//! Expression emission and type coercion.

use super::csharp::{Emitter, enum_value_cs, falls_through};
use crate::sema::api::API;
use crate::sema::escape::{Field, is_cs_struct};
use crate::sema::infer::{REFLECTIVE, builtin_class, parse_int};
use crate::sema::naming::{self, escape};
use crate::sema::symbols::SymKind;
use crate::sema::types::{ApiKind, Res, Ty};
use crate::syntax::ast::*;
use crate::syntax::strings::encode;

/// Whether `code` binds tighter than any operator around it.
fn is_primary(code: &str) -> bool {
    if let Some(rest) = code.strip_prefix("new ") {
        // An initializer (`new X { .. }`) belongs to the expression.
        return is_primary(&rest.replacen(" {", "{", 1));
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut previous = ' ';
    for c in code.chars() {
        let before = std::mem::replace(&mut previous, c);
        if in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            // Type arguments, not operators or `=>`.
            '<' if before.is_alphanumeric() => depth += 1,
            '>' if !matches!(before, ' ' | '=') => depth -= 1,
            ' ' if depth <= 0 => return false,
            _ => {}
        }
    }
    !code.starts_with(['(', '-', '!', '~']) || (code.starts_with('(') && wraps(code))
}

/// Whether `code` is a call, which C# allows as a statement.
pub fn is_invocation(code: &str) -> bool {
    let callee = match code.strip_prefix("await ") {
        Some(c) => return !c.is_empty(),
        None => code,
    };
    if !callee.ends_with(')') || !is_primary(callee) && !callee.starts_with('(') {
        return false;
    }
    let Some(rest) = callee.strip_prefix('(') else { return true };
    let mut depth = 1;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return rest[i + 1..].starts_with('.') && is_primary(&format!("x{}", &rest[i + 1..]));
        }
    }
    false
}

/// `(...)` spanning the whole string.
fn wraps(code: &str) -> bool {
    let mut depth = 0;
    for (i, c) in code.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1 == code.len();
                }
            }
            _ => {}
        }
    }
    false
}

pub fn paren(code: String) -> String {
    if is_primary(&code) { code } else { format!("({code})") }
}

fn substitute(template: &str, recv: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find('}') else { break };
        match &rest[1..end] {
            "recv" => out.push_str(recv),
            "args" => out.push_str(&args.join(", ")),
            n => match n.parse::<usize>() {
                Ok(n) => out.push_str(args.get(n).map(String::as_str).unwrap_or("default")),
                Err(_) => out.push_str(&rest[..=end]),
            },
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    // An empty `{args}` leaves a dangling separator.
    out.replace(", )", ")").replace("(, ", "(")
}

fn float_literal(s: &str) -> String {
    let mut s: String = s.chars().filter(|c| *c != '_').collect();
    if s.ends_with('.') {
        s.push('0');
    }
    if s.starts_with('.') {
        s.insert(0, '0');
    }
    s.replace(".e", ".0e")
}

impl Emitter<'_> {
    pub fn flush_line(&mut self, s: &str) {
        self.line(s);
    }

    fn rt(&mut self, call: String) -> String {
        self.uses_runtime = true;
        format!("Rt.{call}")
    }

    /// `e` converted to `to`.
    pub fn value(&mut self, e: &Expr, to: &Ty) -> String {
        match (&e.kind, to) {
            (ExprKind::Null, Ty::Variant | Ty::Unknown) => return "default(Variant)".into(),
            (ExprKind::Null, t) if t.is_object() => return "null".into(),
            (ExprKind::Null, _) => return "default".into(),
            (ExprKind::Int(_), Ty::Int) if e.ty == Ty::Long && fits_int(e) => return self.expr(e),
            (ExprKind::Unary(op, x), Ty::Int) if op == "-" && fits_int(x) => return self.expr(e),
            (ExprKind::Int(_), Ty::Float) => {
                let s = self.expr(e);
                return format!("{s}.0").replace("L.0", ".0");
            }
            (ExprKind::Array(items), Ty::Array(_) | Ty::List(_) | Ty::Slice(_) | Ty::Packed(_) | Ty::Record(_)) => {
                return self.array_literal(items, to);
            }
            (ExprKind::Dict(pairs), Ty::Dict(..) | Ty::Map(..) | Ty::Record(_)) => return self.dict_literal(pairs, to),
            (ExprKind::Cond(a, c, b), _) if !matches!(to, Ty::Unknown) => {
                let c = self.cond(c);
                let a = self.value(a, to);
                let b = self.value(b, to);
                return format!("{} ? {} : {}", paren(c), paren(a), paren(b));
            }
            (ExprKind::Lambda(_), _) => return self.expr(e),
            _ => {}
        }
        if let Ty::Meta(t) = &e.ty {
            return self.class_value(e, t, to);
        }
        let code = self.expr(e);
        // Unsigned engine properties do not convert implicitly.
        match (self.cs_member_type(e), to) {
            (Some("uint"), Ty::Int) | (Some("ulong"), Ty::Int | Ty::Long) if matches!(e.kind, ExprKind::Ident(_) | ExprKind::Attr(..)) => {
                format!("({}){}", self.type_name(to), paren(code))
            }
            _ => self.coerce(code, &e.ty, to),
        }
    }

    /// A type name used as a value.
    fn class_value(&mut self, e: &Expr, t: &Ty, to: &Ty) -> String {
        match t {
            Ty::Script(_) => {
                let tn = self.type_name(t);
                let code = self.rt(format!("Script<{tn}>()"));
                self.coerce(code, &Ty::Engine("Script".into()), to)
            }
            Ty::Engine(c) if API.is_singleton(API.gd_name(c)) => format!("{c}.Singleton"),
            Ty::Engine(c) => {
                let code = self.rt(format!("Native({})", encode(API.gd_name(c))));
                self.coerce(code, &Ty::Variant, to)
            }
            Ty::Enum(en) => match en.strip_prefix('#').and_then(|r| r.split_once(':')) {
                Some((c, n)) => self.enum_dictionary(c.parse().expect("class id"), n),
                None => {
                    self.diags.error(self.path, e.pos, "GD2CS002", "engine enum used as a value".into());
                    "default".into()
                }
            },
            _ => {
                self.diags.error(self.path, e.pos, "GD2CS002", "built-in type used as a value".into());
                "default".into()
            }
        }
    }

    pub fn coerce(&mut self, code: String, from: &Ty, to: &Ty) -> String {
        use Ty::*;
        if from == to || matches!(to, Unknown | Void | Meta(_)) {
            return code;
        }
        match (from, to) {
            (Null, Variant) => "default(Variant)".into(),
            (Null, _) => "default".into(),
            (Enum(_), Variant) => format!("(int){}", paren(code)),
            (List(_) | Slice(_), Variant) => self.rt(format!("ToArray({code})")),
            (_, Variant) => code,
            (Variant | Unknown, Bool | Int | Long | Float | String | StringName | NodePath | Builtin(_)) => {
                format!("({}){}", self.type_name(to), paren(code))
            }
            (Variant | Unknown, Enum(_)) => format!("({})(int){}", self.type_name(to), paren(code)),
            (Variant | Unknown, _) => format!("{}.As<{}>()", paren(code), self.type_name(to)),
            (Enum(_), Enum(_)) => format!("({}){}", self.type_name(to), paren(code)),
            (Float | Long | Enum(_), Int) | (Float | Enum(_), Long) => format!("({}){}", self.type_name(to), paren(code)),
            (Int | Long | Float, Enum(_)) => format!("({}){}", self.type_name(to), paren(code)),
            (Int | Long | Float, Bool) => format!("{} != 0", paren(code)),
            (Bool, Int | Long | Float) => format!("({} ? 1 : 0)", paren(code)),
            (String, Int | Long) => format!("({}){}.ToInt()", self.type_name(to), paren(code)),
            (String, Float) => format!("{}.ToFloat()", paren(code)),
            (Int | Long | Float | Bool | Builtin(_), String) => self.rt(format!("Str({code})")),
            (Engine(_) | Script(_), Engine(_) | Script(_)) => {
                if self.syms.common_base(from, to) == *to {
                    code
                } else {
                    format!("({}){}", self.type_name(to), paren(code))
                }
            }
            (Array(a), Array(b)) if !a.is_dynamic() && b.is_dynamic() => format!("(Godot.Collections.Array){}", paren(code)),
            (Array(a), Array(_)) if a.is_dynamic() => format!("new {}({code})", self.type_name(to)),
            (Array(a), Array(b)) if self.type_name(a) != self.type_name(b) => {
                format!("new {}((Godot.Collections.Array){})", self.type_name(to), paren(code))
            }
            (Dict(k, _), Dict(k2, _)) if !k.is_dynamic() && k2.is_dynamic() => format!("(Godot.Collections.Dictionary){}", paren(code)),
            (Dict(k, _), Dict(..)) if k.is_dynamic() => format!("new {}({code})", self.type_name(to)),
            (List(_), Slice(_) | Packed(_)) => format!("{}.ToArray()", paren(code)),
            (List(_) | Slice(_), Array(_)) => {
                let array = self.rt(format!("ToArray({code})"));
                self.coerce(array, &Ty::untyped_array(), to)
            }
            (Packed(_), Array(_)) => format!("Variant.From({code}).AsGodotArray()"),
            (Array(_), Packed(_)) => {
                let t = self.type_name(to);
                format!("Variant.From({code}).As<{t}>()")
            }
            (_, Builtin(b)) if matches!(b.as_str(), "byte" | "double" | "float" | "uint" | "ulong") => format!("({b}){}", paren(code)),
            (Builtin(a), Builtin(b)) if a != b => format!("({b}){}", paren(code)),
            _ => code,
        }
    }

    /// `e` as a C# `bool`, following GDScript truthiness.
    pub fn cond(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Binary(a, op, b) if op == "and" || op == "or" => {
                let sym = if op == "and" { "&&" } else { "||" };
                let a = self.cond(a);
                let b = self.cond(b);
                return format!("{} {sym} {}", paren(a), paren(b));
            }
            ExprKind::Unary(op, x) if op == "not" => {
                let x = self.cond(x);
                return format!("!{}", paren(x));
            }
            _ => {}
        }
        let code = self.expr(e);
        match &e.ty {
            Ty::Bool => code,
            Ty::Int | Ty::Long | Ty::Float => format!("{} != 0", paren(code)),
            Ty::Enum(_) => format!("(int){} != 0", paren(code)),
            Ty::String => format!("!string.IsNullOrEmpty({code})"),
            Ty::Engine(_) | Ty::Script(_) | Ty::Record(_) => format!("{} != null", paren(code)),
            Ty::Array(_) | Ty::Dict(..) | Ty::List(_) | Ty::Map(..) => format!("{} is {{ Count: > 0 }}", paren(code)),
            Ty::Slice(_) | Ty::Packed(_) => format!("{} is {{ Length: > 0 }}", paren(code)),
            Ty::Builtin(b) if b == "Callable" || b == "Signal" => self.rt(format!("Truthy({code})")),
            Ty::Builtin(_) => format!("{} != default", paren(code)),
            _ => self.rt(format!("Truthy({code})")),
        }
    }

    /// A value stored in a typed C# collection. `float[]` holds what GDScript calls `float`
    /// in single precision.
    fn element(&mut self, e: &Expr, elem: &Ty, packed: bool) -> String {
        if packed && *elem == Ty::Float {
            return self.api_arg(e, "float");
        }
        self.value(e, elem)
    }

    fn array_literal(&mut self, items: &[Expr], ty: &Ty) -> String {
        let elem = match ty {
            Ty::Array(e) | Ty::List(e) | Ty::Slice(e) | Ty::Packed(e) => (**e).clone(),
            _ => Ty::Unknown,
        };
        let parts: Vec<String> = match ty {
            Ty::Record(r) => {
                let records = self.records;
                items.iter().zip(&records[*r].fields).map(|(i, f)| format!("{} = {}", f.name, self.value(i, &f.ty))).collect()
            }
            _ => items.iter().map(|i| self.element(i, &elem, matches!(ty, Ty::Packed(_)))).collect(),
        };
        let body = if parts.is_empty() { String::new() } else { format!(" {} ", parts.join(", ")) };
        match ty {
            Ty::Slice(_) | Ty::Packed(_) if parts.is_empty() => format!("new {}", self.type_name(ty).replacen("[]", "[0]", 1)),
            Ty::Slice(_) | Ty::Packed(_) => format!("new {} {{{body}}}", self.type_name(ty)),
            _ if parts.is_empty() => format!("new {}()", self.type_name(ty)),
            _ => format!("new {} {{{body}}}", self.type_name(ty)),
        }
    }

    fn dict_literal(&mut self, pairs: &[(Expr, Expr)], ty: &Ty) -> String {
        let tn = self.type_name(ty);
        if let Ty::Record(r) = ty {
            let records = self.records;
            let record = &records[*r];
            let mut parts = Vec::new();
            // In source order, in which the values are evaluated.
            for (k, v) in pairs {
                let (ExprKind::Str(k) | ExprKind::StrName(k)) = &k.kind else { continue };
                let Some(Field { name: cs, ty, .. }) = record.field(k) else { continue };
                let v = self.value(v, ty);
                parts.push(if record.is_struct { format!("{cs}: {v}") } else { format!("{cs} = {v}") });
            }
            return if record.is_struct {
                format!("new {tn}({})", parts.join(", "))
            } else if parts.is_empty() {
                format!("new {tn}()")
            } else {
                format!("new {tn} {{ {} }}", parts.join(", "))
            };
        }
        let (kt, vt) = match ty {
            Ty::Dict(k, v) | Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            _ => (Ty::Variant, Ty::Variant),
        };
        let parts: Vec<String> =
            pairs.iter().map(|(k, v)| format!("{{ {}, {} }}", self.value(k, &kt), self.value(v, &vt))).collect();
        if parts.is_empty() { format!("new {tn}()") } else { format!("new {tn} {{ {} }}", parts.join(", ")) }
    }

    fn int_literal(&mut self, s: &str) -> String {
        let clean: String = s.chars().filter(|c| *c != '_').collect();
        match parse_int(s) {
            Some(v) if clean.starts_with("0o") => v.to_string(),
            // A smaller literal converts implicitly.
            Some(v) if i32::try_from(v).is_err() => format!("{clean}L"),
            _ => clean,
        }
    }

    pub fn expr(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Null => "default".into(),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Int(s) => self.int_literal(s),
            ExprKind::Float(s) => float_literal(s),
            ExprKind::Str(s) => encode(s),
            ExprKind::StrName(s) => format!("new StringName({})", encode(s)),
            ExprKind::NodePath(s) => format!("new NodePath({})", encode(s)),
            ExprKind::GetNode(path) => {
                let t = self.type_name(&e.ty);
                format!("GetNode<{t}>({})", encode(path))
            }
            ExprKind::Ident(name) => self.ident(e, name),
            ExprKind::Array(items) => {
                let ty = if e.ty.is_dynamic() { Ty::untyped_array() } else { e.ty.clone() };
                self.array_literal(items, &ty)
            }
            ExprKind::Dict(pairs) => {
                let ty = if e.ty.is_dynamic() { Ty::untyped_dict() } else { e.ty.clone() };
                self.dict_literal(pairs, &ty)
            }
            ExprKind::Unary(op, x) => {
                if op == "not" {
                    let c = self.cond(x);
                    return format!("!{}", paren(c));
                }
                let code = self.expr(x);
                if x.ty.is_dynamic() {
                    let f = if op == "-" { "Neg" } else if op == "~" { "BitNot" } else { return code };
                    return self.rt(format!("{f}({code})"));
                }
                let cast = if matches!(x.ty, Ty::Enum(_)) { "(int)" } else { "" };
                format!("{op}{cast}{}", paren(code))
            }
            ExprKind::Binary(a, op, b) => self.binary(e, a, op, b),
            ExprKind::Cond(a, c, b) => {
                let c = self.cond(c);
                let ty = e.ty.clone();
                let mut a = self.value(a, &ty);
                let b = self.value(b, &ty);
                if ty.is_dynamic() {
                    a = format!("(Variant){}", paren(a));
                }
                format!("({} ? {} : {})", paren(c), paren(a), paren(b))
            }
            ExprKind::Attr(base, name) => self.attr(e, base, name),
            ExprKind::Index(base, idx) => self.index(e, base, idx),
            ExprKind::Call(callee, args) => self.call(e, callee, args),
            ExprKind::Super(name, args) => self.super_call(e, name, args),
            ExprKind::Lambda(f) => self.lambda(e, f),
            ExprKind::Await(x) => self.await_expr(x, true),
            ExprKind::Binding(l) => escape(&naming::camel(&l.name)),
            ExprKind::OpenEnding => "default".into(),
        }
    }

    pub fn local(&self, name: &str) -> String {
        self.scopes.iter().rev().find_map(|s| s.get(name)).cloned().unwrap_or_else(|| escape(&naming::camel(name)))
    }

    fn ident(&mut self, e: &Expr, name: &str) -> String {
        match &e.res {
            Res::Local => self.local(name),
            Res::Member(c, n) => self.member(*c, n, None),
            Res::Api { .. } => self.api_value(e, None, ""),
            Res::Cs(cs) => self.cs_value(cs),
            Res::Autoload(n) => format!("Autoloads.{}", escape(n)),
            Res::Template(t) => substitute(t, "this", &[]),
            _ => match &e.ty {
                Ty::Meta(t) => self.type_name(t),
                _ => escape(name),
            },
        }
    }

    /// Value of a script member; `recv` is `None` for implicit `this`.
    fn member(&mut self, c: usize, name: &str, recv: Option<(String, bool)>) -> String {
        let syms = self.syms;
        let Some(sym) = syms.classes[c].get(name) else { return escape(name) };
        let cs = if c == self.class && recv.is_none() && self.accessor_of.as_deref() == Some(name) {
            super::csharp::backing(&sym.cs)
        } else {
            escape(&sym.cs)
        };
        let is_static = sym.is_static || matches!(sym.kind, SymKind::Const | SymKind::Enum | SymKind::EnumValue | SymKind::Class);
        // Members of enclosing classes and of other types need qualification.
        let prefix = match &recv {
            Some((r, _)) if !is_static => format!("{r}."),
            Some((r, true)) => format!("{r}."),
            Some(_) => format!("{}.", self.class_name(c)),
            None if is_static && !syms.derives(self.class, c) => format!("{}.", self.class_name(c)),
            None => String::new(),
        };
        let object = recv.as_ref().map(|r| r.0.clone()).unwrap_or_else(|| "this".into());
        let names = if recv.is_none() { String::new() } else { format!("{}.", self.class_name(c)) };
        match sym.kind {
            SymKind::Func if sym.is_static => {
                let mut tys: Vec<String> = sym.params.iter().map(|p| self.type_name(&p.ty)).collect();
                if sym.ty != Ty::Void {
                    tys.push(self.type_name(&sym.ty));
                }
                let generics = if tys.is_empty() { String::new() } else { format!("<{}>", tys.join(", ")) };
                format!("Callable.From{generics}({prefix}{cs})")
            }
            SymKind::Func => format!("new Callable({object}, {names}MethodName.{cs})"),
            SymKind::Signal => format!("new Signal({object}, {names}SignalName.{})", sym.cs),
            SymKind::Class => self.type_name(match &sym.ty {
                Ty::Meta(t) => t,
                other => other,
            }),
            _ => format!("{prefix}{cs}"),
        }
    }

    /// An engine or builtin member used as a value.
    fn api_value(&mut self, e: &Expr, recv: Option<(&Expr, String)>, name: &str) -> String {
        let Res::Api { cs, kind, owner, .. } = &e.res else { return name.to_string() };
        let is_type = recv.as_ref().is_some_and(|r| matches!(r.0.ty, Ty::Meta(_)));
        let recv = recv.map(|r| r.1);
        match kind {
            ApiKind::Property => match recv {
                Some(r) => format!("{r}.{cs}"),
                None => cs.clone(),
            },
            ApiKind::Signal => {
                let object = recv.unwrap_or_else(|| "this".into());
                let owner = owner.as_deref().map(|o| self.api_owner(o)).unwrap_or_else(|| "GodotObject".into());
                format!("new Signal({object}, {owner}.SignalName.{cs})")
            }
            ApiKind::Method => {
                let gd = owner.as_deref().and_then(|o| API.sharp.types.get(o)).and_then(|t| {
                    t.members.iter().find(|m| m.name == *cs).and_then(|m| m.gd_name.clone())
                });
                let object = recv.filter(|_| !is_type).unwrap_or_else(|| "this".into());
                format!("new Callable({object}, {})", encode(&gd.unwrap_or_else(|| name.to_string())))
            }
        }
    }

    fn cs_value(&mut self, cs: &str) -> String {
        if let Some(rest) = cs.strip_prefix("#value:") {
            let mut parts = rest.splitn(3, ':');
            let c: usize = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
            let en = parts.next().unwrap_or("");
            let value = parts.next().unwrap_or("");
            let ty = self.type_name(&Ty::Enum(self.syms.enum_name(c, en)));
            return format!("{ty}.{}", enum_value_cs(value));
        }
        self.engine_name(cs)
    }

    fn enum_dictionary(&mut self, c: usize, en: &str) -> String {
        let ty = self.type_name(&Ty::Enum(self.syms.enum_name(c, en)));
        let values = self.asts[c].members.iter().find_map(|m| match &m.kind {
            MemberKind::Enum(e) if e.name.as_deref() == Some(en) => Some(&e.values),
            _ => None,
        });
        let pairs: Vec<String> =
            values.into_iter().flatten().map(|v| format!("{{ {}, (int){ty}.{} }}", encode(&v.0), enum_value_cs(&v.0))).collect();
        format!("new Godot.Collections.Dictionary {{ {} }}", pairs.join(", "))
    }

    /// Code naming the receiver of a member access.
    pub fn receiver(&mut self, base: &Expr) -> String {
        match &base.ty {
            Ty::Meta(t) if !matches!(base.res, Res::Member(..)) => match (&**t, &base.res) {
                (_, Res::Cs(cs)) => cs.clone(),
                _ => self.type_name(t),
            },
            Ty::Meta(t) => self.type_name(t),
            _ => {
                let code = self.expr(base);
                paren(code)
            }
        }
    }

    /// The object a signal belongs to; singletons are static classes in C#.
    fn signal_owner(&mut self, signal: &Expr) -> String {
        match &signal.kind {
            ExprKind::Attr(o, _) => match &o.ty {
                Ty::Meta(t) => match &**t {
                    Ty::Engine(c) => format!("{c}.Singleton"),
                    _ => self.receiver(o),
                },
                _ => self.receiver(o),
            },
            _ => "this".into(),
        }
    }

    fn attr(&mut self, e: &Expr, base: &Expr, name: &str) -> String {
        if let Ty::Record(r) = base.ty {
            let recv = self.receiver(base);
            return self.record_field(&recv, r, name);
        }
        match &e.res {
            Res::Member(c, n) => {
                let is_type = matches!(base.ty, Ty::Meta(_));
                let recv = self.receiver(base);
                let recv = if recv == "this" || recv == "base" { None } else { Some((recv, is_type)) };
                self.member(*c, n, recv)
            }
            Res::Api { .. } => {
                let recv = self.receiver(base);
                self.api_value(e, Some((base, recv)), name)
            }
            Res::Cs(cs) => match cs.strip_prefix("#enum:") {
                Some(rest) => {
                    let (c, en) = rest.split_once(':').expect("enum reference");
                    self.enum_dictionary(c.parse().expect("class id"), en)
                }
                None => self.cs_value(cs),
            },
            Res::Template(t) => {
                let recv = self.receiver(base);
                substitute(t, &recv, &[])
            }
            _ => {
                let recv = self.receiver(base);
                if base.ty.is_object() {
                    format!("{recv}.Get({})", encode(name))
                } else if matches!(base.ty, Ty::Meta(_)) {
                    format!("{recv}.{}", naming::pascal(name))
                } else {
                    self.rt(format!("Get({recv}, {})", encode(name)))
                }
            }
        }
    }

    /// Reads a field the record has. A missing one is an error, as in GDScript.
    fn record_field(&self, recv: &str, r: usize, key: &str) -> String {
        let Some(f) = self.records[r].field(key) else { return format!("{recv}.{}", naming::pascal(key)) };
        let value = if f.optional && is_cs_struct(&f.ty, self.records) { ".Value" } else { "" };
        format!("{recv}.{}{value}", f.name)
    }

    /// A field as the target of an assignment.
    pub fn record_target(&mut self, base: &Expr, r: usize, target: &Expr) -> String {
        let recv = self.receiver(base);
        let key = match &target.kind {
            ExprKind::Attr(_, k) => k,
            ExprKind::Index(_, i) => match &i.kind {
                ExprKind::Str(k) | ExprKind::StrName(k) | ExprKind::Int(k) => k,
                _ => unreachable!("records are only indexed with literals"),
            },
            _ => unreachable!("a record field is an attribute or an index"),
        };
        match self.records[r].field(key) {
            Some(f) => format!("{recv}.{}", f.name),
            None => format!("{recv}.{}", naming::pascal(key)),
        }
    }

    fn record_has(&self, recv: &str, r: usize, key: &str) -> String {
        match self.records[r].field(key) {
            Some(f) if f.optional => format!("{recv}.{} != null", f.name),
            f => f.is_some().to_string(),
        }
    }

    fn index(&mut self, e: &Expr, base: &Expr, idx: &Expr) -> String {
        let recv = self.receiver(base);
        if let Ty::Record(r) = base.ty {
            let key = match &idx.kind {
                ExprKind::Str(s) | ExprKind::StrName(s) | ExprKind::Int(s) => s.clone(),
                _ => String::new(),
            };
            return self.record_field(&recv, r, &key);
        }
        // A negative literal counts from the end.
        let from_end = match &idx.kind {
            ExprKind::Unary(op, x) if op == "-" => match &x.kind {
                ExprKind::Int(n) => Some(format!("^{n}")),
                _ => None,
            },
            _ => None,
        };
        match &base.ty {
            Ty::Array(elem) => {
                let i = from_end.unwrap_or_else(|| self.value(idx, &Ty::Int));
                let code = format!("{recv}[{i}]");
                // The untyped indexer yields `Variant`.
                if elem.is_dynamic() { code } else { self.coerce(code, elem, &e.ty) }
            }
            Ty::List(_) | Ty::Slice(_) | Ty::Packed(_) => {
                let i = from_end.unwrap_or_else(|| self.value(idx, &Ty::Int));
                format!("{recv}[{i}]")
            }
            Ty::String => {
                let i = from_end.unwrap_or_else(|| self.value(idx, &Ty::Int));
                format!("{recv}[{i}].ToString()")
            }
            Ty::Dict(k, _) | Ty::Map(k, _) => {
                let k = (**k).clone();
                let i = self.value(idx, &k);
                format!("{recv}[{i}]")
            }
            Ty::Builtin(_) => {
                let i = self.value(idx, &Ty::Int);
                format!("{recv}[{i}]")
            }
            _ => {
                let recv = if matches!(base.ty, Ty::Meta(_)) { self.value(base, &Ty::Variant) } else { recv };
                let i = self.value(idx, &Ty::Variant);
                self.rt(format!("Index({recv}, {i})"))
            }
        }
    }

    fn binary(&mut self, e: &Expr, a: &Expr, op: &str, b: &Expr) -> String {
        match op {
            "and" | "or" => return self.cond(e),
            "as" => {
                return match &e.ty {
                    t if t.is_object() => {
                        let tn = self.type_name(t);
                        let code = self.expr(a);
                        if a.ty.is_dynamic() {
                            format!("({}.AsGodotObject() as {tn})", paren(code))
                        } else {
                            format!("({} as {tn})", paren(code))
                        }
                    }
                    t => {
                        let t = t.clone();
                        self.value(a, &t)
                    }
                };
            }
            "is" | "is not" => {
                let code = self.expr(a);
                let code = paren(code);
                let test = match &b.ty {
                    Ty::Meta(t) if t.is_object() => {
                        let tn = self.type_name(t);
                        if a.ty.is_dynamic() { format!("{code}.AsGodotObject() is {tn}") } else { format!("{code} is {tn}") }
                    }
                    Ty::Meta(t) => {
                        let kind = variant_type(t);
                        format!("Variant.From({code}).VariantType == Variant.Type.{kind}")
                    }
                    _ => {
                        let other = self.expr(b);
                        self.rt(format!("IsType({code}, {other})"))
                    }
                };
                return if op == "is" { format!("({test})") } else { format!("!({test})") };
            }
            "in" | "not in" => {
                let not = if op == "in" { "" } else { "!" };
                if let (Ty::Record(r), ExprKind::Str(k) | ExprKind::StrName(k)) = (&b.ty, &a.kind) {
                    let recv = self.receiver(b);
                    let test = self.record_has(&recv, *r, k);
                    return if not.is_empty() { test } else { format!("!{}", paren(test)) };
                }
                let needle = self.expr(a);
                let test = match &b.ty {
                    Ty::Array(t) | Ty::List(t) => {
                        let t = (**t).clone();
                        let needle = self.value(a, &t);
                        format!("{}.Contains({needle})", self.receiver(b))
                    }
                    Ty::String => {
                        let needle = self.value(a, &Ty::String);
                        format!("{}.Contains({needle})", self.receiver(b))
                    }
                    Ty::Dict(k, _) | Ty::Map(k, _) => {
                        let k = (**k).clone();
                        let needle = self.value(a, &k);
                        format!("{}.ContainsKey({needle})", self.receiver(b))
                    }
                    Ty::Slice(t) | Ty::Packed(t) => {
                        let t = (**t).clone();
                        let needle = self.value(a, &t);
                        let elem = if matches!(b.ty, Ty::Packed(_)) { String::new() } else { format!("<{}>", self.type_name(&t)) };
                        format!("(System.Array.IndexOf{elem}({}, {needle}) >= 0)", self.receiver(b))
                    }
                    _ => {
                        let hay = self.value(b, &Ty::Variant);
                        self.rt(format!("In({needle}, {hay})"))
                    }
                };
                return format!("{not}{test}");
            }
            _ => {}
        }
        if op == "%" && a.ty == Ty::String {
            let fmt = self.expr(a);
            let ExprKind::Array(items) = &b.kind else {
                let arg = self.value(b, &Ty::Variant);
                // An array holds the arguments; anything else is the only one.
                let f = if matches!(b.ty, Ty::Array(_)) || b.ty.is_dynamic() { "FormatWith" } else { "Format" };
                return self.rt(format!("{f}({fmt}, {arg})"));
            };
            let args = items.iter().map(|i| self.value(i, &Ty::Variant)).collect::<Vec<_>>().join(", ");
            return self.rt(format!("Format({fmt}, {args})"));
        }
        let equality = op == "==" || op == "!=";
        let containers = matches!(a.ty, Ty::Array(_) | Ty::Dict(..)) && matches!(b.ty, Ty::Array(_) | Ty::Dict(..));
        let null = matches!(a.ty, Ty::Null) || matches!(b.ty, Ty::Null);
        if equality && (containers || a.ty.is_dynamic() || b.ty.is_dynamic()) {
            let l = self.value(a, &Ty::Variant);
            let r = self.value(b, &Ty::Variant);
            let not = if op == "==" { "" } else { "!" };
            let call = self.rt(format!("Eq({l}, {r})"));
            return format!("{not}{call}");
        }
        if equality && matches!((&a.ty, &b.ty), (Ty::Packed(_) | Ty::Slice(_), Ty::Packed(_) | Ty::Slice(_))) {
            let l = self.expr(a);
            let r = self.value(b, &a.ty);
            let not = if op == "==" { "" } else { "!" };
            let call = self.rt(format!("SameElements({l}, {r})"));
            return format!("{not}{call}");
        }
        if equality && null {
            let other = if matches!(a.ty, Ty::Null) { b } else { a };
            let code = self.expr(other);
            return if other.ty.is_object() || matches!(other.ty, Ty::Record(_)) {
                format!("{} {op} null", paren(code))
            } else {
                // Value types are never null.
                (op == "!=").to_string()
            };
        }
        if a.ty.is_dynamic() || b.ty.is_dynamic() {
            let l = self.value(a, &Ty::Variant);
            let r = self.value(b, &Ty::Variant);
            let code = self.rt(format!("Op(Variant.Operator.{}, {l}, {r})", operator_name(op)));
            return self.coerce(code, &Ty::Variant, &e.ty);
        }
        let mut l = self.expr(a);
        let mut r = self.expr(b);
        // C# would compute two `int` operands in 32 bits.
        let narrow = |x: &Expr| x.ty == Ty::Int || matches!(x.kind, ExprKind::Int(_)) && fits_int(x);
        if e.ty == Ty::Long && matches!(op, "+" | "-" | "*" | "<<") && narrow(a) && narrow(b) {
            l = format!("(long){}", paren(l));
        }
        if matches!(op, "<<" | ">>") && b.ty == Ty::Long && !narrow(b) {
            r = format!("(int){}", paren(r));
        }
        match (&a.ty, &b.ty) {
            (Ty::Array(_), Ty::Array(_)) if op == "+" => return self.rt(format!("Concat({l}, {r})")),
            (Ty::String | Ty::StringName | Ty::NodePath, Ty::String | Ty::StringName | Ty::NodePath) => {
                if a.ty != Ty::String {
                    l = format!("(string){}", paren(l));
                }
                if b.ty != Ty::String {
                    r = format!("(string){}", paren(r));
                }
                if matches!(op, "<" | ">" | "<=" | ">=") {
                    return format!("string.CompareOrdinal({l}, {r}) {op} 0");
                }
            }
            // Integer vectors only combine with `int`.
            (Ty::Builtin(v), Ty::Long) if v.ends_with('I') => r = format!("(int){}", paren(r)),
            (Ty::Long, Ty::Builtin(v)) if v.ends_with('I') => l = format!("(int){}", paren(l)),
            // GodotSharp vector operators take `float`.
            (Ty::Builtin(_), Ty::Float) => r = format!("(float){}", paren(r)),
            (Ty::Float, Ty::Builtin(_)) => l = format!("(float){}", paren(l)),
            (Ty::Enum(x), Ty::Enum(y)) if x == y && equality => {}
            (Ty::Enum(_), y) if y.is_numeric() => {
                l = format!("(int){}", paren(l));
                if matches!(y, Ty::Enum(_)) {
                    r = format!("(int){}", paren(r));
                }
            }
            (x, Ty::Enum(_)) if x.is_numeric() => r = format!("(int){}", paren(r)),
            _ => {}
        }
        if op == "**" {
            let code = format!("Mathf.Pow((double){}, (double){})", paren(l), paren(r));
            return if e.ty == Ty::Float { code } else { format!("({}){code}", self.type_name(&e.ty)) };
        }
        format!("{} {op} {}", paren(l), paren(r))
    }

    /// Argument converted to the C# parameter type `p`.
    fn api_arg(&mut self, arg: &Expr, p: &str) -> String {
        if p == "float" {
            return match &arg.kind {
                ExprKind::Float(s) => format!("{}f", float_literal(s)),
                ExprKind::Int(_) => self.expr(arg),
                _ => {
                    let code = self.value(arg, &Ty::Float);
                    format!("(float){}", paren(code))
                }
            };
        }
        if p.ends_with("[]") && p.starts_with("Variant") {
            return self.value(arg, &Ty::Variant);
        }
        let want = API.cs_ty(p);
        match want {
            Ty::Unknown => self.expr(arg),
            Ty::Int if matches!(p, "byte" | "sbyte" | "short" | "ushort") => {
                let code = self.value(arg, &Ty::Int);
                format!("({p}){}", paren(code))
            }
            Ty::Long if matches!(p, "ulong" | "uint") => {
                let code = self.value(arg, &Ty::Long);
                format!("({p}){}", paren(code))
            }
            _ => self.value(arg, &want),
        }
    }

    fn args(&mut self, args: &[Expr], tys: &[Ty]) -> Vec<String> {
        args.iter().enumerate().map(|(i, a)| self.value(a, tys.get(i).unwrap_or(&Ty::Variant))).collect()
    }

    /// Call arguments, renaming literals that name a member of a script class.
    fn api_args(&mut self, method: &str, target: Option<usize>, args: &[Expr], params: &[String]) -> Vec<String> {
        let variadic = params.last().filter(|p| *p == "Variant[]").map(|_| params.len() - 1);
        args.iter()
            .enumerate()
            .map(|(i, a)| {
                if i == 0
                    && REFLECTIVE.contains(&method)
                    && let (Some(c), ExprKind::Str(s) | ExprKind::StrName(s)) = (target, &a.kind)
                    && let Some((_, sym)) = self.syms.find(c, s)
                {
                    return encode(&sym.cs);
                }
                match params.get(i) {
                    Some(_) if variadic.is_some_and(|v| i >= v) => self.value(a, &Ty::Variant),
                    Some(p) => self.api_arg(a, p),
                    None => self.value(a, &Ty::Variant),
                }
            })
            .collect()
    }

    fn param_types(&self, c: usize, name: &str) -> Vec<Ty> {
        self.syms.find(c, name).map(|s| s.1.params.iter().map(|p| p.ty.clone()).collect()).unwrap_or_default()
    }

    /// Name under which a script method is called; awaited engine callbacks have a task variant.
    fn method_cs(&self, c: usize, name: &str, awaited: bool) -> String {
        let Some(s) = self.syms.classes[c].get(name) else { return escape(name) };
        let engine = s.engine_virtual || s.signal_handler || s.engine_called || s.external;
        if awaited && s.coroutine && engine { format!("{}Async", s.cs) } else { escape(&s.cs) }
    }

    /// `code`, or a temporary holding it when C# cannot pass `e` by `ref`.
    fn variable(&mut self, e: &Expr, code: String) -> String {
        let place = matches!(e.kind, ExprKind::Ident(_) | ExprKind::Attr(..) | ExprKind::Index(..));
        if place && !self.is_copy(e) && code == self.expr(e) {
            return code;
        }
        let tmp = self.temp("tmp");
        self.line(&format!("var {tmp} = {code};"));
        if place && code == self.expr(e) {
            self.after.push(format!("{code} = {tmp};"));
        }
        tmp
    }

    fn script_call(&mut self, c: usize, name: &str, recv: Option<String>, args: &[Expr], awaited: bool) -> String {
        let tys = self.param_types(c, name);
        let syms = self.syms;
        let refs: Vec<bool> = syms.classes[c].get(name).map(|s| s.params.iter().map(|p| p.by_ref).collect()).unwrap_or_default();
        let args: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let code = self.value(a, tys.get(i).unwrap_or(&Ty::Variant));
                if refs.get(i) == Some(&true) { format!("ref {}", self.variable(a, code)) } else { code }
            })
            .collect();
        let args = args.join(", ");
        let Some(sym) = syms.classes[c].get(name) else { return format!("{}({args})", escape(name)) };
        if sym.kind != SymKind::Func {
            let target = self.member(c, name, recv.map(|r| (r, false)));
            return format!("{target}.Call({args})");
        }
        let cs = self.method_cs(c, name, awaited);
        match recv {
            _ if sym.is_static && !syms.derives(self.class, c) => format!("{}.{cs}({args})", self.class_name(c)),
            Some(_) if sym.is_static => format!("{}.{cs}({args})", self.class_name(c)),
            Some(r) => format!("{r}.{cs}({args})"),
            None => format!("{cs}({args})"),
        }
    }

    pub fn call(&mut self, e: &Expr, callee: &Expr, args: &[Expr]) -> String {
        self.call_inner(e, callee, args, false)
    }

    fn call_inner(&mut self, e: &Expr, callee: &Expr, args: &[Expr], awaited: bool) -> String {
        let (base, name) = match &callee.kind {
            ExprKind::Ident(n) => (None, n.as_str()),
            ExprKind::Attr(b, n) => (Some(&**b), n.as_str()),
            _ => {
                let f = self.expr(callee);
                let args = self.args(args, &[]).join(", ");
                return format!("{}.Call({args})", paren(f));
            }
        };
        if let Some(base) = base {
            if matches!(&base.ty, Ty::Builtin(b) if b == "Signal") && matches!(name, "emit" | "connect" | "disconnect" | "is_connected") {
                return self.signal_call(base, name, args);
            }
            if matches!(base.ty, Ty::Record(_)) {
                let code = self.receiver(base);
                if let (Ty::Record(r), Some(ExprKind::Str(k) | ExprKind::StrName(k))) = (&base.ty, args.first().map(|a| &a.kind)) {
                    let records = self.records;
                    match (name, records[*r].field(k)) {
                        ("get", Some(f)) if f.optional => {
                            return match args.get(1) {
                                Some(d) if !matches!(d.kind, ExprKind::Null) => {
                                    let d = self.value(d, &f.ty);
                                    format!("({code}.{} ?? {})", f.name, paren(d))
                                }
                                _ => format!("{code}.{}", f.name),
                            };
                        }
                        // Every literal of the group has the key, so the default is never used.
                        ("get", Some(f)) => return format!("{code}.{}", f.name),
                        ("has", _) => return self.record_has(&code, *r, k),
                        _ => {}
                    }
                }
                self.diags.error(self.path, callee.pos, "GD2CS002", format!("`{name}` on a lowered record"));
                return code;
            }
        }
        match &callee.res {
            Res::Local => {
                let f = self.local(name);
                let args = self.args(args, &[]).join(", ");
                format!("{f}.Call({args})")
            }
            Res::Member(c, n) => {
                let recv = base.map(|b| self.receiver(b)).filter(|r| r != "this");
                self.script_call(*c, n, recv, args, awaited)
            }
            Res::Template(_) if name == "is_instance_of" && matches!(args, [_, t] if matches!(t.ty, Ty::Meta(_))) => self.binary(e, &args[0], "is", &args[1]),
            Res::Template(t) => {
                let recv = base.map(|b| self.receiver(b)).unwrap_or_else(|| "this".into());
                let elem = match base.map(|b| &b.ty) {
                    Some(Ty::Array(t) | Ty::List(t) | Ty::Slice(t)) => Some(((**t).clone(), false)),
                    Some(Ty::Packed(t)) => Some(((**t).clone(), true)),
                    _ => None,
                };
                // The bridge takes `Variant`; C# helpers need the parameter types.
                let params = match base {
                    _ if t.starts_with("Rt.Gd") => Vec::new(),
                    Some(b) => API.builtin_params(builtin_class(&b.ty), name),
                    None => API.utility_params(name),
                };
                // Which argument is an element of the collection; the others are indices or collections.
                let element_at = match name {
                    "append" | "push_back" | "push_front" | "fill" | "has" | "find" | "rfind" | "count" | "erase" | "bsearch" => Some(0),
                    "insert" | "set" => Some(1),
                    _ => None,
                };
                let args: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| match &elem {
                        _ if let Some(Ty::Map(k, v)) = base.map(|b| &b.ty) => {
                            let (k, v) = ((**k).clone(), (**v).clone());
                            self.value(a, if i == 0 { &k } else { &v })
                        }
                        _ if matches!(name, "append_array" | "assign") && matches!(base, Some(b) if matches!(b.ty, Ty::Array(_) | Ty::List(_))) && !t.starts_with("Rt.") => {
                            self.value(a, &base.map(|b| b.ty.clone()).unwrap_or_default())
                        }
                        Some((t, packed)) if element_at == Some(i) && !t.is_dynamic() => self.element(a, t, *packed),
                        _ if matches!(a.kind, ExprKind::Null) || matches!(a.ty, Ty::Enum(_) | Ty::Meta(_)) => match params.get(i) {
                            Some(Ty::Long) if base.is_some() => self.value(a, &Ty::Int),
                            Some(p) if !p.is_dynamic() => self.value(a, p),
                            _ => self.value(a, &Ty::Variant),
                        },
                        // These read all 64 bits of a GDScript `int`.
                        _ if a.ty.is_dynamic() && reads_long(name, i) => self.value(a, &Ty::Long),
                        // C# takes `int` where the methods of built-in types take a GDScript `int`.
                        _ if base.is_some() && params.get(i) == Some(&Ty::Long) && a.ty == Ty::Long && !reads_long(name, i) => self.value(a, &Ty::Int),
                        _ => match params.get(i) {
                            Some(Ty::Long) if a.ty.is_dynamic() && base.is_some() => self.value(a, &Ty::Int),
                            Some(p) if a.ty.is_dynamic() && !p.is_dynamic() => self.value(a, p),
                            Some(p @ (Ty::Array(_) | Ty::Dict(..) | Ty::Packed(_))) if a.ty != *p => self.value(a, p),
                            _ => self.expr(a),
                        },
                    })
                    .collect();
                if t.contains("Rt.") {
                    self.uses_runtime = true;
                }
                // Extension methods and properties of `string` do not convert their receiver.
                // The bridge passes the value on with its own type.
                let recv = match base.map(|b| &b.ty) {
                    Some(Ty::StringName) if !t.starts_with("Rt.Gd") => format!("((string){recv})"),
                    // Most helpers take the untyped collections, which share their storage.
                    Some(ty @ (Ty::Array(_) | Ty::Dict(..))) if untyped_helper(t) => {
                        let untyped = if matches!(ty, Ty::Array(_)) { Ty::untyped_array() } else { Ty::untyped_dict() };
                        self.coerce(recv, ty, &untyped)
                    }
                    _ => recv,
                };
                let t = if t.contains("{as}") {
                    let convert = match &e.ty {
                        Ty::Variant | Ty::Unknown | Ty::Void => String::new(),
                        ty => format!(".As<{}>()", self.type_name(ty)),
                    };
                    t.replace("{as}", &convert)
                } else {
                    t.clone()
                };
                let int = self.type_name(&Ty::script_int());
                let recv = match base {
                    // `ref` needs a variable, which elements and properties are not.
                    Some(b) if t.contains("ref {recv}") => self.variable(b, recv),
                    _ => recv,
                };
                let elem = elem.map(|e| self.type_name(&e.0)).unwrap_or_default();
                let code = substitute(&t.replace("{int}", &int).replace("{elem}", &elem), &recv, &args);
                match &e.ty {
                    Ty::Array(elem) if !elem.is_dynamic() && untyped_helper(&t) => self.coerce(code, &Ty::untyped_array(), &e.ty),
                    _ => code,
                }
            }
            Res::Api { cs, params, owner, .. } => {
                let target = match base.map(|b| &b.ty) {
                    Some(Ty::Script(c)) => Some(*c),
                    Some(_) => None,
                    None => Some(self.class),
                };
                let args = self.api_args(name, target, args, params).join(", ");
                // Changing the script replaces the C# object of a Godot object.
                if let (Some(b), "set_script") = (base, name)
                    && b.ty.is_object()
                    && (b.res == Res::Local || matches!(b.res, Res::Member(..)) && !self.is_copy(b))
                {
                    let recv = self.receiver(b);
                    return format!("{recv} = {}", self.rt(format!("SetScript({recv}, {args})")));
                }
                let code = match base {
                    // `GD.` and `Mathf.` functions are stored qualified.
                    None => format!("{cs}({args})"),
                    Some(b) => {
                        let recv = match (&b.ty, owner) {
                            (Ty::Meta(t), Some(o)) if !matches!(**t, Ty::Script(_)) => o.clone(),
                            (Ty::StringName, Some(o)) if o == "StringExtensions" => format!("((string){})", self.receiver(b)),
                            _ => self.receiver(b),
                        };
                        format!("{recv}.{cs}({args})")
                    }
                };
                let generic = API.sharp.types.get(owner.as_deref().unwrap_or("")).and_then(|t| t.members.iter().find(|m| m.name == *cs && m.kind == "method"));
                match generic {
                    Some(m) if m.ty == "T" => code.replacen(&format!("{cs}("), &format!("{cs}<{}>(", self.type_name(&e.ty)), 1),
                    Some(m) if matches!(m.ty.as_str(), "long" | "ulong" | "uint") && e.ty == Ty::Int => format!("(int){code}"),
                    Some(m) if m.ty == "ulong" && e.ty == Ty::Long => format!("(long){code}"),
                    _ => code,
                }
            }
            Res::Cs(cs) => self.global_call(e, callee, cs, args),
            Res::Unmapped(n) => {
                let msg = format!("no C# translation for `{n}`");
                let args = self.args(args, &[]).join(", ");
                self.diags.error(self.path, callee.pos, "GD2CS003", msg);
                let recv = base.map(|b| format!("{}.", self.receiver(b))).unwrap_or_default();
                format!("{recv}{name}({args})")
            }
            _ => {
                let target = base.and_then(|b| match b.ty {
                    Ty::Script(c) => Some(c),
                    _ => None,
                });
                let mut argv: Vec<String> = self.api_args(name, target, args, &[]);
                match base {
                    Some(b) => {
                        let recv = if matches!(b.ty, Ty::Meta(_)) { self.value(b, &Ty::Variant) } else { self.receiver(b) };
                        argv.insert(0, encode(name));
                        let argv = argv.join(", ");
                        let code = if b.ty.is_object() {
                            format!("{recv}.Call({argv})")
                        } else {
                            self.rt(format!("Call({recv}, {argv})"))
                        };
                        self.coerce(code, &Ty::Variant, &e.ty)
                    }
                    None => format!("{}({})", escape(name), argv.join(", ")),
                }
            }
        }
    }

    fn signal_call(&mut self, signal: &Expr, method: &str, args: &[Expr]) -> String {
        // `obj.signal_name` lets the object's own methods be used.
        let named = match (&signal.res, &signal.kind) {
            (Res::Member(c, n), _) => {
                let Some(sym) = self.syms.classes[*c].get(n) else { return String::new() };
                let tys: Vec<Ty> = sym.params.iter().map(|p| p.ty.clone()).collect();
                let cs = sym.cs.clone();
                Some((format!("{}.SignalName.{cs}", self.class_name(*c)), tys))
            }
            (Res::Api { cs, owner, params, .. }, _) => {
                let owner = owner.as_deref().map(|o| self.api_owner(o)).unwrap_or_else(|| "GodotObject".into());
                Some((format!("{owner}.SignalName.{cs}"), params.iter().map(|p| API.cs_ty(p)).collect()))
            }
            _ => None,
        };
        let Some((name, tys)) = named else {
            let recv = self.expr(signal);
            let args: Vec<String> = args.iter().map(|a| self.value(a, &Ty::Variant)).collect();
            return match API.over("Signal", method) {
                Some(Some(t)) => substitute(t, &paren(recv), &args),
                _ => format!("{}.{method}({})", paren(recv), args.join(", ")),
            };
        };
        let object = self.signal_owner(signal);
        let prefix = if object == "this" { String::new() } else { format!("{object}.") };
        match method {
            "emit" => {
                let mut all = vec![name];
                for (i, a) in args.iter().enumerate() {
                    let ty = tys.get(i).unwrap_or(&Ty::Variant);
                    let v = self.value(a, ty);
                    all.push(self.coerce(v, ty, &Ty::Variant));
                }
                format!("{prefix}EmitSignal({})", all.join(", "))
            }
            "connect" => {
                let cb = args.first().map(|a| self.expr(a)).unwrap_or_default();
                let flags = args.get(1).map(|a| {
                    let f = self.value(a, &Ty::Int);
                    format!(", (uint){}", paren(f))
                });
                format!("{prefix}Connect({name}, {cb}{})", flags.unwrap_or_default())
            }
            "disconnect" | "is_connected" => {
                let cb = args.first().map(|a| self.expr(a)).unwrap_or_default();
                let f = if method == "disconnect" { "Disconnect" } else { "IsConnected" };
                format!("{prefix}{f}({name}, {cb})")
            }
            other => {
                self.diags.error(self.path, signal.pos, "GD2CS003", format!("no C# translation for `Signal.{other}`"));
                format!("{prefix}{other}({name})")
            }
        }
    }

    fn global_call(&mut self, e: &Expr, callee: &Expr, cs: &str, args: &[Expr]) -> String {
        if cs == "new" {
            let ty = self.type_name(&e.ty);
            let tys = match e.ty {
                Ty::Script(c) => self.param_types(c, "_init"),
                _ => Vec::new(),
            };
            let args = self.args(args, &tys).join(", ");
            return format!("new {ty}({args})");
        }
        if let Some(rest) = cs.strip_prefix("#enum:") {
            let (c, en) = rest.split_once(':').expect("enum reference");
            let dict = self.enum_dictionary(c.parse().expect("class id"), en);
            let name = match &callee.kind {
                ExprKind::Attr(_, n) => n.as_str(),
                _ => "",
            };
            let args: Vec<String> = args.iter().map(|a| self.value(a, &Ty::Variant)).collect();
            return match API.over("Dictionary", name) {
                Some(Some(t)) => substitute(t, &paren(dict), &args),
                _ => format!("{}.{}({})", paren(dict), naming::pascal(name), args.join(", ")),
            };
        }
        if let Some(f) = cs.strip_prefix("#fold:") {
            let ty = e.ty.clone();
            let mut argv: Vec<String> = args.iter().map(|a| self.value(a, &ty)).collect();
            let f = match ty {
                Ty::Long => f.replace("Mathf", "System.Math"),
                Ty::Variant | Ty::Unknown => self.rt(f.trim_start_matches("Mathf.").to_string()),
                _ => f.to_string(),
            };
            let mut code = argv.pop().unwrap_or_default();
            while let Some(a) = argv.pop() {
                code = format!("{f}({a}, {code})");
            }
            return code;
        }
        match cs {
            "load" => {
                let path = args.first().map(|a| self.value(a, &Ty::String)).unwrap_or_default();
                match &e.ty {
                    Ty::Meta(t) => self.type_name(t),
                    t => format!("GD.Load<{}>({path})", self.type_name(t)),
                }
            }
            "range" => {
                let args = args.iter().map(|a| self.value(a, &Ty::script_int())).collect::<Vec<_>>().join(", ");
                self.rt(format!("Range({args})"))
            }
            "len" => {
                let Some(a) = args.first() else { return "0".into() };
                let code = self.expr(a);
                match a.ty {
                    Ty::String | Ty::Slice(_) | Ty::Packed(_) => format!("{}.Length", paren(code)),
                    Ty::Array(_) | Ty::Dict(..) | Ty::List(_) | Ty::Map(..) => format!("{}.Count", paren(code)),
                    _ => self.rt(format!("Len({code})")),
                }
            }
            "assert" => {
                let cond = args.first().map(|a| self.cond(a)).unwrap_or_default();
                let msg = args.get(1).map(|a| format!(", {}", self.value(a, &Ty::String))).unwrap_or_default();
                format!("System.Diagnostics.Debug.Assert({cond}{msg})")
            }
            "convert" => {
                let ty = e.ty.clone();
                match (&ty, args) {
                    (Ty::String, [a]) if matches!(a.ty, Ty::StringName | Ty::NodePath) => {
                        let code = self.expr(a);
                        format!("((string){})", paren(code))
                    }
                    // Without a cast, `float(a) / b` would divide integers.
                    (Ty::Float, [a]) if matches!(a.ty, Ty::Int | Ty::Long | Ty::Enum(_)) && !matches!(a.kind, ExprKind::Int(_)) => {
                        let code = self.expr(a);
                        format!("((double){})", paren(code))
                    }
                    (Ty::Int | Ty::Long | Ty::Float | Ty::Bool | Ty::String, [a]) => {
                        let code = self.value(a, &ty);
                        // `int()` truncates even when the source already is an int expression.
                        paren(code)
                    }
                    (Ty::Array(_), []) => "new Godot.Collections.Array()".into(),
                    (Ty::Packed(_), []) => {
                        let tn = self.type_name(&ty);
                        format!("System.Array.Empty<{}>()", tn.trim_end_matches("[]"))
                    }
                    (Ty::Dict(..), []) => "new Godot.Collections.Dictionary()".into(),
                    (Ty::Builtin(b), []) if identity(b).is_some() => identity(b).unwrap_or_default().into(),
                    (Ty::Array(_) | Ty::Dict(..) | Ty::Packed(_), [a]) => {
                        let code = self.expr(a);
                        self.coerce(code, &a.ty, &ty)
                    }
                    (Ty::Builtin(b), _) => {
                        if let [a] = args {
                            // A cast between the float and integer variants, or from `Variant`.
                            let root = |t: &str| t.trim_end_matches('I').to_string();
                            if a.ty.is_dynamic() || matches!(&a.ty, Ty::Builtin(from) if root(from) == root(b)) {
                                let code = self.expr(a);
                                return self.coerce(code, &a.ty, &ty);
                            }
                        }
                        // `Callable(self, "name")` follows the method's rename.
                        if b == "Callable"
                            && let [object, Expr { kind: ExprKind::Str(name) | ExprKind::StrName(name), .. }] = args
                            && let Ty::Script(c) = object.ty
                            && let Some((_, sym)) = self.syms.find(c, name)
                        {
                            let target = self.expr(object);
                            return format!("new Callable({target}, {})", encode(&sym.cs));
                        }
                        let tys: Vec<Ty> = args.iter().map(|a| a.ty.clone()).collect();
                        let params = API.constructor_params(API.gd_builtin_name(b), &tys).unwrap_or_default();
                        let argv: Vec<String> = args
                            .iter()
                            .enumerate()
                            .map(|(i, a)| match params.get(i) {
                                Some(Ty::Float) => self.api_arg(a, "float"),
                                Some(Ty::Long) => self.value(a, &Ty::Int),
                                Some(p) => self.value(a, p),
                                None => self.expr(a),
                            })
                            .collect();
                        format!("new {b}({})", argv.join(", "))
                    }
                    _ => {
                        let t = self.type_name(&ty);
                        let argv: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                        format!("new {t}({})", argv.join(", "))
                    }
                }
            }
            _ => {
                let args = self.args(args, &[]).join(", ");
                format!("{cs}({args})")
            }
        }
    }

    fn super_call(&mut self, e: &Expr, name: &str, args: &[Expr]) -> String {
        let method = if name.is_empty() { self.func.clone() } else { name.to_string() };
        let class = self.class;
        if let Some(b) = self.syms.script_base(class)
            && let Some((owner, s)) = self.syms.find(b, &method)
        {
            let cs = escape(&s.cs);
            let tys = self.param_types(owner, &method);
            let args = self.args(args, &tys).join(", ");
            return format!("base.{cs}({args})");
        }
        let engine = self.syms.engine_base(class);
        let (cs, params) = match (&e.res, API.member(engine, &method, &["method"])) {
            (Res::Api { cs, params, .. }, _) if !name.is_empty() => (cs.clone(), params.clone()),
            (_, Some((_, m))) => (m.name.clone(), m.params.iter().map(|p| p.ty.clone()).collect()),
            _ => {
                self.diags.error(self.path, e.pos, "GD2CS003", format!("base class has no method `{method}`"));
                (method, Vec::new())
            }
        };
        let args = self.api_args("", None, args, &params).join(", ");
        format!("base.{cs}({args})")
    }

    fn lambda(&mut self, e: &Expr, f: &Func) -> String {
        let mut captured = Vec::new();
        naming::visit_block(&f.body, &mut |e| {
            if let (ExprKind::Ident(n), Res::Local) = (&e.kind, &e.res)
                && self.mutable.contains(n)
                && self.scopes.iter().any(|s| s.contains_key(n))
                && !captured.contains(n)
            {
                captured.push(n.clone());
            }
        });
        // Declared ahead of the statement that creates the lambda.
        let mut copies = std::collections::HashMap::new();
        for name in captured {
            let source = self.local(&name);
            let copy = self.temp(&format!("{}Captured", naming::camel(&name)));
            self.line(&format!("var {copy} = {source};"));
            copies.insert(name, copy);
        }
        self.scopes.push(copies);
        let saved_out = std::mem::take(&mut self.out);
        let ret = if matches!(&e.res, Res::Cs(c) if c.is_empty()) { Ty::Void } else { Ty::Variant };
        let outer_ret = std::mem::replace(&mut self.ret, ret.clone());
        self.scopes.push(Default::default());
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                let name = self.new_local(&p.local.name);
                format!("{} {name}", self.type_name(&p.local.ty))
            })
            .collect();
        let mut awaits = false;
        naming::visit_block(&f.body, &mut |e| awaits |= matches!(e.kind, ExprKind::Await(_)));
        self.line("");
        self.open("");
        self.stmts(&f.body);
        if ret != Ty::Void && falls_through(&f.body) {
            self.line("return default;");
        }
        self.close();
        self.scopes.pop();
        self.scopes.pop();
        self.ret = outer_ret;
        let body = std::mem::replace(&mut self.out, saved_out);
        let body = body.trim_end();
        let prefix = if awaits { "async " } else { "" };
        let rt = if ret == Ty::Void { "" } else { "Variant " };
        format!("Callable.From({prefix}{rt}({}) =>{body})", params.join(", "))
    }

    /// `await x`; `used` when its result is consumed.
    pub fn await_expr(&mut self, x: &Expr, used: bool) -> String {
        if let ExprKind::Call(callee, args) = &x.kind
            && !matches!(&x.ty, Ty::Builtin(b) if b == "Signal")
        {
            let call = self.call_inner(x, callee, args, true);
            let coroutine = match &callee.res {
                Res::Member(c, n) => self.is_func(*c, n) && self.syms.classes[*c].get(n).is_some_and(|s| s.coroutine),
                _ => false,
            };
            return if coroutine { format!("await {call}") } else { call };
        }
        if !matches!(&x.ty, Ty::Builtin(b) if b == "Signal") {
            let code = self.expr(x);
            if !x.ty.is_dynamic() {
                return code;
            }
            let this = if self.in_static { "null" } else { "this" };
            let call = self.rt(format!("Await({this}, {code})"));
            return format!("await {call}");
        }
        let (object, name) = match &x.res {
            Res::Member(c, n) => {
                let sym = self.syms.classes[*c].get(n).map(|s| s.cs.clone()).unwrap_or_default();
                let object = self.signal_owner(x);
                (object, format!("{}.SignalName.{sym}", self.class_name(*c)))
            }
            Res::Api { cs, owner, .. } => {
                let object = self.signal_owner(x);
                let owner = owner.as_deref().map(|o| self.api_owner(o)).unwrap_or_else(|| "GodotObject".into());
                (object, format!("{owner}.SignalName.{cs}"))
            }
            _ => {
                let signal = self.expr(x);
                let signal = paren(signal);
                (format!("{signal}.Owner"), format!("{signal}.Name"))
            }
        };
        let this = if self.in_static { self.rt("Waiter".into()) } else { String::new() };
        let prefix = if this.is_empty() { String::new() } else { format!("{this}.") };
        let code = format!("await {prefix}ToSignal({object}, {name})");
        if used { self.rt(format!("First({code})")) } else { code }
    }
}

/// GDScript's no-argument value of types whose C# `default` is all zeroes.
pub fn identity(builtin: &str) -> Option<&'static str> {
    Some(match builtin {
        "Basis" => "Basis.Identity",
        "Transform2D" => "Transform2D.Identity",
        "Transform3D" => "Transform3D.Identity",
        "Quaternion" => "Quaternion.Identity",
        "Projection" => "Projection.Identity",
        "Color" => "new Color(0, 0, 0, 1)",
        _ => return None,
    })
}

/// Whether `template` calls a helper that has no overload for typed collections.
fn untyped_helper(template: &str) -> bool {
    let Some(name) = template.strip_prefix("Rt.").and_then(|t| t.split('(').next()) else { return false };
    if name.starts_with("Gd") {
        return false;
    }
    let declaration = |l: &str| l.contains(&format!(" {name}<")) && (l.contains("Collections.Array<T") || l.contains("Collections.Dictionary<T"));
    let takes_variant = |l: &str| l.contains(&format!(" {name}(Variant "));
    !crate::RUNTIME.lines().any(|l| declaration(l) || takes_variant(l))
}

pub fn fits_int(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Int(s) if parse_int(s).is_some_and(|v| i32::try_from(v).is_ok()))
}

/// Parameters the C# side takes as `long`, to keep all 64 bits.
fn reads_long(method: &str, param: usize) -> bool {
    match method {
        "num_uint64" | "hex64" => param == 0,
        "encode_u64" | "encode_s64" => param == 1,
        _ => false,
    }
}

fn operator_name(op: &str) -> &'static str {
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
        "^" => "BitXor",
        "<" => "Less",
        "<=" => "LessEqual",
        ">" => "Greater",
        ">=" => "GreaterEqual",
        "!=" => "NotEqual",
        _ => "Equal",
    }
}

fn variant_type(t: &Ty) -> String {
    match t {
        Ty::Bool => "Bool".into(),
        Ty::Int | Ty::Long => "Int".into(),
        Ty::Float => "Float".into(),
        Ty::String => "String".into(),
        Ty::StringName => "StringName".into(),
        Ty::NodePath => "NodePath".into(),
        Ty::Array(_) => "Array".into(),
        Ty::Dict(..) => "Dictionary".into(),
        Ty::Builtin(b) if b == "Rid" || b == "Aabb" => b.clone(),
        Ty::Builtin(b) => b.clone(),
        Ty::Packed(e) => crate::sema::infer::packed_name(e).into(),
        _ => "Object".into(),
    }
}
