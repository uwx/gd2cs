using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public override void _Ready()
    {
        long i = 1;
        double f = 1.0;
        string s = "a";
        Godot.Collections.Array a = new Godot.Collections.Array { 1 };
        Node n = null;
        Variant v = Vector2.One;
        if (((((((i != 0) && (f != 0)) && (!string.IsNullOrEmpty(s))) && (a is { Count: > 0 })) && (n != null)) && Rt.Truthy(v)) && (!(GetParent<Node>() != null)))
        {
        }
        while (i != 0)
        {
            i -= 1;
        }
    }
}
