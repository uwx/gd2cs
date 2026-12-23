using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    private int _totalBacking = 0;
    public int Total
    {
        get
        {
            return _totalBacking;
        }
        set
        {
            int value2 = value;
            _totalBacking = value2;
        }
    }
    private int _otherBacking = 1;
    public int Other
    {
        get => (int)GetOther();
        set => SetOther(value);
    }

    private void SetOther(Variant v)
    {
        _otherBacking = (int)v;
    }

    private Variant GetOther()
    {
        return _otherBacking;
    }
}
