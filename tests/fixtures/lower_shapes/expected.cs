using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    // options: lower
    private Config _config = new Config { Hp = 5, Title = "boss" };
    private Point _point = new Point(X: 1, Y: 2);
    private System.Collections.Generic.Dictionary<string, long> _scores = new System.Collections.Generic.Dictionary<string, long>();
    private long[] _fixed = new long[] { 1, 2, 3 };
    private System.Collections.Generic.List<long> _queue = new System.Collections.Generic.List<long>();
    private Pair _pair = new Pair { Item0 = 1, Item1 = "one" };

    public override void _Ready()
    {
        _config.Hp -= 1;
        _config.Title = "minion";
        long sum = _point.X + _point.Y;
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
        long[] copy = _fixed[..];
        System.Array.Sort(copy);
        sum += _pair.Item0;
        sum += Total(new long[] { 4, 5 });
    }

    public long Total(long[] values)
    {
        long @out = 0;
        foreach (long v in values)
        {
            @out += v;
        }
        return @out;
    }
}
using Godot;

public sealed class Config
{
    public long Hp;
    public string Title;
}

public readonly record struct Point(long X, long Y);

public sealed class Pair
{
    public long Item0;
    public string Item1;
}
