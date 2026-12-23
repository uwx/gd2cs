/// Static type of a GDScript value as it will exist in C#.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Ty {
    #[default]
    Unknown,
    Void,
    Null,
    Bool,
    Int,
    Long,
    Float,
    String,
    StringName,
    NodePath,
    Variant,
    /// Engine value type (`Vector2`, `Color`, `Callable`, `Signal`, `Rid`, ...).
    Builtin(String),
    /// `GodotObject` subclass, by C# name.
    Engine(String),
    /// Converted script class.
    Script(usize),
    /// C# enum type name.
    Enum(String),
    /// `Godot.Collections.Array`; element is `Variant` unless declared `Array[T]`.
    Array(Box<Ty>),
    Dict(Box<Ty>, Box<Ty>),
    /// Packed array, by element type; a C# array.
    Packed(Box<Ty>),
    /// A type used as a value (`Vector2.ZERO`, `MyClass.new()`).
    Meta(Box<Ty>),
    // Lowered collections.
    List(Box<Ty>),
    Slice(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Record(usize),
}

impl Ty {
    pub fn untyped_array() -> Ty {
        Ty::Array(Box::new(Ty::Variant))
    }

    pub fn untyped_dict() -> Ty {
        Ty::Dict(Box::new(Ty::Variant), Box::new(Ty::Variant))
    }

    /// The GDScript type of a value read from a packed array with this C# element type.
    pub fn widened(self) -> Ty {
        match self {
            Ty::Builtin(b) if b == "byte" => Ty::Int,
            Ty::Builtin(b) if b == "double" => Ty::Float,
            other => other,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int | Ty::Long | Ty::Float | Ty::Enum(_))
    }

    pub fn is_object(&self) -> bool {
        matches!(self, Ty::Engine(_) | Ty::Script(_))
    }

    /// C# structs, for which `a.b.x = v` through a property needs write back.
    pub fn is_struct(&self) -> bool {
        matches!(self, Ty::Builtin(_))
    }

    pub fn is_dynamic(&self) -> bool {
        matches!(self, Ty::Variant | Ty::Unknown)
    }
}

/// What an expression refers to, decided during analysis.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Res {
    #[default]
    None,
    Local,
    /// Member `name` of the script class.
    Member(usize, String),
    /// Engine or builtin member with a C# name. `params` are C# parameter types.
    Api { cs: String, kind: ApiKind, params: Vec<String>, owner: Option<String> },
    /// Expansion with `{recv}`, `{0}`.. and `{args}` placeholders.
    Template(String),
    /// Verbatim C# (constants, type names).
    Cs(String),
    /// Autoload singleton by node name.
    Autoload(String),
    Unmapped(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ApiKind {
    Method,
    Property,
    Signal,
}
