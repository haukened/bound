using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Programs keep memory that they used once, in case they need it again. Bound needn't.</summary>
internal static unsafe class Memory
{
    public static void GiveBack()
    {
#if TESTING
        Try.Measure("before");
#endif
        Collect();
        // What belonged to Windows is only free once these are done.
        GC.WaitForPendingFinalizers();
        Collect();
#if TESTING
        Try.Measure("after .NET's");
#endif
        var all = new Optimize { Version = 1 };
        HeapSetInformation(0, 3, &all, (nuint)sizeof(Optimize));
#if TESTING
        Try.Measure("after Windows' heaps");
#endif
    }

    private static void Collect() => GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);

    [StructLayout(LayoutKind.Sequential)]
    private struct Optimize
    {
        public uint Version, Flags;
    }

    /// <summary>Without a heap, it's all of them.</summary>
    [DllImport("kernel32.dll")]
    private static extern int HeapSetInformation(nint heap, int what, Optimize* value, nuint size);
}
