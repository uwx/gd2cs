//! Script classes and their members.

use super::api::API;
use super::types::Ty;
use crate::syntax::ast::*;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymKind {
    Var,
    Const,
    Signal,
    Func,
    Enum,
    EnumValue,
    Class,
}

#[derive(Debug, Clone)]
pub struct ParamSym {
    pub name: String,
    pub ty: Ty,
    pub declared: bool,
    /// A packed array the function resizes, which callers see in GDScript.
    pub by_ref: bool,
    /// The function writes into this packed array.
    pub written: bool,
}

#[derive(Debug, Clone)]
pub struct Sym {
    pub name: String,
    /// C# identifier, assigned by `naming`.
    pub cs: String,
    /// The GDScript name, when untyped code uses it but C# cannot declare it.
    pub alias: Option<String>,
    pub kind: SymKind,
    /// Variable/constant type or return type.
    pub ty: Ty,
    /// The type is written in the source and never widened.
    pub declared: bool,
    pub params: Vec<ParamSym>,
    pub is_static: bool,
    pub pos: Pos,
    /// Referenced by a scene, resource or reflective call.
    pub external: bool,
    /// Referenced dynamically; the reference cannot be rewritten.
    pub pinned: bool,
    pub coroutine: bool,
    pub awaited: bool,
    /// Connected to a signal or otherwise invoked by the engine.
    pub engine_called: bool,
    pub signal_handler: bool,
    pub overridden: bool,
    pub overrides: bool,
    pub engine_virtual: bool,
    pub used_outside: bool,
    pub used_by_subclass: bool,
    pub exported: bool,
}

impl Sym {
    pub fn new(name: &str, kind: SymKind, pos: Pos) -> Sym {
        Sym {
            name: name.to_string(),
            cs: name.to_string(),
            alias: None,
            kind,
            ty: Ty::Unknown,
            declared: false,
            params: Vec::new(),
            is_static: false,
            pos,
            external: false,
            pinned: false,
            coroutine: false,
            awaited: false,
            engine_called: false,
            signal_handler: false,
            overridden: false,
            overrides: false,
            engine_virtual: false,
            used_outside: false,
            used_by_subclass: false,
            exported: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct ClassSym {
    pub cs: String,
    pub gd_name: Option<String>,
    pub outer: Option<usize>,
    pub file: usize,
    /// `Ty::Engine` or `Ty::Script`.
    pub base: Ty,
    pub members: Vec<Sym>,
    pub(crate) index: HashMap<String, usize>,
    pub inner: HashMap<String, usize>,
    pub external_name: bool,
}

impl ClassSym {
    pub fn add(&mut self, sym: Sym) {
        self.index.insert(sym.name.clone(), self.members.len());
        self.members.push(sym);
    }

    pub fn get(&self, name: &str) -> Option<&Sym> {
        self.index.get(name).map(|i| &self.members[*i])
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Sym> {
        self.index.get(name).map(|i| &mut self.members[*i])
    }
}

#[derive(Debug, Default)]
pub struct Symbols {
    pub classes: Vec<ClassSym>,
    /// `class_name` declarations.
    pub globals: HashMap<String, usize>,
    /// `res://` path of each file's outer class.
    pub paths: HashMap<String, usize>,
    /// Autoload name -> type of the singleton node.
    pub autoloads: HashMap<String, Ty>,
    /// (script class, node path) -> node type from the scenes using the script.
    pub node_types: HashMap<(usize, String), Ty>,
    /// Scene connections between a script signal and a script method.
    pub connections: Vec<((usize, String), (usize, String))>,
}

impl Symbols {
    /// The engine class a script class ultimately derives from.
    pub fn engine_base(&self, class: usize) -> &str {
        let mut cur = class;
        for _ in 0..=self.classes.len() {
            match &self.classes[cur].base {
                Ty::Script(b) => cur = *b,
                Ty::Engine(e) => return e,
                _ => break,
            }
        }
        "RefCounted"
    }

    pub fn script_base(&self, class: usize) -> Option<usize> {
        match self.classes[class].base {
            Ty::Script(b) => Some(b),
            _ => None,
        }
    }

    pub fn derives(&self, mut class: usize, base: usize) -> bool {
        for _ in 0..=self.classes.len() {
            if class == base {
                return true;
            }
            match self.script_base(class) {
                Some(b) => class = b,
                None => break,
            }
        }
        false
    }

    /// Finds a member in `class` or its script bases.
    pub fn find(&self, class: usize, name: &str) -> Option<(usize, &Sym)> {
        let mut cur = Some(class);
        for _ in 0..=self.classes.len() {
            let c = cur?;
            if let Some(s) = self.classes[c].get(name) {
                return Some((c, s));
            }
            cur = self.script_base(c);
        }
        None
    }

    /// Lexical lookup: own and inherited members, then enclosing classes.
    pub fn lookup(&self, class: usize, name: &str) -> Option<(usize, &Sym)> {
        let mut cur = Some(class);
        while let Some(c) = cur {
            if let Some(f) = self.find(c, name) {
                return Some(f);
            }
            cur = self.classes[c].outer;
        }
        None
    }

    /// Resolves a type name visible from `class`.
    pub fn named_type(&self, class: usize, name: &str) -> Option<Ty> {
        if let Some((head, tail)) = name.split_once('.') {
            return match self.named_type(class, head)? {
                Ty::Script(c) => self.named_type(c, tail),
                Ty::Engine(e) => API.class_enum(&e, tail).map(Ty::Enum),
                _ => None,
            };
        }
        let prim = match name {
            "void" => Some(Ty::Void),
            "Variant" => Some(Ty::Variant),
            "Array" => Some(Ty::untyped_array()),
            "Dictionary" => Some(Ty::untyped_dict()),
            _ => None,
        };
        if prim.is_some() {
            return prim;
        }
        let mut cur = Some(class);
        while let Some(c) = cur {
            if let Some(i) = self.classes[c].inner.get(name) {
                return Some(Ty::Script(*i));
            }
            if let Some((owner, s)) = self.find(c, name) {
                match (s.kind, &s.ty) {
                    (SymKind::Enum, _) => return Some(Ty::Enum(self.enum_name(owner, &s.name))),
                    (SymKind::Const, Ty::Meta(t)) => return Some((**t).clone()),
                    _ => {}
                }
            }
            cur = self.classes[c].outer;
        }
        if let Some(c) = self.globals.get(name) {
            return Some(Ty::Script(*c));
        }
        if let Some(e) = API.class_enum(self.engine_base(class), name) {
            return Some(Ty::Enum(e));
        }
        if API.is_builtin(name) || matches!(name, "int" | "float" | "bool") {
            return Some(API.gd_ty(name));
        }
        if API.sharp.enums.contains_key(name) {
            return Some(Ty::Enum(name.to_string()));
        }
        API.engine_class(name).map(|e| Ty::Engine(e.to_string()))
    }

    /// Script enums are identified as `#class:name` until emission.
    pub fn enum_name(&self, class: usize, name: &str) -> String {
        format!("#{class}:{name}")
    }

    pub fn type_ref(&self, class: usize, t: &TypeRef) -> Ty {
        let TypeRef::Named(name, args) = t else { return Ty::Unknown };
        match (name.as_str(), args.len()) {
            ("Array", 1) => Ty::Array(Box::new(self.type_ref(class, &args[0]))),
            ("Dictionary", 2) => Ty::Dict(Box::new(self.type_ref(class, &args[0])), Box::new(self.type_ref(class, &args[1]))),
            _ => self.named_type(class, name).unwrap_or(Ty::Variant),
        }
    }

    pub fn common_base(&self, a: &Ty, b: &Ty) -> Ty {
        let chain = |t: &Ty| {
            let mut out = vec![t.clone()];
            let mut cur = t.clone();
            for _ in 0..64 {
                cur = match &cur {
                    Ty::Script(c) => self.classes[*c].base.clone(),
                    Ty::Engine(e) => match API.base_of(e) {
                        Some(b) => Ty::Engine(b.to_string()),
                        None => break,
                    },
                    _ => break,
                };
                out.push(cur.clone());
            }
            out
        };
        let other = chain(b);
        chain(a).into_iter().find(|t| other.contains(t)).unwrap_or(Ty::Variant)
    }

    /// Least upper bound in the inference lattice.
    pub fn join(&self, a: &Ty, b: &Ty) -> Ty {
        use Ty::*;
        match (a, b) {
            _ if a == b => a.clone(),
            (Unknown, x) | (x, Unknown) => x.clone(),
            (Null, x) | (x, Null) if x.is_object() || matches!(x, Array(_) | Dict(..) | Packed(_)) => x.clone(),
            (Int, Float) | (Float, Int) | (Long, Float) | (Float, Long) => Float,
            (Int, Long) | (Long, Int) => Long,
            (Int, Enum(_)) | (Enum(_), Int) => Int,
            (x, y) if x.is_object() && y.is_object() => self.common_base(x, y),
            (Array(_), Array(_)) => Ty::untyped_array(),
            (Dict(..), Dict(..)) => Ty::untyped_dict(),
            _ => Variant,
        }
    }
}
