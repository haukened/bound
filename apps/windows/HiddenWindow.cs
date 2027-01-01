using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Hears what Windows tells apps, also while Bound's own window is closed. It's never on the screen.</summary>
internal sealed unsafe class HiddenWindow
{
    public const string Kind = "Bound.Hidden";

    private static HiddenWindow? only;

    public nint Handle { get; }

    /// <summary>A message and its two values, on the thread that made this window.</summary>
    public event Action<uint, nuint, nint>? Heard;

    public HiddenWindow()
    {
        only = this;
        var module = GetModuleHandleW(0);
        fixed (char* kind = Kind)
        {
            var type = new WindowType { Size = (uint)sizeof(WindowType), Hear = &Hear, Module = module, Name = kind };
            RegisterClassExW(&type);
            // One that only gets messages meant for it wouldn't hear that the PC wakes, or that the taskbar is new.
            Handle = CreateWindowExW(0, kind, null, 0, 0, 0, 0, 0, 0, 0, module, 0);
        }
    }

    public void Close() => DestroyWindow(Handle);

    [UnmanagedCallersOnly]
    private static nint Hear(nint window, uint message, nuint one, nint two)
    {
        only?.Heard?.Invoke(message, one, two);
        return DefWindowProcW(window, message, one, two);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WindowType
    {
        public uint Size, Style;
        public delegate* unmanaged<nint, uint, nuint, nint, nint> Hear;
        public int ClassExtra, WindowExtra;
        public nint Module, Icon, Cursor, Background;
        public char* Menu, Name;
        public nint SmallIcon;
    }

    [DllImport("kernel32.dll")]
    private static extern nint GetModuleHandleW(nint name);
    [DllImport("user32.dll")]
    private static extern ushort RegisterClassExW(WindowType* type);
    [DllImport("user32.dll")]
    private static extern nint CreateWindowExW(uint extra, char* kind, char* title, uint style, int x, int y, int width, int height, nint parent, nint menu, nint module, nint value);
    [DllImport("user32.dll")]
    private static extern int DestroyWindow(nint window);
    [DllImport("user32.dll")]
    private static extern nint DefWindowProcW(nint window, uint message, nuint one, nint two);
}
