//! GodotSharp / GDScript API name tables.

use super::types::Ty;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub struct Sharp {
    pub types: HashMap<String, CsType>,
    pub enums: HashMap<String, HashMap<String, i64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsType {
    pub gd_name: String,
    pub base: Option<String>,
    pub is_value_type: bool,
    /// Declared in GodotSharpEditor.
    pub editor: bool,
    pub members: Vec<CsMember>,
    pub enums: HashMap<String, HashMap<String, i64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsMember {
    pub kind: String,
    pub name: String,
    pub gd_name: Option<String>,
    #[serde(rename = "static")]
    pub is_static: bool,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
    #[serde(rename = "type")]
    pub ty: String,
    pub params: Vec<CsParam>,
}

#[derive(Deserialize)]
pub struct CsParam {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Deserialize)]
pub struct Ext {
    pub utility_functions: Vec<ExtFn>,
    pub builtin_classes: Vec<ExtClass>,
    pub classes: Vec<ExtClass>,
    pub global_enums: Vec<ExtEnum>,
    pub singletons: Vec<ExtNamed>,
}

#[derive(Deserialize)]
pub struct ExtNamed {
    pub name: String,
}

#[derive(Deserialize)]
pub struct ExtFn {
    pub name: String,
    #[serde(default)]
    pub return_type: Option<String>,
    #[serde(default)]
    pub return_value: Option<ExtRet>,
    #[serde(default)]
    pub arguments: Vec<ExtRet>,
}

#[derive(Deserialize)]
pub struct ExtRet {
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Deserialize)]
pub struct ExtClass {
    pub name: String,
    #[serde(default)]
    pub inherits: Option<String>,
    #[serde(default)]
    pub methods: Vec<ExtFn>,
    #[serde(default)]
    pub enums: Vec<ExtEnum>,
    #[serde(default)]
    pub members: Vec<ExtMember>,
    #[serde(default)]
    pub constructors: Vec<ExtConstructor>,
}

#[derive(Deserialize)]
pub struct ExtConstructor {
    #[serde(default)]
    pub arguments: Vec<ExtRet>,
}

#[derive(Deserialize)]
pub struct ExtMember {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Deserialize)]
pub struct ExtEnum {
    pub name: String,
    pub values: Vec<ExtValue>,
}

#[derive(Deserialize)]
pub struct ExtValue {
    pub name: String,
    pub value: i64,
}

pub struct Api {
    pub sharp: Sharp,
    pub ext: Ext,
    /// `"Class.method"` or `"@.function"` -> template; `None` means no translation.
    pub overrides: HashMap<String, Option<String>>,
    /// GDScript class name -> C# class name, for `GodotObject` subclasses and singletons.
    gd_classes: HashMap<String, String>,
    ext_builtins: HashMap<String, usize>,
    ext_classes: HashMap<String, usize>,
}

pub static API: LazyLock<Api> = LazyLock::new(Api::load);

pub fn norm(s: &str) -> String {
    s.chars().filter(|c| *c != '_').flat_map(char::to_lowercase).collect()
}

impl Api {
    fn load() -> Api {
        let sharp: Sharp = serde_json::from_str(include_str!("../../data/godotsharp.json")).expect("godotsharp.json");
        let ext: Ext = serde_json::from_str(include_str!("../../data/extension_api.json")).expect("extension_api.json");
        let overrides = serde_json::from_str(include_str!("../../data/overrides.json")).expect("overrides.json");
        let mut gd_classes = HashMap::new();
        for c in &ext.classes {
            // Godot renames `Object` and singleton classes keep their engine name.
            // Singletons exist both as a static class (`Input`) and as `InputInstance`.
            let cs = sharp
                .types
                .iter()
                .filter(|(_, t)| t.gd_name == c.name && !t.is_value_type)
                .map(|(n, _)| n)
                .min_by_key(|n| (**n != c.name, n.len()))
                .cloned();
            if let Some(cs) = cs {
                gd_classes.insert(c.name.clone(), cs);
            }
        }
        let ext_builtins = ext.builtin_classes.iter().enumerate().map(|(i, c)| (c.name.clone(), i)).collect();
        let ext_classes = ext.classes.iter().enumerate().map(|(i, c)| (c.name.clone(), i)).collect();
        Api { sharp, ext, overrides, gd_classes, ext_builtins, ext_classes }
    }

    pub fn engine_class(&self, gd: &str) -> Option<&str> {
        if gd == "Object" {
            return Some("GodotObject");
        }
        self.gd_classes.get(gd).map(String::as_str)
    }

    pub fn is_singleton(&self, name: &str) -> bool {
        self.ext.singletons.iter().any(|s| s.name == name)
    }

    pub fn is_builtin(&self, gd: &str) -> bool {
        self.ext_builtins.contains_key(gd)
    }

    pub fn is_editor_type(&self, cs: &str) -> bool {
        self.sharp.types.get(cs).is_some_and(|t| t.editor)
    }

    pub fn base_of(&self, cs: &str) -> Option<&str> {
        self.sharp.types.get(cs)?.base.as_deref()
    }

    pub fn inherits<'a>(&'a self, mut cs: &'a str, base: &str) -> bool {
        loop {
            if cs == base {
                return true;
            }
            match self.base_of(cs) {
                Some(b) => cs = b,
                None => return false,
            }
        }
    }

    /// Finds a member of `cs` or its bases by its GDScript name.
    pub fn member(&self, cs: &str, gd: &str, kinds: &[&str]) -> Option<(&str, &CsMember)> {
        let want = norm(gd);
        let mut cur = cs;
        loop {
            let (name, t) = self.sharp.types.get_key_value(cur)?;
            let found = t
                .members
                .iter()
                .filter(|m| kinds.contains(&m.kind.as_str()))
                .filter(|m| m.gd_name.as_deref() == Some(gd))
                // Prefer the non-generic overload (`GetNode` over `GetNode<T>`) and arrays over spans.
                .min_by_key(|m| (m.ty == "T", m.params.iter().any(|p| p.ty.contains("Span<"))))
                .or_else(|| {
                    t.members
                        .iter()
                        .filter(|m| kinds.contains(&m.kind.as_str()) && m.gd_name.is_none())
                        .find(|m| norm(&m.name) == want)
                });
            if let Some(m) = found {
                return Some((name, m));
            }
            cur = t.base.as_deref()?;
        }
    }

    /// Whether `cs` or a base class declares a member spelled `name` in C#.
    pub fn declares<'a>(&'a self, mut cs: &'a str, name: &str) -> bool {
        while let Some(t) = self.sharp.types.get(cs) {
            if t.members.iter().any(|m| m.name == name) {
                return true;
            }
            match &t.base {
                Some(b) => cs = b,
                None => break,
            }
        }
        false
    }

    /// Virtual engine method overridden by `gd` in a class deriving from `cs`.
    pub fn virtual_method(&self, cs: &str, gd: &str) -> Option<&CsMember> {
        if !gd.starts_with('_') {
            return None;
        }
        self.member(cs, gd, &["method"]).map(|(_, m)| m).filter(|m| m.is_virtual)
    }

    /// Type for a C# type name as written in the dump.
    pub fn cs_ty(&self, cs: &str) -> Ty {
        match cs {
            "void" => Ty::Void,
            "bool" => Ty::Bool,
            "int" | "uint" | "byte" | "sbyte" | "short" | "ushort" => Ty::Int,
            "long" | "ulong" => Ty::Long,
            "float" | "double" => Ty::Float,
            "string" => Ty::String,
            "StringName" => Ty::StringName,
            "NodePath" => Ty::NodePath,
            "Variant" | "object" => Ty::Variant,
            "Godot.Collections.Array" => Ty::untyped_array(),
            "Godot.Collections.Dictionary" => Ty::untyped_dict(),
            "T" => Ty::Unknown,
            _ => {
                if let Some(e) = cs.strip_suffix("[]") {
                    let elem = match e {
                        "byte" | "double" => Ty::Builtin(e.to_string()),
                        _ => self.cs_ty(e),
                    };
                    return Ty::Packed(Box::new(elem));
                }
                if let Some(e) = cs.strip_prefix("Godot.Collections.Array<").and_then(|s| s.strip_suffix('>')) {
                    return Ty::Array(Box::new(self.cs_ty(e)));
                }
                if let Some(e) = cs.strip_prefix("Godot.Collections.Dictionary<").and_then(|s| s.strip_suffix('>')) {
                    let (k, v) = e.split_once(',').unwrap_or((e, "Variant"));
                    return Ty::Dict(Box::new(self.cs_ty(k)), Box::new(self.cs_ty(v)));
                }
                if let Some(e) = cs.strip_prefix("System.Nullable<").and_then(|s| s.strip_suffix('>')) {
                    return self.cs_ty(e);
                }
                match self.sharp.types.get(cs) {
                    Some(t) if t.is_value_type => Ty::Builtin(cs.to_string()),
                    Some(_) => Ty::Engine(cs.to_string()),
                    None if self.enum_values(cs).is_some() => Ty::Enum(cs.to_string()),
                    None => Ty::Variant,
                }
            }
        }
    }

    pub fn enum_values(&self, cs: &str) -> Option<&HashMap<String, i64>> {
        if let Some(v) = self.sharp.enums.get(cs) {
            return Some(v);
        }
        let (class, name) = cs.rsplit_once('.')?;
        self.sharp.types.get(class)?.enums.get(name)
    }

    /// Type for a GDScript type name from the extension API.
    pub fn gd_ty(&self, gd: &str) -> Ty {
        if let Some(e) = gd.strip_prefix("enum::").or_else(|| gd.strip_prefix("bitfield::")) {
            let cs = match e.split_once('.') {
                Some((class, name)) => {
                    let owner = self.engine_class(class).unwrap_or(class);
                    self.cs_enum(owner, name)
                }
                None => self.sharp.enums.contains_key(e).then(|| e.to_string()),
            };
            return cs.map(Ty::Enum).unwrap_or(Ty::Long);
        }
        if let Some(e) = gd.strip_prefix("typedarray::") {
            return Ty::Array(Box::new(self.gd_ty(e)));
        }
        match gd {
            "int" => Ty::script_int(),
            "float" => Ty::Float,
            "bool" => Ty::Bool,
            "String" => Ty::String,
            "StringName" => Ty::StringName,
            "NodePath" => Ty::NodePath,
            "Variant" => Ty::Variant,
            "Array" => Ty::untyped_array(),
            "Dictionary" => Ty::untyped_dict(),
            "PackedByteArray" => Ty::Packed(Box::new(Ty::Builtin("byte".into()))),
            "PackedInt32Array" => Ty::Packed(Box::new(Ty::Int)),
            "PackedInt64Array" => Ty::Packed(Box::new(Ty::Long)),
            "PackedFloat32Array" => Ty::Packed(Box::new(Ty::Float)),
            "PackedFloat64Array" => Ty::Packed(Box::new(Ty::Builtin("double".into()))),
            "PackedStringArray" => Ty::Packed(Box::new(Ty::String)),
            "PackedVector2Array" => Ty::Packed(Box::new(Ty::Builtin("Vector2".into()))),
            "PackedVector3Array" => Ty::Packed(Box::new(Ty::Builtin("Vector3".into()))),
            "PackedVector4Array" => Ty::Packed(Box::new(Ty::Builtin("Vector4".into()))),
            "PackedColorArray" => Ty::Packed(Box::new(Ty::Builtin("Color".into()))),
            "RID" => Ty::Builtin("Rid".into()),
            "AABB" => Ty::Builtin("Aabb".into()),
            // `Vector2i` is `Vector2I` in C#.
            "Vector2i" | "Vector3i" | "Vector4i" | "Rect2i" => Ty::Builtin(format!("{}I", &gd[..gd.len() - 1])),
            _ if self.is_builtin(gd) => Ty::Builtin(gd.to_string()),
            _ => match self.engine_class(gd) {
                Some(cs) => Ty::Engine(cs.to_string()),
                None => Ty::Variant,
            },
        }
    }

    /// C# name of the enum `gd` declared in C# class `owner`.
    pub fn cs_enum(&self, owner: &str, gd: &str) -> Option<String> {
        let want = norm(gd);
        let t = self.sharp.types.get(owner)?;
        let name = t.enums.keys().find(|n| norm(n) == want).or_else(|| t.enums.keys().find(|n| norm(n) == format!("{want}enum")))?;
        Some(format!("{owner}.{name}"))
    }

    fn enum_member(&self, cs_enum: &str, gd: &str, value: i64) -> Option<String> {
        let values = self.enum_values(cs_enum)?;
        let want = norm(gd);
        let mut names: Vec<&String> = values.iter().filter(|(_, v)| **v == value).map(|(n, _)| n).collect();
        names.sort_by_key(|n| (!want.ends_with(&norm(n)), n.len()));
        names.first().map(|n| format!("{cs_enum}.{n}"))
    }

    /// `ClassName.ENUM_VALUE` or a global enum value, as (C# expression, type).
    pub fn enum_constant(&self, gd_class: Option<&str>, gd: &str) -> Option<(String, Ty)> {
        let (enums, owner): (&[ExtEnum], Option<&str>) = match gd_class {
            None => (&self.ext.global_enums, None),
            Some(c) => {
                let c = self.ext_classes.get(c).map(|i| &self.ext.classes[*i])?;
                if !c.enums.iter().any(|e| e.values.iter().any(|v| v.name == gd)) {
                    return self.enum_constant(Some(c.inherits.as_deref()?), gd);
                }
                (&c.enums, self.engine_class(&c.name))
            }
        };
        let (e, v) = enums.iter().find_map(|e| e.values.iter().find(|v| v.name == gd).map(|v| (e, v)))?;
        let cs = match (owner, e.name.split_once('.')) {
            (Some(o), _) => self.cs_enum(o, &e.name)?,
            (None, Some((class, name))) => self.cs_enum(class, name)?,
            (None, None) => e.name.clone(),
        };
        let member = self.enum_member(&cs, gd, v.value)?;
        Some((member, Ty::Enum(cs)))
    }

    /// Enum declared by an engine class (`Node.ProcessMode`).
    pub fn class_enum(&self, cs_class: &str, gd: &str) -> Option<String> {
        self.cs_enum(cs_class, gd).or_else(|| self.class_enum(self.base_of(cs_class)?, gd))
    }

    pub fn builtin_method_ty(&self, class: &str, method: &str) -> Option<Ty> {
        let c = &self.ext.builtin_classes[*self.ext_builtins.get(class)?];
        let m = c.methods.iter().find(|m| m.name == method)?;
        Some(m.return_type.as_deref().map(|t| self.gd_ty(t)).unwrap_or(Ty::Void))
    }

    /// Parameter types of a builtin method.
    pub fn builtin_params(&self, class: &str, method: &str) -> Vec<Ty> {
        let class = self.ext_builtins.get(class).map(|i| &self.ext.builtin_classes[*i]);
        let method = class.and_then(|c| c.methods.iter().find(|m| m.name == method));
        method.map(|m| m.arguments.iter().map(|a| self.gd_ty(&a.ty)).collect()).unwrap_or_default()
    }

    /// Parameter types of the constructor of `class` that takes `args`.
    pub fn constructor_params(&self, class: &str, args: &[Ty]) -> Option<Vec<Ty>> {
        let c = &self.ext.builtin_classes[*self.ext_builtins.get(class)?];
        let candidates = c.constructors.iter().filter(|k| k.arguments.len() == args.len());
        let typed = candidates.map(|k| k.arguments.iter().map(|a| self.gd_ty(&a.ty)).collect::<Vec<_>>());
        typed.min_by_key(|params| {
            let cost = |(p, a): (&Ty, &Ty)| match (p, a) {
                (p, a) if p == a => 0,
                (_, a) if a.is_dynamic() => 0,
                (p, a) if p.is_numeric() && a.is_numeric() => 1,
                (Ty::String | Ty::StringName, Ty::String | Ty::StringName) => 1,
                (p, a) if p.is_object() && a.is_object() => 1,
                _ => 10,
            };
            params.iter().zip(args).map(cost).sum::<u32>()
        })
    }

    pub fn builtin_member_ty(&self, class: &str, member: &str) -> Option<Ty> {
        let c = &self.ext.builtin_classes[*self.ext_builtins.get(class)?];
        c.members.iter().find(|m| m.name == member).map(|m| self.gd_ty(&m.ty))
    }

    /// Parameter types of a global function.
    pub fn utility_params(&self, name: &str) -> Vec<Ty> {
        let f = self.ext.utility_functions.iter().find(|f| f.name == name);
        f.map(|f| f.arguments.iter().map(|a| self.gd_ty(&a.ty)).collect()).unwrap_or_default()
    }

    /// Return type of a global function. Those of GDScript itself are not in the extension API.
    pub fn utility_ty(&self, name: &str) -> Option<Ty> {
        match name {
            "char" => return Some(Ty::String),
            "ord" => return Some(Ty::script_int()),
            // Unsigned 32-bit.
            "hash" => return Some(Ty::Long),
            "is_instance_of" | "type_exists" => return Some(Ty::Bool),
            "Color8" => return Some(Ty::Builtin("Color".into())),
            "convert" => return Some(Ty::Variant),
            "weakref" => return Some(Ty::Engine("WeakRef".into())),
            "print_debug" | "print_stack" => return Some(Ty::Void),
            "get_stack" => return Some(Ty::untyped_array()),
            _ => {}
        }
        let f = self.ext.utility_functions.iter().find(|f| f.name == name)?;
        Some(f.return_type.as_deref().map(|t| self.gd_ty(t)).unwrap_or(Ty::Void))
    }

    pub fn class_method_ty(&self, gd_class: &str, method: &str) -> Option<Ty> {
        let c = &self.ext.classes[*self.ext_classes.get(gd_class)?];
        match c.methods.iter().find(|m| m.name == method) {
            Some(m) => Some(m.return_value.as_ref().map(|r| self.gd_ty(&r.ty)).unwrap_or(Ty::Void)),
            None => self.class_method_ty(c.inherits.as_deref()?, method),
        }
    }

    pub fn gd_name(&self, cs: &str) -> &str {
        self.sharp.types.get(cs).map(|t| t.gd_name.as_str()).unwrap_or("Object")
    }

    /// `Vector2`/`Color`/... as named in the extension API.
    pub fn gd_builtin_name<'a>(&self, cs: &'a str) -> &'a str {
        match cs {
            "Rid" => "RID",
            "Aabb" => "AABB",
            "Vector2I" => "Vector2i",
            "Vector3I" => "Vector3i",
            "Vector4I" => "Vector4i",
            "Rect2I" => "Rect2i",
            other => other,
        }
    }

    /// Template for a builtin method that has no same-named C# member.
    pub fn over(&self, class: &str, name: &str) -> Option<&Option<String>> {
        self.overrides.get(&format!("{class}.{name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unmapped name would fail the conversion.
    #[test]
    fn every_utility_and_builtin_method_is_mapped() {
        let has = |owners: &[&str], name: &str| {
            owners.iter().any(|o| API.sharp.types.get(*o).is_some_and(|t| t.members.iter().any(|m| norm(&m.name) == norm(name))))
        };
        let mut missing = Vec::new();
        for f in &API.ext.utility_functions {
            if !has(&["GD", "Mathf"], &f.name) && !matches!(API.over("@", &f.name), Some(Some(_))) {
                missing.push(format!("@.{}", f.name));
            }
        }
        for class in &API.ext.builtin_classes {
            let owners: &[&str] = match class.name.as_str() {
                // `StringName` methods are looked up as `String` methods.
                "Nil" | "bool" | "int" | "float" | "StringName" => continue,
                "String" => &["StringExtensions", "string"],
                "Array" => &["Godot.Collections.Array"],
                "Dictionary" => &["Godot.Collections.Dictionary"],
                "RID" => &["Rid"],
                "AABB" => &["Aabb"],
                // C# arrays: only overrides apply.
                n if n.starts_with("Packed") => &[],
                "Vector2i" => &["Vector2I"],
                "Vector3i" => &["Vector3I"],
                "Vector4i" => &["Vector4I"],
                "Rect2i" => &["Rect2I"],
                n => std::slice::from_ref(Box::leak(Box::new(n))),
            };
            for m in &class.methods {
                if !has(owners, &m.name) && !matches!(API.over(&class.name, &m.name), Some(Some(_))) {
                    missing.push(format!("{}.{}", class.name, m.name));
                }
            }
        }
        assert!(missing.is_empty(), "add to data/overrides.json: {missing:?}");
    }
}
