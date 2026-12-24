using Godot;
using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Text.Json;

/// Reflects over GodotSharp and GodotSharpEditor and writes data/godotsharp.json for gd2cs.
public partial class Main : Node
{
    const BindingFlags Declared = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;

    public override void _Ready()
    {
        var types = new SortedDictionary<string, object>(StringComparer.Ordinal);
        foreach (var t in Exported())
        {
            if (t.IsEnum || t.Name is "PropertyName" or "MethodName" or "SignalName" || typeof(Delegate).IsAssignableFrom(t))
                continue;
            types[TypeName(t)] = Dump(t);
        }
        var enums = new SortedDictionary<string, object>(StringComparer.Ordinal);
        foreach (var t in Exported())
            if (t.IsEnum && !t.IsNested)
                enums[TypeName(t)] = EnumValues(t);
        var path = ProjectSettings.GlobalizePath("res://") + "../../data/godotsharp.json";
        System.IO.File.WriteAllText(path, JsonSerializer.Serialize(new { types, enums }));
        GD.Print($"apidump: {types.Count} types");
        GetTree().Quit();
    }

    static IEnumerable<Type> Exported() =>
        typeof(GodotObject).Assembly.GetExportedTypes().Concat(typeof(EditorPlugin).Assembly.GetExportedTypes());

    static Dictionary<string, long> EnumValues(Type e)
    {
        var values = new Dictionary<string, long>();
        foreach (var f in e.GetFields(BindingFlags.Public | BindingFlags.Static))
        {
            var raw = f.GetRawConstantValue();
            values[f.Name] = raw is ulong u ? unchecked((long)u) : Convert.ToInt64(raw);
        }
        return values;
    }

    static Dictionary<string, string> Names(Type t, string nested)
    {
        var map = new Dictionary<string, string>();
        var n = t.GetNestedType(nested, BindingFlags.Public);
        if (n == null) return map;
        foreach (var f in n.GetFields(BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly))
            map[f.Name] = f.GetValue(null)?.ToString();
        return map;
    }

    static string TypeName(Type t)
    {
        if (t.IsByRef) return TypeName(t.GetElementType());
        if (t.IsArray) return TypeName(t.GetElementType()) + "[]";
        if (t.IsGenericParameter) return t.Name;
        if (t == typeof(void)) return "void";
        if (t == typeof(byte)) return "byte";
        if (t == typeof(sbyte)) return "sbyte";
        if (t == typeof(short)) return "short";
        if (t == typeof(ushort)) return "ushort";
        if (t == typeof(char)) return "char";
        if (t == typeof(int)) return "int";
        if (t == typeof(uint)) return "uint";
        if (t == typeof(long)) return "long";
        if (t == typeof(ulong)) return "ulong";
        if (t == typeof(float)) return "float";
        if (t == typeof(double)) return "double";
        if (t == typeof(bool)) return "bool";
        if (t == typeof(string)) return "string";
        if (t == typeof(object)) return "object";
        var name = t.Name;
        var tick = name.IndexOf('`');
        if (tick >= 0) name = name[..tick];
        if (t.IsNested) name = TypeName(t.DeclaringType) + "." + name;
        else if (t.Namespace != null && t.Namespace != "Godot") name = t.Namespace + "." + name;
        if (t.IsGenericType)
            name += "<" + string.Join(",", t.GetGenericArguments().Select(TypeName)) + ">";
        return name;
    }

    static object Param(ParameterInfo p) => new
    {
        name = p.Name,
        type = (p.IsOut ? "out " : p.ParameterType.IsByRef && !p.IsIn ? "ref " : "") + TypeName(p.ParameterType),
        hasDefault = p.HasDefaultValue || p.IsDefined(typeof(ParamArrayAttribute)),
    };

    static object Member(string kind, string name, string gdName, bool isStatic, bool isVirtual, string type, object[] ps) =>
        new { kind, name, gdName, @static = isStatic, @virtual = isVirtual, type, @params = ps };

    static object Dump(Type t)
    {
        var methods = Names(t, "MethodName");
        var props = Names(t, "PropertyName");
        var signals = Names(t, "SignalName");
        var members = new List<object>();
        foreach (var m in t.GetMethods(Declared))
        {
            if (m.IsSpecialName && !m.Name.StartsWith("op_")) continue;
            var isVirtual = m.IsVirtual && !m.IsFinal;
            if (!(m.IsPublic || (m.IsFamily && isVirtual))) continue;
            members.Add(Member("method", m.Name, methods.GetValueOrDefault(m.Name), m.IsStatic, isVirtual, TypeName(m.ReturnType), m.GetParameters().Select(Param).ToArray()));
        }
        foreach (var p in t.GetProperties(Declared))
        {
            var acc = p.GetMethod ?? p.SetMethod;
            if (acc == null || !acc.IsPublic) continue;
            members.Add(Member("property", p.Name, props.GetValueOrDefault(p.Name), acc.IsStatic, false, TypeName(p.PropertyType), p.GetIndexParameters().Select(Param).ToArray()));
        }
        foreach (var f in t.GetFields(Declared))
        {
            if (!f.IsPublic) continue;
            members.Add(Member(f.IsLiteral ? "constant" : "field", f.Name, null, f.IsStatic, false, TypeName(f.FieldType), Array.Empty<object>()));
        }
        foreach (var e in t.GetEvents(Declared))
        {
            var invoke = e.EventHandlerType.GetMethod("Invoke");
            members.Add(Member("signal", e.Name, signals.GetValueOrDefault(e.Name), e.AddMethod.IsStatic, false, TypeName(e.EventHandlerType), invoke.GetParameters().Select(Param).ToArray()));
        }
        var enums = new SortedDictionary<string, object>(StringComparer.Ordinal);
        foreach (var n in t.GetNestedTypes(BindingFlags.Public))
        {
            if (!n.IsEnum) continue;
            enums[n.Name] = EnumValues(n);
        }
        var cls = t.GetCustomAttributesData().FirstOrDefault(a => a.AttributeType.Name == "GodotClassNameAttribute");
        return new
        {
            editor = t.Assembly == typeof(EditorPlugin).Assembly,
            gdName = cls != null ? (string)cls.ConstructorArguments[0].Value : t.Name,
            @base = t.BaseType == null || t.BaseType == typeof(object) || t.BaseType == typeof(ValueType) ? null : TypeName(t.BaseType),
            isValueType = t.IsValueType,
            members,
            enums,
        };
    }
}
