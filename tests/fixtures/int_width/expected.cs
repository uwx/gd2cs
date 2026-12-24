using Godot;
using System.Threading.Tasks;

public partial class In : Node2D
{
    // options: infer_types
    public long Total = 0;
    public Godot.Collections.Array<long> Cells = new Godot.Collections.Array<long> { 1 };

    public override void _Ready()
    {
        long big = ((long)1) << 40;
        Total += GetChildCount();
        ZIndex = (int)Total;
        Vector2I v = new Vector2I((int)Total, 2) * ((int)Total);
        Node child = GetChild<Node>((int)Total);
        GD.Print(Rt.Join(big, System.Math.Max(Total, 2), System.Math.Max(Total, System.Math.Max(1, 2)), System.Math.Abs(Total), v, child));
    }
}
