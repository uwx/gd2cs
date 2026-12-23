//! Owned GDScript AST. `ty` and `res` are filled by semantic analysis.

use crate::sema::types::{Res, Ty};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub pos: Pos,
    pub kind: ExprKind,
    pub ty: Ty,
    pub res: Res,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Null,
    Bool(bool),
    Int(String),
    Float(String),
    Str(String),
    StrName(String),
    NodePath(String),
    /// `$a/b` or `%a`; the unique-name `%` is kept in the path.
    GetNode(String),
    Ident(String),
    Array(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    Unary(String, Box<Expr>),
    Binary(Box<Expr>, String, Box<Expr>),
    /// `then if cond else other`
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Attr(Box<Expr>, String),
    Call(Box<Expr>, Vec<Expr>),
    /// `super.name(..)`, `super(..)` (empty name) or `.name(..)`
    Super(String, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Lambda(Box<Func>),
    Await(Box<Expr>),
    /// `var name` inside a match pattern
    Binding(Local),
    /// `..` inside a match pattern
    OpenEnding,
}

impl Expr {
    pub fn new(pos: Pos, kind: ExprKind) -> Self {
        Expr { pos, kind, ty: Ty::Unknown, res: Res::None }
    }
}

/// A declared local, parameter, loop variable or pattern binding.
#[derive(Debug, Clone)]
pub struct Local {
    pub name: String,
    pub pos: Pos,
    /// Type written in the source.
    pub annot: Option<TypeRef>,
    pub ty: Ty,
}

impl Local {
    pub fn new(name: String, pos: Pos, annot: Option<TypeRef>) -> Self {
        Local { name, pos, annot, ty: Ty::Unknown }
    }
}

#[derive(Debug, Clone)]
pub enum TypeRef {
    /// `:=`
    Inferred,
    /// `A.B` or `Array[T]`
    Named(String, Vec<TypeRef>),
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<Expr>,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub local: Local,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    pub pos: Pos,
    pub params: Vec<Param>,
    pub ret: Option<TypeRef>,
    pub body: Block,
    pub is_static: bool,
    /// Arguments of `func _init(..).(args)` style base calls.
    pub base_args: Option<Vec<Expr>>,
}

pub type Block = Vec<Stmt>;

#[derive(Debug, Clone)]
pub struct Stmt {
    pub pos: Pos,
    pub kind: StmtKind,
    /// Own-line comments preceding the statement (without `#`).
    pub comments: Vec<String>,
    pub trailing: Option<String>,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Expr(Expr),
    Var(Local, Option<Expr>, bool),
    Assign(Expr, String, Expr),
    If(Vec<(Expr, Block)>, Option<Block>),
    For(Local, Expr, Block),
    While(Expr, Block),
    Match(Expr, Vec<MatchArm>),
    Return(Option<Expr>),
    Pass,
    Break,
    Continue,
    Breakpoint,
    Comment,
    Unsupported(String, String),
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub patterns: Vec<Expr>,
    pub guard: Option<Expr>,
    pub body: Block,
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub local: Local,
    pub value: Option<Expr>,
    pub is_static: bool,
    pub setter: Option<Accessor>,
    pub getter: Option<Accessor>,
}

#[derive(Debug, Clone)]
pub enum Accessor {
    /// `set(value): body` / `get: body`
    Inline(Option<Local>, Block),
    /// `set = name`
    Method(String),
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: Option<String>,
    pub values: Vec<(String, Option<Expr>, Pos)>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub pos: Pos,
    pub annotations: Vec<Annotation>,
    pub comments: Vec<String>,
    pub trailing: Option<String>,
    pub kind: MemberKind,
}

// One per source member, so boxing the large variants would only add indirection.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum MemberKind {
    Var(VarDecl),
    Const(Local, Expr),
    Signal(String, Vec<Param>),
    Func(Func),
    Enum(EnumDecl),
    Class(Class),
    /// Standalone annotation such as `@export_group`.
    Annotation,
    Comment,
    Unsupported(String, String),
}

#[derive(Debug, Clone, Default)]
pub struct Class {
    /// Index in the flattened class list; a nested `MemberKind::Class` holds only this.
    pub id: usize,
    pub name: Option<String>,
    /// `extends` target: a dotted name or a `res://` path.
    pub extends: Option<String>,
    pub annotations: Vec<Annotation>,
    pub members: Vec<Member>,
    pub pos: Pos,
}
