using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public Node First;
    public Node Second;

    public override void _Ready()
    {
        First = GetNode<Node>("A");
        Second = First.GetChild<Node>(0);
    }
}
