using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public override void _Ready()
    {
        Godot.Collections.Dictionary d = new Godot.Collections.Dictionary { { "a", 1 } };
        Godot.Collections.Array arr = new Godot.Collections.Array { 1, 2, 3 };
        for (long i = 10; i > 0; i -= 2)
        {
            GD.Print(Rt.Join(i));
        }
        foreach (Variant item in Rt.Range(0, 10, (long)arr[0]))
        {
            long i2 = (long)item;
            GD.Print(Rt.Join(i2));
        }
        foreach (Variant key in d.Keys)
        {
            GD.Print(Rt.Join(key));
        }
        foreach (string c in Rt.Chars("ab"))
        {
            GD.Print(Rt.Join(c));
        }
        foreach (Variant item2 in arr)
        {
            Variant v = item2;
            v = Rt.Op(Variant.Operator.Add, v, 1);
            GD.Print(Rt.Join(v));
        }
        GD.Print(Rt.Join((long)Mathf.Pow((double)2, (double)8), Mathf.Pow((double)2.0, (double)2)));
        GD.Print(Rt.Join(arr.Contains(1), !d.ContainsKey("a")));
        GD.Print(Rt.Join(Rt.Format("%s and %d", "x", 2)));
        GD.Print(Rt.Join(arr[^1]));
        GD.Print(Rt.Join(((arr.Count > 2) ? "yes" : "no")));
        Callable f = Callable.From(Variant (long x) =>
        {
            return x + 1;
        });
        GD.Print(Rt.Join(f.Call(1)));
        Node2D n = (GetNodeOrNull<Node>("x") as Node2D);
        GD.Print(Rt.Join((n is Sprite2D), !(n is Node), ((1 != 0) && (!(0 != 0))) || false));
        GD.Print(Rt.Join(System.Math.Max(1, System.Math.Max(2, 3)), Mathf.Min(1.5, 2.0), System.Math.Abs(-3), arr.Count, System.Math.Clamp(5, 0, 1), ((long)"4".ToInt()), 2.0, Rt.Str(1, "a")));
    }
}
