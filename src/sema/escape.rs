//! `--lower`: replaces Godot collections that never leave converted code with C# types.
//!
//! Every allocation site and declaration is a node; values flowing between them unify the nodes.
//! One use the C# type cannot serve keeps the whole group as a Godot collection.

use super::api::API;
use super::infer::{binary_ty, parse_int};
use super::naming::{self, pascal};
use super::symbols::{SymKind, Symbols};
use super::types::{Res, Ty};
use crate::diag::Diags;
use crate::syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Record {
    pub name: String,
    pub is_struct: bool,
    /// (GDScript key, C# field, type)
    pub fields: Vec<(String, String, Ty)>,
}

impl Record {
    pub fn field(&self, key: &str) -> String {
        self.fields.iter().find(|f| f.0 == key).map(|f| f.1.clone()).unwrap_or_else(|| pascal(key))
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Debug)]
enum Key {
    Field(usize, String),
    Param(usize, String, usize),
    Return(usize, String),
    Local(usize, u32, u32),
}

#[derive(Default, Clone)]
struct Facts {
    dict: bool,
    /// (file path, position, variable) of the first declaration.
    origin: Option<(usize, Pos, String)>,
    rejected: Option<String>,
    elem: Ty,
    key: Ty,
    /// Key and element types written in the source (`Array[T]`), which the values convert to.
    declared: Option<(Ty, Ty)>,
    resizes: bool,
    iterated: bool,
    erases: bool,
    /// Accessed with a key or index that is not a literal.
    computed: bool,
    used_keys: BTreeSet<String>,
    /// Keys of each dictionary literal, or length of each array literal.
    shapes: BTreeSet<Vec<String>>,
    /// A method is called on an element, by name at run time.
    element_called: bool,
    /// Some literal is `{}`, which a record cannot tell from one with default values.
    empty: bool,
    fields: BTreeMap<String, Ty>,
    /// Written after construction.
    mutated: bool,
    /// Uses that only a full collection supports.
    collection_use: bool,
}

impl Facts {
    fn elem_ty(&self) -> Ty {
        self.declared.as_ref().map(|d| &d.1).unwrap_or(&self.elem).clone()
    }

    fn key_ty(&self) -> Ty {
        self.declared.as_ref().map(|d| &d.0).unwrap_or(&self.key).clone()
    }
}

#[derive(Default)]
struct Graph {
    parent: Vec<usize>,
    facts: Vec<Facts>,
    slots: HashMap<Key, usize>,
}

impl Graph {
    fn node(&mut self, dict: bool) -> usize {
        self.parent.push(self.parent.len());
        self.facts.push(Facts { dict, ..Facts::default() });
        self.parent.len() - 1
    }

    fn find(&self, mut n: usize) -> usize {
        while self.parent[n] != n {
            n = self.parent[n];
        }
        n
    }

    fn at(&mut self, n: usize) -> &mut Facts {
        let r = self.find(n);
        &mut self.facts[r]
    }

    fn reject(&mut self, n: usize, why: &str) {
        self.at(n).rejected.get_or_insert_with(|| why.to_string());
    }

    fn union(&mut self, syms: &Symbols, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return;
        }
        let other = std::mem::take(&mut self.facts[b]);
        self.parent[b] = a;
        let f = &mut self.facts[a];
        if f.dict != other.dict {
            f.rejected.get_or_insert_with(|| "mixes arrays and dictionaries".into());
        }
        // Report the earliest declaration.
        f.origin = match (f.origin.take(), other.origin) {
            (Some(x), Some(y)) => Some(if (x.0, x.1.line) <= (y.0, y.1.line) { x } else { y }),
            (x, y) => x.or(y),
        };
        f.rejected = f.rejected.take().or(other.rejected);
        f.elem = syms.join(&f.elem, &other.elem);
        f.key = syms.join(&f.key, &other.key);
        f.declared = match (f.declared.take(), other.declared) {
            (Some(x), Some(y)) if x != y => {
                f.rejected.get_or_insert_with(|| "is declared with different element types".into());
                Some(x)
            }
            (x, y) => x.or(y),
        };
        f.resizes |= other.resizes;
        f.iterated |= other.iterated;
        f.erases |= other.erases;
        f.computed |= other.computed;
        f.mutated |= other.mutated;
        f.collection_use |= other.collection_use;
        f.used_keys.extend(other.used_keys);
        f.shapes.extend(other.shapes);
        f.empty |= other.empty;
        f.element_called |= other.element_called;
        for (k, t) in other.fields {
            let e = f.fields.entry(k).or_default();
            *e = syms.join(e, &t);
        }
    }
}

fn is_coll(t: &Ty) -> bool {
    matches!(t, Ty::Array(_) | Ty::Dict(..) | Ty::List(_) | Ty::Slice(_) | Ty::Map(..) | Ty::Record(_))
}

fn literal_key(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Str(s) | ExprKind::StrName(s) => Some(s.clone()),
        ExprKind::Int(s) => parse_int(s).map(|v| v.to_string()),
        _ => None,
    }
}

struct Walk<'a> {
    syms: &'a mut Symbols,
    g: Graph,
    decided: Option<&'a HashMap<usize, Ty>>,
    records: &'a [Record],
    class: usize,
    func: String,
    scopes: Vec<HashMap<String, (usize, Ty)>>,
    /// Literal nodes are numbered in visit order, identically in both passes.
    literals: Vec<usize>,
    next_literal: usize,
    /// Loop variables whose type follows the lowered element type.
    loop_vars: Vec<(String, Ty)>,
}

impl Walk<'_> {
    fn decision(&self, n: usize) -> Option<Ty> {
        self.decided?.get(&self.g.find(n)).cloned()
    }

    fn literal(&mut self, dict: bool) -> usize {
        if self.next_literal == self.literals.len() {
            let n = self.g.node(dict);
            self.literals.push(n);
        }
        self.next_literal += 1;
        self.literals[self.next_literal - 1]
    }

    fn slot(&mut self, key: Key, ty: &Ty, name: &str, pos: Pos) -> Option<usize> {
        let dict = matches!(ty, Ty::Dict(..) | Ty::Map(..) | Ty::Record(_));
        if !is_coll(ty) {
            return None;
        }
        if let Some(n) = self.g.slots.get(&key) {
            return Some(*n);
        }
        let n = self.g.node(dict);
        self.g.slots.insert(key, n);
        let class = self.class;
        let f = self.g.at(n);
        f.origin = Some((class, pos, name.to_string()));
        // A declared element type is a fact about the group.
        match ty {
            Ty::Array(e) if !e.is_dynamic() => f.declared = Some((Ty::Unknown, (**e).clone())),
            Ty::Dict(k, v) if !v.is_dynamic() => f.declared = Some(((**k).clone(), (**v).clone())),
            _ => {}
        }
        Some(n)
    }

    fn escape(&mut self, e: &mut Expr, why: &str) {
        if let Some(n) = self.flow(e) {
            self.g.reject(n, why);
        }
    }

    /// `value` is stored into `slot`.
    fn store(&mut self, slot: Option<usize>, value: &mut Expr, why: &str) {
        let from = self.flow(value);
        match (slot, from) {
            (Some(a), Some(b)) => self.g.union(self.syms, a, b),
            (Some(a), None) if matches!(value.kind, ExprKind::Null) => self.g.reject(a, "is compared with or set to null"),
            (Some(a), None) => self.g.reject(a, "receives a collection created by the engine or dynamic code"),
            (None, Some(b)) => self.g.reject(b, why),
            (None, None) => {}
        }
    }

    fn element(&mut self, n: usize, value: &mut Expr) {
        if let Some(inner) = self.flow(value) {
            self.g.reject(inner, "is stored inside another collection");
        }
        if self.g.find(n) != self.source_of(value) {
            let t = value.ty.clone();
            let f = self.g.at(n);
            f.elem = self.syms.join(&f.elem, &t);
        }
    }

    /// The group an element read comes from, so that `a[0] = a[1]` adds no information.
    fn source_of(&mut self, e: &mut Expr) -> usize {
        match &mut e.kind {
            ExprKind::Index(base, _) => {
                let mut b = (**base).clone();
                let saved = self.next_literal;
                let n = self.flow(&mut b).map(|n| self.g.find(n));
                self.next_literal = saved;
                n.unwrap_or(usize::MAX)
            }
            _ => usize::MAX,
        }
    }

    fn access(&mut self, n: usize, key: &mut Expr) {
        let dict = self.g.at(n).dict;
        self.escape(key, "is used as a key");
        match literal_key(key) {
            Some(k) => {
                self.g.at(n).used_keys.insert(k);
            }
            None => self.g.at(n).computed = true,
        }
        if dict {
            let t = key.ty.clone();
            let f = self.g.at(n);
            f.key = self.syms.join(&f.key, &t);
        }
    }

    /// The type of reading `key` from a group.
    fn read_ty(&mut self, n: usize, key: Option<&str>) -> Ty {
        match self.decision(n) {
            Some(Ty::Record(r)) => {
                key.and_then(|k| self.records[r].fields.iter().find(|f| f.0 == k)).map(|f| f.2.clone()).unwrap_or(Ty::Variant)
            }
            Some(Ty::List(e) | Ty::Slice(e) | Ty::Map(_, e)) => *e,
            _ => {
                let f = self.g.at(n);
                let t = match key.and_then(|k| f.fields.get(k)) {
                    Some(t) if f.dict && f.declared.is_none() => t.clone(),
                    _ => f.elem_ty(),
                };
                // While collecting, an unknown read must not count as `Variant`.
                if t == Ty::Unknown && self.decided.is_some() { Ty::Variant } else { t }
            }
        }
    }

    /// Gives an element read its concrete type; kept collections stay as analysis typed them.
    fn retype(&mut self, n: usize, key: Option<&str>, ty: &mut Ty) {
        if self.decided.is_none() || self.decision(n).is_some() {
            *ty = self.read_ty(n, key);
        }
    }

    /// Visits `e` and returns its group if it is a tracked collection.
    fn flow(&mut self, e: &mut Expr) -> Option<usize> {
        let node = self.flow_inner(e);
        if let Some(t) = node.and_then(|n| self.decision(n)) {
            e.ty = t;
        }
        node
    }

    fn flow_inner(&mut self, e: &mut Expr) -> Option<usize> {
        match &mut e.kind {
            ExprKind::Array(items) => {
                let n = self.literal(false);
                let len = items.len();
                self.g.at(n).shapes.insert((0..len).map(|i| i.to_string()).collect());
                for (i, item) in items.iter_mut().enumerate() {
                    self.element(n, item);
                    let t = item.ty.clone();
                    let f = self.g.at(n).fields.entry(i.to_string()).or_default();
                    *f = self.syms.join(f, &t);
                }
                Some(n)
            }
            ExprKind::Dict(pairs) => {
                let n = self.literal(true);
                let mut shape = Vec::new();
                for (k, v) in pairs.iter_mut() {
                    self.escape(k, "is used as a key");
                    self.element(n, v);
                    let kt = k.ty.clone();
                    let vt = v.ty.clone();
                    let key = match &k.kind {
                        ExprKind::Str(s) | ExprKind::StrName(s) => Some(s.clone()),
                        _ => None,
                    };
                    let f = self.g.at(n);
                    f.key = self.syms.join(&f.key, &kt);
                    match key {
                        Some(key) => {
                            shape.push(key.clone());
                            let t = f.fields.entry(key).or_default();
                            *t = self.syms.join(t, &vt);
                        }
                        None => f.computed = true,
                    }
                }
                if pairs.is_empty() {
                    self.g.at(n).empty = true;
                }
                if !shape.is_empty() {
                    shape.sort();
                    self.g.at(n).shapes.insert(shape);
                }
                Some(n)
            }
            ExprKind::Ident(name) => match &e.res {
                Res::Local => {
                    if let Some((_, t)) = self.loop_vars.iter().rev().find(|v| v.0 == *name) {
                        e.ty = t.clone();
                    }
                    let name = name.clone();
                    self.scopes.iter().rev().find_map(|s| s.get(&name)).map(|s| s.0)
                }
                Res::Member(c, n) => {
                    let (c, n) = (*c, n.clone());
                    self.member_slot(c, &n)
                }
                _ => None,
            },
            ExprKind::Attr(base, name) => {
                if let Res::Member(c, n) = &e.res {
                    let (c, n) = (*c, n.clone());
                    self.escape(base, "has a member accessed");
                    return self.member_slot(c, &n);
                }
                let name = name.clone();
                if let Some(n) = self.flow(base) {
                    if self.g.at(n).dict && matches!(e.res, Res::Template(_)) {
                        self.g.at(n).used_keys.insert(name.clone());
                        self.retype(n, Some(&name), &mut e.ty);
                    } else {
                        self.g.reject(n, "has a member accessed");
                    }
                }
                None
            }
            ExprKind::Index(base, idx) => {
                match self.flow(base) {
                    Some(n) => {
                        self.access(n, idx);
                        let key = literal_key(idx);
                        self.retype(n, key.as_deref(), &mut e.ty);
                    }
                    None => self.escape(idx, "is used as an index"),
                }
                None
            }
            ExprKind::Binary(a, op, b) => {
                let op = op.clone();
                match op.as_str() {
                    "in" | "not in" => {
                        let needle = self.flow(a);
                        if let Some(n) = needle {
                            self.g.reject(n, "is searched for");
                        }
                        if let Some(n) = self.flow(b)
                            && self.g.at(n).dict
                        {
                            self.access(n, a);
                            self.g.at(n).collection_use = true;
                        }
                    }
                    "and" | "or" => {
                        self.flow(a);
                        self.flow(b);
                    }
                    _ => {
                        self.escape(a, &format!("is an operand of `{op}`"));
                        self.escape(b, &format!("is an operand of `{op}`"));
                        let t = binary_ty(self.syms, &a.ty, &op, &b.ty);
                        if op != "as" && (t != Ty::Unknown || self.decided.is_none()) {
                            e.ty = t;
                        }
                    }
                }
                None
            }
            ExprKind::Unary(_, x) => {
                // Truthiness works on every lowered type.
                self.flow(x);
                None
            }
            ExprKind::Cond(a, c, b) => {
                self.flow(c);
                let x = self.flow(a);
                let y = self.flow(b);
                match (x, y) {
                    (Some(x), Some(y)) => {
                        self.g.union(self.syms, x, y);
                        Some(x)
                    }
                    (Some(n), None) | (None, Some(n)) => {
                        self.g.reject(n, "shares a conditional with an untracked value");
                        None
                    }
                    (None, None) => {
                        if a.ty.is_numeric() && b.ty.is_numeric() {
                            e.ty = self.syms.join(&a.ty, &b.ty);
                        }
                        None
                    }
                }
            }
            ExprKind::Call(callee, args) => self.call(callee, args, &mut e.ty),
            ExprKind::Super(_, args) => {
                for a in args {
                    self.escape(a, "is passed to a base method");
                }
                None
            }
            ExprKind::Lambda(f) => {
                for p in &mut f.params {
                    if let Some(d) = &mut p.default {
                        self.escape(d, "is a lambda default");
                    }
                }
                let outer = std::mem::take(&mut self.func);
                self.block(&mut f.body);
                self.func = outer;
                None
            }
            ExprKind::Await(x) => {
                let n = self.flow(x);
                if let ExprKind::Call(..) = x.kind {
                    return n;
                }
                if let Some(n) = n {
                    self.g.reject(n, "is awaited");
                }
                None
            }
            _ => None,
        }
    }

    fn member_slot(&mut self, class: usize, name: &str) -> Option<usize> {
        let sym = self.syms.classes[class].get(name)?;
        if !matches!(sym.kind, SymKind::Var | SymKind::Const) {
            return None;
        }
        let (ty, pos, escapes) = (sym.ty.clone(), sym.pos, sym.external || sym.pinned || sym.exported);
        let n = self.slot(Key::Field(class, name.to_string()), &ty, name, pos)?;
        if escapes {
            self.g.reject(n, "is exported or referenced by a scene, resource or string");
        }
        Some(n)
    }

    fn param_slot(&mut self, class: usize, func: &str, i: usize) -> Option<usize> {
        let sym = self.syms.classes[class].get(func)?;
        let p = sym.params.get(i)?;
        let (ty, name, pos) = (p.ty.clone(), p.name.clone(), sym.pos);
        let visible = sym.external || sym.signal_handler || sym.engine_virtual || sym.engine_called;
        let n = self.slot(Key::Param(class, func.to_string(), i), &ty, &name, pos)?;
        if visible {
            self.g.reject(n, "is a parameter of a method the engine calls");
        }
        Some(n)
    }

    fn return_slot(&mut self, class: usize, func: &str) -> Option<usize> {
        let sym = self.syms.classes[class].get(func)?;
        let (ty, pos) = (sym.ty.clone(), sym.pos);
        let visible = sym.external || sym.signal_handler || sym.engine_virtual || sym.engine_called;
        let n = self.slot(Key::Return(class, func.to_string()), &ty, func, pos)?;
        if visible {
            self.g.reject(n, "is returned to the engine");
        }
        Some(n)
    }

    fn call(&mut self, callee: &mut Expr, args: &mut [Expr], ty: &mut Ty) -> Option<usize> {
        if let ExprKind::Attr(base, name) = &mut callee.kind
            && !matches!(callee.res, Res::Member(..))
        {
            let name = name.clone();
            let source = self.source_of(base);
            if source != usize::MAX && callee.res == Res::None {
                self.g.at(source).element_called = true;
            }
            if let Some(n) = self.flow(base) {
                return self.method(n, &name, args, &mut callee.res, ty);
            }
        } else if let ExprKind::Attr(base, _) = &mut callee.kind {
            self.escape(base, "has a method called");
        }
        if let Res::Member(c, f) = &callee.res {
            let (c, f) = (*c, f.clone());
            if self.syms.classes[c].get(&f).is_some_and(|s| s.kind == SymKind::Func) {
                for (i, a) in args.iter_mut().enumerate() {
                    let slot = self.param_slot(c, &f, i);
                    self.store(slot, a, "is passed to an untracked parameter");
                }
                return self.return_slot(c, &f);
            }
        }
        if matches!(&callee.kind, ExprKind::Ident(n) if n == "len") {
            for a in args {
                if let Some(n) = self.flow(a) {
                    self.g.at(n).collection_use = true;
                }
            }
            return None;
        }
        for a in args {
            self.escape(a, "reaches an engine API, builtin function or dynamic call");
        }
        None
    }

    /// A method on a tracked collection.
    fn method(&mut self, n: usize, name: &str, args: &mut [Expr], res: &mut Res, ty: &mut Ty) -> Option<usize> {
        let dict = self.g.at(n).dict;
        let mut result = None;
        let mapped = match (dict, name) {
            (false, "size" | "is_empty") | (false, "has" | "find" | "sort" | "reverse") => {
                for a in args.iter_mut() {
                    self.escape(a, "is searched for");
                }
                true
            }
            (false, "append" | "push_back" | "insert") => {
                self.g.at(n).resizes = true;
                if let Some((value, index)) = args.split_last_mut() {
                    index.iter_mut().for_each(|a| self.escape(a, "is used as an index"));
                    self.element(n, value);
                }
                true
            }
            (false, "remove_at" | "erase" | "clear" | "pop_back" | "pop_front") => {
                self.g.at(n).resizes = true;
                args.iter_mut().for_each(|a| self.escape(a, "is searched for"));
                true
            }
            (false, "append_array") => {
                self.g.at(n).resizes = true;
                for a in args.iter_mut() {
                    match self.flow(a) {
                        Some(o) => self.g.union(self.syms, n, o),
                        None => self.g.reject(n, "appends an untracked array"),
                    }
                }
                true
            }
            (_, "duplicate") => {
                if args.first().is_some_and(|a| !matches!(a.kind, ExprKind::Bool(false))) {
                    self.g.reject(n, "is deep duplicated");
                }
                result = Some(n);
                true
            }
            (true, "size" | "is_empty" | "keys" | "values") => {
                self.g.at(n).collection_use = true;
                if matches!(name, "keys" | "values") {
                    self.g.at(n).iterated = true;
                }
                true
            }
            (true, "clear") => {
                self.g.at(n).collection_use = true;
                self.g.at(n).erases = true;
                true
            }
            (true, "erase") => {
                self.g.at(n).erases = true;
                args.iter_mut().for_each(|a| self.access(n, a));
                true
            }
            (true, "has") => {
                self.g.at(n).collection_use = true;
                args.iter_mut().for_each(|a| self.access(n, a));
                true
            }
            (true, "get") => {
                if let Some((key, default)) = args.split_first_mut() {
                    self.access(n, key);
                    default.iter_mut().for_each(|a| self.element(n, a));
                }
                true
            }
            _ => false,
        };
        if !mapped {
            args.iter_mut().for_each(|a| self.escape(a, "is passed to an unmapped method"));
            self.g.reject(n, &format!("calls `{name}`"));
            return None;
        }
        if matches!(name, "pop_back" | "pop_front") {
            self.retype(n, None, ty);
        }
        if name == "get" {
            self.retype(n, args.first().and_then(literal_key).as_deref(), ty);
        }
        if let Some(t) = self.decision(n) {
            let template = match (&t, name) {
                (Ty::Slice(_), "size") => "{recv}.Length".to_string(),
                (Ty::Slice(_), "is_empty") => "({recv}.Length == 0)".into(),
                (Ty::Slice(_), "has") => "(System.Array.IndexOf<{elem}>({recv}, {0}) >= 0)".into(),
                (Ty::Slice(_), "find") => "System.Array.IndexOf<{elem}>({recv}, {0})".into(),
                (Ty::Slice(_), "sort") => "System.Array.Sort({recv})".into(),
                (Ty::Slice(_), "reverse") => "System.Array.Reverse({recv})".into(),
                (Ty::Slice(_), "duplicate") => "{recv}[..]".into(),
                (Ty::List(_) | Ty::Map(..), "duplicate") => "new(({recv}))".into(),
                (Ty::Map(..), "has") => "{recv}.ContainsKey({0})".into(),
                // A copy, which the loop body may change the dictionary under.
                (Ty::Map(..), "keys") => "Rt.ToList({recv}.Keys)".into(),
                (Ty::Map(..), "values") => "Rt.ToList({recv}.Values)".into(),
                (Ty::Map(..), "get") => "Rt.DictGet({recv}, {args})".into(),
                _ => API.over(if dict { "Dictionary" } else { "Array" }, name).and_then(|o| o.clone()).unwrap_or_else(|| {
                    format!("{{recv}}.{}({{args}})", pascal(name))
                }),
            };
            if matches!(t, Ty::Record(_)) {
                return result;
            }
            *res = Res::Template(template);
            if let (Ty::Map(k, v), "keys" | "values") = (&t, name) {
                *ty = Ty::List(if name == "keys" { k.clone() } else { v.clone() });
            }
        }
        result
    }

    fn block(&mut self, b: &mut Block) {
        self.scopes.push(HashMap::new());
        for s in b {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    fn declare_local(&mut self, l: &mut Local) -> Option<usize> {
        let ty = l.ty.clone();
        let slot = self.slot(Key::Local(self.class, l.pos.line, l.pos.col), &ty, &l.name, l.pos);
        if let Some(n) = slot {
            if let Some(t) = self.decision(n) {
                l.ty = t;
            }
            self.scopes.last_mut().expect("scope").insert(l.name.clone(), (n, ty));
        }
        slot
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::Expr(e) => {
                self.flow(e);
            }
            StmtKind::Var(l, v, _) => {
                let slot = self.declare_local(l);
                if let Some(v) = v {
                    self.store(slot, v, "is stored in a dynamic variable");
                }
            }
            StmtKind::Assign(target, op, value) => {
                if let ExprKind::Index(base, idx) = &mut target.kind
                    && let Some(n) = self.flow(base)
                {
                    self.access(n, idx);
                    self.g.at(n).mutated = true;
                    self.write(n, literal_key(idx), op, value);
                    self.retype(n, literal_key(idx).as_deref(), &mut target.ty);
                    return;
                }
                if let ExprKind::Attr(base, name) = &mut target.kind
                    && matches!(target.res, Res::Template(_))
                {
                    let name = name.clone();
                    if let Some(n) = self.flow(base) {
                        self.g.at(n).used_keys.insert(name.clone());
                        self.g.at(n).mutated = true;
                        self.write(n, Some(name.clone()), op, value);
                        self.retype(n, Some(&name), &mut target.ty);
                        return;
                    }
                }
                let slot = self.flow(target);
                if op == "=" {
                    self.store(slot, value, "is stored in a dynamic or engine target");
                } else {
                    if let Some(n) = slot {
                        self.g.reject(n, "is modified with a compound operator");
                    }
                    self.escape(value, "is used with a compound operator");
                }
            }
            StmtKind::If(arms, other) => {
                for (c, b) in arms {
                    self.flow(c);
                    self.block(b);
                }
                if let Some(b) = other {
                    self.block(b);
                }
            }
            StmtKind::While(c, b) => {
                self.flow(c);
                self.block(b);
            }
            StmtKind::For(l, iter, b) => {
                let mark = self.loop_vars.len();
                if let Some(n) = self.flow(iter) {
                    self.g.at(n).iterated = true;
                    self.g.at(n).collection_use = true;
                    if l.annot.is_none() {
                        let ty = match self.decision(n) {
                            Some(Ty::List(e) | Ty::Slice(e)) => Some(*e),
                            Some(Ty::Map(k, _)) => Some(*k),
                            Some(_) => None,
                            // Kept collections yield what analysis typed.
                            None if self.decided.is_some() => None,
                            None => {
                                let f = self.g.at(n);
                                Some(if f.dict { f.key_ty() } else { f.elem_ty() })
                            }
                        };
                        if let Some(ty) = ty {
                            if self.decided.is_some() {
                                l.ty = ty.clone();
                            }
                            self.loop_vars.push((l.name.clone(), ty));
                        }
                    }
                }
                self.scopes.push(HashMap::new());
                self.block(b);
                self.scopes.pop();
                self.loop_vars.truncate(mark);
            }
            StmtKind::Match(v, arms) => {
                self.escape(v, "is matched against patterns");
                for a in arms {
                    if let Some(g) = &mut a.guard {
                        self.flow(g);
                    }
                    self.block(&mut a.body);
                }
            }
            StmtKind::Return(Some(v)) => {
                let slot = if self.func.is_empty() { None } else { self.return_slot(self.class, &self.func.clone()) };
                self.store(slot, v, "is returned from a dynamic function");
            }
            _ => {}
        }
    }

    fn write(&mut self, n: usize, key: Option<String>, op: &str, value: &mut Expr) {
        if let Some(inner) = self.flow(value) {
            self.g.reject(inner, "is stored inside another collection");
        }
        let mut t = value.ty.clone();
        if op != "=" {
            let current = self.read_ty(n, key.as_deref());
            t = binary_ty(self.syms, &current, op.trim_end_matches('='), &t);
        }
        let f = self.g.at(n);
        f.elem = self.syms.join(&f.elem, &t);
        if let Some(key) = key {
            let e = f.fields.entry(key).or_default();
            *e = self.syms.join(e, &t);
        }
    }

    fn run(&mut self, asts: &mut [Class]) {
        self.next_literal = 0;
        for (i, ast) in asts.iter_mut().enumerate() {
            self.class = i;
            for m in &mut ast.members {
                self.func.clear();
                self.scopes = vec![HashMap::new()];
                match &mut m.kind {
                    MemberKind::Var(v) => {
                        let slot = self.member_slot(i, &v.local.name);
                        if let Some(n) = slot
                            && let Some(t) = self.decision(n)
                        {
                            v.local.ty = t;
                        }
                        if let Some(e) = &mut v.value {
                            self.store(slot, e, "is stored in a dynamic field");
                        }
                        for acc in [&mut v.setter, &mut v.getter].into_iter().flatten() {
                            if let Accessor::Inline(_, b) = acc {
                                self.block(b);
                            }
                        }
                    }
                    MemberKind::Const(l, e) => {
                        let slot = self.member_slot(i, &l.name);
                        self.store(slot, e, "is stored in a dynamic constant");
                    }
                    MemberKind::Func(f) => {
                        self.func = f.name.clone();
                        for (p, param) in f.params.iter_mut().enumerate() {
                            let slot = self.param_slot(i, &f.name, p);
                            if let Some(n) = slot {
                                let ty = param.local.ty.clone();
                                self.scopes[0].insert(param.local.name.clone(), (n, ty));
                                if let Some(t) = self.decision(n) {
                                    param.local.ty = t;
                                }
                            }
                            if let Some(d) = &mut param.default {
                                self.store(slot, d, "is a default of a dynamic parameter");
                            }
                        }
                        self.block(&mut f.body);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn is_value(t: &Ty) -> bool {
    matches!(t, Ty::Bool | Ty::Int | Ty::Long | Ty::Float | Ty::String | Ty::Enum(_) | Ty::Builtin(_))
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The C# type of one group, or why it stays a Godot collection.
fn decide(f: &Facts, records: &mut Vec<Record>, taken: &mut BTreeSet<String>) -> Result<Ty, String> {
    let name = |f: &Facts| {
        let var = f.origin.as_ref().map(|o| o.2.trim_start_matches('_')).unwrap_or("data");
        let mut name = pascal(var);
        if taken.contains(&name) {
            name.push_str("Data");
        }
        naming::unique(&name, |n| taken.contains(n))
    };
    if let Some(why) = &f.rejected {
        return Err(why.clone());
    }
    let (key_ty, elem_ty) = (f.key_ty(), f.elem_ty());
    let nested = |t: &Ty| is_coll(t);
    if matches!(elem_ty, Ty::Packed(_)) && f.element_called {
        return Err("holds packed arrays that are changed in place".into());
    }
    if nested(&elem_ty) {
        return Err("holds other collections".into());
    }
    if f.dict {
        let record = f.shapes.len() == 1
            && f.declared.is_none()
            && !f.computed
            && !f.collection_use
            && !f.iterated
            && !f.erases
            && !f.empty
            && f.shapes.iter().flatten().all(|k| identifier(k))
            && f.used_keys.iter().all(|k| f.shapes.iter().any(|s| s.contains(k)));
        if record {
            let keys = f.shapes.iter().next().expect("one shape");
            let fields: Vec<(String, String, Ty)> = keys
                .iter()
                .map(|k| {
                    let t = f.fields.get(k).cloned().unwrap_or(Ty::Variant);
                    let t = if matches!(t, Ty::Unknown | Ty::Null) || nested(&t) { Ty::Variant } else { t };
                    (k.clone(), pascal(k), t)
                })
                .collect();
            let name = name(f);
            taken.insert(name.clone());
            let is_struct = !f.mutated && fields.iter().all(|x| is_value(&x.2));
            records.push(Record { name, is_struct, fields });
            return Ok(Ty::Record(records.len() - 1));
        }
        if f.iterated && f.erases {
            return Err("is iterated and erased from, so insertion order matters".into());
        }
        if key_ty.is_dynamic() || elem_ty.is_dynamic() || elem_ty == Ty::Null {
            return Err("has mixed or unknown key or value types".into());
        }
        return Ok(Ty::Map(Box::new(key_ty), Box::new(elem_ty)));
    }
    if elem_ty == Ty::Variant {
        let fixed = f.shapes.len() == 1 && !f.resizes && !f.computed && !f.iterated && !f.collection_use;
        let len = f.shapes.iter().next().map_or(0, Vec::len);
        if fixed && len > 0 && f.used_keys.iter().all(|k| k.parse::<usize>().is_ok_and(|i| i < len)) {
            let fields = (0..len)
                .map(|i| {
                    let t = f.fields.get(&i.to_string()).cloned().unwrap_or(Ty::Variant);
                    let t = if matches!(t, Ty::Unknown | Ty::Null) || nested(&t) { Ty::Variant } else { t };
                    (i.to_string(), format!("Item{i}"), t)
                })
                .collect();
            let name = name(f);
            taken.insert(name.clone());
            records.push(Record { name, is_struct: false, fields });
            return Ok(Ty::Record(records.len() - 1));
        }
        return Err("has mixed element types".into());
    }
    if elem_ty == Ty::Unknown || elem_ty == Ty::Null {
        return Err("has an unknown element type".into());
    }
    let elem = Box::new(elem_ty);
    Ok(if f.resizes { Ty::List(elem) } else { Ty::Slice(elem) })
}

/// Rewrites declaration and expression types of every collection that can be lowered.
pub fn lower(asts: &mut [Class], syms: &mut Symbols, paths: &[String], diags: &mut Diags) -> Vec<Record> {
    let mut taken: BTreeSet<String> = syms.classes.iter().map(|c| c.cs.clone()).collect();
    // A generated type must not hide an engine type, a member or a reserved name.
    taken.extend(API.sharp.types.keys().chain(API.sharp.enums.keys()).filter_map(|n| n.split(['.', '<']).next()).map(str::to_string));
    taken.extend(syms.classes.iter().flat_map(|c| &c.members).map(|m| m.cs.clone()));
    taken.extend(naming::RESERVED.iter().map(|n| n.to_string()));
    let mut walk = Walk {
        syms,
        g: Graph::default(),
        decided: None,
        records: &[],
        class: 0,
        func: String::new(),
        scopes: Vec::new(),
        literals: Vec::new(),
        next_literal: 0,
        loop_vars: Vec::new(),
    };
    // Element types feed expressions which feed element types. Collecting works on a copy.
    let mut scratch = asts.to_vec();
    for _ in 0..3 {
        walk.run(&mut scratch);
    }
    let mut records = Vec::new();
    let mut decided = HashMap::new();
    for n in 0..walk.g.parent.len() {
        if walk.g.find(n) != n {
            continue;
        }
        let facts = &walk.g.facts[n];
        match decide(facts, &mut records, &mut taken) {
            Ok(t) => {
                decided.insert(n, t);
            }
            Err(why) => {
                if let Some((class, pos, var)) = &facts.origin {
                    let path = &paths[walk.syms.classes[*class].file];
                    diags.warn(path, *pos, "GD2CS005", format!("`{var}` stays a Godot collection: it {why}"));
                }
            }
        }
    }
    walk.decided = Some(&decided);
    walk.records = &records;
    walk.run(asts);
    for (key, n) in &walk.g.slots {
        let Some(t) = decided.get(&walk.g.find(*n)) else { continue };
        match key {
            Key::Field(c, name) | Key::Return(c, name) => {
                if let Some(s) = walk.syms.classes[*c].get_mut(name) {
                    s.ty = t.clone();
                }
            }
            Key::Param(c, func, i) => {
                if let Some(s) = walk.syms.classes[*c].get_mut(func) {
                    s.params[*i].ty = t.clone();
                }
            }
            Key::Local(..) => {}
        }
    }
    records
}
