using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    // flags: --infer-types
    public int Hp = 0;
    public Variant NameTag = default(Variant);
    public double Ratio = 0.0;
    public Node Target = null;

    public override void _Ready()
    {
        Hp = 10;
        NameTag = "a";
        Ratio = 0.5;
        Target = GetNode<Node>("A");
        Target = GetNode<Node>("B");
        int total = Add(1, 2);
        Variant mixed = 1;
        mixed = "one";
    }

    public int Add(int a, int b)
    {
        return a + b;
    }
}
