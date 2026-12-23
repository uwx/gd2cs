using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public string SignOf(long x)
    {
        if (x > 0)
        {
            return "plus";
        }
        else if (x < 0)
        {
            return "minus";
        }
        return default;
    }

    public long Both(long x)
    {
        if (x > 0)
        {
            return 1;
        }
        else
        {
            return 2;
        }
    }
}
