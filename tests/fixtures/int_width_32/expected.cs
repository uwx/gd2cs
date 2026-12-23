using Godot;
using System.Threading.Tasks;

public partial class In : Node2D
{
    // flags: --infer-types --int32
    public int Total = 0;
    public Godot.Collections.Array<int> Cells = new Godot.Collections.Array<int> { 1 };

    public override void _Ready()
    {
        int big = 1 << 40;
        Total += GetChildCount();
        ZIndex = Total;
        Vector2I v = new Vector2I(Total, 2) * Total;
        Node child = GetChild<Node>(Total);
        GD.Print(Rt.Join(big, System.Math.Max(Total, 2), Mathf.Max(Total, Mathf.Max(1, 2)), Mathf.Abs(Total), v, child));
    }
}
