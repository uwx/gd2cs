using Godot;
using System.Threading.Tasks;

public partial class In : Node2D
{
    public Godot.Collections.Array<Vector2> Cells = new Godot.Collections.Array<Vector2> { Vector2.Zero };
    public Rect2 Area = new Rect2();

    public override void _Ready()
    {
        var tmp = Position;
        tmp.X += (float)1.0;
        Position = tmp;
        GetNode<Node>("Sprite").Set("position", Rt.With(GetNode<Node>("Sprite").Get("position"), "y", 2));
        var tmp2 = Area.Position;
        tmp2.X = (float)3.0;
        Area.Position = tmp2;
        var tmp3 = Cells[0];
        tmp3.X += 1;
        Cells[0] = tmp3;
        Vector2 local = new Vector2();
        local.X = (float)4.0;
        GetParent<Node>().GetParent<Node>().SetName("x");
    }
}
