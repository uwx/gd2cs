//! Declares symbols, then types every expression to a fixpoint over the whole project.

use super::api::{API, norm};
use super::symbols::*;
use super::types::{ApiKind, Res, Ty};
use crate::diag::Diags;
use crate::syntax::ast::*;
use std::collections::{HashMap, HashSet};

pub fn is_literal(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::StrName(_) => true,
        ExprKind::NodePath(_) | ExprKind::Array(_) | ExprKind::Dict(_) => true,
        ExprKind::Unary(op, x) => op == "-" && is_literal(x),
        _ => false,
    }
}

/// The typed array in `x as Array[T]`, which parses as an index expression.
fn cast_type(e: &Expr) -> Option<TypeRef> {
    fn name(e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Ident(n) => Some(n.clone()),
            ExprKind::Attr(b, n) => Some(format!("{}.{n}", name(b)?)),
            _ => None,
        }
    }
    match &e.kind {
        ExprKind::Index(base, t) if matches!(&base.kind, ExprKind::Ident(n) if n == "Array") => {
            Some(TypeRef::Named("Array".into(), vec![TypeRef::Named(name(t)?, Vec::new())]))
        }
        _ => None,
    }
}

/// Registers members of every class. `asts[i]` belongs to `syms.classes[i]`.
pub fn declare(asts: &[Class], syms: &mut Symbols) {
    for (i, ast) in asts.iter().enumerate() {
        for m in &ast.members {
            let sym = match &m.kind {
                MemberKind::Var(v) => {
                    let mut s = Sym::new(&v.local.name, SymKind::Var, m.pos);
                    s.is_static = v.is_static;
                    s.exported = m.annotations.iter().any(|a| a.name.starts_with("export"));
                    Some(s)
                }
                MemberKind::Const(l, _) => Some(Sym::new(&l.name, SymKind::Const, m.pos)),
                MemberKind::Signal(n, params) => {
                    let mut s = Sym::new(n, SymKind::Signal, m.pos);
                    s.ty = Ty::Builtin("Signal".into());
                    s.declared = true;
                    s.params = params.iter().map(|p| ParamSym { name: p.local.name.clone(), ty: Ty::Unknown, declared: false, by_ref: false, written: false }).collect();
                    Some(s)
                }
                MemberKind::Func(f) => {
                    let mut s = Sym::new(&f.name, SymKind::Func, f.pos);
                    s.is_static = f.is_static;
                    s.params = f.params.iter().map(|p| ParamSym { name: p.local.name.clone(), ty: Ty::Unknown, declared: false, by_ref: false, written: false }).collect();
                    Some(s)
                }
                MemberKind::Enum(e) => {
                    if let Some(n) = &e.name {
                        let mut s = Sym::new(n, SymKind::Enum, m.pos);
                        s.ty = Ty::Meta(Box::new(Ty::Enum(syms.enum_name(i, n))));
                        s.declared = true;
                        Some(s)
                    } else {
                        for (name, _, pos) in &e.values {
                            let mut s = Sym::new(name, SymKind::EnumValue, *pos);
                            s.ty = Ty::script_int();
                            s.declared = true;
                            syms.classes[i].add(s);
                        }
                        None
                    }
                }
                _ => None,
            };
            if let Some(s) = sym {
                syms.classes[i].add(s);
            }
        }
    }
    // Inner classes are members of their outer class.
    for i in 0..syms.classes.len() {
        let inner: Vec<(String, usize)> = syms.classes[i].inner.iter().map(|(n, c)| (n.clone(), *c)).collect();
        for (name, c) in inner {
            let mut s = Sym::new(&name, SymKind::Class, asts[c].pos);
            s.ty = Ty::Meta(Box::new(Ty::Script(c)));
            s.declared = true;
            syms.classes[i].add(s);
        }
    }
}

/// Applies annotations and engine signatures, which need all symbols declared.
pub fn declare_types(asts: &[Class], syms: &mut Symbols, infer: bool) {
    for (i, ast) in asts.iter().enumerate() {
        for m in &ast.members {
            match &m.kind {
                MemberKind::Var(v) => {
                    let ty = match &v.local.annot {
                        Some(t @ TypeRef::Named(..)) => Some(syms.type_ref(i, t)),
                        Some(TypeRef::Inferred) => None,
                        None if !infer && !v.value.as_ref().is_some_and(is_literal) => Some(Ty::Variant),
                        None => None,
                    };
                    if let (Some(ty), Some(s)) = (ty, syms.classes[i].get_mut(&v.local.name)) {
                        s.ty = ty;
                        s.declared = true;
                    }
                }
                MemberKind::Const(l, _) => {
                    if let Some(t @ TypeRef::Named(..)) = &l.annot {
                        let ty = syms.type_ref(i, t);
                        if let Some(s) = syms.classes[i].get_mut(&l.name) {
                            s.ty = ty;
                            s.declared = true;
                        }
                    }
                }
                MemberKind::Signal(name, params) => {
                    let tys: Vec<Option<Ty>> = params.iter().map(|p| p.local.annot.as_ref().map(|t| syms.type_ref(i, t))).collect();
                    if let Some(s) = syms.classes[i].get_mut(name) {
                        for (p, t) in s.params.iter_mut().zip(tys) {
                            if let Some(t) = t {
                                p.ty = t;
                                p.declared = true;
                            } else if !infer {
                                p.ty = Ty::Variant;
                                p.declared = true;
                            }
                        }
                    }
                }
                MemberKind::Func(f) => {
                    let virt = API.virtual_method(syms.engine_base(i), &f.name);
                    let tys: Vec<Option<Ty>> = f
                        .params
                        .iter()
                        .enumerate()
                        // An override must have the engine's signature, whatever is annotated.
                        .map(|(n, p)| match (virt.and_then(|v| v.params.get(n)), &p.local.annot) {
                            (Some(cp), _) => Some(API.cs_ty(&cp.ty)),
                            (None, Some(t @ TypeRef::Named(..))) => Some(syms.type_ref(i, t)),
                            _ => None,
                        })
                        .collect();
                    let mut ret = f.ret.as_ref().map(|t| syms.type_ref(i, t));
                    if let Some(v) = virt {
                        ret = Some(API.cs_ty(&v.ty));
                    }
                    let is_virtual = virt.is_some();
                    if let Some(s) = syms.classes[i].get_mut(&f.name) {
                        s.engine_virtual = is_virtual;
                        for (p, t) in s.params.iter_mut().zip(tys) {
                            if let Some(t) = t {
                                p.ty = t;
                                p.declared = true;
                            }
                        }
                        if let Some(r) = ret {
                            s.ty = r;
                            s.declared = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Overrides.
    for i in 0..syms.classes.len() {
        let Some(base) = syms.script_base(i) else { continue };
        let names: Vec<String> =
            syms.classes[i].members.iter().filter(|m| m.kind == SymKind::Func && !m.is_static && m.name != "_init").map(|m| m.name.clone()).collect();
        for name in names {
            let Some((owner, s)) = syms.find(base, &name) else { continue };
            if s.kind != SymKind::Func {
                continue;
            }
            if let Some(s) = syms.classes[owner].get_mut(&name) {
                s.overridden = true;
            }
            if let Some(s) = syms.classes[i].get_mut(&name) {
                s.overrides = true;
            }
        }
    }
}

struct Scope {
    vars: HashMap<String, (Ty, bool)>,
}

struct Walk<'a> {
    syms: &'a mut Symbols,
    class: usize,
    infer: bool,
    scopes: Vec<Scope>,
    returns: Ty,
    has_await: bool,
    changed: bool,
    /// Declarations are final; a variable that only ever holds `null` is a `Variant`.
    settled: bool,
    report: Option<(&'a mut Diags, &'a str)>,
}

/// Runs inference until declarations stop changing, then reports unmapped names.
pub fn analyze(asts: &mut [Class], syms: &mut Symbols, infer: bool, paths: &[String], diags: &mut Diags) {
    for _ in 0..12 {
        if !pass(asts, syms, infer, false, None) {
            break;
        }
    }
    // Whatever nothing assigned is dynamic.
    for c in &mut syms.classes {
        for m in &mut c.members {
            if matches!(m.ty, Ty::Unknown | Ty::Null) {
                m.ty = if m.kind == SymKind::Func { Ty::Void } else { Ty::Variant };
            }
            for p in &mut m.params {
                if matches!(p.ty, Ty::Unknown | Ty::Null) {
                    p.ty = Ty::Variant;
                }
            }
        }
    }
    for _ in 0..4 {
        if !pass(asts, syms, infer, true, None) {
            break;
        }
    }
    pass(asts, syms, infer, true, Some((diags, paths)));
}

fn pass(asts: &mut [Class], syms: &mut Symbols, infer: bool, settled: bool, mut report: Option<(&mut Diags, &[String])>) -> bool {
    let mut changed = false;
    for (i, ast) in asts.iter_mut().enumerate() {
        let file = syms.classes[i].file;
        let mut w = Walk {
            syms,
            class: i,
            infer,
            scopes: Vec::new(),
            returns: Ty::Unknown,
            has_await: false,
            changed: false,
            settled,
            report: report.as_mut().map(|(d, p)| (&mut **d, p[file].as_str())),
        };
        for m in &mut ast.members {
            for a in &mut m.annotations {
                for arg in &mut a.args {
                    w.expr(arg);
                }
            }
            w.member(m);
        }
        changed |= w.changed;
    }
    changed |= link_overrides(syms);
    changed |= link_connections(syms);
    changed
}

fn link_connections(syms: &mut Symbols) -> bool {
    let mut changed = false;
    for n in 0..syms.connections.len() {
        let ((sc, sig), (c, method)) = syms.connections[n].clone();
        let Some(tys) = syms.classes[sc].get(&sig).map(|s| s.params.iter().map(|p| p.ty.clone()).collect::<Vec<_>>()) else { continue };
        for (i, t) in tys.iter().enumerate() {
            let Some(p) = syms.classes[c].get(&method).and_then(|s| s.params.get(i)) else { break };
            let new = syms.join(&p.ty, t);
            if !p.declared && new != p.ty {
                syms.classes[c].get_mut(&method).expect("just found").params[i].ty = new;
                changed = true;
            }
        }
    }
    changed
}

fn link_overrides(syms: &mut Symbols) -> bool {
    let mut changed = false;
    for i in 0..syms.classes.len() {
        let Some(base) = syms.script_base(i) else { continue };
        let names: Vec<String> = syms.classes[i].members.iter().filter(|m| m.overrides).map(|m| m.name.clone()).collect();
        for name in names {
            let Some((owner, b)) = syms.find(base, &name) else { continue };
            let b = b.clone();
            let Some(mut d) = syms.classes[i].get(&name).cloned() else { continue };
            let mut b2 = b.clone();
            let ret = syms.join(&b.ty, &d.ty);
            changed |= ret != b.ty || ret != d.ty;
            b2.ty = ret.clone();
            d.ty = ret;
            for (x, y) in b2.params.iter_mut().zip(d.params.iter_mut()) {
                let t = syms.join(&x.ty, &y.ty);
                changed |= t != x.ty || t != y.ty;
                x.ty = t.clone();
                y.ty = t;
            }
            b2.coroutine |= d.coroutine;
            d.coroutine = b2.coroutine;
            if let Some(s) = syms.classes[owner].get_mut(&name) {
                *s = b2;
            }
            if let Some(s) = syms.classes[i].get_mut(&name) {
                *s = d;
            }
        }
    }
    changed
}

impl Walk<'_> {
    fn diag(&mut self, pos: Pos, code: &str, msg: String) {
        if let Some((d, path)) = &mut self.report {
            d.error(path, pos, code, msg);
        }
    }

    fn widen_sym(&mut self, class: usize, name: &str, ty: &Ty) {
        let ty = &ty.clone().declared_as();
        if *ty == Ty::Unknown || *ty == Ty::Void {
            return;
        }
        let Some(s) = self.syms.classes[class].get(name) else { return };
        if s.declared {
            return;
        }
        let new = self.syms.join(&s.ty, ty);
        if new != s.ty {
            self.changed = true;
            self.syms.classes[class].get_mut(name).expect("just found").ty = new;
        }
    }

    fn widen_param(&mut self, class: usize, name: &str, idx: usize, ty: &Ty) {
        let ty = &ty.clone().declared_as();
        if *ty == Ty::Unknown || *ty == Ty::Void {
            return;
        }
        let Some(p) = self.syms.classes[class].get(name).and_then(|s| s.params.get(idx)) else { return };
        if p.declared {
            return;
        }
        let new = self.syms.join(&p.ty, ty);
        if new != p.ty {
            self.changed = true;
            self.syms.classes[class].get_mut(name).expect("just found").params[idx].ty = new;
        }
    }

    fn flag(&mut self, class: usize, name: &str, f: impl FnOnce(&mut Sym) -> &mut bool) {
        if let Some(s) = self.syms.classes[class].get_mut(name) {
            let b = f(s);
            if !*b {
                *b = true;
                self.changed = true;
            }
        }
    }

    fn lookup_local(&self, name: &str) -> Option<&(Ty, bool)> {
        self.scopes.iter().rev().find_map(|s| s.vars.get(name))
    }

    /// Declares a local from its annotation and previous inference.
    fn declare_local(&mut self, l: &mut Local, init: Option<(&Ty, bool)>) {
        let (ty, declared) = match &l.annot {
            Some(t @ TypeRef::Named(..)) => (self.syms.type_ref(self.class, t), true),
            Some(TypeRef::Inferred) => (init.map(|i| i.0.clone().declared_as()).unwrap_or(Ty::Variant), true),
            None if !self.infer && !init.is_some_and(|i| i.1) => (Ty::Variant, true),
            None => {
                let mut ty = l.ty.clone();
                if let Some((t, _)) = init {
                    ty = self.syms.join(&ty, &t.clone().declared_as());
                }
                (ty, false)
            }
        };
        let ty = if self.settled && ty == Ty::Null { Ty::Variant } else { ty };
        if ty != l.ty {
            self.changed = true;
            l.ty = ty.clone();
        }
        if let Some(s) = self.scopes.last_mut() {
            s.vars.insert(l.name.clone(), (ty, declared));
        }
    }

    fn close_scope(&mut self, block: &mut Block) {
        let scope = self.scopes.pop().expect("scope");
        for s in block {
            if let StmtKind::Var(l, ..) = &mut s.kind
                && let Some((t, _)) = scope.vars.get(&l.name)
                && *t != l.ty
            {
                l.ty = t.clone();
                self.changed = true;
            }
        }
    }

    fn member(&mut self, m: &mut Member) {
        let class = self.class;
        match &mut m.kind {
            MemberKind::Var(v) => {
                if let Some(e) = &mut v.value {
                    let t = self.expr(e);
                    if matches!(v.local.annot, Some(TypeRef::Inferred)) {
                        if let Some(s) = self.syms.classes[class].get_mut(&v.local.name)
                            && t != Ty::Unknown
                            && s.ty != t.clone().declared_as()
                        {
                            s.ty = t.clone().declared_as();
                            s.declared = true;
                            self.changed = true;
                        }
                    } else {
                        self.widen_sym(class, &v.local.name, &t);
                    }
                }
                let ty = self.syms.classes[class].get(&v.local.name).map(|s| s.ty.clone()).unwrap_or_default();
                v.local.ty = ty.clone();
                for (acc, is_set) in [(&mut v.setter, true), (&mut v.getter, false)] {
                    match acc {
                        Some(Accessor::Inline(param, body)) => {
                            self.scopes.push(Scope { vars: HashMap::new() });
                            if let Some(p) = param {
                                p.ty = ty.clone();
                                self.scopes.last_mut().expect("scope").vars.insert(p.name.clone(), (ty.clone(), true));
                            }
                            let outer = std::mem::replace(&mut self.returns, Ty::Unknown);
                            self.block(body);
                            let r = std::mem::replace(&mut self.returns, outer);
                            if !is_set {
                                self.widen_sym(class, &v.local.name, &r);
                            }
                            self.scopes.pop();
                        }
                        Some(Accessor::Method(name)) => {
                            let name = name.clone();
                            if is_set {
                                self.widen_param(class, &name, 0, &ty);
                            }
                        }
                        None => {}
                    }
                }
            }
            MemberKind::Const(l, e) => {
                let t = self.expr(e);
                self.widen_sym(class, &l.name, &t);
                l.ty = self.syms.classes[class].get(&l.name).map(|s| s.ty.clone()).unwrap_or_default();
            }
            MemberKind::Enum(en) => {
                for (_, v, _) in &mut en.values {
                    if let Some(e) = v {
                        self.expr(e);
                    }
                }
            }
            MemberKind::Func(f) => self.func(f),
            _ => {}
        }
    }

    fn func(&mut self, f: &mut Func) {
        let class = self.class;
        let Some(sym) = self.syms.classes[class].get(&f.name).cloned() else { return };
        self.scopes.push(Scope { vars: HashMap::new() });
        self.returns = Ty::Unknown;
        self.has_await = false;
        for (i, p) in f.params.iter_mut().enumerate() {
            if let Some(d) = &mut p.default {
                let t = self.expr(d);
                if matches!(p.local.annot, Some(TypeRef::Inferred)) || self.infer {
                    self.widen_param(class, &f.name, i, &t);
                } else if !sym.params[i].declared {
                    self.widen_param(class, &f.name, i, &Ty::Variant);
                }
            } else if !self.infer && !sym.params[i].declared {
                self.widen_param(class, &f.name, i, &Ty::Variant);
            }
            if sym.external && !sym.signal_handler {
                self.widen_param(class, &f.name, i, &Ty::Variant);
            }
            let ty = self.syms.classes[class].get(&f.name).map(|s| s.params[i].ty.clone()).unwrap_or_default();
            p.local.ty = ty.clone();
            self.scopes.last_mut().expect("scope").vars.insert(p.local.name.clone(), (ty, true));
        }
        if let Some(args) = &mut f.base_args {
            let base = self.syms.script_base(class);
            for (i, a) in args.iter_mut().enumerate() {
                let t = self.expr(a);
                if let Some(b) = base {
                    self.widen_param(b, "_init", i, &t);
                }
            }
        }
        self.block(&mut f.body);
        self.scopes.pop();
        let mut ret = std::mem::replace(&mut self.returns, Ty::Unknown);
        if ret == Ty::Unknown && !has_value_return(&f.body) {
            ret = Ty::Void;
        } else if !self.infer && ret != Ty::Void {
            ret = Ty::Variant;
        }
        if ret != Ty::Void {
            self.widen_sym(class, &f.name, &ret);
        }
        if self.has_await {
            self.flag(class, &f.name, |s| &mut s.coroutine);
        }
    }

    fn block(&mut self, b: &mut Block) {
        self.scopes.push(Scope { vars: HashMap::new() });
        for s in b.iter_mut() {
            self.stmt(s);
        }
        self.close_scope(b);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::Expr(e) => {
                self.expr(e);
            }
            StmtKind::Var(l, v, _) => {
                let init = v.as_mut().map(|e| {
                    let t = self.expr(e);
                    (t, is_literal(e))
                });
                self.declare_local(l, init.as_ref().map(|(t, lit)| (t, *lit)));
            }
            StmtKind::Assign(target, op, value) => {
                let tt = self.expr(target);
                let mut vt = self.expr(value);
                if op != "=" {
                    vt = binary_ty(self.syms, &tt, op.trim_end_matches('='), &vt);
                }
                match (&target.kind, &target.res) {
                    (ExprKind::Ident(n), Res::Local) => {
                        let n = n.clone();
                        let joined = self.lookup_local(&n).filter(|(_, d)| !d).map(|(t, _)| self.syms.join(t, &vt.clone().declared_as()));
                        if let Some(j) = joined
                            && let Some(e) = self.scopes.iter_mut().rev().find_map(|s| s.vars.get_mut(&n))
                            && e.0 != j
                        {
                            e.0 = j;
                            self.changed = true;
                        }
                    }
                    (_, Res::Member(c, n)) => {
                        let (c, n) = (*c, n.clone());
                        self.widen_sym(c, &n, &vt);
                    }
                    _ => {}
                }
            }
            StmtKind::If(arms, other) => {
                for (c, b) in arms {
                    self.expr(c);
                    self.block(b);
                }
                if let Some(b) = other {
                    self.block(b);
                }
            }
            StmtKind::For(l, iter, body) => {
                let it = self.expr(iter);
                let elem = match (&iter.kind, &it) {
                    (ExprKind::Call(f, _), _) if matches!(&f.kind, ExprKind::Ident(n) if n == "range") => Ty::script_int(),
                    (_, Ty::Int | Ty::Long) => Ty::script_int(),
                    (_, Ty::Float) => Ty::Float,
                    (_, Ty::String) => Ty::String,
                    (_, Ty::Array(e)) => (**e).clone(),
                    (_, Ty::Packed(e)) => (**e).clone().widened(),
                    (_, Ty::Dict(k, _)) => (**k).clone(),
                    (_, Ty::Unknown) => Ty::Unknown,
                    _ => Ty::Variant,
                };
                self.scopes.push(Scope { vars: HashMap::new() });
                let ty = match &l.annot {
                    Some(t) => self.syms.type_ref(self.class, t),
                    None => elem.declared_as(),
                };
                if ty != l.ty && ty != Ty::Unknown {
                    l.ty = ty;
                    self.changed = true;
                }
                self.scopes.last_mut().expect("scope").vars.insert(l.name.clone(), (l.ty.clone(), true));
                self.block(body);
                self.scopes.pop();
            }
            StmtKind::While(c, b) => {
                self.expr(c);
                self.block(b);
            }
            StmtKind::Match(v, arms) => {
                let t = self.expr(v);
                for a in arms {
                    self.scopes.push(Scope { vars: HashMap::new() });
                    for p in &mut a.patterns {
                        self.pattern(p, &t);
                    }
                    if let Some(g) = &mut a.guard {
                        self.expr(g);
                    }
                    self.block(&mut a.body);
                    self.scopes.pop();
                }
            }
            StmtKind::Return(v) => {
                let t = match v {
                    Some(e) => self.expr(e),
                    None => return,
                };
                // Whoever awaits the result waits for the coroutine it comes from.
                if let Some(e) = v
                    && let ExprKind::Call(callee, _) = &e.kind
                    && let Res::Member(c, n) = &callee.res
                    && self.syms.classes[*c].get(n).is_some_and(|s| s.kind == SymKind::Func && s.coroutine)
                {
                    let call = std::mem::replace(e, Expr::new(e.pos, ExprKind::Null));
                    *e = Expr::new(call.pos, ExprKind::Await(Box::new(call)));
                    self.expr(e);
                    self.changed = true;
                }
                self.returns = self.syms.join(&self.returns, &t);
            }
            _ => {}
        }
    }

    fn pattern(&mut self, p: &mut Expr, scrutinee: &Ty) {
        match &mut p.kind {
            ExprKind::Binding(l) => {
                l.ty = if *scrutinee == Ty::Unknown { Ty::Variant } else { scrutinee.clone() };
                p.ty = l.ty.clone();
                self.scopes.last_mut().expect("scope").vars.insert(l.name.clone(), (l.ty.clone(), true));
            }
            ExprKind::Array(items) => {
                p.ty = Ty::untyped_array();
                for i in items {
                    self.pattern(i, &Ty::Variant);
                }
            }
            ExprKind::Dict(pairs) => {
                p.ty = Ty::untyped_dict();
                for (k, v) in pairs {
                    self.expr(k);
                    self.pattern(v, &Ty::Variant);
                }
            }
            ExprKind::OpenEnding => {}
            ExprKind::Ident(n) if n == "_" => {}
            _ => {
                self.expr(p);
            }
        }
    }

    fn expr(&mut self, e: &mut Expr) -> Ty {
        let ty = self.expr_inner(e);
        e.ty = ty.clone();
        ty
    }

    fn expr_inner(&mut self, e: &mut Expr) -> Ty {
        let pos = e.pos;
        match &mut e.kind {
            ExprKind::Null => Ty::Null,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Int(s) => {
                if parse_int(s).is_some_and(|v| v > i32::MAX as i128 || v < i32::MIN as i128) { Ty::Long } else { Ty::script_int() }
            }
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(_) => Ty::String,
            ExprKind::StrName(_) => Ty::StringName,
            ExprKind::NodePath(_) => Ty::NodePath,
            ExprKind::GetNode(path) => {
                e.res = Res::None;
                self.syms.node_types.get(&(self.class, path.clone())).cloned().unwrap_or(Ty::Engine("Node".into()))
            }
            ExprKind::Ident(name) => {
                let name = name.clone();
                let (ty, res) = self.ident(&name, pos);
                e.res = res;
                ty
            }
            ExprKind::Array(items) => {
                for i in items {
                    self.expr(i);
                }
                Ty::untyped_array()
            }
            ExprKind::Dict(pairs) => {
                for (k, v) in pairs {
                    self.expr(k);
                    self.expr(v);
                }
                Ty::untyped_dict()
            }
            ExprKind::Unary(op, x) => {
                let t = self.expr(x);
                match op.as_str() {
                    "not" => Ty::Bool,
                    "~" if !t.is_dynamic() => Ty::script_int(),
                    _ => t,
                }
            }
            ExprKind::Binary(l, op, r) => {
                let lt = self.expr(l);
                let rt = match cast_type(r) {
                    Some(t) if op == "as" => {
                        r.ty = Ty::Meta(Box::new(self.syms.type_ref(self.class, &t)));
                        r.ty.clone()
                    }
                    _ => self.expr(r),
                };
                match op.as_str() {
                    "as" => match rt {
                        Ty::Meta(t) => *t,
                        _ => Ty::Variant,
                    },
                    _ => binary_ty(self.syms, &lt, op, &rt),
                }
            }
            ExprKind::Cond(a, c, b) => {
                let at = self.expr(a);
                self.expr(c);
                let bt = self.expr(b);
                self.syms.join(&at, &bt)
            }
            ExprKind::Attr(base, name) => {
                let bt = self.expr(base);
                let name = name.clone();
                let (ty, res) = self.attr(&bt, &name, pos, false);
                e.res = res;
                ty
            }
            ExprKind::Index(base, idx) => {
                let bt = self.expr(base);
                self.expr(idx);
                match bt {
                    Ty::Array(t) => *t,
                    Ty::Packed(t) => t.widened(),
                    Ty::Dict(_, v) => *v,
                    Ty::String => Ty::String,
                    Ty::Unknown => Ty::Unknown,
                    Ty::Builtin(b) if b.starts_with("Vector") => {
                        if b.ends_with('I') { Ty::script_int() } else { Ty::Float }
                    }
                    _ => Ty::Variant,
                }
            }
            ExprKind::Call(callee, args) => self.call(callee, args),
            ExprKind::Super(name, args) => {
                let tys: Vec<Ty> = args.iter_mut().map(|a| self.expr(a)).collect();
                self.super_call(name, &tys, e.pos, &mut e.res)
            }
            ExprKind::Lambda(f) => {
                self.scopes.push(Scope { vars: HashMap::new() });
                for p in &mut f.params {
                    if let Some(d) = &mut p.default {
                        self.expr(d);
                    }
                    let ty = match &p.local.annot {
                        Some(t @ TypeRef::Named(..)) => self.syms.type_ref(self.class, t),
                        _ => Ty::Variant,
                    };
                    p.local.ty = ty.clone();
                    self.scopes.last_mut().expect("scope").vars.insert(p.local.name.clone(), (ty, true));
                }
                let outer = std::mem::replace(&mut self.returns, Ty::Unknown);
                let outer_await = std::mem::replace(&mut self.has_await, false);
                self.block(&mut f.body);
                let ret = std::mem::replace(&mut self.returns, outer);
                self.has_await = outer_await;
                self.scopes.pop();
                e.ty = if f.ret.is_some() {
                    f.ret.as_ref().map(|t| self.syms.type_ref(self.class, t)).unwrap_or_default()
                } else if has_value_return(&f.body) {
                    ret
                } else {
                    Ty::Void
                };
                // The expression is a Callable; the body's return type is kept in `res`.
                e.res = Res::Cs(if e.ty == Ty::Void { String::new() } else { "func".into() });
                Ty::Builtin("Callable".into())
            }
            ExprKind::Await(x) => {
                self.has_await = true;
                let t = self.expr(x);
                if let ExprKind::Call(callee, _) = &x.kind
                    && let Res::Member(c, n) = &callee.res
                {
                    let (c, n) = (*c, n.clone());
                    self.flag(c, &n, |s| &mut s.awaited);
                }
                match t {
                    Ty::Builtin(b) if b == "Signal" => Ty::Variant,
                    t => t,
                }
            }
            ExprKind::Binding(_) | ExprKind::OpenEnding => Ty::Variant,
        }
    }

    fn member_ref(&mut self, owner: usize, name: &str, called: bool) -> (Ty, Res) {
        let s = self.syms.classes[owner].get(name).expect("found by caller");
        let (kind, ty) = (s.kind, s.ty.clone());
        if owner != self.class {
            if self.syms.derives(self.class, owner) {
                self.flag(owner, name, |s| &mut s.used_by_subclass);
            } else {
                self.flag(owner, name, |s| &mut s.used_outside);
            }
        }
        let res = Res::Member(owner, name.to_string());
        match kind {
            SymKind::Func if !called => {
                self.flag(owner, name, |s| &mut s.engine_called);
                (Ty::Builtin("Callable".into()), res)
            }
            SymKind::EnumValue => (Ty::script_int(), res),
            _ => (ty, res),
        }
    }

    fn ident(&mut self, name: &str, pos: Pos) -> (Ty, Res) {
        if let Some((t, _)) = self.lookup_local(name) {
            return (t.clone(), Res::Local);
        }
        let class = self.class;
        match name {
            "self" => return (Ty::Script(class), Res::Cs("this".into())),
            "super" => return (self.syms.classes[class].base.clone(), Res::Cs("base".into())),
            _ => {}
        }
        if let Some((owner, _)) = self.syms.lookup(class, name) {
            return self.member_ref(owner, name, false);
        }
        if let Some(c) = self.syms.globals.get(name) {
            return (Ty::Meta(Box::new(Ty::Script(*c))), Res::None);
        }
        if let Some(t) = self.syms.autoloads.get(name) {
            return (t.clone(), Res::Autoload(name.to_string()));
        }
        let base = self.syms.engine_base(class).to_string();
        let found = self.engine_member(&base, name, false);
        if found.1 != Res::None {
            return found;
        }
        if API.is_singleton(name)
            && let Some(c) = API.engine_class(name)
        {
            // `EditorInterface` is not a static class like the other singletons.
            if API.member(c, "singleton", &["property"]).is_some_and(|(o, m)| o == c && m.ty == c) {
                return (Ty::Engine(c.to_string()), Res::Cs(format!("{c}.Singleton")));
            }
            return (Ty::Meta(Box::new(Ty::Engine(c.to_string()))), Res::Cs(c.to_string()));
        }
        if let Some(c) = API.engine_class(name) {
            return (Ty::Meta(Box::new(Ty::Engine(c.to_string()))), Res::Cs(c.to_string()));
        }
        if API.is_builtin(name) || matches!(name, "int" | "float" | "bool") {
            let t = API.gd_ty(name);
            return (Ty::Meta(Box::new(t)), Res::None);
        }
        let constant = match name {
            "PI" => Some("Mathf.Pi"),
            "TAU" => Some("Mathf.Tau"),
            "INF" => Some("Mathf.Inf"),
            "NAN" => Some("Mathf.NaN"),
            _ => None,
        };
        if let Some(c) = constant {
            return (Ty::Float, Res::Cs(c.into()));
        }
        if let Some((cs, ty)) = API.enum_constant(None, name) {
            return (ty, Res::Cs(cs));
        }
        if let Some(t) = self.syms.named_type(class, name) {
            return (Ty::Meta(Box::new(t)), Res::None);
        }
        self.diag(pos, "GD2CS003", format!("unknown identifier `{name}`"));
        (Ty::Variant, Res::Unmapped(name.to_string()))
    }

    /// Property, signal, method, constant or enum of an engine class.
    fn engine_member(&mut self, cs: &str, name: &str, called: bool) -> (Ty, Res) {
        let none = (Ty::Variant, Res::None);
        let kinds: &[&str] = if called { &["method"] } else { &["property", "signal", "field", "constant"] };
        if let Some((owner, m)) = API.member(cs, name, kinds) {
            let owner = owner.to_string();
            let params = m.params.iter().map(|p| p.ty.clone()).collect();
            let (kind, ty) = match m.kind.as_str() {
                "method" => (ApiKind::Method, API.cs_ty(&m.ty)),
                "signal" => (ApiKind::Signal, Ty::Builtin("Signal".into())),
                _ => (ApiKind::Property, API.cs_ty(&m.ty)),
            };
            let ty = if kind == ApiKind::Method {
                // GDScript's own return type keeps typed arrays and enums.
                API.class_method_ty(API.gd_name(&owner), name).filter(|t| matches!(t, Ty::Array(_)) && ty == Ty::untyped_array()).unwrap_or(ty)
            } else {
                ty
            };
            return (ty, Res::Api { cs: m.name.clone(), kind, params, owner: Some(owner) });
        }
        // Methods of `Object` on a static class such as `ProjectSettings`.
        if called && API.is_singleton(API.gd_name(cs)) && let Some((_, m)) = API.member("GodotObject", name, &["method"]) {
            let params = m.params.iter().map(|p| p.ty.clone()).collect();
            return (API.cs_ty(&m.ty), Res::Api { cs: m.name.clone(), kind: ApiKind::Method, params, owner: Some(format!("{cs}.Singleton")) });
        }
        if called {
            // `get_x()` / `set_x(v)` / `is_x()` are properties in GodotSharp.
            for (prefix, set) in [("get_", false), ("is_", false), ("set_", true)] {
                if let Some(prop) = name.strip_prefix(prefix)
                    && let Some((_, m)) = API.member(cs, prop, &["property"]).or_else(|| API.member(cs, name, &["property"]))
                {
                    let ty = API.cs_ty(&m.ty);
                    return if set {
                        let cast = if matches!(m.ty.as_str(), "int" | "uint") { format!("({})", m.ty) } else { String::new() };
                        (Ty::Void, Res::Template(format!("{{recv}}.{} = {cast}({{0}})", m.name)))
                    } else {
                        (ty, Res::Template(format!("{{recv}}.{}", m.name)))
                    };
                }
            }
            return none;
        }
        if let Some((owner, m)) = API.member(cs, name, &["method"]) {
            let params = m.params.iter().map(|p| p.ty.clone()).collect();
            let res = Res::Api { cs: m.name.clone(), kind: ApiKind::Method, params, owner: Some(owner.to_string()) };
            return (Ty::Builtin("Callable".into()), res);
        }
        if let Some((cs_name, ty)) = API.enum_constant(Some(API.gd_name(cs)), name) {
            return (ty, Res::Cs(cs_name));
        }
        if name.chars().next().is_some_and(char::is_uppercase) {
            // Integer constants such as `NOTIFICATION_READY`.
            let want = norm(name);
            let mut cur = Some(cs);
            while let Some(c) = cur {
                if let Some(t) = API.sharp.types.get(c)
                    && let Some(m) = t.members.iter().find(|m| (m.kind == "constant" || m.kind == "field") && norm(&m.name) == want)
                {
                    return (API.cs_ty(&m.ty), Res::Cs(format!("{c}.{}", m.name)));
                }
                cur = API.base_of(c);
            }
            if let Some(e) = API.class_enum(cs, name) {
                return (Ty::Meta(Box::new(Ty::Enum(e.clone()))), Res::Cs(e));
            }
        }
        none
    }

    /// Builtin struct, `String`, `Array`, `Dictionary` or `Callable` method.
    fn builtin_method(&mut self, ty: &Ty, name: &str, argc: usize, pos: Pos) -> (Ty, Res) {
        let (class, cs): (&str, &str) = match ty {
            Ty::String => ("String", "StringExtensions"),
            Ty::StringName => ("String", "StringExtensions"),
            Ty::Array(_) => ("Array", "Godot.Collections.Array"),
            Ty::Dict(..) => ("Dictionary", "Godot.Collections.Dictionary"),
            Ty::Packed(e) => (packed_name(e), ""),
            Ty::Builtin(b) => (API.gd_builtin_name(b), b.as_str()),
            Ty::NodePath => ("NodePath", "NodePath"),
            _ => return (Ty::Variant, Res::None),
        };
        let ret = API.builtin_method_ty(class, name);
        let ret = match (ty, name) {
            (Ty::Array(e) | Ty::Packed(e), "pop_back" | "pop_front" | "pop_at" | "front" | "back" | "pick_random" | "max" | "min" | "get") => {
                Some((**e).clone().widened())
            }
            (Ty::Dict(_, v), "get" | "get_or_add") => Some((**v).clone()),
            (Ty::Dict(k, _), "keys") => Some(Ty::Array(k.clone())),
            (Ty::Dict(_, v), "values") => Some(Ty::Array(v.clone())),
            (Ty::Array(_), "duplicate" | "slice" | "filter") => Some(ty.clone()),
            // Hashes are unsigned 32-bit.
            (_, "hash" | "get_id") => Some(Ty::Long),
            (Ty::Packed(_), "decode_u32" | "decode_u64" | "decode_s64") => Some(Ty::Long),
            _ => ret,
        };
        let Some(ret) = ret else {
            self.diag(pos, "GD2CS003", format!("`{class}` has no method `{name}`"));
            return (Ty::Variant, Res::Unmapped(name.to_string()));
        };
        if let Some(over) = API.over(class, name) {
            return match over {
                Some(t) => (ret, Res::Template(t.clone())),
                None => {
                    self.diag(pos, "GD2CS003", format!("no C# translation for `{class}.{name}`"));
                    (ret, Res::Unmapped(format!("{class}.{name}")))
                }
            };
        }
        if let Some(t) = API.sharp.types.get(cs) {
            let want = norm(name);
            // Extension methods take the receiver as their first parameter.
            let skip = usize::from(cs == "StringExtensions");
            let mut found: Vec<_> = t.members.iter().filter(|m| norm(&m.name) == want && m.kind != "constant").collect();
            found.sort_by_key(|m| (m.params.len().saturating_sub(skip) < argc, m.params.iter().any(|p| p.ty == "float"), m.params.len()));
            if let Some(m) = found.first() {
                let params = m.params.iter().skip(skip).map(|p| p.ty.clone()).collect();
                if m.kind == "method" {
                    return (ret, Res::Api { cs: m.name.clone(), kind: ApiKind::Method, params, owner: m.is_static.then(|| cs.to_string()) });
                }
                return (ret, Res::Template(format!("{{recv}}.{}", m.name)));
            }
        }
        self.diag(pos, "GD2CS003", format!("no C# translation for `{class}.{name}`"));
        (ret, Res::Unmapped(format!("{class}.{name}")))
    }

    fn attr(&mut self, base: &Ty, name: &str, pos: Pos, called: bool) -> (Ty, Res) {
        match base {
            Ty::Script(c) => {
                if let Some((owner, _)) = self.syms.find(*c, name) {
                    return self.member_ref(owner, name, called);
                }
                let e = self.syms.engine_base(*c).to_string();
                self.engine_member(&e, name, called)
            }
            Ty::Engine(c) => self.engine_member(c, name, called),
            Ty::Meta(inner) => match &**inner {
                Ty::Script(c) => {
                    if let Some((owner, _)) = self.syms.find(*c, name) {
                        return self.member_ref(owner, name, called);
                    }
                    let e = self.syms.engine_base(*c).to_string();
                    self.engine_member(&e, name, called)
                }
                Ty::Engine(c) => self.engine_member(c, name, called),
                Ty::Enum(e) => {
                    let ty = Ty::Enum(e.clone());
                    if let Some(rest) = e.strip_prefix('#') {
                        let (c, en) = rest.split_once(':').expect("script enum");
                        let c: usize = c.parse().expect("class id");
                        // Dictionary methods on an enum (`Enum.keys()`).
                        if called {
                            return (Ty::untyped_array(), Res::Cs(format!("#enum:{c}:{en}")));
                        }
                        return (ty, Res::Cs(format!("#value:{c}:{en}:{name}")));
                    }
                    let member = API.enum_values(e).and_then(|v| v.keys().find(|k| norm(name).ends_with(&norm(k))));
                    match member {
                        Some(m) => (ty, Res::Cs(format!("{e}.{m}"))),
                        None => (ty, Res::Unmapped(name.to_string())),
                    }
                }
                Ty::Builtin(b) => {
                    let want = norm(name);
                    let owners: &[&str] = if b == "Color" { &["Colors", "Color"] } else { &[b.as_str()] };
                    for owner in owners {
                        if let Some(m) = API.sharp.types.get(*owner).and_then(|t| t.members.iter().find(|m| norm(&m.name) == want)) {
                            let cs = format!("{owner}.{}", m.name);
                            if m.kind == "method" {
                                let params = m.params.iter().map(|p| p.ty.clone()).collect();
                                let ret = API.builtin_method_ty(API.gd_builtin_name(b), name).unwrap_or(API.cs_ty(&m.ty));
                                return (ret, Res::Api { cs: m.name.clone(), kind: ApiKind::Method, params, owner: Some(owner.to_string()) });
                            }
                            return (API.cs_ty(&m.ty), Res::Cs(cs));
                        }
                    }
                    // `Vector3.AXIS_X` is `Vector3.Axis.X`.
                    let enums = API.sharp.types.get(b.as_str()).into_iter().flat_map(|t| &t.enums);
                    for (en, values) in enums {
                        if let Some(v) = values.keys().find(|v| norm(&format!("{en}{v}")) == want) {
                            let en = format!("{b}.{en}");
                            return (Ty::Enum(en.clone()), Res::Cs(format!("{en}.{v}")));
                        }
                    }
                    if let Some(Some(t)) = API.over(API.gd_builtin_name(b), name) {
                        return (inner.as_ref().clone(), Res::Template(t.clone()));
                    }
                    self.diag(pos, "GD2CS003", format!("no C# translation for `{b}.{name}`"));
                    (Ty::Variant, Res::Unmapped(name.to_string()))
                }
                _ => (Ty::Variant, Res::None),
            },
            Ty::Builtin(b) if b == "Signal" => (Ty::Variant, Res::None),
            Ty::Builtin(b) if !called => {
                let gd = API.gd_builtin_name(b);
                let want = norm(name);
                let m = API.sharp.types.get(b.as_str()).and_then(|t| t.members.iter().find(|m| m.kind != "method" && norm(&m.name) == want));
                match m {
                    Some(m) => {
                        let ty = API.builtin_member_ty(gd, name).unwrap_or(API.cs_ty(&m.ty));
                        (ty, Res::Api { cs: m.name.clone(), kind: ApiKind::Property, params: Vec::new(), owner: None })
                    }
                    None => {
                        self.diag(pos, "GD2CS003", format!("`{b}` has no member `{name}`"));
                        (Ty::Variant, Res::Unmapped(name.to_string()))
                    }
                }
            }
            Ty::Dict(_, v) if !called => ((**v).clone(), Res::Template(format!("{{recv}}[{}]", crate::syntax::strings::encode(name)))),
            Ty::Unknown => (Ty::Unknown, Res::None),
            _ => (Ty::Variant, Res::None),
        }
    }

    fn join_args(&mut self, class: usize, name: &str, tys: &[Ty]) {
        for (i, t) in tys.iter().enumerate() {
            self.widen_param(class, name, i, t);
        }
    }

    fn super_call(&mut self, name: &str, tys: &[Ty], pos: Pos, res: &mut Res) -> Ty {
        let class = self.class;
        // A bare `super()` calls the method being defined; emission knows its name.
        if name.is_empty() {
            *res = Res::None;
            return Ty::Variant;
        }
        if let Some(b) = self.syms.script_base(class)
            && let Some((owner, _)) = self.syms.find(b, name)
        {
            let (ty, r) = self.member_ref(owner, name, true);
            *res = r;
            self.join_args(owner, name, tys);
            return ty;
        }
        let e = self.syms.engine_base(class).to_string();
        let (ty, r) = self.engine_member(&e, name, true);
        if r == Res::None {
            self.diag(pos, "GD2CS003", format!("base class has no method `{name}`"));
            *res = Res::Unmapped(name.to_string());
        } else {
            *res = r;
        }
        ty
    }

    /// Widens a method's parameters with the types of the signal it handles.
    fn connect_types(&mut self, signal: &Expr, handler: &Expr) {
        let Res::Member(c, method) = &handler.res else { return };
        let (c, method) = (*c, method.clone());
        let tys: Vec<Ty> = match &signal.res {
            Res::Member(sc, sn) => self.syms.classes[*sc].get(sn).map(|s| s.params.iter().map(|p| p.ty.clone()).collect()).unwrap_or_default(),
            Res::Api { params, .. } => params.iter().map(|p| API.cs_ty(p)).collect(),
            _ => return,
        };
        self.flag(c, &method, |s| &mut s.signal_handler);
        self.join_args(c, &method, &tys);
    }

    fn call(&mut self, callee: &mut Expr, args: &mut [Expr]) -> Ty {
        let argc = args.len();
        let tys: Vec<Ty> = args.iter_mut().map(|a| self.expr(a)).collect();
        let pos = callee.pos;
        let (ty, res) = match &mut callee.kind {
            ExprKind::Ident(name) => {
                let name = name.clone();
                // Locals can only be called with `.call()`, so this names a function.
                if let Some((owner, s)) = self.syms.lookup(self.class, &name)
                    && s.kind == SymKind::Func
                {
                    let (ty, res) = self.member_ref(owner, &name, true);
                    self.join_args(owner, &name, &tys);
                    (ty, res)
                } else {
                    self.global_call(&name, args, &tys, pos)
                }
            }
            ExprKind::Attr(base, name) => {
                let name = name.clone();
                let bt = self.expr(base);
                if let Ty::Builtin(b) = &bt
                    && b == "Signal"
                    && matches!(name.as_str(), "emit" | "connect" | "disconnect" | "is_connected")
                {
                    match name.as_str() {
                        "emit" => {
                            if let Res::Member(c, n) = &base.res {
                                let (c, n) = (*c, n.clone());
                                self.join_args(c, &n, &tys);
                            }
                        }
                        "connect" if !args.is_empty() => self.connect_types(base, &args[0]),
                        _ => {}
                    }
                    let ty = match name.as_str() {
                        "is_connected" => Ty::Bool,
                        _ => Ty::Void,
                    };
                    (ty, Res::None)
                } else if name == "new" && matches!(bt, Ty::Meta(_)) {
                    let Ty::Meta(t) = bt else { unreachable!("matched above") };
                    if let Ty::Script(c) = *t {
                        self.join_args(c, "_init", &tys);
                    }
                    (*t, Res::Cs("new".into()))
                } else if let Ty::Meta(t) = &bt
                    && let class @ (Ty::String | Ty::Builtin(_)) = &**t
                    && API.over(builtin_class(class), &name).is_some()
                {
                    let class = class.clone();
                    self.builtin_method(&class, &name, argc, pos)
                } else {
                    match &bt {
                        Ty::String | Ty::StringName | Ty::NodePath | Ty::Array(_) | Ty::Dict(..) | Ty::Packed(_) => {
                            self.builtin_method(&bt, &name, argc, pos)
                        }
                        Ty::Builtin(_) => self.builtin_method(&bt, &name, argc, pos),
                        _ => {
                            let (ty, res) = self.attr(&bt, &name, pos, true);
                            match &res {
                                Res::Member(c, n) if self.syms.classes[*c].get(n).is_some_and(|s| s.kind == SymKind::Func) => {
                                    let (c, n) = (*c, n.clone());
                                    self.join_args(c, &n, &tys);
                                }
                                _ => {}
                            }
                            (ty, res)
                        }
                    }
                }
            }
            _ => {
                self.expr(callee);
                (Ty::Variant, Res::None)
            }
        };
        callee.res = res;
        callee.ty = ty.clone();
        ty
    }

    fn global_call(&mut self, name: &str, args: &mut [Expr], tys: &[Ty], pos: Pos) -> (Ty, Res) {
        let first_str = args.first().and_then(|a| match &a.kind {
            ExprKind::Str(s) => Some(s.as_str()),
            _ => None,
        });
        match name {
            "preload" | "load" => {
                let ty = first_str.map(|p| self.resource_ty(p)).unwrap_or(Ty::Engine("Resource".into()));
                return (ty, Res::Cs("load".into()));
            }
            "range" => return (Ty::untyped_array(), Res::Cs("range".into())),
            "len" => return (Ty::script_int(), Res::Cs("len".into())),
            "assert" => return (Ty::Void, Res::Cs("assert".into())),
            "int" => return (Ty::script_int(), Res::Cs("convert".into())),
            "float" => return (Ty::Float, Res::Cs("convert".into())),
            "bool" => return (Ty::Bool, Res::Cs("convert".into())),
            "max" | "min" => {
                let ty = tys.iter().fold(Ty::Unknown, |a, b| self.syms.join(&a, b));
                let f = if name == "max" { "Mathf.Max" } else { "Mathf.Min" };
                return (ty, Res::Cs(format!("#fold:{f}")));
            }
            _ => {}
        }
        if API.is_builtin(name) {
            let t = API.gd_ty(name);
            return (t, Res::Cs("convert".into()));
        }
        // C# picks an overload from static types, which untyped arguments do not have.
        if matches!(name, "abs" | "sign" | "clamp" | "lerp" | "snapped" | "wrap" | "floor" | "ceil" | "round") && tys.iter().any(Ty::is_dynamic) {
            return (Ty::Variant, Res::Template(format!("Rt.GdStatic(\"{name}\", {{args}})")));
        }
        if let Some(over) = API.over("@", name) {
            let ty = match API.utility_ty(name).unwrap_or(Ty::Variant) {
                // The C# overload for `long` returns `long`.
                Ty::Int if matches!(name, "absi" | "maxi" | "mini" | "clampi" | "wrapi") && tys.contains(&Ty::Long) => Ty::Long,
                ty => ty,
            };
            return match over {
                Some(t) => (ty, Res::Template(t.clone())),
                None => {
                    self.diag(pos, "GD2CS003", format!("no C# translation for `{name}()`"));
                    (ty, Res::Unmapped(name.into()))
                }
            };
        }
        if let Some(ty) = API.utility_ty(name) {
            let want = norm(name);
            for owner in ["GD", "Mathf"] {
                let mut found: Vec<_> = API.sharp.types[owner].members.iter().filter(|m| norm(&m.name) == want && m.kind == "method").collect();
                found.sort_by_key(|m| {
                    let bad = m.params.iter().zip(tys).filter(|(p, t)| !matches!((&p.ty[..], t), ("double", _) | ("int", Ty::Int) | ("long", Ty::Long))).count();
                    (m.params.len() < tys.len(), bad)
                });
                if let Some(m) = found.first() {
                    let params = m.params.iter().map(|p| p.ty.clone()).collect();
                    let ty = if ty == Ty::Variant { API.cs_ty(&m.ty) } else { ty };
                    // `Mathf` has no `long` overloads; its `float` ones would be chosen instead.
                    let integers = tys.iter().all(|t| matches!(t, Ty::Int | Ty::Long)) && tys.contains(&Ty::Long);
                    if integers && owner == "Mathf" {
                        let cs = match m.name.as_str() {
                            n @ ("Max" | "Min" | "Clamp" | "Abs" | "Sign") => Some(format!("System.Math.{n}")),
                            n @ ("PosMod" | "Wrap") => Some(format!("Rt.{n}")),
                            _ => None,
                        };
                        if let Some(cs) = cs {
                            let ty = if m.name == "Sign" { Ty::Int } else { Ty::Long };
                            return (ty, Res::Api { cs, kind: ApiKind::Method, params: vec!["long".into(); tys.len()], owner: None });
                        }
                    }
                    return (ty, Res::Api { cs: format!("{owner}.{}", m.name), kind: ApiKind::Method, params, owner: Some(owner.into()) });
                }
            }
        }
        let base = self.syms.engine_base(self.class).to_string();
        let found = self.engine_member(&base, name, true);
        if found.1 != Res::None {
            return found;
        }
        self.diag(pos, "GD2CS003", format!("unknown function `{name}`"));
        (Ty::Variant, Res::Unmapped(name.to_string()))
    }

    fn resource_ty(&mut self, path: &str) -> Ty {
        if let Some(c) = self.syms.paths.get(path) {
            return Ty::Meta(Box::new(Ty::Script(*c)));
        }
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let cs = match ext.as_str() {
            "tscn" | "scn" => "PackedScene",
            "png" | "jpg" | "jpeg" | "svg" | "webp" => "Texture2D",
            "wav" | "ogg" | "mp3" => "AudioStream",
            "ttf" | "otf" => "FontFile",
            _ => "Resource",
        };
        Ty::Engine(cs.into())
    }
}

pub fn binary_ty(syms: &Symbols, l: &Ty, op: &str, r: &Ty) -> Ty {
    use Ty::*;
    match op {
        "and" | "or" | "in" | "not in" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "is" | "is not" => return Bool,
        _ => {}
    }
    if matches!(l, Unknown) || matches!(r, Unknown) {
        return if matches!(l, String) && op == "%" { String } else { Unknown };
    }
    if op == "%" && matches!(l, String) {
        return String;
    }
    if l.is_dynamic() || r.is_dynamic() {
        return Variant;
    }
    match (l, r) {
        (String | StringName | NodePath, String | StringName | NodePath) if op == "+" => String,
        (Array(_), Array(_)) if op == "+" => syms.join(l, r),
        (Float, x) | (x, Float) if x.is_numeric() => Float,
        (Long, x) | (x, Long) if x.is_numeric() => Long,
        (x, y) if x.is_numeric() && y.is_numeric() => Ty::script_int(),
        (Builtin(a), Builtin(b)) => {
            // Transform * point yields the point type.
            let transforms = a.starts_with("Transform") || a == "Basis" || a == "Quaternion" || a == "Projection";
            let widens = b.starts_with("Vector") && !b.ends_with('I');
            if (transforms && op == "*") || widens { r.clone() } else { l.clone() }
        }
        (Builtin(a), x) if x.is_numeric() => {
            if a.ends_with('I') && *x == Float { Builtin(a.trim_end_matches('I').to_string()) } else { l.clone() }
        }
        (x, Builtin(_)) if x.is_numeric() => r.clone(),
        _ => Variant,
    }
}

/// The extension API class whose methods a value of type `t` has.
pub fn builtin_class(t: &Ty) -> &str {
    match t {
        Ty::Builtin(b) => API.gd_builtin_name(b),
        Ty::Array(_) | Ty::List(_) | Ty::Slice(_) => "Array",
        Ty::Dict(..) | Ty::Map(..) => "Dictionary",
        Ty::Packed(e) => packed_name(e),
        Ty::NodePath => "NodePath",
        Ty::Meta(t) => builtin_class(t),
        _ => "String",
    }
}

pub fn packed_name(elem: &Ty) -> &'static str {
    match elem {
        Ty::Int => "PackedInt32Array",
        Ty::Long => "PackedInt64Array",
        Ty::Float => "PackedFloat32Array",
        Ty::Builtin(b) if b == "byte" => "PackedByteArray",
        Ty::Builtin(b) if b == "double" => "PackedFloat64Array",
        Ty::String => "PackedStringArray",
        Ty::Builtin(b) if b == "Vector2" => "PackedVector2Array",
        Ty::Builtin(b) if b == "Vector3" => "PackedVector3Array",
        Ty::Builtin(b) if b == "Vector4" => "PackedVector4Array",
        _ => "PackedColorArray",
    }
}

pub fn parse_int(s: &str) -> Option<i128> {
    let s: String = s.chars().filter(|c| *c != '_').collect();
    let (digits, radix) = match s.get(..2) {
        Some("0x" | "0X") => (&s[2..], 16),
        Some("0b" | "0B") => (&s[2..], 2),
        Some("0o" | "0O") => (&s[2..], 8),
        _ => (&s[..], 10),
    };
    i128::from_str_radix(digits, radix).ok()
}

pub fn has_value_return(b: &Block) -> bool {
    b.iter().any(|s| match &s.kind {
        StmtKind::Return(v) => v.is_some(),
        StmtKind::If(arms, other) => arms.iter().any(|a| has_value_return(&a.1)) || other.as_ref().is_some_and(has_value_return),
        StmtKind::For(_, _, b) | StmtKind::While(_, b) => has_value_return(b),
        StmtKind::Match(_, arms) => arms.iter().any(|a| has_value_return(&a.body)),
        _ => false,
    })
}

/// Names of methods whose first string argument names a member of the receiver.
pub const REFLECTIVE: &[&str] = &[
    "call", "call_deferred", "callv", "connect", "disconnect", "is_connected", "emit_signal", "has_method", "has_signal", "get", "set",
    "set_deferred", "tween_property", "rpc", "rpc_id", "call_group", "get_indexed", "set_indexed", "call_thread_safe",
];

/// Marks members reached by name at run time, so that they are not renamed.
pub fn mark_reflective(asts: &[Class], syms: &mut Symbols) {
    let mut names: HashSet<String> = HashSet::new();
    // Strings handed to script code, which may look up a method or signal with them.
    let mut passed: HashSet<String> = HashSet::new();
    let mut classes: HashSet<usize> = HashSet::new();
    for (i, ast) in asts.iter().enumerate() {
        let mut literals = Vec::new();
        let mut dynamic = false;
        crate::sema::naming::visit_exprs(ast, &mut |e| match &e.kind {
            // A member of an unknown object is looked up by its GDScript name at run time.
            ExprKind::Attr(base, n) if e.res == Res::None && (base.ty.is_dynamic() || base.ty.is_object()) => {
                names.insert(n.clone());
            }
            ExprKind::Str(s) | ExprKind::StrName(s) => literals.push(s.clone()),
            ExprKind::Call(f, args) => {
                let (recv, name) = match &f.kind {
                    ExprKind::Attr(b, n) => (Some(&b.ty), n.as_str()),
                    ExprKind::Ident(n) => (None, n.as_str()),
                    _ => return,
                };
                if matches!(&f.res, Res::Member(..) | Res::None) && !REFLECTIVE.contains(&name) {
                    passed.extend(args.iter().filter_map(|a| match &a.kind {
                        ExprKind::Str(s) | ExprKind::StrName(s) => Some(s.clone()),
                        _ => None,
                    }));
                }
                // `undo.add_do_method(self, "name")`
                if let Res::Api { params, .. } = &f.res
                    && !REFLECTIVE.contains(&name)
                {
                    passed.extend(args.iter().zip(params).filter_map(|(a, p)| match &a.kind {
                        ExprKind::Str(s) | ExprKind::StrName(s) if p == "StringName" => Some(s.clone()),
                        _ => None,
                    }));
                }
                let callable = name == "Callable" && args.len() == 2;
                if !callable && !REFLECTIVE.contains(&name) {
                    return;
                }
                if recv.is_some_and(|t| matches!(t, Ty::Array(_) | Ty::Dict(..) | Ty::Builtin(_))) {
                    return;
                }
                let at = if callable || matches!(name, "call_group" | "tween_property" | "rpc_id") { 1 } else { 0 };
                let target = if callable || name == "tween_property" { args.first().map(|a| &a.ty) } else { recv };
                let class = match target {
                    Some(Ty::Script(c)) => Some(*c),
                    Some(_) => None,
                    None => Some(i),
                };
                match args.get(at).map(|a| &a.kind) {
                    Some(ExprKind::Str(s) | ExprKind::StrName(s) | ExprKind::NodePath(s)) => {
                        // A literal on a known class is rewritten at emission.
                        if class.is_none() || matches!(name, "call_group" | "tween_property" | "rpc" | "rpc_id") {
                            names.insert(s.split(':').next().unwrap_or(s).to_string());
                        }
                    }
                    Some(_) => match class {
                        Some(c) => {
                            classes.insert(c);
                        }
                        None => dynamic = true,
                    },
                    None => {}
                }
            }
            _ => {}
        });
        if dynamic {
            names.extend(literals);
        }
    }
    for (i, c) in syms.classes.iter_mut().enumerate() {
        for m in &mut c.members {
            let named = matches!(m.kind, SymKind::Func | SymKind::Signal) && passed.contains(&m.name);
            if classes.contains(&i) || names.contains(&m.name) || named {
                m.external = true;
                m.pinned = true;
            }
        }
    }
}

/// Methods that change a packed array without resizing it.
fn writes_in_place(method: &str) -> bool {
    matches!(method, "fill" | "sort" | "reverse" | "set") || method.starts_with("encode_") || method.starts_with("bswap")
}

/// How the packed array in the variable `name` is changed: (written at all, resized).
pub fn packed_changes(syms: &Symbols, body: &[Stmt], name: &str) -> (bool, bool) {
    let is_it = |e: &Expr| matches!(&e.kind, ExprKind::Ident(n) if n == name);
    let (mut written, mut resized) = (false, false);
    crate::sema::naming::visit_stmts(body, &mut |s| {
        if let StmtKind::Assign(Expr { kind: ExprKind::Index(base, _), .. }, ..) = &s.kind {
            written |= is_it(base);
        }
    });
    crate::sema::naming::visit_block(body, &mut |e| {
        let ExprKind::Call(callee, args) = &e.kind else { return };
        if let ExprKind::Attr(base, method) = &callee.kind
            && is_it(base)
        {
            resized |= matches!(&callee.res, Res::Template(t) if t.contains("ref {recv}"));
            written |= writes_in_place(method);
        }
        if let Res::Member(c, f) = &callee.res
            && let Some(f) = syms.classes[*c].get(f)
        {
            for (_, p) in args.iter().zip(&f.params).filter(|(a, _)| is_it(a)) {
                written |= p.written;
                resized |= p.by_ref;
            }
        }
    });
    (written || resized, resized)
}

/// Finds packed array parameters that are written to.
fn mark_written_params(asts: &[Class], syms: &mut Symbols) {
    let mut changed = true;
    while std::mem::take(&mut changed) {
        for (i, ast) in asts.iter().enumerate() {
            for m in &ast.members {
                let MemberKind::Func(f) = &m.kind else { continue };
                for (at, p) in f.params.iter().enumerate() {
                    let open = syms.classes[i].get(&f.name).and_then(|s| s.params.get(at)).is_some_and(|p| matches!(p.ty, Ty::Packed(_)) && !p.written);
                    if open && packed_changes(syms, &f.body, &p.local.name).0
                        && let Some(s) = syms.classes[i].get_mut(&f.name)
                    {
                        s.params[at].written = true;
                        changed = true;
                    }
                }
            }
        }
    }
}

/// Finds packed array parameters that are resized, by the function itself or by one it calls.
pub fn mark_ref_params(asts: &[Class], syms: &mut Symbols, paths: &[String], diags: &mut Diags) {
    loop {
        let mut found = Vec::new();
        for (i, ast) in asts.iter().enumerate() {
            for m in &ast.members {
                let MemberKind::Func(f) = &m.kind else { continue };
                let Some(sym) = syms.classes[i].get(&f.name) else { continue };
                let open = |n: &str| {
                    let at = f.params.iter().position(|p| p.local.name == n)?;
                    let p = sym.params.get(at)?;
                    (matches!(p.ty, Ty::Packed(_)) && !p.by_ref).then_some(at)
                };
                let mut resized = Vec::new();
                crate::sema::naming::visit_func(f, &mut |e| {
                    let ExprKind::Call(callee, args) = &e.kind else { return };
                    match (&callee.kind, &callee.res) {
                        (ExprKind::Attr(base, _), Res::Template(t)) if t.contains("ref {recv}") => {
                            if let (ExprKind::Ident(n), Res::Local) = (&base.kind, &base.res) {
                                resized.extend(open(n));
                            }
                        }
                        (_, Res::Member(c, name)) => {
                            let Some(target) = syms.classes[*c].get(name) else { return };
                            for (a, p) in args.iter().zip(&target.params) {
                                if let (true, ExprKind::Ident(n), Res::Local) = (p.by_ref, &a.kind, &a.res) {
                                    resized.extend(open(n));
                                }
                            }
                        }
                        _ => {}
                    }
                });
                found.extend(resized.into_iter().map(|at| (i, f, m.pos, at)));
            }
        }
        let mut changed = false;
        for (i, f, pos, at) in found {
            let class = &mut syms.classes[i];
            let file = class.file;
            let Some(sym) = class.get_mut(&f.name) else { continue };
            let param = &f.params[at].local.name;
            // C# has no `ref` for coroutines, lambdas' captures or methods with a given signature.
            let mut captured = false;
            crate::sema::naming::visit_func(f, &mut |e| {
                if let ExprKind::Lambda(l) = &e.kind {
                    crate::sema::naming::visit_func(l, &mut |e| captured |= matches!(&e.kind, ExprKind::Ident(n) if n == param));
                }
            });
            let mut assigned = HashSet::new();
            crate::emit::csharp::assigned_locals(&f.body, &mut assigned);
            let called = sym.engine_called || sym.signal_handler || sym.external;
            if captured || assigned.contains(param) || called || sym.coroutine || sym.engine_virtual || sym.overrides || sym.overridden {
                let message = format!("`{}` resizes its packed array parameter `{param}`, which its callers do not see in C#", f.name);
                if !diags.0.iter().any(|d| d.message == message) {
                    diags.warn(&paths[file], pos, "GD2CS007", message);
                }
                continue;
            }
            sym.params[at].by_ref = true;
            changed = true;
        }
        if !changed {
            break;
        }
    }
    mark_written_params(asts, syms);
}
