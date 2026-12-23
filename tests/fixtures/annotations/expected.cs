using Godot;
using System.Threading.Tasks;

[Tool]
[Icon("res://icon.png")]
[GlobalClass]
public partial class Annotated : Node
{
    [ExportGroup("Stats", "stat_")]
    [Export]
    public long StatHp = 3;
    [Export(PropertyHint.Range, "0,10,0.5,or_greater")]
    public double Ranged = 1.0;
    [Export(PropertyHint.Enum, "Fire,Ice")]
    public long Element;
    [Export(PropertyHint.File, "*.json")]
    public string FilePath = "";
    [Export(PropertyHint.Flags, "A,B")]
    public long Bits = 0;
    [Export(PropertyHint.MultilineText, "")]
    public string Text = "";
    public static long Count = 0;
    /// Documented.
    public static readonly PackedScene Scene = GD.Load<PackedScene>("res://main.tscn");

    [Rpc(MultiplayerApi.RpcMode.AnyPeer, CallLocal = true, TransferMode = MultiplayerPeer.TransferModeEnum.Reliable, TransferChannel = 2)]
    public void Ping()
    {
    }

    public static void Bump()
    {
        Count += 1;
    }
}
