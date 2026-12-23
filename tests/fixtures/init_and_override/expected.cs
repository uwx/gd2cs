using Godot;
using System.Threading.Tasks;

public partial class In : Node
{
    public partial class Base : RefCounted
    {
        public long Id;

        public Base(long value)
        {
            Id = value;
        }
        public Base() { }

        public virtual string Describe(string prefix)
        {
            return prefix + Rt.Str(Id);
        }
    }

    public partial class Derived : In.Base
    {
        public Derived() : base(5)
        {
        }

        public override string Describe(string prefix)
        {
            return (string)Rt.Op(Variant.Operator.Add, "derived ", base.Describe(prefix));
        }
    }
}
