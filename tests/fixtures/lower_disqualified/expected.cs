// 4:1 warning GD2CS005: `exported` stays a Godot collection: it is exported or referenced by a scene, resource or string
// 5:1 warning GD2CS005: `printed` stays a Godot collection: it reaches an engine API, builtin function or dynamic call
// 6:1 warning GD2CS005: `sorted_custom` stays a Godot collection: it calls `sort_custom`
// 7:1 warning GD2CS005: `deep` stays a Godot collection: it is deep duplicated
// 8:1 warning GD2CS005: `compared` stays a Godot collection: it is an operand of `==`
// 9:1 warning GD2CS005: `engine` stays a Godot collection: it reaches an engine API, builtin function or dynamic call
// 10:1 warning GD2CS005: `mixed` stays a Godot collection: it has mixed element types
// 11:1 warning GD2CS005: `iterated_and_erased` stays a Godot collection: it is iterated and erased from, so insertion order matters
// 12:1 warning GD2CS005: `nested` stays a Godot collection: it holds other collections
using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    // flags: --lower
    [Export]
    public Godot.Collections.Array Exported = new Godot.Collections.Array { 1 };
    public Godot.Collections.Array Printed = new Godot.Collections.Array { 1 };
    public Godot.Collections.Array SortedCustom = new Godot.Collections.Array { 2 };
    public Godot.Collections.Array Deep = new Godot.Collections.Array { 3 };
    public Godot.Collections.Array Compared = new Godot.Collections.Array { 4 };
    public Godot.Collections.Array Engine = new Godot.Collections.Array { 5 };
    public Godot.Collections.Array Mixed = new Godot.Collections.Array { 1, "a" };
    public Godot.Collections.Dictionary IteratedAndErased = new Godot.Collections.Dictionary();
    public Godot.Collections.Array Nested = new Godot.Collections.Array { new Godot.Collections.Array { 1 } };

    public override void _Ready()
    {
        GD.Print(Rt.Join(Printed));
        Rt.SortCustom(SortedCustom, Callable.From(Variant (Variant a, Variant b) =>
        {
            return (bool)Rt.Op(Variant.Operator.Less, a, b);
        }));
        Godot.Collections.Array d = Deep.Duplicate(true);
        bool same = Rt.Eq(Compared, new Godot.Collections.Array { 4 });
        SetMeta("x", Engine);
        Mixed.Add(2);
        IteratedAndErased["a"] = 1;
        IteratedAndErased.Remove("a");
        foreach (Variant k in IteratedAndErased.Keys)
        {
        }
    }
}
