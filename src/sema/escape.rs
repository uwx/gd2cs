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
    pub fields: Vec<Field>,
}

pub struct Field {
    /// GDScript key.
    pub key: String,
    /// C# name.
    pub name: String,
    pub ty: Ty,
    /// Only some of the literals have the key; `null` when it is missing.
    pub optional: bool,
}

impl Record {
    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }
}

/// Whether C# stores this type by value, so that "missing" needs `Nullable<T>`.
pub fn is_cs_struct(t: &Ty, records: &[Record]) -> bool {
    match t {
        Ty::Bool | Ty::Int | Ty::Long | Ty::Float | Ty::Enum(_) | Ty::Builtin(_) | Ty::Variant => true,
        Ty::Record(r) => records[*r].is_struct,
        _ => false,
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Debug)]
enum Key {
    Field(usize, String),
    Param(usize, String, usize),
    Return(usize, String),
    Local(usize, u32, u32),
    /// The result of a cast.
    Cast(usize, u32, u32),
}

#[derive(Default, Clone)]
struct Facts {
    dict: bool,
    /// (file path, position, variable) of the first declaration.
    origin: Option<(usize, Pos, String)>,
    rejected: Option<String>,
    /// Why the declarations of the group cannot share a C# type.
    conflict: Option<String>,
    /// Type of the elements that are not collections.
    elem: Ty,
    key: Ty,
    /// The Godot type, for when the group stays a Godot collection.
    kept: Ty,
    /// Group of the elements that are collections.
    inner: Option<usize>,
    /// The same for elements with a literal key, while the group may become a record.
    inners: BTreeMap<String, usize>,
    /// The group cannot be a record, so all its elements are one group.
    uniform: bool,
    /// Elements are compared by value.
    compares: bool,
    /// Types of `get` defaults, by key.
    defaults: BTreeMap<String, Ty>,
    /// Keys modified with a compound operator.
    compound: BTreeSet<String>,
    /// Keys tested with `has`.
    tested: BTreeSet<String>,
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

    fn nested(&self) -> bool {
        self.inner.is_some() || !self.inners.is_empty()
    }

    /// Whether collections are stored next to other values.
    fn mixed(&self) -> bool {
        self.nested() && !matches!(self.elem, Ty::Unknown)
    }

    fn keys(&self) -> BTreeSet<&String> {
        self.shapes.iter().flatten().collect()
    }

    /// A fixed set of literal keys: becomes a record.
    fn is_record(&self) -> bool {
        if self.declared.is_some() || self.uniform || self.computed || self.collection_use || self.iterated || self.shapes.is_empty() {
            return false;
        }
        if self.dict {
            let keys = self.keys();
            return !self.erases
                && !self.empty
                && keys.iter().all(|k| identifier(k))
                && self.used_keys.iter().chain(&self.tested).all(|k| keys.contains(k));
        }
        let len = self.shapes.first().map_or(0, Vec::len);
        (self.elem == Ty::Variant || self.mixed())
            && self.shapes.len() == 1
            && !self.resizes
            && len > 0
            && self.used_keys.iter().all(|k| k.parse::<usize>().is_ok_and(|i| i < len))
    }

    /// Forgets how the group is used but not what flows into it, before walking the project again.
    fn forget_uses(&mut self) {
        *self = Facts {
            dict: self.dict,
            origin: self.origin.take(),
            elem: std::mem::take(&mut self.elem),
            key: std::mem::take(&mut self.key),
            kept: std::mem::take(&mut self.kept),
            inner: self.inner,
            inners: std::mem::take(&mut self.inners),
            uniform: self.uniform,
            declared: self.declared.take(),
            fields: std::mem::take(&mut self.fields),
            // Conflicts between declarations are found when groups meet, which happens once.
            conflict: self.conflict.take(),
            ..Facts::default()
        };
    }
}

#[derive(Default)]
struct Graph {
    parent: Vec<usize>,
    facts: Vec<Facts>,
    slots: HashMap<Key, usize>,
    /// Groups were linked during the current walk.
    merged: bool,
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
        let mut pending = vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            let (a, b) = (self.find(a), self.find(b));
            if a == b {
                continue;
            }
            self.merged = true;
            let other = std::mem::take(&mut self.facts[b]);
            self.parent[b] = a;
            let f = &mut self.facts[a];
            f.conflict = f.conflict.take().or(other.conflict);
            if f.dict != other.dict {
                f.conflict.get_or_insert_with(|| "mixes arrays and dictionaries".into());
            }
            // Report the earliest declaration.
            f.origin = match (f.origin.take(), other.origin) {
                (Some(x), Some(y)) => Some(if (x.0, x.1.line) <= (y.0, y.1.line) { x } else { y }),
                (x, y) => x.or(y),
            };
            f.rejected = f.rejected.take().or(other.rejected);
            f.elem = syms.join(&f.elem, &other.elem);
            f.key = syms.join(&f.key, &other.key);
            f.kept = syms.join(&f.kept, &other.kept);
            f.declared = match (f.declared.take(), other.declared) {
                (Some(x), Some(y)) if x != y => {
                    f.conflict.get_or_insert_with(|| "is declared with different element types".into());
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
            f.compares |= other.compares;
            f.uniform |= other.uniform;
            f.used_keys.extend(other.used_keys);
            f.compound.extend(other.compound);
            f.tested.extend(other.tested);
            f.shapes.extend(other.shapes);
            f.empty |= other.empty;
            f.element_called |= other.element_called;
            for (k, t) in other.fields {
                let e = f.fields.entry(k).or_default();
                *e = syms.join(e, &t);
            }
            for (k, t) in other.defaults {
                let e = f.defaults.entry(k).or_default();
                *e = syms.join(e, &t);
            }
            match (f.inner, other.inner) {
                (Some(x), Some(y)) => pending.push((x, y)),
                (x, y) => f.inner = x.or(y),
            }
            for (k, n) in other.inners {
                match f.inners.get(&k) {
                    Some(m) => pending.push((*m, n)),
                    None => {
                        f.inners.insert(k, n);
                    }
                }
            }
        }
    }

    /// The group of the collections stored in `n`, under `key` if it is a literal.
    fn child(&mut self, n: usize, key: Option<&str>) -> Option<usize> {
        let f = self.at(n);
        key.and_then(|k| f.inners.get(k)).copied().or(f.inner)
    }

    fn add_child(&mut self, syms: &Symbols, n: usize, key: Option<&str>, child: usize) {
        let f = self.at(n);
        let old = match key {
            Some(k) if !f.uniform => f.inners.insert(k.to_string(), child),
            _ => f.inner.replace(child),
        };
        if let Some(old) = old {
            self.union(syms, old, child);
        } else {
            self.merged = true;
        }
    }

    /// Makes the elements of every group that cannot be a record one group.
    fn unify_elements(&mut self, syms: &Symbols) {
        for n in 0..self.parent.len() {
            if self.find(n) != n || self.facts[n].is_record() {
                continue;
            }
            self.facts[n].uniform = true;
            for (_, c) in std::mem::take(&mut self.facts[n].inners) {
                self.add_child(syms, n, None, c);
            }
        }
    }

    /// Keeps the content of a kept collection, which must be Godot collections too.
    fn propagate(&mut self) {
        let mut pending: Vec<usize> = (0..self.parent.len()).filter(|n| self.find(*n) == *n && self.facts[*n].rejected.is_some()).collect();
        while let Some(n) = pending.pop() {
            let children: Vec<usize> = self.facts[n].inner.iter().chain(self.facts[n].inners.values()).copied().collect();
            for c in children {
                let c = self.find(c);
                if self.facts[c].rejected.is_none() {
                    self.reject(c, "is stored inside a collection that stays a Godot collection");
                    pending.push(c);
                }
            }
        }
    }

    /// Whether `n` contains itself, for which there is no C# type.
    fn is_recursive(&self, n: usize) -> bool {
        let mut seen = BTreeSet::new();
        let mut pending = vec![n];
        while let Some(m) = pending.pop() {
            for c in self.facts[m].inner.iter().chain(self.facts[m].inners.values()) {
                let c = self.find(*c);
                if c == n {
                    return true;
                }
                if seen.insert(c) {
                    pending.push(c);
                }
            }
        }
        false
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
    scopes: Vec<HashMap<String, usize>>,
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
        if let Some(n) = self.g.slots.get(&key) {
            return Some(*n);
        }
        if !is_coll(ty) {
            return None;
        }
        let n = self.typed_node(ty);
        self.g.slots.insert(key, n);
        let class = self.class;
        self.g.at(n).origin = Some((class, pos, name.to_string()));
        Some(n)
    }

    /// A group with the facts its Godot type declares.
    fn typed_node(&mut self, ty: &Ty) -> usize {
        let n = self.g.node(matches!(ty, Ty::Dict(..) | Ty::Map(..) | Ty::Record(_)));
        self.g.at(n).kept = ty.clone();
        let elem = match ty {
            Ty::Array(e) if !e.is_dynamic() => (Ty::Unknown, (**e).clone()),
            Ty::Dict(k, v) if !v.is_dynamic() => ((**k).clone(), (**v).clone()),
            _ => return n,
        };
        if is_coll(&elem.1) {
            let c = self.typed_node(&elem.1);
            let f = self.g.at(n);
            f.inner = Some(c);
            f.uniform = true;
            f.key = elem.0;
        } else {
            self.g.at(n).declared = Some(elem);
        }
        n
    }

    /// The group of a declaration without a type, when the value it starts with is a collection.
    fn adopt(&mut self, key: Key, name: &str, pos: Pos, from: usize) -> usize {
        if let Some(n) = self.g.slots.get(&key) {
            return *n;
        }
        let from = self.g.find(from);
        let n = self.g.node(self.g.facts[from].dict);
        self.g.slots.insert(key, n);
        self.g.at(n).origin = Some((self.class, pos, name.to_string()));
        n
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

    /// `value` is stored in the collection `n`.
    fn element(&mut self, n: usize, key: Option<&str>, value: &mut Expr) {
        let inner = self.flow(value).or_else(|| {
            is_coll(&value.ty).then(|| {
                let key = Key::Cast(self.class, value.pos.line, value.pos.col);
                let c = match self.g.slots.get(&key) {
                    Some(c) => *c,
                    None => {
                        let c = self.typed_node(&value.ty);
                        self.g.slots.insert(key, c);
                        c
                    }
                };
                self.g.reject(c, "receives a collection created by the engine or dynamic code");
                c
            })
        });
        if let Some(c) = inner {
            if self.g.child(n, key).map(|x| self.g.find(x)) != Some(self.g.find(c)) {
                self.g.add_child(self.syms, n, key, c);
            }
            return;
        }
        if matches!(value.kind, ExprKind::Null)
            && let Some(c) = self.g.child(n, key)
        {
            self.g.reject(c, "is compared with or set to null");
        }
        if self.g.find(n) != self.source_of(value) {
            let t = value.ty.clone();
            let f = self.g.at(n);
            f.elem = self.syms.join(&f.elem, &t);
            if let Some(key) = key {
                let e = f.fields.entry(key.to_string()).or_default();
                *e = self.syms.join(e, &t);
            }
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
        if let Some(c) = self.g.child(n, key) {
            return self.decision(c).unwrap_or_else(|| self.g.at(c).kept.clone());
        }
        match self.decision(n) {
            Some(Ty::Record(r)) => {
                key.and_then(|k| self.records[r].field(k)).map(|f| f.ty.clone()).unwrap_or(Ty::Variant)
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

    fn keep(&mut self, n: usize, ty: &Ty) {
        if is_coll(ty) && self.decided.is_none() {
            let f = self.g.at(n);
            f.kept = self.syms.join(&f.kept, ty);
        }
    }

    fn flow_inner(&mut self, e: &mut Expr) -> Option<usize> {
        // `[] as Array[T]` is the literal with a declared type.
        if let ExprKind::Binary(a, op, _) = &mut e.kind
            && op == "as"
            && is_coll(&e.ty)
        {
            let from = self.flow(a);
            let key = Key::Cast(self.class, e.pos.line, e.pos.col);
            let n = self.slot(key, &e.ty.clone(), "", e.pos)?;
            self.g.at(n).origin = None;
            match from {
                Some(from) => self.g.union(self.syms, n, from),
                None => self.g.reject(n, "receives a collection created by the engine or dynamic code"),
            }
            if self.decision(n).is_some() {
                *e = std::mem::replace(a, Expr::new(e.pos, ExprKind::Null));
            }
            return Some(n);
        }
        match &mut e.kind {
            ExprKind::Array(items) => {
                let n = self.literal(false);
                let len = items.len();
                self.g.at(n).shapes.insert((0..len).map(|i| i.to_string()).collect());
                self.keep(n, &e.ty);
                for (i, item) in items.iter_mut().enumerate() {
                    self.element(n, Some(&i.to_string()), item);
                }
                Some(n)
            }
            ExprKind::Dict(pairs) => {
                let n = self.literal(true);
                let mut shape = Vec::new();
                self.keep(n, &e.ty);
                for (k, v) in pairs.iter_mut() {
                    self.escape(k, "is used as a key");
                    let key = match &k.kind {
                        ExprKind::Str(s) | ExprKind::StrName(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.element(n, key.as_deref(), v);
                    let kt = k.ty.clone();
                    let f = self.g.at(n);
                    f.key = self.syms.join(&f.key, &kt);
                    match key {
                        Some(key) => shape.push(key),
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
                    self.scopes.iter().rev().find_map(|s| s.get(&name)).copied()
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
                    if self.g.at(n).dict && matches!(e.res, Res::None | Res::Template(_)) {
                        self.g.at(n).used_keys.insert(name.clone());
                        self.retype(n, Some(&name), &mut e.ty);
                        if matches!(self.decision(n), Some(Ty::Map(..))) {
                            e.res = Res::Template(format!("{{recv}}[{}]", crate::syntax::strings::encode(&name)));
                        }
                        return self.g.child(n, Some(&name));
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
                        return self.g.child(n, key.as_deref());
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
                        let hay = self.flow(b);
                        if let Some(n) = hay {
                            self.g.at(n).compares |= !self.g.at(n).dict;
                        }
                        if let Some(n) = hay
                            && self.g.at(n).dict
                        {
                            self.test(n, a);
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

    /// `key in n` or `n.has(key)`.
    fn test(&mut self, n: usize, key: &mut Expr) {
        match &key.kind {
            ExprKind::Str(s) | ExprKind::StrName(s) => {
                let s = s.clone();
                let t = key.ty.clone();
                let f = self.g.at(n);
                f.key = self.syms.join(&f.key, &t);
                f.tested.insert(s);
            }
            _ => {
                self.access(n, key);
                self.g.at(n).collection_use = true;
            }
        }
    }

    /// A method on a tracked collection.
    fn method(&mut self, n: usize, name: &str, args: &mut [Expr], res: &mut Res, ty: &mut Ty) -> Option<usize> {
        let dict = self.g.at(n).dict;
        let mut result = None;
        if matches!((dict, name), (false, "has" | "find" | "erase" | "sort")) {
            self.g.at(n).compares = true;
        }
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
                    self.element(n, None, value);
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
                self.g.at(n).collection_use |= dict;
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
                if name == "values" && self.g.at(n).nested() {
                    self.g.reject(n, "lists the collections it holds");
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
                args.iter_mut().for_each(|a| self.test(n, a));
                true
            }
            (true, "get") => {
                if let Some((key, default)) = args.split_first_mut() {
                    self.access(n, key);
                    self.default(n, literal_key(key), default.first_mut());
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
            result = self.g.child(n, None);
        }
        if name == "get" {
            let key = args.first().and_then(literal_key);
            self.retype(n, key.as_deref(), ty);
            result = self.g.child(n, key.as_deref());
        }
        if ty.is_dynamic() && (self.decided.is_none() || self.decision(n).is_some()) {
            match name {
                "size" | "find" => *ty = Ty::Int,
                "is_empty" | "has" => *ty = Ty::Bool,
                _ => {}
            }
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

    /// The value `get` returns when `key` is missing.
    fn default(&mut self, n: usize, key: Option<String>, default: Option<&mut Expr>) {
        let ty = match default {
            Some(e) => {
                let null = matches!(e.kind, ExprKind::Null);
                let before = self.g.at(n).fields.clone();
                self.element(n, key.as_deref(), e);
                // A default says nothing about the values that are present.
                self.g.at(n).fields = before;
                if null { Ty::Null } else { e.ty.clone() }
            }
            None => Ty::Null,
        };
        if let Some(key) = key {
            let e = self.g.at(n).defaults.entry(key).or_insert_with(|| ty.clone());
            *e = self.syms.join(e, &ty);
        }
    }

    fn block(&mut self, b: &mut Block) {
        self.scopes.push(HashMap::new());
        for s in b {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    fn declare_local(&mut self, l: &mut Local) -> Option<usize> {
        let slot = if is_coll(&l.ty) {
            self.slot(Key::Local(self.class, l.pos.line, l.pos.col), &l.ty.clone(), &l.name, l.pos)
        } else {
            None
        };
        if let Some(n) = slot {
            self.bind(l, n);
        }
        slot
    }

    fn bind(&mut self, l: &mut Local, n: usize) {
        if let Some(t) = self.decision(n) {
            l.ty = t;
        }
        self.scopes.last_mut().expect("scope").insert(l.name.clone(), n);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::Expr(e) => {
                self.flow(e);
            }
            StmtKind::Var(l, v, _) => {
                let slot = self.declare_local(l);
                if let Some(v) = v {
                    let untyped = slot.is_none() && l.ty.is_dynamic() && !matches!(l.annot, Some(TypeRef::Named(..)));
                    if untyped && let Some(from) = self.flow(v) {
                        let n = self.adopt(Key::Local(self.class, l.pos.line, l.pos.col), &l.name, l.pos, from);
                        self.g.union(self.syms, n, from);
                        self.bind(l, n);
                    } else if !untyped {
                        self.store(slot, v, "is stored in a dynamic variable");
                    }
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
                    && matches!(target.res, Res::None | Res::Template(_))
                {
                    let name = name.clone();
                    if let Some(n) = self.flow(base) {
                        self.g.at(n).used_keys.insert(name.clone());
                        self.g.at(n).mutated = true;
                        self.write(n, Some(name.clone()), op, value);
                        self.retype(n, Some(&name), &mut target.ty);
                        if matches!(self.decision(n), Some(Ty::Map(..))) {
                            target.res = Res::Template(format!("{{recv}}[{}]", crate::syntax::strings::encode(&name)));
                        }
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
                let mut scope = HashMap::new();
                if let Some(n) = self.flow(iter) {
                    self.g.at(n).iterated = true;
                    self.g.at(n).collection_use = true;
                    let child = if self.g.at(n).dict { None } else { self.g.child(n, None) };
                    if let Some(c) = child {
                        scope.insert(l.name.clone(), c);
                        if self.decision(n).is_some() {
                            l.ty = self.read_ty(n, None);
                            self.loop_vars.push((l.name.clone(), l.ty.clone()));
                        }
                    } else if l.annot.is_none() {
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
                self.scopes.push(scope);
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
        if op == "=" {
            self.element(n, key.as_deref(), value);
            return;
        }
        if let Some(c) = self.g.child(n, key.as_deref()) {
            self.g.reject(c, "is modified with a compound operator");
        }
        self.escape(value, "is used with a compound operator");
        let current = self.read_ty(n, key.as_deref());
        let t = binary_ty(self.syms, &current, op.trim_end_matches('='), &value.ty);
        let f = self.g.at(n);
        f.elem = self.syms.join(&f.elem, &t);
        if let Some(key) = key {
            let e = f.fields.entry(key.clone()).or_default();
            *e = self.syms.join(e, &t);
            f.compound.insert(key);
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
                                self.scopes[0].insert(param.local.name.clone(), n);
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

/// Why a group must stay a Godot collection, judging by its own use.
fn obstacle(f: &Facts) -> Option<String> {
    if let Some(why) = f.rejected.as_ref().or(f.conflict.as_ref()) {
        return Some(why.clone());
    }
    let (key, elem) = (f.key_ty(), f.elem_ty());
    let why = if matches!(elem, Ty::Packed(_)) && f.element_called {
        "holds packed arrays that are changed in place"
    } else if f.nested() && f.compares {
        "compares the collections it holds"
    } else if f.is_record() {
        let odd = f.dict && f.keys().into_iter().any(|k| {
            let optional = !f.shapes.iter().all(|s| s.contains(k));
            optional && !f.inners.contains_key(k) && !optional_field(f, k)
        });
        if !odd {
            return None;
        }
        "reads missing keys in a way a record cannot tell from present ones"
    } else if f.dict && f.iterated && f.erases {
        "is iterated and erased from, so insertion order matters"
    } else if f.dict && (is_coll(&key) || key.is_dynamic()) {
        "has mixed or unknown key or value types"
    } else if f.nested() {
        if !f.mixed() {
            return None;
        }
        "holds collections and other values"
    } else if f.dict && (elem.is_dynamic() || elem == Ty::Null) {
        "has mixed or unknown key or value types"
    } else if elem == Ty::Variant {
        "has mixed element types"
    } else if elem == Ty::Unknown || elem == Ty::Null {
        "has an unknown element type"
    } else {
        return None;
    };
    Some(why.into())
}

/// Whether `null` can stand for a missing `k` in every use of it.
fn optional_field(f: &Facts, k: &str) -> bool {
    let ty = f.fields.get(k).cloned().unwrap_or(Ty::Variant);
    // A stored `null` would look like a missing key.
    let nullable = matches!(ty, Ty::Engine(_) | Ty::Script(_) | Ty::Variant | Ty::Unknown | Ty::Null);
    let default = match f.defaults.get(k) {
        None => true,
        Some(Ty::Null) => matches!(ty, Ty::Engine(_) | Ty::Script(_)),
        Some(d) => !nullable && *d == ty,
    };
    default && !f.compound.contains(k) && !(nullable && f.tested.contains(k)) && !matches!(ty, Ty::Unknown | Ty::Null)
}

/// Builds the C# types of the groups that can be lowered.
struct Types<'a> {
    g: &'a Graph,
    decided: HashMap<usize, Ty>,
    records: Vec<Record>,
    taken: &'a mut BTreeSet<String>,
}

impl Types<'_> {
    fn of(&mut self, n: usize, hint: &str) -> Ty {
        let n = self.g.find(n);
        if let Some(t) = self.decided.get(&n) {
            return t.clone();
        }
        let f = &self.g.facts[n];
        if f.rejected.is_some() {
            return f.kept.clone();
        }
        let hint = f.origin.as_ref().map(|o| o.2.trim_start_matches('_')).filter(|n| !n.is_empty()).unwrap_or(hint);
        let t = if f.is_record() {
            self.record(f, hint)
        } else {
            let elem = match f.inner {
                Some(c) => self.of(c, &format!("{}_item", hint.trim_end_matches('s'))),
                None => f.elem_ty(),
            };
            match f.dict {
                true => Ty::Map(Box::new(f.key_ty()), Box::new(elem)),
                false if f.resizes => Ty::List(Box::new(elem)),
                false => Ty::Slice(Box::new(elem)),
            }
        };
        self.decided.insert(n, t.clone());
        t
    }

    fn record(&mut self, f: &Facts, hint: &str) -> Ty {
        let mut keys: Vec<&String> = f.keys().into_iter().collect();
        if !f.dict {
            keys.sort_by_key(|k| k.parse::<usize>().unwrap_or(0));
        }
        let mut fields: Vec<Field> = Vec::new();
        for k in keys {
            let ty = match f.inners.get(k) {
                Some(_) if f.fields.get(k).is_some_and(|t| *t != Ty::Null) => Ty::Variant,
                Some(c) => self.of(*c, k),
                None => match f.fields.get(k) {
                    Some(t) if !matches!(t, Ty::Unknown | Ty::Null) => t.clone(),
                    _ => Ty::Variant,
                },
            };
            let name = if f.dict { pascal(k) } else { format!("Item{k}") };
            fields.push(Field { key: k.clone(), name, ty, optional: !f.shapes.iter().all(|s| s.contains(k)) });
        }
        // Optional parameters of a record struct come last.
        fields.sort_by_key(|x| x.optional);
        let mut name = pascal(if hint.is_empty() { "data" } else { hint });
        if self.taken.contains(&name) {
            name.push_str("Data");
        }
        let name = naming::unique(&name, |n| self.taken.contains(n));
        self.taken.insert(name.clone());
        let is_struct = f.dict && !f.mutated && fields.iter().all(|x| is_value(&x.ty));
        self.records.push(Record { name, is_struct, fields });
        Ty::Record(self.records.len() - 1)
    }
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
    for round in 0.. {
        walk.g.merged = false;
        walk.g.facts.iter_mut().for_each(Facts::forget_uses);
        walk.run(&mut scratch);
        if round >= 2 {
            walk.g.unify_elements(walk.syms);
            // Uses are complete once no more groups are linked.
            if !walk.g.merged {
                break;
            }
        }
    }
    let roots: Vec<usize> = (0..walk.g.parent.len()).filter(|n| walk.g.find(*n) == *n).collect();
    for &n in &roots {
        if let Some(why) = obstacle(&walk.g.facts[n]) {
            walk.g.facts[n].rejected = Some(why);
        } else if walk.g.is_recursive(n) {
            walk.g.reject(n, "contains itself");
        }
    }
    walk.g.propagate();
    let mut types = Types { g: &walk.g, decided: HashMap::new(), records: Vec::new(), taken: &mut taken };
    for &n in &roots {
        let facts = &walk.g.facts[n];
        if facts.rejected.is_none() {
            types.of(n, "");
        } else if let (Some((class, pos, var)), Some(why)) = (&facts.origin, &facts.rejected) {
            let path = &paths[walk.syms.classes[*class].file];
            diags.warn(path, *pos, "GD2CS005", format!("`{var}` stays a Godot collection: it {why}"));
        }
    }
    let Types { decided, records, .. } = types;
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
            Key::Local(..) | Key::Cast(..) => {}
        }
    }
    records
}
