//! tree-sitter CST -> owned AST.

use super::ast::*;
use super::strings::decode;
use tree_sitter::{Node, Parser};

pub struct Parsed {
    pub class: Class,
    /// Position of the first ERROR or MISSING node.
    pub error: Option<Pos>,
}

pub fn parse(src: &str) -> Parsed {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_gdscript::LANGUAGE.into()).expect("grammar version");
    let tree = parser.parse(src, None).expect("parser has a language");
    let root = tree.root_node();
    if let Some(n) = find_error(root) {
        return Parsed { class: Class::default(), error: Some(pos(n)) };
    }
    let lw = Lower { src };
    let mut class = Class { pos: pos(root), ..Class::default() };
    lw.members(root, &mut class, true);
    Parsed { class, error: None }
}

fn find_error(n: Node) -> Option<Node> {
    if n.is_error() || n.is_missing() {
        return Some(n);
    }
    if !n.has_error() {
        return None;
    }
    let mut c = n.walk();
    n.children(&mut c).find_map(find_error).or(Some(n))
}

fn pos(n: Node) -> Pos {
    let p = n.start_position();
    Pos { line: p.row as u32 + 1, col: p.column as u32 + 1 }
}

fn named(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|c| c.kind() != "comment" && c.kind() != "line_continuation").collect()
}

struct Lower<'a> {
    src: &'a str,
}

/// Comment bookkeeping for one statement list.
#[derive(Default)]
struct Pending {
    comments: Vec<String>,
    last_row: Option<usize>,
}

impl Lower<'_> {
    fn text(&self, n: Node) -> &str {
        &self.src[n.byte_range()]
    }

    fn field_text(&self, n: Node, field: &str) -> String {
        n.child_by_field_name(field).map(|c| self.text(c).to_string()).unwrap_or_default()
    }

    fn comment_text(&self, n: Node) -> String {
        self.text(n).strip_prefix('#').unwrap_or("").trim_end().to_string()
    }

    /// Comments nested at the tail of `n` (the grammar gives trailing comments to the inner body).
    fn members(&self, node: Node, class: &mut Class, top: bool) {
        let mut anns: Vec<Annotation> = Vec::new();
        let mut pending = Pending::default();
        let mut cur = node.walk();
        for child in node.named_children(&mut cur) {
            match child.kind() {
                "comment" => {
                    let text = self.comment_text(child);
                    if pending.last_row == Some(child.start_position().row) && let Some(m) = class.members.last_mut() {
                        m.trailing = Some(text);
                    } else {
                        pending.comments.push(text);
                    }
                    continue;
                }
                "line_continuation" | "name" => continue,
                _ => {}
            }
            pending.last_row = Some(child.end_position().row);
            match child.kind() {
                "annotation" | "annotations" => {
                    let list = if child.kind() == "annotation" { vec![child] } else { named(child) };
                    for a in list {
                        let ann = self.annotation(a);
                        if matches!(ann.name.as_str(), "tool" | "icon" | "static_unload") && top {
                            class.annotations.push(ann);
                        } else if matches!(ann.name.as_str(), "export_group" | "export_subgroup" | "export_category") {
                            class.members.push(Member {
                                pos: ann.pos,
                                annotations: vec![ann],
                                comments: std::mem::take(&mut pending.comments),
                                trailing: None,
                                kind: MemberKind::Annotation,
                            });
                        } else {
                            anns.push(ann);
                        }
                    }
                    continue;
                }
                "extends_statement" => {
                    class.extends = Some(self.extends(child));
                    continue;
                }
                "class_name_statement" => {
                    class.name = Some(self.field_text(child, "name"));
                    if let Some(e) = child.child_by_field_name("extends") {
                        class.extends = Some(self.extends(e));
                    }
                    for a in named(child) {
                        if a.kind() == "annotations" {
                            class.annotations.extend(named(a).into_iter().map(|a| self.annotation(a)));
                        }
                    }
                    class.annotations.append(&mut anns);
                    continue;
                }
                "pass_statement" => continue,
                _ => {}
            }
            let mut member = Member {
                pos: pos(child),
                annotations: std::mem::take(&mut anns),
                comments: std::mem::take(&mut pending.comments),
                trailing: None,
                kind: MemberKind::Comment,
            };
            for c in named(child) {
                if c.kind() == "annotations" {
                    member.annotations.extend(named(c).into_iter().map(|a| self.annotation(a)));
                }
            }
            member.kind = self.member_kind(child);
            class.members.push(member);
        }
        if !pending.comments.is_empty() {
            class.members.push(Member {
                pos: pos(node),
                annotations: Vec::new(),
                comments: pending.comments,
                trailing: None,
                kind: MemberKind::Comment,
            });
        }
    }

    fn unsupported(&self, n: Node) -> (String, String) {
        (format!("unsupported construct `{}`", n.kind()), self.text(n).to_string())
    }

    fn extends(&self, n: Node) -> String {
        let t = named(n);
        match t.first() {
            Some(s) if s.kind() == "string" => decode(self.text(*s)),
            Some(s) => self.text(*s).to_string(),
            None => String::new(),
        }
    }

    fn member_kind(&self, n: Node) -> MemberKind {
        match n.kind() {
            "variable_statement" => MemberKind::Var(self.var_decl(n)),
            "const_statement" => {
                let (local, value) = self.local_decl(n);
                match value {
                    Some(v) => MemberKind::Const(local, v),
                    None => {
                        let (m, s) = self.unsupported(n);
                        MemberKind::Unsupported(m, s)
                    }
                }
            }
            "signal_statement" => {
                let params = n.child_by_field_name("parameters").map(|p| self.params(p)).unwrap_or_default();
                MemberKind::Signal(self.field_text(n, "name"), params)
            }
            "function_definition" => MemberKind::Func(self.func(n, self.field_text(n, "name"))),
            "constructor_definition" => MemberKind::Func(self.func(n, "_init".to_string())),
            "enum_definition" => {
                let name = n.child_by_field_name("name").map(|c| self.text(c).to_string());
                let values = n
                    .child_by_field_name("body")
                    .map(|b| {
                        named(b)
                            .into_iter()
                            .map(|e| {
                                let value = e.child_by_field_name("right").map(|v| self.expr(v));
                                (self.field_text(e, "left"), value, pos(e))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                MemberKind::Enum(EnumDecl { name, values })
            }
            "class_definition" => {
                let mut class = Class {
                    name: Some(self.field_text(n, "name")),
                    extends: n.child_by_field_name("extends").map(|e| self.extends(e)),
                    pos: pos(n),
                    ..Class::default()
                };
                if let Some(b) = n.child_by_field_name("body") {
                    self.members(b, &mut class, false);
                }
                MemberKind::Class(class)
            }
            _ => {
                let (m, s) = self.unsupported(n);
                MemberKind::Unsupported(m, s)
            }
        }
    }

    fn annotation(&self, n: Node) -> Annotation {
        let name = named(n).iter().find(|c| c.kind() == "identifier").map(|c| self.text(*c).to_string()).unwrap_or_default();
        let args = n.child_by_field_name("arguments").map(|a| self.list(a)).unwrap_or_default();
        Annotation { name, args, pos: pos(n) }
    }

    fn type_ref(&self, n: Node) -> TypeRef {
        if n.kind() == "inferred_type" {
            return TypeRef::Inferred;
        }
        let text: String = self.text(n).chars().filter(|c| !c.is_whitespace()).collect();
        parse_type(&text)
    }

    /// Name, annotation and initializer of a `var`/`const` node.
    fn local_decl(&self, n: Node) -> (Local, Option<Expr>) {
        let annot = n.child_by_field_name("type").map(|t| self.type_ref(t));
        let value = n.child_by_field_name("value").map(|v| self.expr(v));
        (Local::new(self.field_text(n, "name"), pos(n), annot), value)
    }

    fn var_decl(&self, n: Node) -> VarDecl {
        let (local, value) = self.local_decl(n);
        let mut decl = VarDecl {
            local,
            value,
            is_static: n.child_by_field_name("static").is_some(),
            setter: None,
            getter: None,
        };
        if let Some(sg) = n.child_by_field_name("setget") {
            for c in named(sg) {
                match c.kind() {
                    "set_body" => {
                        let param = named(c)
                            .iter()
                            .find(|p| p.kind() == "parameters")
                            .and_then(|p| self.params(*p).into_iter().next())
                            .map(|p| p.local);
                        let body = c.child_by_field_name("body").map(|b| self.block(b)).unwrap_or_default();
                        decl.setter = Some(Accessor::Inline(param, body));
                    }
                    "get_body" => {
                        let body = c.child_by_field_name("body").map(|b| self.block(b)).unwrap_or_default();
                        decl.getter = Some(Accessor::Inline(None, body));
                    }
                    "setter" => decl.setter = Some(Accessor::Method(self.text(c).to_string())),
                    "getter" => decl.getter = Some(Accessor::Method(self.text(c).to_string())),
                    _ => {}
                }
            }
        }
        decl
    }

    fn params(&self, n: Node) -> Vec<Param> {
        named(n)
            .into_iter()
            .map(|p| {
                if p.kind() == "identifier" {
                    return Param { local: Local::new(self.text(p).to_string(), pos(p), None), default: None };
                }
                let kids = named(p);
                let name = kids.iter().find(|c| c.kind() == "identifier").map(|c| self.text(*c)).unwrap_or("");
                let mut annot = p.child_by_field_name("type").map(|t| self.type_ref(t));
                let default = p.child_by_field_name("value").map(|v| self.expr(v));
                let mut name = name.to_string();
                if p.kind() == "variadic_parameter" {
                    name = self.text(p).trim_start_matches('.').split(':').next().unwrap_or("").trim().to_string();
                    annot = Some(TypeRef::Named("Array".into(), Vec::new()));
                }
                Param { local: Local::new(name, pos(p), annot), default }
            })
            .collect()
    }

    fn func(&self, n: Node, name: String) -> Func {
        let mut is_static = false;
        let mut c = n.walk();
        for ch in n.children(&mut c) {
            is_static |= ch.kind() == "static_keyword";
        }
        Func {
            name,
            pos: pos(n),
            params: n.child_by_field_name("parameters").map(|p| self.params(p)).unwrap_or_default(),
            ret: n.child_by_field_name("return_type").map(|t| self.type_ref(t)),
            body: n.child_by_field_name("body").map(|b| self.block(b)).unwrap_or_default(),
            is_static,
            base_args: n.child_by_field_name("arguments").map(|a| self.list(a)),
        }
    }

    fn block(&self, n: Node) -> Block {
        let mut out: Block = Vec::new();
        let mut pending = Pending::default();
        let mut cur = n.walk();
        // A comment on the header line (`if x: # why`) precedes the first statement.
        for child in n.named_children(&mut cur) {
            match child.kind() {
                "comment" => {
                    let text = self.comment_text(child);
                    if pending.last_row == Some(child.start_position().row) && let Some(s) = out.last_mut() {
                        s.trailing = Some(text);
                    } else {
                        pending.comments.push(text);
                    }
                }
                "line_continuation" => {}
                _ => {
                    pending.last_row = Some(child.end_position().row);
                    let mut stmt = self.stmt(child);
                    stmt.comments = std::mem::take(&mut pending.comments);
                    out.push(stmt);
                }
            }
        }
        if !pending.comments.is_empty() {
            out.push(Stmt { pos: pos(n), kind: StmtKind::Comment, comments: pending.comments, trailing: None });
        }
        out
    }

    fn stmt(&self, n: Node) -> Stmt {
        let body = |n: Node| n.child_by_field_name("body").map(|b| self.block(b)).unwrap_or_default();
        let cond = |n: Node, f: &str| match n.child_by_field_name(f) {
            Some(c) => self.expr(c),
            None => Expr::new(pos(n), ExprKind::Null),
        };
        let kind = match n.kind() {
            "expression_statement" => match named(n).first() {
                Some(e) if e.kind() == "assignment" => StmtKind::Assign(cond(*e, "left"), "=".into(), cond(*e, "right")),
                Some(e) if e.kind() == "augmented_assignment" => {
                    StmtKind::Assign(cond(*e, "left"), self.field_text(*e, "op"), cond(*e, "right"))
                }
                Some(e) => StmtKind::Expr(self.expr(*e)),
                None => StmtKind::Pass,
            },
            "variable_statement" => {
                let (local, value) = self.local_decl(n);
                StmtKind::Var(local, value, false)
            }
            "const_statement" => {
                let (local, value) = self.local_decl(n);
                StmtKind::Var(local, value, true)
            }
            "return_statement" => StmtKind::Return(named(n).first().map(|e| self.expr(*e))),
            "pass_statement" => StmtKind::Pass,
            "break_statement" => StmtKind::Break,
            "continue_statement" => StmtKind::Continue,
            "breakpoint_statement" => StmtKind::Breakpoint,
            "region_start" | "region_end" | "annotation" | "annotations" => StmtKind::Comment,
            "if_statement" => {
                let mut arms = vec![(cond(n, "condition"), body(n))];
                let mut other = None;
                let mut c = n.walk();
                for alt in n.children_by_field_name("alternative", &mut c) {
                    if alt.kind() == "elif_clause" {
                        arms.push((cond(alt, "condition"), body(alt)));
                    } else {
                        other = Some(body(alt));
                    }
                }
                StmtKind::If(arms, other)
            }
            "for_statement" => {
                let annot = n.child_by_field_name("type").map(|t| self.type_ref(t));
                let var = n.child_by_field_name("left").map(pos).unwrap_or_else(|| pos(n));
                StmtKind::For(Local::new(self.field_text(n, "left"), var, annot), cond(n, "right"), body(n))
            }
            "while_statement" => StmtKind::While(cond(n, "condition"), body(n)),
            "match_statement" => {
                let arms = n
                    .child_by_field_name("body")
                    .map(|b| {
                        named(b)
                            .into_iter()
                            .filter(|s| s.kind() == "pattern_section")
                            .map(|s| {
                                let mut patterns = Vec::new();
                                let mut guard = None;
                                for p in named(s) {
                                    match p.kind() {
                                        "body" => {}
                                        "pattern_guard" => guard = named(p).first().map(|g| self.expr(*g)),
                                        _ => patterns.push(self.expr(p)),
                                    }
                                }
                                MatchArm { patterns, guard, body: body(s) }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                StmtKind::Match(cond(n, "value"), arms)
            }
            _ => {
                let (m, s) = self.unsupported(n);
                StmtKind::Unsupported(m, s)
            }
        };
        Stmt { pos: pos(n), kind, comments: Vec::new(), trailing: None }
    }

    fn list(&self, n: Node) -> Vec<Expr> {
        named(n).into_iter().map(|c| self.expr(c)).collect()
    }

    fn expr(&self, n: Node) -> Expr {
        let p = pos(n);
        let field = |f: &str| match n.child_by_field_name(f) {
            Some(c) => Box::new(self.expr(c)),
            None => Box::new(Expr::new(p, ExprKind::Null)),
        };
        let first = || match named(n).first() {
            Some(c) => self.expr(*c),
            None => Expr::new(p, ExprKind::Null),
        };
        let kind = match n.kind() {
            "null" => ExprKind::Null,
            "true" => ExprKind::Bool(true),
            "false" => ExprKind::Bool(false),
            "integer" => ExprKind::Int(self.text(n).to_string()),
            "float" => ExprKind::Float(self.text(n).to_string()),
            "string" => ExprKind::Str(decode(self.text(n))),
            "string_name" => ExprKind::StrName(decode(self.text(n))),
            "node_path" => ExprKind::NodePath(decode(self.text(n))),
            "get_node" => {
                let t = self.text(n);
                let (prefix, rest) = t.split_at(1);
                let rest = if rest.starts_with(['"', '\'']) { decode(rest) } else { rest.to_string() };
                ExprKind::GetNode(if prefix == "%" { format!("%{rest}") } else { rest })
            }
            "identifier" | "name" => ExprKind::Ident(self.text(n).to_string()),
            "array" => ExprKind::Array(self.list(n)),
            "dictionary" => {
                let mut pairs = Vec::new();
                for c in named(n) {
                    if c.kind() == "pair" {
                        let (Some(l), Some(v)) = (c.child_by_field_name("left"), c.child_by_field_name("value")) else {
                            continue;
                        };
                        let mut key = self.expr(l);
                        // Lua style `{ name = value }` has a string key.
                        let mut cc = c.walk();
                        if c.children(&mut cc).any(|t| t.kind() == "=")
                            && let ExprKind::Ident(s) = key.kind
                        {
                            key.kind = ExprKind::Str(s);
                        }
                        pairs.push((key, self.expr(v)));
                    } else if c.kind() == "pattern_open_ending" {
                        pairs.push((Expr::new(pos(c), ExprKind::OpenEnding), Expr::new(pos(c), ExprKind::OpenEnding)));
                    } else {
                        pairs.push((self.expr(c), Expr::new(pos(c), ExprKind::OpenEnding)));
                    }
                }
                ExprKind::Dict(pairs)
            }
            "pattern_open_ending" => ExprKind::OpenEnding,
            "pattern_binding" => {
                let name = named(n).first().map(|c| self.text(*c).to_string()).unwrap_or_default();
                ExprKind::Binding(Local::new(name, p, None))
            }
            "parenthesized_expression" => return first(),
            "unary_operator" => {
                let op = n.child(0).map(|c| self.text(c)).unwrap_or("");
                let op = if op == "!" { "not" } else { op };
                ExprKind::Unary(op.to_string(), Box::new(first()))
            }
            "binary_operator" => {
                let mut c = n.walk();
                let op: Vec<&str> = n.children_by_field_name("op", &mut c).map(|o| self.text(o)).collect();
                let op = match op.join(" ").split_whitespace().collect::<Vec<_>>().join(" ").as_str() {
                    "&&" => "and".to_string(),
                    "||" => "or".to_string(),
                    o => o.to_string(),
                };
                ExprKind::Binary(field("left"), op, field("right"))
            }
            "conditional_expression" => {
                let k = named(n);
                if k.len() == 3 {
                    ExprKind::Cond(Box::new(self.expr(k[0])), Box::new(self.expr(k[1])), Box::new(self.expr(k[2])))
                } else {
                    ExprKind::Null
                }
            }
            "await_expression" => ExprKind::Await(Box::new(first())),
            "attribute" => {
                let kids = named(n);
                let mut iter = kids.into_iter();
                let Some(head) = iter.next() else { return Expr::new(p, ExprKind::Null) };
                let mut acc = self.expr(head);
                for part in iter {
                    let pp = pos(part);
                    let name_of = |part: Node| {
                        named(part).iter().find(|c| c.kind() == "identifier").map(|c| self.text(*c).to_string()).unwrap_or_default()
                    };
                    let args = part.child_by_field_name("arguments");
                    acc = match part.kind() {
                        "attribute_call" => {
                            let name = name_of(part);
                            let args = args.map(|a| self.list(a)).unwrap_or_default();
                            if matches!(&acc.kind, ExprKind::Ident(s) if s == "super") {
                                Expr::new(pp, ExprKind::Super(name, args))
                            } else {
                                let f = Expr::new(pp, ExprKind::Attr(Box::new(acc), name));
                                Expr::new(pp, ExprKind::Call(Box::new(f), args))
                            }
                        }
                        "attribute_subscript" => {
                            let f = Expr::new(pp, ExprKind::Attr(Box::new(acc), name_of(part)));
                            let idx = args.and_then(|a| self.list(a).into_iter().next());
                            let idx = idx.unwrap_or_else(|| Expr::new(pp, ExprKind::Null));
                            Expr::new(pp, ExprKind::Index(Box::new(f), Box::new(idx)))
                        }
                        _ => Expr::new(pp, ExprKind::Attr(Box::new(acc), self.text(part).to_string())),
                    };
                }
                return acc;
            }
            "subscript" => {
                let base = first();
                let idx = n.child_by_field_name("arguments").and_then(|a| self.list(a).into_iter().next());
                ExprKind::Index(Box::new(base), Box::new(idx.unwrap_or_else(|| Expr::new(p, ExprKind::Null))))
            }
            "call" => {
                let f = first();
                let args = n.child_by_field_name("arguments").map(|a| self.list(a)).unwrap_or_default();
                // `get_node("path")` is `$path`, which is typed from the scenes.
                if matches!(&f.kind, ExprKind::Ident(s) if s == "get_node")
                    && let [Expr { kind: ExprKind::Str(path) | ExprKind::NodePath(path), .. }] = args.as_slice()
                {
                    ExprKind::GetNode(path.clone())
                } else if matches!(&f.kind, ExprKind::Ident(s) if s == "super") {
                    ExprKind::Super(String::new(), args)
                } else {
                    ExprKind::Call(Box::new(f), args)
                }
            }
            "base_call" => {
                let name = named(n).iter().find(|c| c.kind() == "identifier").map(|c| self.text(*c).to_string()).unwrap_or_default();
                let args = n.child_by_field_name("arguments").map(|a| self.list(a)).unwrap_or_default();
                ExprKind::Super(name, args)
            }
            "lambda" => {
                let name = self.field_text(n, "name");
                ExprKind::Lambda(Box::new(self.func(n, name)))
            }
            other => {
                // The grammar only yields this for constructs it gained after 6.1.0.
                ExprKind::Ident(format!("__unsupported_{other}"))
            }
        };
        Expr::new(p, kind)
    }
}

fn parse_type(text: &str) -> TypeRef {
    match text.find('[') {
        Some(i) => {
            let inner = &text[i + 1..text.len() - 1];
            let mut depth = 0;
            let mut parts = Vec::new();
            let mut start = 0;
            for (j, c) in inner.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    ',' if depth == 0 => {
                        parts.push(parse_type(&inner[start..j]));
                        start = j + 1;
                    }
                    _ => {}
                }
            }
            parts.push(parse_type(&inner[start..]));
            TypeRef::Named(text[..i].to_string(), parts)
        }
        None => TypeRef::Named(text.to_string(), Vec::new()),
    }
}
