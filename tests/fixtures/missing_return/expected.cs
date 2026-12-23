using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public string SignOf(int x)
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

    public int Both(int x)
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
