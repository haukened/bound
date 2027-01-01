using System.Runtime.InteropServices;

namespace Bound;

/// <summary>
/// Hears what Windows tells apps, also while Bound's own window is closed. It's never on the screen. It has a thread of
/// its own, as Bound's window otherwise takes the keyboard from the icon's menu when it changes, which closes the menu.
/// </summary>
internal sealed unsafe class HiddenWindow
{
    public const string Kind = "Bound.Hidden";

    private static HiddenWindow? only;

    public nint Handle { get; private set; }

    /// <summary>A message and its two values, on this window's own thread.</summary>
    public event Action<uint, nuint, nint>? Heard;

    public HiddenWindow()
    {
        only = this;
        using var isThere = new ManualResetEventSlim();
        new Thread(() =>
        {
            Make();
            isThere.Set();
            Message message;
            while (GetMessageW(&message, 0, 0, 0) > 0) DispatchMessageW(&message);
        }) { IsBackground = true }.Start();
        isThere.Wait();
    }

    private void Make()
    {
        var module = GetModuleHandleW(0);
        fixed (char* kind = Kind)
        {
            var type = new WindowType { Size = (uint)sizeof(WindowType), Hear = &Hear, Module = module, Name = kind };
            RegisterClassExW(&type);
            // One that only gets messages meant for it wouldn't hear that the PC wakes, or that the taskbar is new.
            Handle = CreateWindowExW(0, kind, null, 0, 0, 0, 0, 0, 0, 0, module, 0);
        }
    }

    public void Close() => PostMessageW(Handle, 0x10, 0, 0);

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

    [StructLayout(LayoutKind.Sequential)]
    private struct Message
    {
        public nint Window;
        public uint Which;
        public nuint One;
        public nint Two;
        public uint Time;
        public int X, Y;
        public uint Private;
    }

    [DllImport("kernel32.dll")]
    private static extern nint GetModuleHandleW(nint name);
    [DllImport("user32.dll")]
    private static extern ushort RegisterClassExW(WindowType* type);
    [DllImport("user32.dll")]
    private static extern nint CreateWindowExW(uint extra, char* kind, char* title, uint style, int x, int y, int width, int height, nint parent, nint menu, nint module, nint value);
    [DllImport("user32.dll")]
    private static extern int PostMessageW(nint window, uint message, nuint one, nint two);
    [DllImport("user32.dll")]
    private static extern int GetMessageW(Message* message, nint window, uint from, uint to);
    [DllImport("user32.dll")]
    private static extern nint DispatchMessageW(Message* message);
    [DllImport("user32.dll")]
    private static extern nint DefWindowProcW(nint window, uint message, nuint one, nint two);
}
