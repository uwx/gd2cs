using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public enum Kind
    {
        A,
        B,
    }

    public Variant Simple(In.Kind k, long n)
    {
        switch (k)
        {
            case In.Kind.A:
            {
                return 1;
            }
            case In.Kind.B:
            {
                break;
            }
        }
        switch (n)
        {
            case 1:
            case 2:
            {
                return 2;
            }
            default:
            {
                return 3;
            }
        }
        return default;
    }

    public void Complex(Variant v)
    {
        for (long i = 0; i < 3; i++)
        {
            Variant subject = v;
            bool matched = false;
            if (!matched && (Rt.IsArray(subject, 2, true) && Rt.Matches(Rt.Index(subject, 0), 1)))
            {
                Variant x = Rt.Index(subject, 1);
                matched = true;
                GD.Print(Rt.Join(x));
            }
            if (!matched && (Rt.IsDict(subject, 2, false) && Rt.Has(subject, "name") && Rt.Has(subject, "kind") && Rt.Matches(Rt.Index(subject, "kind"), "a")))
            {
                Variant n = Rt.Index(subject, "name");
                matched = true;
                GD.Print(Rt.Join(n));
            }
            if (!matched)
            {
                Variant y = subject;
                if ((Variant.From(y).VariantType == Variant.Type.Int) && ((bool)Rt.Op(Variant.Operator.Greater, y, 2)))
                {
                    matched = true;
                    break;
                }
            }
            if (!matched)
            {
                matched = true;
                continue;
            }
        }
    }
}
