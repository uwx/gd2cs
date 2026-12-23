using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public Variant F(Variant a, Variant list, Vector2 offset, Variant twice)
    {
        Rt.Call(list, "append", a);
        return new Godot.Collections.Array { list, offset, twice };
    }
    public Variant F(Variant a)
    {
        Variant list = new Godot.Collections.Array();
        Vector2 offset = Vector2.Zero;
        Variant twice = Rt.Op(Variant.Operator.Multiply, a, 2);
        return F(a, list, offset, twice);
    }
    public Variant F(Variant a, Variant list)
    {
        Vector2 offset = Vector2.Zero;
        Variant twice = Rt.Op(Variant.Operator.Multiply, a, 2);
        return F(a, list, offset, twice);
    }
    public Variant F(Variant a, Variant list, Vector2 offset)
    {
        Variant twice = Rt.Op(Variant.Operator.Multiply, a, 2);
        return F(a, list, offset, twice);
    }

    public override void _Ready()
    {
        F(1);
        F(1, new Godot.Collections.Array { 2 });
    }
}
