using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    // flags: --lower
    private Config _config = new Config { Hp = 5, Title = "boss" };
    private Point _point = new Point(X: 1, Y: 2);
    private System.Collections.Generic.Dictionary<string, int> _scores = new System.Collections.Generic.Dictionary<string, int>();
    private int[] _fixed = new int[] { 1, 2, 3 };
    private System.Collections.Generic.List<int> _queue = new System.Collections.Generic.List<int>();
    private Pair _pair = new Pair { Item0 = 1, Item1 = "one" };

    public override void _Ready()
    {
        _config.Hp -= 1;
        _config.Title = "minion";
        int sum = _point.X + _point.Y;
        _scores["a"] = 1;
        _scores["b"] = Rt.DictGet(_scores, "a", 0) + 1;
        foreach (string key in _scores.Keys)
        {
            sum += _scores[key];
        }
        _fixed[0] = _fixed[1] + _fixed.Length;
        _queue.Add(1);
        _queue.Add(2);
        _queue.Remove(1);
        while (!(_queue.Count == 0))
        {
            sum += Rt.PopBack(_queue);
        }
        int[] copy = _fixed[..];
        System.Array.Sort(copy);
        sum += _pair.Item0;
        sum += Total(new int[] { 4, 5 });
    }

    public int Total(int[] values)
    {
        int @out = 0;
        foreach (int v in values)
        {
            @out += v;
        }
        return @out;
    }
}
using Godot;

public sealed class Config
{
    public int Hp;
    public string Title;
}

public readonly record struct Point(int X, int Y);

public sealed class Pair
{
    public int Item0;
    public string Item1;
}
