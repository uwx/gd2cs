using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    [Signal]
    public delegate void DoneEventHandler();

    public override void _Ready() => _ = _ReadyAsync();
    public async Task _ReadyAsync()
    {
        await ToSignal(GetTree(), SceneTree.SignalName.ProcessFrame);
        Variant x = await Later(1);
        GD.Print(Rt.Join(x));
    }

    public async Task<long> Later(long v)
    {
        await ToSignal(this, In.SignalName.Done);
        return v;
    }

    public async Task Chain()
    {
        await _ReadyAsync();
    }
}
