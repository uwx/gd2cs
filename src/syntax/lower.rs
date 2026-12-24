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
    let parsed = parse_source(src, &[]);
    let Some(error) = parsed.error else { return parsed };
    // The grammar rejects some valid code.
    let repaired = super::repair::repair(src);
    let retried = parse_source(&repaired.src, &repaired.rows);
    if retried.error.is_none() { retried } else { Parsed { error: Some(error), ..retried } }
}

/// `rows` maps rows of `src` to rows of the original file; empty when they are the same.
fn parse_source(src: &str, rows: &[u32]) -> Parsed {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_gdscript::LANGUAGE.into()).expect("grammar version");
    let tree = parser.parse(src, None).expect("parser has a language");
    let root = tree.root_node();
    if let Some(n) = find_error(root) {
        return Parsed { class: Class::default(), error: Some(pos(n)) };
    }
    let lw = Lower { src, rows };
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
    rows: &'a [u32],
}

/// An operator expression in source order.
enum Token<'t> {
    Operand(Expr),
    Prefix(String, Pos),
    Infix(String),
    If,
    Else,
    Await(Pos),
    /// Attribute, call or subscript applied to what precedes it.
    Tail(Node<'t>),
}

/// Whether the grammar may have applied `n`'s tail to a whole operator expression.
/// It parses `a - b.c.d` as `(a - b.c).d`.
fn is_loose(n: Node) -> bool {
    match n.kind() {
        "binary_operator" | "unary_operator" | "conditional_expression" | "await_expression" => true,
        "attribute" | "subscript" | "call" => named(n).first().is_some_and(|c| is_loose(*c)),
        _ => false,
    }
}

const TERNARY: u8 = 2;
const NOT: u8 = 5;
const SIGN: u8 = 14;
const BIT_NOT: u8 = 15;
const AWAIT: u8 = 18;

/// Godot's operator precedence (`GDScriptParser::Precedence`).
fn precedence(op: &str) -> u8 {
    match op {
        "as" => 1,
        "or" => 3,
        "and" => 4,
        "in" | "not in" => 6,
        "==" | "!=" | "<" | ">" | "<=" | ">=" => 7,
        "|" => 8,
        "^" => 9,
        "&" => 10,
        "<<" | ">>" => 11,
        "+" | "-" => 12,
        "**" => 16,
        "is" | "is not" => 17,
        _ => 13,
    }
}

/// Comment bookkeeping for one statement list.
#[derive(Default)]
struct Pending {
    comments: Vec<String>,
    last_row: Option<usize>,
}

impl Lower<'_> {
    fn pos(&self, n: Node) -> Pos {
        let mut p = pos(n);
        if let Some(row) = self.rows.get(p.line as usize - 1) {
            p.line = row + 1;
        }
        p
    }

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
                "region_start" | "region_end" => {
                    pending.comments.push(format!(" {}", self.text(child).trim_start_matches('#').trim()));
                    continue;
                }
                _ => {}
            }
            let mut member = Member {
                pos: self.pos(child),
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
                pos: self.pos(node),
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
                                (self.field_text(e, "left"), value, self.pos(e))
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
                    pos: self.pos(n),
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
        Annotation { name, args, pos: self.pos(n) }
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
        (Local::new(self.field_text(n, "name"), self.pos(n), annot), value)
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
                    return Param { local: Local::new(self.text(p).to_string(), self.pos(p), None), default: None };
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
                Param { local: Local::new(name, self.pos(p), annot), default }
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
            pos: self.pos(n),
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
            out.push(Stmt { pos: self.pos(n), kind: StmtKind::Comment, comments: pending.comments, trailing: None });
        }
        out
    }

    fn stmt(&self, n: Node) -> Stmt {
        let body = |n: Node| n.child_by_field_name("body").map(|b| self.block(b)).unwrap_or_default();
        let cond = |n: Node, f: &str| match n.child_by_field_name(f) {
            Some(c) => self.expr(c),
            None => Expr::new(self.pos(n), ExprKind::Null),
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
                let var = n.child_by_field_name("left").map(|c| self.pos(c)).unwrap_or_else(|| self.pos(n));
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
        Stmt { pos: self.pos(n), kind, comments: Vec::new(), trailing: None }
    }

    fn list(&self, n: Node) -> Vec<Expr> {
        named(n).into_iter().map(|c| self.expr(c)).collect()
    }

    fn flatten<'t>(&self, n: Node<'t>, out: &mut Vec<Token<'t>>) {
        let kids = named(n);
        match n.kind() {
            "binary_operator" => {
                let mut c = n.walk();
                let op: Vec<&str> = n.children_by_field_name("op", &mut c).map(|o| self.text(o)).collect();
                let op = op.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
                n.child_by_field_name("left").iter().for_each(|l| self.flatten(*l, out));
                out.push(Token::Infix(match op.as_str() {
                    "&&" => "and".into(),
                    "||" => "or".into(),
                    _ => op,
                }));
                n.child_by_field_name("right").iter().for_each(|r| self.flatten(*r, out));
            }
            "unary_operator" => {
                let op = n.child(0).map(|c| self.text(c)).unwrap_or("");
                out.push(Token::Prefix(if op == "!" { "not".into() } else { op.into() }, self.pos(n)));
                kids.iter().for_each(|k| self.flatten(*k, out));
            }
            "conditional_expression" => {
                for (i, k) in kids.iter().enumerate() {
                    match i {
                        1 => out.push(Token::If),
                        2 => out.push(Token::Else),
                        _ => {}
                    }
                    self.flatten(*k, out);
                }
            }
            "await_expression" => {
                out.push(Token::Await(self.pos(n)));
                kids.iter().for_each(|k| self.flatten(*k, out));
            }
            "attribute" if is_loose(n) => {
                self.flatten(kids[0], out);
                out.extend(kids[1..].iter().map(|k| Token::Tail(*k)));
            }
            "subscript" | "call" if is_loose(n) => {
                self.flatten(kids[0], out);
                out.push(Token::Tail(n));
            }
            _ => out.push(Token::Operand(self.expr(n))),
        }
    }

    /// Precedence climbing over `tokens`, which is in reverse source order.
    fn climb(&self, tokens: &mut Vec<Token>, min: u8) -> Expr {
        let mut left = match tokens.pop() {
            Some(Token::Operand(e)) => e,
            Some(Token::Prefix(op, p)) => {
                let bind = match op.as_str() {
                    "not" => NOT,
                    "~" => BIT_NOT,
                    _ => SIGN,
                };
                Expr::new(p, ExprKind::Unary(op, Box::new(self.climb(tokens, bind))))
            }
            Some(Token::Await(p)) => Expr::new(p, ExprKind::Await(Box::new(self.climb(tokens, AWAIT)))),
            _ => Expr::new(Pos::default(), ExprKind::Null),
        };
        loop {
            let p = left.pos;
            left = match tokens.last() {
                Some(Token::Tail(n)) => {
                    let n = *n;
                    tokens.pop();
                    self.tail(left, n)
                }
                Some(Token::Infix(op)) if precedence(op) >= min => {
                    let op = op.clone();
                    tokens.pop();
                    // The right side of these is a type.
                    let bind = if matches!(op.as_str(), "as" | "is" | "is not") { u8::MAX } else { precedence(&op) + 1 };
                    let right = self.climb(tokens, bind);
                    Expr::new(p, ExprKind::Binary(Box::new(left), op, Box::new(right)))
                }
                Some(Token::If) if TERNARY >= min => {
                    tokens.pop();
                    let cond = self.climb(tokens, TERNARY);
                    tokens.pop();
                    let other = self.climb(tokens, TERNARY);
                    Expr::new(p, ExprKind::Cond(Box::new(left), Box::new(cond), Box::new(other)))
                }
                _ => return left,
            };
        }
    }

    /// `n` applied to `base`: a part of an `attribute`, or a whole `call` or `subscript`.
    fn tail(&self, base: Expr, n: Node) -> Expr {
        let p = self.pos(n);
        let name = || named(n).iter().find(|c| c.kind() == "identifier").map(|c| self.text(*c).to_string()).unwrap_or_default();
        let args = n.child_by_field_name("arguments").map(|a| self.list(a)).unwrap_or_default();
        let index = |base: Expr, args: Vec<Expr>| {
            let idx = args.into_iter().next().unwrap_or_else(|| Expr::new(p, ExprKind::Null));
            Expr::new(p, ExprKind::Index(Box::new(base), Box::new(idx)))
        };
        match n.kind() {
            "attribute_call" => {
                if matches!(&base.kind, ExprKind::Ident(s) if s == "super") {
                    return Expr::new(p, ExprKind::Super(name(), args));
                }
                let f = Expr::new(p, ExprKind::Attr(Box::new(base), name()));
                Expr::new(p, ExprKind::Call(Box::new(f), args))
            }
            "attribute_subscript" => index(Expr::new(p, ExprKind::Attr(Box::new(base), name())), args),
            "subscript" => index(base, args),
            "call" => Expr::new(p, ExprKind::Call(Box::new(base), args)),
            _ => Expr::new(p, ExprKind::Attr(Box::new(base), self.text(n).to_string())),
        }
    }

    fn expr(&self, n: Node) -> Expr {
        if is_loose(n) {
            let mut tokens = Vec::new();
            self.flatten(n, &mut tokens);
            tokens.reverse();
            return self.climb(&mut tokens, 0);
        }
        let p = self.pos(n);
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
                        pairs.push((Expr::new(self.pos(c), ExprKind::OpenEnding), Expr::new(self.pos(c), ExprKind::OpenEnding)));
                    } else {
                        pairs.push((self.expr(c), Expr::new(self.pos(c), ExprKind::OpenEnding)));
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
            "attribute" => {
                let kids = named(n);
                let Some((head, parts)) = kids.split_first() else { return Expr::new(p, ExprKind::Null) };
                return parts.iter().fold(self.expr(*head), |base, part| self.tail(base, *part));
            }
            "subscript" => return self.tail(first(), n),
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
