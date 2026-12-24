//! Statement emission.

use super::csharp::Emitter;
use super::expr::{fits_int, is_invocation, paren};
use crate::sema::api::API;
use crate::sema::infer::packed_changes;
use crate::sema::symbols::SymKind;
use crate::sema::types::{ApiKind, Res, Ty};
use crate::syntax::ast::*;

impl Emitter<'_> {
    /// Statements of a nested scope; the caller writes the braces.
    pub fn body(&mut self, b: &[Stmt]) {
        self.scopes.push(Default::default());
        self.stmts(b);
        self.scopes.pop();
    }

    fn braced(&mut self, header: &str, b: &[Stmt]) {
        self.open(header);
        self.body(b);
        self.close();
    }

    /// Where a packed array has to be stored back to, when `s` reads it from a place that
    /// GDScript would share and C# copies.
    fn shared_source(&mut self, s: &Stmt, rest: &[Stmt]) -> Option<String> {
        let StmtKind::Var(l, Some(init), _) = &s.kind else { return None };
        if !matches!(l.ty, Ty::Packed(_)) {
            return None;
        }
        let element = matches!(&init.kind, ExprKind::Index(base, _) if matches!(base.ty, Ty::Dict(..) | Ty::Array(_) | Ty::Map(..) | Ty::List(_) | Ty::Slice(_)));
        let variable = matches!((&init.kind, &init.res), (ExprKind::Ident(_) | ExprKind::Attr(..), Res::Member(..) | Res::Local));
        let (written, resized) = packed_changes(self.syms, rest, &l.name);
        let lost = if element { written } else { variable && resized };
        if !lost || self.is_copy(init) && !element {
            return None;
        }
        let mut simple = true;
        crate::sema::naming::visit_expr(init, &mut |e| simple &= !matches!(e.kind, ExprKind::Call(..) | ExprKind::Await(_) | ExprKind::Super(..)));
        let source = self.expr(init);
        // The code stores it itself, or changes what the place refers to.
        let mut replaced = false;
        crate::sema::naming::visit_stmts(rest, &mut |s| {
            if let StmtKind::Assign(target, ..) = &s.kind {
                let name = matches!(&target.kind, ExprKind::Ident(n) if *n == l.name);
                replaced |= name || matches!(target.kind, ExprKind::Index(..) | ExprKind::Attr(..) | ExprKind::Ident(_)) && self.expr(target) == source;
            }
        });
        (simple && !replaced).then_some(source)
    }

    /// Whether the resource in local `name` stays inside `rest`, so that it can be closed at its end.
    fn stays_local(rest: &[Stmt], name: &str) -> bool {
        let mut uses = 0;
        let mut receivers = 0;
        crate::sema::naming::visit_block(rest, &mut |e| match &e.kind {
            ExprKind::Ident(n) if n == name => uses += 1,
            ExprKind::Attr(b, _) => receivers += u32::from(matches!(&b.kind, ExprKind::Ident(n) if n == name)),
            ExprKind::Unary(op, b) if op == "not" => receivers += u32::from(matches!(&b.kind, ExprKind::Ident(n) if n == name)),
            ExprKind::Binary(a, op, _) if op == "==" || op == "!=" => {
                receivers += u32::from(matches!(&a.kind, ExprKind::Ident(n) if n == name));
            }
            // Passing it on is fine as long as the callee is done with it on return.
            ExprKind::Call(f, args) if matches!(f.res, Res::Member(..)) => {
                receivers += args.iter().filter(|a| matches!(&a.kind, ExprKind::Ident(n) if n == name)).count() as u32;
            }
            _ => {}
        });
        crate::sema::naming::visit_stmts(rest, &mut |s| {
            if let StmtKind::If(arms, _) = &s.kind {
                receivers += arms.iter().filter(|a| matches!(&a.0.kind, ExprKind::Ident(n) if n == name)).count() as u32;
            }
        });
        uses == receivers
    }

    pub fn stmts(&mut self, b: &[Stmt]) {
        for (i, s) in b.iter().enumerate() {
            let rest = &b[i + 1..];
            self.comments(&s.comments);
            let start = self.out.len();
            self.stmt(s);
            for l in std::mem::take(&mut self.after) {
                self.line(&l);
            }
            // GDScript closes a file when its last reference goes away; C# only when it is collected.
            if let StmtKind::Var(l, Some(_), _) = &s.kind
                && matches!(&l.ty, Ty::Engine(e) if e == "FileAccess")
                && Self::stays_local(rest, &l.name)
            {
                self.out.insert_str(start + 4 * self.indent, "using ");
            }
            if let Some(t) = &s.trailing
                && self.out.len() > start
                && self.out.ends_with(";\n")
            {
                self.out.pop();
                self.out.push_str(&format!(" //{t}\n"));
            } else if let Some(t) = &s.trailing {
                self.line(&format!("//{t}"));
            }
            if let Some(source) = self.shared_source(s, rest) {
                let StmtKind::Var(l, ..) = &s.kind else { unreachable!("only variables share") };
                let name = self.local(&l.name);
                self.open("try");
                self.stmts(rest);
                self.close();
                self.open("finally");
                self.line(&format!("{source} = {name}; // shared in GDScript"));
                self.close();
                return;
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Pass | StmtKind::Comment => {}
            StmtKind::Break => self.line("break;"),
            StmtKind::Continue => self.line("continue;"),
            StmtKind::Breakpoint => self.line("System.Diagnostics.Debugger.Break();"),
            StmtKind::Unsupported(msg, src) => self.unsupported(s.pos, "GD2CS002", msg, src),
            StmtKind::Expr(e) => self.expr_stmt(e),
            StmtKind::Var(l, init, _) => {
                let tn = self.type_name(&l.ty);
                let value = match init {
                    Some(e) => Some(self.value(e, &l.ty)),
                    None => self.default_value(&l.ty),
                };
                let name = self.new_local(&l.name);
                let value = value.unwrap_or_else(|| "default".into());
                self.line(&format!("{tn} {name} = {value};"));
            }
            StmtKind::Assign(target, op, value) => self.assign(target, op, value),
            StmtKind::If(arms, other) => {
                for (i, (c, b)) in arms.iter().enumerate() {
                    let c = self.cond(c);
                    let kw = if i == 0 { "if" } else { "else if" };
                    self.braced(&format!("{kw} ({c})"), b);
                }
                if let Some(b) = other {
                    self.braced("else", b);
                }
            }
            StmtKind::While(c, b) => {
                let c = self.cond(c);
                self.braced(&format!("while ({c})"), b);
            }
            StmtKind::For(l, iter, b) => self.for_loop(l, iter, b),
            StmtKind::Match(v, arms) => self.match_stmt(v, arms),
            StmtKind::Return(v) => match v {
                Some(e) if self.ret != Ty::Void => {
                    let ret = self.ret.clone();
                    let code = self.value(e, &ret);
                    self.line(&format!("return {code};"));
                }
                Some(e) => {
                    // `return call()` in a void function.
                    if !matches!(e.kind, ExprKind::Null) {
                        self.expr_stmt(e);
                    }
                    self.line("return;");
                }
                None if self.ret != Ty::Void => self.line("return default;"),
                None => self.line("return;"),
            },
        }
    }

    fn expr_stmt(&mut self, e: &Expr) {
        let code = match &e.kind {
            ExprKind::Await(x) => self.await_expr(x, false),
            // A free-standing string is a comment in GDScript.
            ExprKind::Str(s) => {
                for l in s.lines() {
                    self.line(&format!("// {l}"));
                }
                return;
            }
            _ => self.expr(e),
        };
        let statement = matches!(e.kind, ExprKind::Call(..) | ExprKind::Super(..) | ExprKind::Await(_))
            && (is_invocation(&code) || code.contains(" = Rt.SetScript("));
        // A coroutine started without `await` discards its task on purpose.
        let started = matches!(&e.kind, ExprKind::Call(f, _) if matches!(&f.res, Res::Member(c, n)
            if self.syms.classes[*c].get(n).is_some_and(|s| s.coroutine && !(s.engine_virtual || s.signal_handler || s.engine_called || s.external))));
        let prefix = if statement && !started { "" } else { "_ = " };
        self.line(&format!("{prefix}{code};"));
    }

    /// Whether assigning through `e` would modify a temporary copy.
    pub fn is_copy(&self, e: &Expr) -> bool {
        match (&e.kind, &e.res) {
            (_, Res::Local) => false,
            (_, Res::Member(c, n)) => {
                self.asts[*c].members.iter().any(|m| matches!(&m.kind, MemberKind::Var(v) if v.local.name == *n && (v.setter.is_some() || v.getter.is_some())))
            }
            (ExprKind::Index(base, _), _) => !matches!(base.ty, Ty::Slice(_) | Ty::Packed(_)),
            (_, Res::Api { kind: ApiKind::Property, .. } | Res::Template(_) | Res::Autoload(_)) => true,
            (ExprKind::Attr(..), _) => true,
            _ => false,
        }
    }

    fn hoist(&mut self, e: &Expr, hint: &str) -> Expr {
        let code = self.expr(e);
        let name = self.temp(hint);
        self.line(&format!("var {name} = {code};"));
        self.scopes.last_mut().expect("scope").insert(name.clone(), name.clone());
        let mut out = Expr::new(e.pos, ExprKind::Ident(name));
        out.ty = e.ty.clone();
        out.res = Res::Local;
        out
    }

    /// Rewrites an assignment target so that it can be read and written once each.
    /// Returns the new target and the write backs for copied structs, innermost first.
    fn place(&mut self, target: &Expr, post: &mut Vec<String>) -> Expr {
        let mut out = target.clone();
        let (ExprKind::Attr(base, _) | ExprKind::Index(base, _)) = &mut out.kind else { return out };
        let effectful = matches!(base.kind, ExprKind::Call(..) | ExprKind::GetNode(_) | ExprKind::Await(_) | ExprKind::Super(..));
        if base.ty.is_struct() && self.is_copy(base) {
            let inner = self.place(base, post);
            let tmp = self.hoist(&inner, "tmp");
            let lvalue = self.expr(&inner);
            let ExprKind::Ident(name) = &tmp.kind else { unreachable!("hoist returns an identifier") };
            post.insert(0, format!("{lvalue} = {name};"));
            **base = tmp;
        } else if effectful && !matches!(base.kind, ExprKind::GetNode(_)) {
            **base = self.hoist(base, "target");
        } else {
            **base = self.place(base, post);
        }
        out
    }

    /// The C# type of an engine or struct member, which can differ from the GDScript one.
    pub fn cs_member_type(&self, target: &Expr) -> Option<&'static str> {
        let Res::Api { cs, owner, .. } = &target.res else { return None };
        let owner = owner.as_deref().or(match &target.kind {
            ExprKind::Attr(base, _) => match &base.ty {
                Ty::Builtin(b) => Some(b.as_str()),
                _ => None,
            },
            _ => None,
        })?;
        API.sharp.types.get(owner)?.members.iter().find(|m| m.name == *cs).map(|m| m.ty.as_str())
    }

    fn assign(&mut self, target: &Expr, op: &str, value: &Expr) {
        let mut post = Vec::new();
        self.scopes.push(Default::default());
        let target = self.place(target, &mut post);
        let bin = op.strip_suffix('=').filter(|b| !b.is_empty());
        let target_ty = match &target.kind {
            ExprKind::Index(base, _) => match &base.ty {
                Ty::Array(t) | Ty::List(t) | Ty::Slice(t) | Ty::Packed(t) => (**t).clone(),
                Ty::Dict(_, v) | Ty::Map(_, v) => (**v).clone(),
                _ => target.ty.clone(),
            },
            _ => target.ty.clone(),
        };
        let target_ty = if target_ty == Ty::Unknown { Ty::Variant } else { target_ty };
        let cs_type = match &target.kind {
            ExprKind::Index(base, _) => match &base.ty {
                Ty::Packed(t) if **t == Ty::Float => Some("float"),
                Ty::Builtin(b) if b.starts_with("Vector") => Some(if b.ends_with('I') { "int" } else { "float" }),
                _ => None,
            },
            _ => self.cs_member_type(&target),
        };

        // Targets reached by name at run time have no C# lvalue.
        let dynamic = match (&target.kind, &target.res) {
            (ExprKind::Attr(base, name), Res::None) if !matches!(base.ty, Ty::Record(_) | Ty::Meta(_)) => Some((base, Some(name), None)),
            (ExprKind::Index(base, idx), _) if base.ty.is_dynamic() => Some((base, None, Some(idx))),
            _ => None,
        };
        if let Some((base, name, idx)) = dynamic {
            let mut v = self.value(value, &Ty::Variant);
            self.uses_runtime = true;
            if let Some(bin) = bin {
                let current = self.expr(&target);
                v = format!("Rt.Op(Variant.Operator.{}, {current}, {v})", op_name(bin));
            }
            match (name, idx) {
                (Some(n), _) => self.set_dynamic(base, n, v),
                (_, Some(i)) => {
                    let recv = self.receiver(base);
                    let i = self.value(i, &Ty::Variant);
                    self.line(&format!("Rt.SetIndex({recv}, {i}, {v});"));
                }
                _ => unreachable!("dynamic targets have a name or an index"),
            }
        } else {
            // The untyped indexer is written with a `Variant`, but compound operators read a typed value.
            let lhs = match &target.kind {
                ExprKind::Index(base, idx) if matches!(&base.ty, Ty::Array(t) if !t.is_dynamic()) => {
                    let recv = self.receiver(base);
                    let i = self.value(idx, &Ty::Int);
                    format!("{recv}[{i}]")
                }
                ExprKind::Index(base, _) | ExprKind::Attr(base, _) if let Ty::Record(r) = base.ty => self.record_target(base, r, &target),
                _ => self.expr(&target),
            };
            let line = match bin {
                None => {
                    let v = match cs_type {
                        Some("int") => self.value(value, &Ty::Int),
                        Some(t @ ("uint" | "ulong")) => {
                            let v = self.value(value, &Ty::Long);
                            format!("({t}){}", paren(v))
                        }
                        Some("float") => {
                            let v = self.value(value, &Ty::Float);
                            format!("(float){}", paren(v))
                        }
                        _ => self.value(value, &target_ty),
                    };
                    format!("{lhs} = {v};")
                }
                Some(bin) if target_ty.is_dynamic() || value.ty.is_dynamic() || matches!(bin, "**") || (bin == "%" && target_ty == Ty::String) => {
                    let mut combined = Expr::new(target.pos, ExprKind::Binary(Box::new(target.clone()), bin.to_string(), Box::new(value.clone())));
                    combined.ty = if target_ty.is_dynamic() || value.ty.is_dynamic() { Ty::Variant } else { target_ty.clone() };
                    let v = self.value(&combined, &target_ty);
                    match cs_type {
                        Some(t @ ("float" | "int" | "uint" | "ulong")) => format!("{lhs} = ({t}){};", paren(v)),
                        _ => format!("{lhs} = {v};"),
                    }
                }
                Some(bin) => {
                    let v = self.expr(value);
                    let narrows = matches!(target_ty, Ty::Int | Ty::Long) && value.ty == Ty::Float || target_ty == Ty::Int && value.ty == Ty::Long && !fits_int(value);
                    if narrows {
                        let t = self.type_name(&target_ty);
                        format!("{lhs} = ({t})({lhs} {bin} {});", paren(v))
                    } else {
                        let float_operand = cs_type == Some("float") || (matches!(target_ty, Ty::Builtin(_)) && value.ty == Ty::Float);
                        let int_target = cs_type == Some("int") || matches!(&target_ty, Ty::Builtin(b) if b.ends_with('I')) || matches!(op, "<<=" | ">>=");
                        let v = if int_target && value.ty == Ty::Long && !matches!(value.kind, ExprKind::Int(_)) {
                            format!("(int){}", paren(v))
                        } else if float_operand && !matches!(value.kind, ExprKind::Int(_)) {
                            format!("(float){}", paren(v))
                        } else if matches!(value.ty, Ty::Enum(_)) {
                            format!("(int){}", paren(v))
                        } else {
                            v
                        };
                        format!("{lhs} {op} {v};")
                    }
                }
            };
            self.line(&line);
        }
        for l in post {
            self.line(&l);
        }
        self.scopes.pop();
    }

    /// `base.name = value` where the member is only known at run time.
    fn set_dynamic(&mut self, base: &Expr, name: &str, value: String) {
        let n = crate::syntax::strings::encode(name);
        let recv = self.receiver(base);
        if base.ty.is_object() {
            self.line(&format!("{recv}.Set({n}, {value});"));
            return;
        }
        self.uses_runtime = true;
        let with = format!("Rt.With({recv}, {n}, {value})");
        // `base` may hold a struct, so the result is stored back where it came from.
        match (&base.kind, &base.res) {
            (_, Res::Local | Res::Member(..)) => self.line(&format!("{recv} = {with};")),
            (ExprKind::Attr(parent, prop), Res::None) => self.set_dynamic(parent, prop, with),
            (ExprKind::Attr(..), Res::Api { kind: ApiKind::Property, .. }) => {
                let lvalue = self.expr(base);
                let converted = self.coerce(with, &Ty::Variant, &base.ty);
                self.line(&format!("{lvalue} = {converted};"));
            }
            _ => self.line(&format!("{with};")),
        }
    }

    fn for_loop(&mut self, l: &Local, iter: &Expr, body: &[Stmt]) {
        // The members of a `foreach` variable that is a value cannot be written either.
        let assigned = assigns(body, &l.name, l.ty.is_dynamic() || l.ty.is_struct());
        let elem_tn = self.type_name(&l.ty);
        self.scopes.push(Default::default());
        let range = match &iter.kind {
            ExprKind::Call(f, args) if matches!(&f.kind, ExprKind::Ident(n) if n == "range") => Some(args.iter().collect::<Vec<_>>()),
            _ if matches!(iter.ty, Ty::Int | Ty::Long | Ty::Float) => Some(vec![iter]),
            _ => None,
        };
        let step = range.as_ref().and_then(|a| match a.get(2) {
            None => Some(1),
            Some(Expr { kind: ExprKind::Int(s), .. }) => crate::sema::infer::parse_int(s),
            Some(Expr { kind: ExprKind::Unary(op, x), .. }) if op == "-" => match &x.kind {
                ExprKind::Int(s) => crate::sema::infer::parse_int(s).map(|v| -v),
                _ => None,
            },
            _ => None,
        });
        // `(C# element type, collection)` of a `foreach`.
        let (item_ty, source): (Ty, String) = match (&range, step) {
            (Some(args), Some(step)) if step != 0 => {
                let ty = if matches!(l.ty, Ty::Float | Ty::Long) { l.ty.clone() } else { Ty::Int };
                let (start, end) = match args.as_slice() {
                    [end] => ("0".to_string(), self.value(end, &ty)),
                    [start, end, ..] => (self.value(start, &ty), self.value(end, &ty)),
                    [] => ("0".into(), "0".into()),
                };
                let name = self.new_local(&l.name);
                let counter = if assigned { self.temp("index") } else { name.clone() };
                let tn = self.type_name(&ty);
                // The bound is evaluated once, as in GDScript.
                let simple = end.chars().all(|c| c.is_alphanumeric() || c == '_');
                let (decl, end) = if simple {
                    (String::new(), end)
                } else {
                    let limit = self.temp("limit");
                    (format!(", {limit} = {end}"), limit)
                };
                let cmp = if step > 0 { "<" } else { ">" };
                let inc = match step {
                    1 => format!("{counter}++"),
                    -1 => format!("{counter}--"),
                    s if s > 0 => format!("{counter} += {s}"),
                    s => format!("{counter} -= {}", -s),
                };
                if !assigned {
                    self.mutable.insert(l.name.clone());
                }
                self.open(&format!("for ({tn} {counter} = {start}{decl}; {counter} {cmp} {end}; {inc})"));
                if assigned {
                    self.line(&format!("{tn} {name} = {counter};"));
                }
                self.body(body);
                self.close();
                self.scopes.pop();
                return;
            }
            (Some(args), _) => {
                let args = args.iter().map(|a| self.value(a, &Ty::script_int())).collect::<Vec<_>>().join(", ");
                self.uses_runtime = true;
                (Ty::Variant, format!("Rt.Range({args})"))
            }
            (None, _) => {
                let code = self.expr(iter);
                match &iter.ty {
                    Ty::Array(e) => (if e.is_dynamic() { Ty::Variant } else { (**e).clone() }, code),
                    Ty::List(e) | Ty::Slice(e) | Ty::Packed(e) => ((**e).clone(), code),
                    Ty::Dict(k, _) => (if k.is_dynamic() { Ty::Variant } else { (**k).clone() }, format!("{}.Keys", paren(code))),
                    Ty::Map(k, _) => ((**k).clone(), format!("{}.Keys", paren(code))),
                    Ty::String => {
                        self.uses_runtime = true;
                        (Ty::String, format!("Rt.Chars({code})"))
                    }
                    _ => {
                        self.uses_runtime = true;
                        let code = self.value(iter, &Ty::Variant);
                        (Ty::Variant, format!("Rt.Iterate({code})"))
                    }
                }
            }
        };
        let name = self.new_local(&l.name);
        let same = self.type_name(&item_ty) == elem_tn;
        if same && !assigned {
            self.open(&format!("foreach ({elem_tn} {name} in {source})"));
        } else {
            let item = self.temp("item");
            let item_tn = self.type_name(&item_ty);
            self.open(&format!("foreach ({item_tn} {item} in {source})"));
            let converted = self.coerce(item, &item_ty, &l.ty);
            self.line(&format!("{elem_tn} {name} = {converted};"));
        }
        self.body(body);
        self.close();
        self.scopes.pop();
    }

    fn match_stmt(&mut self, v: &Expr, arms: &[MatchArm]) {
        let simple_type = matches!(v.ty, Ty::Int | Ty::Long | Ty::String | Ty::Enum(_) | Ty::Bool);
        let switch = simple_type
            && arms.iter().all(|a| {
                a.guard.is_none() && !breaks(&a.body) && a.patterns.iter().all(|p| is_wildcard(p) || self.is_case_constant(p, &v.ty))
            });
        let subject = self.expr(v);
        if switch {
            self.open(&format!("switch ({subject})"));
            let mut seen = std::collections::HashSet::new();
            for arm in arms {
                let wildcard = arm.patterns.iter().any(is_wildcard);
                // C# rejects a repeated case; the first one wins in GDScript.
                let labels: Vec<String> = arm.patterns.iter().filter(|p| !is_wildcard(p)).map(|p| self.value(p, &v.ty)).collect();
                let labels: Vec<String> = labels.into_iter().filter(|l| seen.insert(l.clone())).collect();
                if labels.is_empty() && !wildcard {
                    continue;
                }
                if wildcard {
                    self.line("default:");
                } else {
                    for l in labels {
                        self.line(&format!("case {l}:"));
                    }
                }
                self.open("");
                self.body(&arm.body);
                if super::csharp::falls_through(&arm.body) {
                    self.line("break;");
                }
                self.close();
                // Later arms are unreachable.
                if wildcard {
                    break;
                }
            }
            self.close();
            return;
        }
        let m = self.temp("subject");
        let tn = self.type_name(&v.ty);
        self.line(&format!("{tn} {m} = {subject};"));
        let done = self.temp("matched");
        self.line(&format!("bool {done} = false;"));
        for arm in arms {
            self.scopes.push(Default::default());
            let mut bindings = Vec::new();
            let conds: Vec<String> = arm.patterns.iter().map(|p| self.pattern(p, &m, &v.ty, &mut bindings)).collect();
            let test = if conds.iter().any(|c| c == "true") {
                format!("!{done}")
            } else {
                format!("!{done} && {}", paren(conds.join(" || ")))
            };
            self.open(&format!("if ({test})"));
            for b in bindings {
                self.line(&b);
            }
            if let Some(g) = &arm.guard {
                let g = self.cond(g);
                self.open(&format!("if ({g})"));
            }
            self.line(&format!("{done} = true;"));
            self.body(&arm.body);
            if arm.guard.is_some() {
                self.close();
            }
            self.close();
            self.scopes.pop();
        }
    }

    fn is_case_constant(&self, p: &Expr, ty: &Ty) -> bool {
        let same = match ty {
            Ty::Enum(_) => p.ty == *ty,
            Ty::Int | Ty::Long => matches!(p.ty, Ty::Int | Ty::Long),
            _ => p.ty == *ty,
        };
        same && match (&p.kind, &p.res) {
            (ExprKind::Int(_) | ExprKind::Str(_) | ExprKind::Bool(_), _) => true,
            (_, Res::Cs(c)) => c.starts_with("#value:") || matches!(p.ty, Ty::Enum(_)),
            (_, Res::Member(c, n)) => self.syms.classes[*c].get(n).is_some_and(|s| matches!(s.kind, SymKind::Const | SymKind::EnumValue)),
            _ => false,
        }
    }

    /// Condition under which `subject` matches `p`; bindings are declarations to emit inside.
    fn pattern(&mut self, p: &Expr, subject: &str, ty: &Ty, bindings: &mut Vec<String>) -> String {
        if is_wildcard(p) {
            return "true".into();
        }
        match &p.kind {
            ExprKind::Binding(l) => {
                let name = self.new_local(&l.name);
                let tn = self.type_name(&l.ty);
                bindings.push(format!("{tn} {name} = {subject};"));
                "true".into()
            }
            ExprKind::Array(items) => {
                let open = items.last().is_some_and(|i| matches!(i.kind, ExprKind::OpenEnding));
                let items = &items[..items.len() - usize::from(open)];
                self.uses_runtime = true;
                let value = self.coerce(subject.to_string(), ty, &Ty::Variant);
                let mut conds = vec![format!("Rt.IsArray({value}, {}, {open})", items.len())];
                for (i, item) in items.iter().enumerate() {
                    let element = format!("Rt.Index({value}, {i})");
                    let c = self.pattern(item, &element, &Ty::Variant, bindings);
                    if c != "true" {
                        conds.push(c);
                    }
                }
                conds.join(" && ")
            }
            ExprKind::Dict(pairs) => {
                let open = pairs.iter().any(|p| matches!(p.0.kind, ExprKind::OpenEnding));
                let pairs: Vec<_> = pairs.iter().filter(|p| !matches!(p.0.kind, ExprKind::OpenEnding)).collect();
                self.uses_runtime = true;
                let value = self.coerce(subject.to_string(), ty, &Ty::Variant);
                let mut conds = vec![format!("Rt.IsDict({value}, {}, {open})", pairs.len())];
                for (k, v) in pairs {
                    let k = self.value(k, &Ty::Variant);
                    conds.push(format!("Rt.Has({value}, {k})"));
                    // A key without a value only has to exist.
                    if !matches!(v.kind, ExprKind::OpenEnding) {
                        let element = format!("Rt.Index({value}, {k})");
                        let c = self.pattern(v, &element, &Ty::Variant, bindings);
                        if c != "true" {
                            conds.push(c);
                        }
                    }
                }
                conds.join(" && ")
            }
            _ => {
                if ty.is_dynamic() {
                    let v = self.value(p, &Ty::Variant);
                    self.uses_runtime = true;
                    format!("Rt.Matches({subject}, {v})")
                } else {
                    let v = self.value(p, ty);
                    format!("{subject} == {v}")
                }
            }
        }
    }
}

fn is_wildcard(p: &Expr) -> bool {
    matches!(&p.kind, ExprKind::Ident(n) if n == "_")
}

fn op_name(op: &str) -> &'static str {
    match op {
        "+" => "Add",
        "-" => "Subtract",
        "*" => "Multiply",
        "/" => "Divide",
        "%" => "Module",
        "**" => "Power",
        "<<" => "ShiftLeft",
        ">>" => "ShiftRight",
        "&" => "BitAnd",
        "|" => "BitOr",
        _ => "BitXor",
    }
}

fn blocks(s: &Stmt) -> Vec<&Block> {
    match &s.kind {
        StmtKind::If(arms, other) => arms.iter().map(|a| &a.1).chain(other).collect(),
        StmtKind::For(_, _, b) | StmtKind::While(_, b) => vec![b],
        StmtKind::Match(_, arms) => arms.iter().map(|a| &a.body).collect(),
        _ => Vec::new(),
    }
}

/// Whether the body reassigns the local `name`, or with `parts` a member of it.
fn assigns(b: &[Stmt], name: &str, parts: bool) -> bool {
    fn root(e: &Expr) -> &Expr {
        match &e.kind {
            ExprKind::Attr(b, _) | ExprKind::Index(b, _) => root(b),
            _ => e,
        }
    }
    b.iter().any(|s| {
        matches!(&s.kind, StmtKind::Assign(target, ..)
            if matches!(&if parts { root(target) } else { target }.kind, ExprKind::Ident(n) if n == name))
            || blocks(s).into_iter().any(|b| assigns(b, name, parts))
    })
}

/// A `break` that would bind to a `switch` instead of the enclosing loop.
fn breaks(b: &[Stmt]) -> bool {
    b.iter().any(|s| match &s.kind {
        StmtKind::Break => true,
        StmtKind::For(..) | StmtKind::While(..) => false,
        _ => blocks(s).into_iter().any(|b| breaks(b)),
    })
}
