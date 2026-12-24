//! C# identifiers.

use super::api::API;
use super::symbols::{SymKind, Symbols};
use super::types::Ty;
use crate::diag::Diags;
use crate::syntax::ast::*;
use std::collections::HashSet;

const KEYWORDS: &[&str] = &[
    "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal",
    "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for",
    "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock", "long", "namespace", "new", "null",
    "object", "operator", "out", "override", "params", "private", "protected", "public", "readonly", "ref", "return", "sbyte",
    "sealed", "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof",
    "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "while",
];

pub const RESERVED: &[&str] =
    &["Autoloads", "Callable", "GD", "Godot", "GodotObject", "Mathf", "NodePath", "Rt", "Signal", "StringName", "System", "Task", "Variant"];

pub fn escape(name: &str) -> String {
    if KEYWORDS.contains(&name) { format!("@{name}") } else { name.to_string() }
}

fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in name.split('_').filter(|p| !p.is_empty()) {
        // SCREAMING_CASE parts are lowered, mixed case is preserved.
        let part = if part.chars().any(char::is_lowercase) { part.to_string() } else { part.to_lowercase() };
        out.push(part);
    }
    out
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

pub fn pascal(name: &str) -> String {
    let out: String = words(name).iter().map(|w| upper_first(w)).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) { name.to_string() } else { out }
}

pub fn camel(name: &str) -> String {
    let w = words(name);
    let Some((head, tail)) = w.split_first() else { return name.to_string() };
    let mut c = head.chars();
    let mut out: String = c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default();
    for t in tail {
        out.push_str(&upper_first(t));
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) { name.to_string() } else { out }
}

/// `base`, or `base2`, `base3`, ... whichever is free.
pub fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}{n}")).find(|c| !taken(c)).expect("unbounded")
}

/// Assigns class names. `stems[file]` is (file stem, parent directory name).
pub fn name_classes(asts: &[Class], syms: &mut Symbols, stems: &[(String, String)]) {
    let mut taken: HashSet<String> = ["Rt", "Autoloads"].iter().map(|s| s.to_string()).collect();
    // `class_name`s are public API, so they claim their spelling first.
    let mut order: Vec<usize> = (0..asts.len()).filter(|i| syms.classes[*i].outer.is_none()).collect();
    order.sort_by_key(|i| asts[*i].name.is_none());
    for i in order {
        let (stem, dir) = &stems[syms.classes[i].file];
        let mut name = asts[i].name.clone().unwrap_or_else(|| pascal(&stem.replace(['-', ' ', '.'], "_")));
        if !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            name = format!("Script{name}");
        }
        name.retain(|c| c.is_alphanumeric() || c == '_');
        if API.engine_class(&name).is_some() && asts[i].name.is_none() {
            name = format!("{name}Script");
        }
        if taken.contains(&name) {
            name = format!("{}{name}", pascal(dir));
        }
        let name = unique(&name, |n| taken.contains(n));
        taken.insert(name.clone());
        syms.classes[i].cs = name;
    }
    for (class, ast) in syms.classes.iter_mut().zip(asts) {
        if class.outer.is_some() {
            class.cs = pascal(ast.name.as_deref().unwrap_or("Inner"));
        }
    }
}

/// Whether a method that keeps its name would collide with an accessor of property `name`.
fn accessor_clash(syms: &Symbols, class: usize, name: &str, rename_referenced: bool) -> bool {
    ["get_", "set_"].iter().any(|prefix| {
        syms.find(class, &format!("{prefix}{name}"))
            .is_some_and(|(_, s)| s.kind == SymKind::Func && (s.pinned || (s.external && !rename_referenced)))
    })
}

pub fn name_members(syms: &mut Symbols, rename_referenced: bool, paths: &[String], diags: &mut Diags) {
    // Bases are named before their subclasses so that overrides copy them.
    let mut order: Vec<usize> = (0..syms.classes.len()).collect();
    let depth = |syms: &Symbols, mut c: usize| {
        let mut d = 0;
        while let Some(b) = syms.script_base(c) {
            c = b;
            d += 1;
            if d > syms.classes.len() {
                break;
            }
        }
        d
    };
    order.sort_by_key(|c| depth(syms, *c));
    for c in order {
        let class_cs = syms.classes[c].cs.clone();
        let file = syms.classes[c].file;
        let engine = syms.engine_base(c).to_string();
        // Members must not hide what generated code refers to.
        let mut taken: HashSet<String> = RESERVED.iter().map(|s| s.to_string()).collect();
        taken.insert(class_cs.clone());
        for i in 0..syms.classes[c].members.len() {
            let m = &syms.classes[c].members[i];
            if m.kind == SymKind::Class {
                let Ty::Meta(t) = &m.ty else { continue };
                let Ty::Script(inner) = **t else { continue };
                let name = unique(&syms.classes[inner].cs, |n| taken.contains(n));
                taken.insert(name.clone());
                syms.classes[inner].cs = name.clone();
                syms.classes[c].members[i].cs = name;
                continue;
            }
            let inherited = m.overrides.then(|| syms.script_base(c).and_then(|b| syms.find(b, &m.name)).map(|(_, s)| s.cs.clone())).flatten();
            let mut alias = None;
            let keep = m.pinned || (m.external && !rename_referenced);
            let name = if let Some(n) = inherited {
                n
            } else if m.engine_virtual {
                API.virtual_method(&engine, &m.name).map(|v| v.name.clone()).unwrap_or_else(|| m.name.clone())
            } else if m.name == "_init" {
                class_cs.clone()
            } else if keep && m.kind == SymKind::Var && accessor_clash(syms, c, &m.name, rename_referenced) {
                // C# reserves `get_x` and `set_x` for the accessors of property `x`.
                let gd = m.name.clone();
                let name = unique(&pascal(&gd), |n| taken.contains(n) || API.declares(&engine, n));
                alias = Some(gd);
                name
            } else if keep {
                diags.warn(&paths[file], m.pos, "GD2CS006", format!("`{}` keeps its name: it is referenced by a scene, resource, string or untyped access", m.name));
                m.name.clone()
            } else {
                let private = m.name.starts_with('_') && !m.used_outside && !m.used_by_subclass && !m.overridden;
                let want = match m.kind {
                    SymKind::Var if private => format!("_{}", camel(&m.name)),
                    _ => pascal(&m.name),
                };
                let clashes_engine = API.declares(&engine, &want);
                let want = if want == class_cs { format!("{want}Value") } else { want };
                if !taken.contains(&want) && !clashes_engine { want } else { unique(&m.name, |n| taken.contains(n)) }
            };
            if m.kind != SymKind::Func || m.name != "_init" {
                taken.insert(name.clone());
                // Signals also occupy their delegate name.
                if m.kind == SymKind::Signal {
                    taken.insert(format!("{name}EventHandler"));
                }
            }
            syms.classes[c].members[i].cs = name;
            syms.classes[c].members[i].alias = alias;
        }
    }
}

/// Calls `f` on every expression of a class, outermost first.
pub fn visit_exprs(class: &Class, f: &mut dyn FnMut(&Expr)) {
    for m in &class.members {
        for a in &m.annotations {
            a.args.iter().for_each(|e| visit_expr(e, f));
        }
        match &m.kind {
            MemberKind::Var(v) => {
                if let Some(e) = &v.value {
                    visit_expr(e, f);
                }
                for acc in [&v.setter, &v.getter].into_iter().flatten() {
                    if let Accessor::Inline(_, b) = acc {
                        visit_block(b, f);
                    }
                }
            }
            MemberKind::Const(_, e) => visit_expr(e, f),
            MemberKind::Func(func) => visit_func(func, f),
            MemberKind::Enum(e) => e.values.iter().filter_map(|v| v.1.as_ref()).for_each(|e| visit_expr(e, f)),
            _ => {}
        }
    }
}

pub fn visit_func(func: &Func, f: &mut dyn FnMut(&Expr)) {
    func.params.iter().filter_map(|p| p.default.as_ref()).for_each(|e| visit_expr(e, f));
    func.base_args.iter().flatten().for_each(|e| visit_expr(e, f));
    visit_block(&func.body, f);
}

/// Calls `f` on every statement, outermost first.
pub fn visit_stmts(b: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    for s in b {
        f(s);
        match &s.kind {
            StmtKind::If(arms, other) => {
                arms.iter().for_each(|a| visit_stmts(&a.1, f));
                other.iter().for_each(|b| visit_stmts(b, f));
            }
            StmtKind::For(_, _, b) | StmtKind::While(_, b) => visit_stmts(b, f),
            StmtKind::Match(_, arms) => arms.iter().for_each(|a| visit_stmts(&a.body, f)),
            _ => {}
        }
    }
}

pub fn visit_block(b: &[Stmt], f: &mut dyn FnMut(&Expr)) {
    for s in b {
        match &s.kind {
            StmtKind::Expr(e) => visit_expr(e, f),
            StmtKind::Var(_, v, _) => v.iter().for_each(|e| visit_expr(e, f)),
            StmtKind::Assign(a, _, b) => {
                visit_expr(a, f);
                visit_expr(b, f);
            }
            StmtKind::If(arms, other) => {
                for (c, b) in arms {
                    visit_expr(c, f);
                    visit_block(b, f);
                }
                if let Some(b) = other {
                    visit_block(b, f);
                }
            }
            StmtKind::For(_, e, b) | StmtKind::While(e, b) => {
                visit_expr(e, f);
                visit_block(b, f);
            }
            StmtKind::Match(e, arms) => {
                visit_expr(e, f);
                for a in arms {
                    a.patterns.iter().for_each(|p| visit_expr(p, f));
                    a.guard.iter().for_each(|p| visit_expr(p, f));
                    visit_block(&a.body, f);
                }
            }
            StmtKind::Return(v) => v.iter().for_each(|e| visit_expr(e, f)),
            _ => {}
        }
    }
}

pub fn visit_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Array(v) => v.iter().for_each(|e| visit_expr(e, f)),
        ExprKind::Dict(v) => v.iter().for_each(|(k, v)| {
            visit_expr(k, f);
            visit_expr(v, f);
        }),
        ExprKind::Unary(_, x) | ExprKind::Attr(x, _) | ExprKind::Await(x) => visit_expr(x, f),
        ExprKind::Binary(a, _, b) | ExprKind::Index(a, b) => {
            visit_expr(a, f);
            visit_expr(b, f);
        }
        ExprKind::Cond(a, b, c) => {
            visit_expr(a, f);
            visit_expr(b, f);
            visit_expr(c, f);
        }
        ExprKind::Call(c, a) => {
            visit_expr(c, f);
            a.iter().for_each(|e| visit_expr(e, f));
        }
        ExprKind::Super(_, a) => a.iter().for_each(|e| visit_expr(e, f)),
        ExprKind::Lambda(l) => visit_func(l, f),
        _ => {}
    }
}
