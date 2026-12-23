using Godot;
using System.Threading.Tasks;

public partial class In : Node2D
{
    public const int MaxSpeed = 10;
    public enum MoveState
    {
        GoingUp,
        Idle,
    }
    [Signal]
    public delegate void HealthChangedEventHandler(int newValue);
    public int WalkSpeed = 1;
    private int _secretValue = 2;
    private int _sharedValue = 3;
    public int PositionOffset = 4;
    public int Lock = 5;

    public int DoThing(int someArg, int @base)
    {
        int localValue = (((someArg + @base) + WalkSpeed) + _secretValue) + MaxSpeed;
        EmitSignal(In.SignalName.HealthChanged, localValue);
        return Helper();
    }

    private int Helper()
    {
        return Lock;
    }

    public void show()
    {
    }

    private void Overridable()
    {
    }

    public partial class SubClass : Node
    {
        public int XValue = 1;
    }
}
