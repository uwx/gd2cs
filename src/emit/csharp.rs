//! Class and member emission.

use crate::diag::Diags;
use crate::sema::api::API;
use crate::sema::escape::Record;
use crate::sema::naming::{self, camel, escape};
use crate::sema::symbols::{Sym, SymKind, Symbols};
use crate::sema::types::{Res, Ty};
use crate::syntax::ast::*;
use crate::syntax::strings::encode;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Argument counts used at call sites of each script method.
pub type Arities = HashMap<(usize, String), BTreeSet<usize>>;

pub fn collect_arities(asts: &[Class]) -> Arities {
    let mut out = Arities::new();
    for ast in asts {
        naming::visit_exprs(ast, &mut |e| {
            if let ExprKind::Call(f, args) = &e.kind
                && let Res::Member(c, n) = &f.res
            {
                out.entry((*c, n.clone())).or_default().insert(args.len());
            }
        });
    }
    out
}

pub struct Emitter<'a> {
    pub syms: &'a Symbols,
    pub asts: &'a [Class],
    pub records: &'a [Record],
    pub arities: &'a Arities,
    pub diags: &'a mut Diags,
    pub path: &'a str,
    pub class: usize,
    pub out: String,
    pub indent: usize,
    /// GDScript name -> C# name of visible locals.
    pub scopes: Vec<HashMap<String, String>>,
    /// Identifiers unavailable to new locals of the current function.
    pub taken: HashSet<String>,
    /// Locals whose value changes; lambdas capture a copy, as in GDScript.
    pub mutable: HashSet<String>,
    pub func: String,
    pub ret: Ty,
    pub in_static: bool,
    /// Property whose accessor is being emitted: access goes to the backing field.
    pub accessor_of: Option<String>,
    pub uses_runtime: bool,
    /// Lines to write after the current statement.
    pub after: Vec<String>,
}

/// Name of a script enum member.
pub fn enum_value_cs(name: &str) -> String {
    naming::pascal(name)
}

impl<'a> Emitter<'a> {
    pub fn line(&mut self, s: &str) {
        if !s.is_empty() {
            for _ in 0..self.indent {
                self.out.push_str("    ");
            }
            self.out.push_str(s);
        }
        self.out.push('\n');
    }

    pub fn open(&mut self, header: &str) {
        if !header.is_empty() {
            self.line(header);
        }
        self.line("{");
        self.indent += 1;
    }

    pub fn close(&mut self) {
        self.indent -= 1;
        self.line("}");
    }

    pub fn comments(&mut self, comments: &[String]) {
        for c in comments {
            match c.strip_prefix('#') {
                Some(doc) => self.line(&format!("///{doc}")),
                None => self.line(&format!("//{c}")),
            }
        }
    }

    pub fn unsupported(&mut self, pos: Pos, code: &str, message: &str, source: &str) {
        self.diags.error(self.path, pos, code, message.to_string());
        self.line(&format!("#error {code}: {message}"));
        for l in source.lines() {
            self.line(&format!("// {l}"));
        }
    }

    pub fn class_name(&self, c: usize) -> String {
        let mut name = escape(&self.syms.classes[c].cs);
        let mut cur = self.syms.classes[c].outer;
        while let Some(o) = cur {
            name = format!("{}.{name}", escape(&self.syms.classes[o].cs));
            cur = self.syms.classes[o].outer;
        }
        let first = name.split('.').next().unwrap_or("");
        if self.is_shadowed(first) { format!("global::{name}") } else { name }
    }

    /// An engine type or static member, qualified if a script member hides it.
    pub fn engine_name(&self, cs: &str) -> String {
        let first = cs.split('.').next().unwrap_or("");
        if cs.contains('(') || first == "this" || first == "base" || !self.is_shadowed(first) { cs.to_string() } else { format!("global::Godot.{cs}") }
    }

    /// Whether a value member visible here has the name of a top-level class.
    fn is_shadowed(&self, class: &str) -> bool {
        let mut outer = Some(self.class);
        while let Some(o) = outer {
            let mut cur = Some(o);
            while let Some(c) = cur {
                let c = &self.syms.classes[c];
                if c.members.iter().any(|m| m.cs == class && m.kind != SymKind::Class && !matches!(m.ty, Ty::Meta(_)) || m.cs == class && m.kind == SymKind::Var) {
                    return true;
                }
                cur = match c.base {
                    Ty::Script(b) => Some(b),
                    _ => None,
                };
            }
            outer = self.syms.classes[o].outer;
        }
        false
    }

    pub fn type_name(&self, t: &Ty) -> String {
        match t {
            Ty::Unknown | Ty::Variant | Ty::Null => "Variant".into(),
            Ty::Void => "void".into(),
            Ty::Bool => "bool".into(),
            Ty::Int => "int".into(),
            Ty::Long => "long".into(),
            Ty::Float => "double".into(),
            Ty::String => "string".into(),
            Ty::StringName => "StringName".into(),
            Ty::NodePath => "NodePath".into(),
            Ty::Builtin(b) => b.clone(),
            Ty::Engine(e) => self.engine_name(e),
            Ty::Script(c) => self.class_name(*c),
            Ty::Enum(e) => match e.strip_prefix('#').and_then(|r| r.split_once(':')) {
                Some((c, n)) => {
                    let c: usize = c.parse().expect("class id");
                    let cs = self.syms.classes[c].get(n).map(|s| s.cs.clone()).unwrap_or_else(|| n.into());
                    format!("{}.{}", self.class_name(c), escape(&cs))
                }
                None => self.engine_name(e),
            },
            Ty::Array(e) if **e == Ty::Variant || **e == Ty::Unknown => "Godot.Collections.Array".into(),
            Ty::Array(e) => format!("Godot.Collections.Array<{}>", self.generic_arg(e)),
            Ty::Dict(k, v) if k.is_dynamic() && v.is_dynamic() => "Godot.Collections.Dictionary".into(),
            Ty::Dict(k, v) => format!("Godot.Collections.Dictionary<{}, {}>", self.generic_arg(k), self.generic_arg(v)),
            Ty::Packed(e) => {
                let e = match &**e {
                    Ty::Float => "float".into(),
                    Ty::Int => "int".into(),
                    other => self.type_name(other),
                };
                format!("{e}[]")
            }
            Ty::Meta(_) => "Variant".into(),
            Ty::List(e) => format!("System.Collections.Generic.List<{}>", self.type_name(e)),
            Ty::Slice(e) => format!("{}[]", self.type_name(e)),
            Ty::Map(k, v) => format!("System.Collections.Generic.Dictionary<{}, {}>", self.type_name(k), self.type_name(v)),
            Ty::Record(r) => self.records[*r].name.clone(),
        }
    }

    /// Godot's generic collections only take Variant compatible types.
    fn generic_arg(&self, t: &Ty) -> String {
        self.type_name(t)
    }

    /// The value GDScript gives an uninitialized declaration.
    pub fn default_value(&self, t: &Ty) -> Option<String> {
        match t {
            Ty::String => Some("\"\"".into()),
            Ty::Builtin(b) => super::expr::identity(b).map(str::to_string),
            Ty::Array(_) | Ty::Dict(..) | Ty::List(_) | Ty::Map(..) => Some("new()".into()),
            Ty::Slice(e) => Some(format!("System.Array.Empty<{}>()", self.type_name(e))),
            Ty::Packed(_) => Some("[]".into()),
            _ => None,
        }
    }

    pub fn new_local(&mut self, gd: &str) -> String {
        let cs = naming::unique(&camel(gd), |n| self.taken.contains(n));
        self.taken.insert(cs.clone());
        let cs = escape(&cs);
        if let Some(s) = self.scopes.last_mut() {
            s.insert(gd.to_string(), cs.clone());
        }
        cs
    }

    pub fn temp(&mut self, hint: &str) -> String {
        let cs = naming::unique(hint, |n| self.taken.contains(n));
        self.taken.insert(cs.clone());
        cs
    }

    pub fn begin_function(&mut self, name: &str, ret: Ty, is_static: bool) {
        self.func = name.to_string();
        self.ret = ret;
        self.in_static = is_static;
        self.scopes = vec![HashMap::new()];
        self.mutable = HashSet::new();
        self.taken = HashSet::new();
        let mut cur = Some(self.class);
        while let Some(c) = cur {
            self.taken.extend(self.syms.classes[c].members.iter().map(|m| m.cs.clone()));
            cur = self.syms.script_base(c);
        }
    }

    pub fn file(mut self, class: usize) -> (String, bool) {
        self.out.push_str("using Godot;\nusing System.Threading.Tasks;\n\n");
        self.class_decl(class);
        (self.out, self.uses_runtime)
    }

    fn annotation_args(&mut self, a: &Annotation) -> Vec<String> {
        a.args
            .iter()
            .map(|e| match &e.kind {
                ExprKind::Str(s) => s.clone(),
                _ => {
                    let s = self.expr(e);
                    s.trim_end_matches('f').to_string()
                }
            })
            .collect()
    }

    fn class_decl(&mut self, id: usize) {
        let asts = self.asts;
        let ast = &asts[id];
        let outer_class = std::mem::replace(&mut self.class, id);
        self.begin_function("", Ty::Void, false);
        for a in &ast.annotations {
            match a.name.as_str() {
                "tool" => self.line("[Tool]"),
                "icon" => {
                    let args = self.annotation_args(a);
                    self.line(&format!("[Icon({})]", encode(args.first().map(String::as_str).unwrap_or(""))));
                }
                _ => {}
            }
        }
        if self.syms.classes[id].gd_name.is_some() && self.syms.classes[id].outer.is_none() {
            self.line("[GlobalClass]");
        }
        let base = self.type_name(&self.syms.classes[id].base);
        let name = escape(&self.syms.classes[id].cs);
        self.open(&format!("public partial class {name} : {base}"));
        let onready: Vec<&Member> = ast
            .members
            .iter()
            .filter(|m| matches!(m.kind, MemberKind::Var(_)) && m.annotations.iter().any(|a| a.name == "onready"))
            .collect();
        // Field initializers that C# cannot evaluate in place.
        let ctor_inits: Vec<&VarDecl> = ast
            .members
            .iter()
            .filter_map(|m| match &m.kind {
                MemberKind::Var(v)
                    if !v.is_static
                        && v.value.as_ref().is_some_and(|e| self.needs_instance(e))
                        && !m.annotations.iter().any(|a| a.name == "onready") =>
                {
                    Some(v)
                }
                _ => None,
            })
            .collect();
        let has_init = ast.members.iter().any(|m| matches!(&m.kind, MemberKind::Func(f) if f.name == "_init"));
        let has_ready = ast.members.iter().any(|m| matches!(&m.kind, MemberKind::Func(f) if f.name == "_ready"));
        let mut groups: Vec<String> = Vec::new();
        for (n, m) in ast.members.iter().enumerate() {
            if n > 0 && matches!(m.kind, MemberKind::Func(_) | MemberKind::Class(_)) {
                self.line("");
            }
            self.comments(&m.comments);
            if let MemberKind::Annotation = m.kind {
                for a in &m.annotations {
                    let args = self.annotation_args(a);
                    let attr = match a.name.as_str() {
                        "export_group" => "ExportGroup",
                        "export_subgroup" => "ExportSubgroup",
                        _ => "ExportCategory",
                    };
                    let args: Vec<String> = args.iter().map(|s| encode(s)).collect();
                    groups.push(format!("[{attr}({})]", args.join(", ")));
                }
                continue;
            }
            if matches!(m.kind, MemberKind::Var(_)) {
                for g in std::mem::take(&mut groups) {
                    self.line(&g);
                }
            }
            self.member_decl(m, &onready, &ctor_inits);
        }
        if !has_init && !ctor_inits.is_empty() {
            self.line("");
            self.open(&format!("public {name}()"));
            self.begin_function("_init", Ty::Void, false);
            self.field_inits(&ctor_inits);
            self.close();
        }
        for (gd, header) in [("_get", "public override Variant _Get(StringName property)"), ("_set", "public override bool _Set(StringName property, Variant value)")] {
            if self.aliases().is_empty() || self.syms.classes[id].get(gd).is_some() {
                continue;
            }
            self.line("");
            self.open(header);
            self.alias_access(gd, "property", "value");
            let call = if gd == "_get" { "base._Get(property)" } else { "base._Set(property, value)" };
            self.line(&format!("return {call};"));
            self.close();
        }
        if !has_ready && !onready.is_empty() {
            self.line("");
            self.begin_function("_ready", Ty::Void, false);
            self.open("public override void _Ready()");
            if let Some(b) = self.syms.script_base(id)
                && self.has_ready(b)
            {
                self.line("base._Ready();");
            }
            self.onready(&onready);
            self.close();
        }
        self.close();
        self.class = outer_class;
    }

    /// Members of the current class whose GDScript name C# cannot declare.
    fn aliases(&self) -> Vec<&'a Sym> {
        let syms = self.syms;
        syms.classes[self.class].members.iter().filter(|m| m.alias.is_some()).collect()
    }

    /// Lets untyped code reach renamed members under their GDScript names.
    fn alias_access(&mut self, method: &str, property: &str, value: &str) {
        for sym in self.aliases() {
            let gd = encode(sym.alias.as_deref().unwrap_or(""));
            let cs = escape(&sym.cs);
            if method == "_get" {
                let v = self.coerce(cs, &sym.ty, &Ty::Variant);
                self.line(&format!("if ({property} == {gd}) return {v};"));
            } else {
                let v = self.coerce(value.to_string(), &Ty::Variant, &sym.ty);
                self.line(&format!("if ({property} == {gd}) {{ {cs} = {v}; return true; }}"));
            }
        }
    }

    fn has_ready(&self, class: usize) -> bool {
        let own = self.asts[class].members.iter().any(|m| {
            matches!(&m.kind, MemberKind::Func(f) if f.name == "_ready") || m.annotations.iter().any(|a| a.name == "onready")
        });
        own || self.syms.script_base(class).is_some_and(|b| self.has_ready(b))
    }

    /// Whether a field initializer reads instance state.
    fn needs_instance(&self, e: &Expr) -> bool {
        let syms = self.syms;
        let mut found = false;
        naming::visit_expr(e, &mut |e| {
            found |= match (&e.kind, &e.res) {
                (ExprKind::GetNode(_), _) => true,
                (ExprKind::Ident(n), _) if n == "self" => true,
                (ExprKind::Ident(_), Res::Member(c, n)) => syms.classes[*c]
                    .get(n)
                    .is_some_and(|s| !s.is_static && matches!(s.kind, SymKind::Var | SymKind::Func | SymKind::Signal)),
                (ExprKind::Ident(_), Res::Api { .. }) => true,
                _ => false,
            }
        });
        found
    }

    fn field_inits(&mut self, inits: &[&VarDecl]) {
        for v in inits {
            let Some(e) = &v.value else { continue };
            let Some(sym) = self.syms.classes[self.class].get(&v.local.name) else { continue };
            let (target, ty) = (self.storage_name(sym, v), sym.ty.clone());
            let value = self.value(e, &ty);
            self.flush_line(&format!("{target} = {value};"));
        }
    }

    fn onready(&mut self, onready: &[&Member]) {
        let decls: Vec<&VarDecl> = onready
            .iter()
            .filter_map(|m| match &m.kind {
                MemberKind::Var(v) => Some(v),
                _ => None,
            })
            .collect();
        self.field_inits(&decls);
    }

    fn storage_name(&self, sym: &Sym, v: &VarDecl) -> String {
        if v.setter.is_some() || v.getter.is_some() { backing(&sym.cs) } else { escape(&sym.cs) }
    }

    fn visibility(&self, s: &Sym) -> &'static str {
        if !s.name.starts_with('_') || s.used_outside || s.external || s.engine_virtual {
            "public"
        } else if s.used_by_subclass || s.overridden || s.overrides {
            "protected"
        } else {
            "private"
        }
    }

    fn export_attrs(&mut self, anns: &[Annotation]) -> Vec<String> {
        let mut out = Vec::new();
        for a in anns {
            if a.name == "onready" || a.name == "warning_ignore" {
                continue;
            }
            let Some(rest) = a.name.strip_prefix("export") else {
                self.diags.error(self.path, a.pos, "GD2CS002", format!("unsupported annotation `@{}`", a.name));
                out.push(format!("#error GD2CS002: unsupported annotation @{}", a.name));
                continue;
            };
            let args = self.annotation_args(a);
            let joined = encode(&args.join(","));
            let hint = |h: &str| format!("[Export(PropertyHint.{h}, {joined})]");
            out.push(match rest.trim_start_matches('_') {
                "" => "[Export]".into(),
                "range" => hint("Range"),
                "enum" => hint("Enum"),
                "file" => hint("File"),
                "dir" => hint("Dir"),
                "global_file" => hint("GlobalFile"),
                "global_dir" => hint("GlobalDir"),
                "multiline" => hint("MultilineText"),
                "placeholder" => hint("PlaceholderText"),
                "flags" => hint("Flags"),
                "exp_easing" => hint("ExpEasing"),
                "color_no_alpha" => hint("ColorNoAlpha"),
                "node_path" => hint("NodePathValidTypes"),
                "flags_2d_render" => hint("Layers2DRender"),
                "flags_2d_physics" => hint("Layers2DPhysics"),
                "flags_2d_navigation" => hint("Layers2DNavigation"),
                "flags_3d_render" => hint("Layers3DRender"),
                "flags_3d_physics" => hint("Layers3DPhysics"),
                "flags_3d_navigation" => hint("Layers3DNavigation"),
                "flags_avoidance" => hint("LayersAvoidance"),
                "storage" => {
                    self.diags.warn(self.path, a.pos, "GD2CS002", "`@export_storage` has no C# equivalent; the property is also shown in the inspector".into());
                    "[Export]".into()
                }
                "custom" => {
                    let code: Vec<String> = a.args.iter().map(|e| self.expr(e)).collect();
                    if code.len() > 2 {
                        self.diags.warn(self.path, a.pos, "GD2CS002", "`@export_custom` usage flags have no C# equivalent".into());
                    }
                    let hs = code.get(1).cloned().unwrap_or_else(|| "\"\"".into());
                    format!("[Export((PropertyHint)({}), {hs})]", code.first().cloned().unwrap_or_default())
                }
                _ => {
                    self.diags.error(self.path, a.pos, "GD2CS002", format!("unsupported annotation `@{}`", a.name));
                    format!("#error GD2CS002: unsupported annotation @{}", a.name)
                }
            });
        }
        out
    }

    fn member_decl(&mut self, m: &'a Member, onready: &[&Member], ctor_inits: &[&VarDecl]) {
        let class = self.class;
        let syms = self.syms;
        let trailing = m.trailing.as_ref().map(|t| format!(" //{t}")).unwrap_or_default();
        match &m.kind {
            MemberKind::Var(v) => {
                let Some(sym) = syms.classes[class].get(&v.local.name) else { return };
                let ty = sym.ty.clone();
                let tn = self.type_name(&ty);
                let vis = self.visibility(sym);
                let stat = if v.is_static { "static " } else { "" };
                let is_onready = m.annotations.iter().any(|a| a.name == "onready");
                self.begin_function("", Ty::Void, v.is_static);
                let init = match &v.value {
                    Some(e) if !is_onready && (v.is_static || !self.needs_instance(e)) => Some(self.value(e, &ty)),
                    _ if is_onready || v.value.is_some() => None,
                    _ => self.default_value(&ty),
                };
                let init = init.map(|i| format!(" = {i}")).unwrap_or_default();
                for a in self.export_attrs(&m.annotations) {
                    self.line(&a);
                }
                if v.setter.is_none() && v.getter.is_none() {
                    self.line(&format!("{vis} {stat}{tn} {}{init};{trailing}", escape(&sym.cs)));
                } else {
                    self.property(v, sym, vis, stat, &tn, &init);
                }
            }
            MemberKind::Const(l, e) => {
                let Some(sym) = syms.classes[class].get(&l.name) else { return };
                // A preloaded script is only a type alias.
                if matches!(sym.ty, Ty::Meta(_)) {
                    return;
                }
                self.begin_function("", Ty::Void, true);
                let value = self.value(e, &sym.ty);
                let constant = matches!(sym.ty, Ty::Bool | Ty::Int | Ty::Long | Ty::Float | Ty::String | Ty::Enum(_))
                    && is_constant(e);
                let kw = if constant { "const" } else { "static readonly" };
                let line = format!("{} {kw} {} {} = {value};{trailing}", self.visibility(sym), self.type_name(&sym.ty), escape(&sym.cs));
                self.line(&line);
            }
            MemberKind::Signal(name, _) => {
                let Some(sym) = syms.classes[class].get(name) else { return };
                let params: Vec<String> =
                    sym.params.iter().map(|p| format!("{} {}", self.type_name(&p.ty), escape(&camel(&p.name)))).collect();
                self.line("[Signal]");
                self.line(&format!("public delegate void {}EventHandler({});{trailing}", sym.cs, params.join(", ")));
            }
            MemberKind::Enum(en) => {
                self.begin_function("", Ty::Void, true);
                match &en.name {
                    Some(n) => {
                        let Some(sym) = syms.classes[class].get(n) else { return };
                        self.open(&format!("public enum {}", escape(&sym.cs)));
                        for (name, value, _) in &en.values {
                            let value = value.as_ref().map(|e| format!(" = (int)({})", self.expr(e))).unwrap_or_default();
                            self.line(&format!("{}{value},", enum_value_cs(name)));
                        }
                        self.close();
                    }
                    None => {
                        let mut previous: Option<String> = None;
                        for (name, value, _) in &en.values {
                            let Some(sym) = syms.classes[class].get(name) else { continue };
                            let value = match (value, &previous) {
                                (Some(e), _) => self.value(e, &Ty::Int),
                                (None, Some(p)) => format!("{p} + 1"),
                                (None, None) => "0".into(),
                            };
                            let cs = escape(&sym.cs);
                            self.line(&format!("{} const int {cs} = {value};", self.visibility(sym)));
                            previous = Some(cs);
                        }
                    }
                }
            }
            MemberKind::Func(f) => self.function(m, f, onready, ctor_inits),
            MemberKind::Class(c) => self.class_decl(c.id),
            MemberKind::Unsupported(msg, src) => self.unsupported(m.pos, "GD2CS002", msg, src),
            MemberKind::Comment | MemberKind::Annotation => {}
        }
    }

    fn property(&mut self, v: &VarDecl, sym: &Sym, vis: &str, stat: &str, tn: &str, init: &str) {
        let field = backing(&sym.cs);
        self.open(&format!("{vis} {stat}{tn} {}", escape(&sym.cs)));
        match &v.getter {
            Some(Accessor::Inline(_, body)) => {
                self.begin_function("", sym.ty.clone(), v.is_static);
                self.accessor_of = Some(sym.name.clone());
                self.open("get");
                self.body(body);
                if falls_through(body) {
                    self.line("return default;");
                }
                self.close();
            }
            Some(Accessor::Method(m)) => {
                let (cs, ret) = match self.syms.find(self.class, m) {
                    Some((_, s)) => (escape(&s.cs), s.ty.clone()),
                    None => (m.clone(), Ty::Unknown),
                };
                let call = self.coerce(format!("{cs}()"), &ret, &sym.ty);
                self.line(&format!("get => {call};"));
            }
            None => self.line(&format!("get => {field};")),
        }
        match &v.setter {
            Some(Accessor::Inline(param, body)) => {
                self.begin_function("", Ty::Void, v.is_static);
                self.accessor_of = Some(sym.name.clone());
                self.taken.insert("value".into());
                self.open("set");
                if let Some(p) = param {
                    // GDScript may reassign the parameter; `value` cannot be renamed.
                    let name = self.new_local(&p.name);
                    self.line(&format!("{tn} {name} = value;"));
                }
                self.body(body);
                self.close();
            }
            Some(Accessor::Method(m)) => {
                let (cs, param) = match self.syms.find(self.class, m) {
                    Some((_, s)) => (escape(&s.cs), s.params.first().map(|p| p.ty.clone()).unwrap_or_default()),
                    None => (m.clone(), Ty::Unknown),
                };
                let value = self.coerce("value".into(), &sym.ty, &param);
                self.line(&format!("set => {cs}({value});"));
            }
            None => self.line(&format!("set => {field} = value;")),
        }
        self.accessor_of = None;
        self.close();
        // Below the property, which the comments and attributes above belong to.
        self.line(&format!("private {stat}{tn} {field}{init};"));
    }

    /// The property whose accessor method `func` is, so that it writes the field directly.
    fn accessor_method_of(&self, func: &str) -> Option<String> {
        self.asts[self.class].members.iter().find_map(|m| match &m.kind {
            MemberKind::Var(v)
                if [&v.setter, &v.getter].into_iter().flatten().any(|a| matches!(a, Accessor::Method(n) if n == func)) =>
            {
                Some(v.local.name.clone())
            }
            _ => None,
        })
    }

    fn rpc_attr(&mut self, a: &Annotation) -> String {
        let mut mode = "Authority";
        let mut extra = Vec::new();
        let words = self.annotation_args(a);
        for w in &words {
            match w.as_str() {
                "any_peer" => mode = "AnyPeer",
                "authority" => {}
                "call_local" => extra.push("CallLocal = true".to_string()),
                "call_remote" => {}
                "reliable" => extra.push("TransferMode = MultiplayerPeer.TransferModeEnum.Reliable".into()),
                "unreliable" => extra.push("TransferMode = MultiplayerPeer.TransferModeEnum.Unreliable".into()),
                "unreliable_ordered" => extra.push("TransferMode = MultiplayerPeer.TransferModeEnum.UnreliableOrdered".into()),
                n => extra.push(format!("TransferChannel = {n}")),
            }
        }
        extra.insert(0, format!("MultiplayerApi.RpcMode.{mode}"));
        format!("[Rpc({})]", extra.join(", "))
    }

    fn function(&mut self, m: &Member, f: &'a Func, onready: &[&Member], ctor_inits: &[&VarDecl]) {
        let class = self.class;
        let syms = self.syms;
        let Some(sym) = syms.classes[class].get(&f.name) else { return };
        for a in &m.annotations {
            match a.name.as_str() {
                "rpc" => {
                    let attr = self.rpc_attr(a);
                    self.line(&attr);
                }
                "warning_ignore" => {}
                other => {
                    let msg = format!("unsupported annotation `@{other}`");
                    self.unsupported(a.pos, "GD2CS002", &msg, "");
                }
            }
        }
        let is_init = f.name == "_init";
        let ret = match API.virtual_method(syms.engine_base(class), &f.name).filter(|_| sym.engine_virtual) {
            Some(v) if is_primitive(&v.ty) => Ty::Builtin(v.ty.clone()),
            _ => sym.ty.clone(),
        };
        self.begin_function(&f.name, ret.clone(), f.is_static);
        self.accessor_of = self.accessor_method_of(&f.name);
        let names: Vec<String> = f.params.iter().map(|p| self.new_local(&p.local.name)).collect();
        let types: Vec<Ty> = sym.params.iter().map(|p| p.ty.clone()).collect();
        let mut type_names: Vec<String> = types.iter().map(|t| self.type_name(t)).collect();
        let virt = if sym.engine_virtual { API.virtual_method(syms.engine_base(class), &f.name) } else { None };
        if let Some(v) = virt {
            for (name, p) in type_names.iter_mut().zip(&v.params) {
                if is_primitive(&p.ty) {
                    name.clone_from(&p.ty);
                }
            }
        }
        // C# only accepts constant defaults, and only at the end of the list.
        for (name, p) in type_names.iter_mut().zip(&sym.params) {
            if p.by_ref {
                name.insert_str(0, "ref ");
            }
        }
        let constants: Vec<Option<String>> =
            f.params.iter().zip(&types).map(|(p, t)| p.default.as_ref().filter(|_| !matches!(t, Ty::Packed(_))).and_then(|d| self.constant_default(d, t))).collect();
        // A call by name has to match the argument count exactly, which needs real overloads.
        // Godot also creates scripts through a constructor without parameters.
        let by_name = sym.external || sym.engine_called || sym.signal_handler || f.name == "_init";
        let kept_from = if by_name { f.params.len() } else { constants.iter().rposition(Option::is_none).map(|i| i + 1).unwrap_or(0) };
        let params: Vec<String> = (0..f.params.len())
            .map(|i| {
                let default = constants[i].as_ref().filter(|_| i >= kept_from).map(|d| format!(" = {d}")).unwrap_or_default();
                format!("{} {}{default}", type_names[i], names[i])
            })
            .collect();
        let vis = self.visibility(sym);
        let mut mods = vis.to_string();
        if f.is_static {
            mods.push_str(" static");
        } else if sym.overrides || sym.engine_virtual {
            mods.push_str(" override");
        } else if sym.overridden {
            mods.push_str(" virtual");
        }
        let cs = escape(&sym.cs);
        let engine_called = sym.engine_virtual || sym.signal_handler || sym.engine_called || sym.external;
        if is_init {
            let mut base_args = f.base_args.as_deref();
            // C# calls the base constructor first, wherever `super()` is.
            let mut super_call = None;
            for (i, s) in f.body.iter().enumerate() {
                if let StmtKind::Expr(Expr { kind: ExprKind::Super(n, args), .. }) = &s.kind
                    && (n.is_empty() || n == "_init")
                {
                    base_args = Some(args);
                    super_call = Some(i);
                    break;
                }
            }
            let base = match base_args {
                Some(args) => {
                    let tys: Vec<Ty> = self
                        .syms
                        .script_base(class)
                        .and_then(|b| self.syms.classes[b].get("_init"))
                        .map(|s| s.params.iter().map(|p| p.ty.clone()).collect())
                        .unwrap_or_default();
                    let args: Vec<String> =
                        args.iter().enumerate().map(|(i, a)| self.value(a, tys.get(i).unwrap_or(&Ty::Unknown))).collect();
                    format!(" : base({})", args.join(", "))
                }
                None => String::new(),
            };
            self.open(&format!("public {cs}({}){base}", params.join(", ")));
            // An overload that evaluates a default on the instance cannot do so in `this(..)`.
            let shared = f.params.iter().filter_map(|p| p.default.as_ref()).any(|d| self.needs_instance(d));
            if shared {
                self.line(&format!("Construct({});", names.join(", ")));
                self.close();
                self.open(&format!("private void Construct({})", params.join(", ")));
            }
            assigned_locals(&f.body, &mut self.mutable);
            self.field_inits(ctor_inits);
            let (before, after) = match super_call {
                Some(i) => (&f.body[..i], &f.body[i + 1..]),
                None => (&f.body[..], &f.body[..0]),
            };
            // Constructors cannot be `async`.
            let run = sym.coroutine.then(|| self.temp("Run"));
            if let Some(run) = &run {
                self.open(&format!("async void {run}()"));
            }
            self.stmts(before);
            self.stmts(after);
            if let Some(run) = run {
                self.close();
                self.line(&format!("{run}();"));
            }
            self.close();
            self.overloads(m.pos, f, sym, &cs, "public", "", &constants, kept_from, &types);
            // Godot instantiates scripts without arguments.
            if f.params.iter().any(|p| p.default.is_none()) {
                self.line(&format!("public {cs}() {{ }}"));
            }
        } else {
            let task = if ret == Ty::Void { "Task".to_string() } else { format!("Task<{}>", self.type_name(&ret)) };
            let plain = self.type_name(&ret);
            let split = sym.coroutine && engine_called && sym.awaited;
            let mut mods = mods;
            let (kw, rt, name) = match (sym.coroutine, engine_called && !split) {
                (false, _) => ("", plain.clone(), cs.clone()),
                (true, true) => (" async", "void".to_string(), cs.clone()),
                (true, false) => (" async", task.clone(), if split { format!("{}Async", sym.cs) } else { cs.clone() }),
            };
            if split {
                let args = names.join(", ");
                self.line(&format!("{mods} void {cs}({}) => _ = {name}({args});", params.join(", ")));
                // The task variant is new, so it cannot override the engine method.
                if sym.engine_virtual {
                    mods = mods.replace(" override", if sym.overridden { " virtual" } else { "" });
                }
            }
            if sym.coroutine && engine_called && !split {
                self.ret = Ty::Void;
            }
            self.open(&format!("{mods}{kw} {rt} {name}({})", params.join(", ")));
            assigned_locals(&f.body, &mut self.mutable);
            match f.name.as_str() {
                "_ready" => self.onready(onready),
                "_get" if sym.engine_virtual => self.alias_access("_get", &names[0], ""),
                "_set" if sym.engine_virtual => self.alias_access("_set", &names[0], &names[1]),
                _ => {}
            }
            self.body(&f.body);
            if self.ret != Ty::Void && falls_through(&f.body) {
                self.line("return default;");
            }
            self.close();
            self.overloads(m.pos, f, sym, &name, &mods, &rt, &constants, kept_from, &types);
            if split {
                self.overloads(m.pos, f, sym, &cs, &mods, "void", &constants, kept_from, &types);
            }
        }
        self.accessor_of = None;
    }

    fn constant_default(&mut self, d: &Expr, ty: &Ty) -> Option<String> {
        let enum_member = matches!(&d.res, Res::Cs(c) if matches!(d.ty, Ty::Enum(_)) && !c.is_empty());
        match &d.kind {
            ExprKind::Null if ty.is_object() || *ty == Ty::Variant => Some("default".into()),
            ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) if !ty.is_dynamic() => Some(self.value(d, ty)),
            ExprKind::Str(_) if *ty == Ty::String => Some(self.value(d, ty)),
            ExprKind::Unary(op, x) if op == "-" && matches!(x.kind, ExprKind::Int(_) | ExprKind::Float(_)) && !ty.is_dynamic() => {
                Some(self.value(d, ty))
            }
            _ if enum_member => Some(self.value(d, ty)),
            _ => None,
        }
    }

    /// Forwarding overloads for defaults that C# cannot express in the signature.
    #[allow(clippy::too_many_arguments)]
    fn overloads(&mut self, pos: Pos, f: &Func, sym: &Sym, cs: &str, mods: &str, ret: &str, constants: &[Option<String>], kept_from: usize, types: &[Ty]) {
        let n = f.params.len();
        let has_default = |i: usize| f.params[i].default.is_some();
        // Defaulted parameters C# cannot declare.
        let lost: Vec<usize> = (0..kept_from).filter(|i| has_default(*i)).collect();
        if lost.is_empty() {
            return;
        }
        let required = (0..n).filter(|i| !has_default(*i)).count();
        let first_default = (0..n).find(|i| has_default(*i)).unwrap_or(n);
        let interleaved = (first_default..n).any(|i| !has_default(i));
        let arities: BTreeSet<usize> = if interleaved {
            self.diags.warn(self.path, pos, "GD2CS004", format!("`{}` has a default before a required parameter; signature repaired with overloads", f.name));
            let used = self.arities.get(&(self.class, f.name.clone()));
            used.into_iter().flatten().copied().filter(|a| *a >= required && *a < n).collect()
        } else {
            // Arities the kept C# defaults do not already cover.
            (required..n).filter(|a| *a < kept_from).collect()
        };
        for arity in arities {
            // Fill defaults C# rejects from the left, then trailing ones from the right.
            let trailing_from = (0..n).rposition(|i| !has_default(i)).map(|i| i + 1).unwrap_or(0);
            let mut order: Vec<usize> = (0..trailing_from).filter(|i| has_default(*i)).collect();
            order.extend((trailing_from..n).rev());
            let omitted: HashSet<usize> = order.into_iter().take(n - arity).collect();
            self.begin_function(&f.name, sym.ty.clone(), f.is_static);
            let mut params = Vec::new();
            let mut names = Vec::new();
            let mut defaults = Vec::new();
            for (i, p) in f.params.iter().enumerate() {
                let name = self.new_local(&p.local.name);
                let tn = self.type_name(&types[i]);
                if omitted.contains(&i) {
                    // Evaluated in order, so a default may use earlier parameters.
                    let d = p.default.as_ref().expect("only defaulted parameters are omitted");
                    let value = match &constants[i] {
                        Some(c) => c.clone(),
                        None => self.value(d, &types[i]),
                    };
                    defaults.push(format!("{tn} {name} = {value};"));
                } else {
                    params.push(format!("{}{tn} {name}", if sym.params[i].by_ref { "ref " } else { "" }));
                }
                names.push(if sym.params[i].by_ref { format!("ref {name}") } else { name });
            }
            if f.name == "_init" && f.params.iter().filter_map(|p| p.default.as_ref()).any(|d| self.needs_instance(d)) {
                self.open(&format!("{mods} {cs}({})", params.join(", ")));
                defaults.iter().for_each(|d| self.line(d));
                self.line(&format!("Construct({});", names.join(", ")));
                self.close();
                continue;
            }
            if f.name == "_init" {
                // Defaults cannot use other parameters here, which only a method body could declare.
                let args: Vec<String> = (0..n)
                    .map(|i| match (&f.params[i].default, omitted.contains(&i)) {
                        (Some(d), true) => constants[i].clone().unwrap_or_else(|| self.value(d, &types[i])),
                        _ => names[i].clone(),
                    })
                    .collect();
                self.line(&format!("{mods} {cs}({}) : this({}) {{ }}", params.join(", "), args.join(", ")));
                continue;
            }
            let mods = mods.replace(" override", "").replace(" virtual", "");
            self.open(&format!("{mods} {ret} {cs}({})", params.join(", ")));
            for d in defaults {
                self.line(&d);
            }
            let keyword = if ret == "void" { "" } else { "return " };
            self.line(&format!("{keyword}{cs}({});", names.join(", ")));
            self.close();
        }
    }

    pub fn is_func(&self, class: usize, name: &str) -> bool {
        self.syms.classes[class].get(name).is_some_and(|s| s.kind == SymKind::Func)
    }

    /// C# name of an engine or script class as a static receiver.
    pub fn api_owner(&self, owner: &str) -> String {
        if API.sharp.types.contains_key(owner) { owner.to_string() } else { "GodotObject".into() }
    }
}

/// C# numeric types other than those GDScript values are declared with.
fn is_primitive(cs: &str) -> bool {
    matches!(cs, "float" | "uint" | "ulong" | "byte")
}

pub fn backing(cs: &str) -> String {
    // `color` and `_color` need different fields.
    if cs.starts_with('_') { format!("_{cs}Backing") } else { format!("_{}Backing", camel(cs)) }
}

fn is_constant(e: &Expr) -> bool {
    let mut ok = true;
    naming::visit_expr(e, &mut |e| {
        ok &= matches!(e.kind, ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Unary(..) | ExprKind::Binary(..))
    });
    ok
}

pub fn assigned_locals(b: &Block, out: &mut HashSet<String>) {
    for s in b {
        match &s.kind {
            StmtKind::Assign(Expr { kind: ExprKind::Ident(n), res: Res::Local, .. }, ..) => {
                out.insert(n.clone());
            }
            StmtKind::If(arms, other) => {
                arms.iter().for_each(|a| assigned_locals(&a.1, out));
                other.iter().for_each(|b| assigned_locals(b, out));
            }
            StmtKind::For(_, _, b) | StmtKind::While(_, b) => assigned_locals(b, out),
            StmtKind::Match(_, arms) => arms.iter().for_each(|a| assigned_locals(&a.body, out)),
            _ => {}
        }
    }
}

/// Whether control can reach the end of the block.
pub fn falls_through(b: &Block) -> bool {
    match b.iter().rev().find(|s| !matches!(s.kind, StmtKind::Comment)) {
        None => true,
        Some(s) => match &s.kind {
            StmtKind::Return(_) => false,
            StmtKind::If(arms, Some(other)) => arms.iter().any(|a| falls_through(&a.1)) || falls_through(other),
            _ => true,
        },
    }
}
