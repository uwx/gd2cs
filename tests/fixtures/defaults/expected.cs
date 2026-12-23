// 4:1 warning GD2CS004: `f` has a default before a required parameter; signature repaired with overloads
using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public Variant F(Variant a, Variant b, Variant c)
    {
        return Rt.Op(Variant.Operator.Add, Rt.Op(Variant.Operator.Add, a, b), c);
    }
    public Variant F(Variant a, Variant c)
    {
        Variant b = 1;
        return F(a, b, c);
    }

    public override void _Ready()
    {
        GD.Print(Rt.Join(F(1, 2)));
        GD.Print(Rt.Join(F(1, 2, 3)));
    }
}
