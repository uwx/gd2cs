using Godot;
using System.Threading.Tasks;

public partial class In : Node2D
{
    public const long MaxSpeed = 10;
    public enum MoveState
    {
        GoingUp,
        Idle,
    }
    [Signal]
    public delegate void HealthChangedEventHandler(long newValue);
    public long WalkSpeed = 1;
    private long _secretValue = 2;
    private long _sharedValue = 3;
    public long PositionOffset = 4;
    public long Lock = 5;

    public long DoThing(long someArg, long @base)
    {
        long localValue = (((someArg + @base) + WalkSpeed) + _secretValue) + MaxSpeed;
        EmitSignal(In.SignalName.HealthChanged, localValue);
        return Helper();
    }

    private long Helper()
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
        public long XValue = 1;
    }
}
