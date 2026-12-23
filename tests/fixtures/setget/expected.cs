using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    private long _totalBacking = 0;
    public long Total
    {
        get
        {
            return _totalBacking;
        }
        set
        {
            long value2 = value;
            _totalBacking = value2;
        }
    }
    private long _otherBacking = 1;
    public long Other
    {
        get => (long)GetOther();
        set => SetOther(value);
    }

    private void SetOther(Variant v)
    {
        _otherBacking = (long)v;
    }

    private Variant GetOther()
    {
        return _otherBacking;
    }
}
