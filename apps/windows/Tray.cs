using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Bound's icon in the notification area, with a menu. A click opens Bound.</summary>
internal sealed unsafe class Tray
{
    private const uint Clicked = 0x8001, RightClicked = 0x7b, Chosen = 0x400, ChosenByKey = 0x401;
    private const uint Add = 0, Delete = 2, SetVersion = 4;

    private readonly nint window, icon;

    public Tray(HiddenWindow hidden, Action open, Action quit)
    {
        window = hidden.Handle;
        var size = GetSystemMetrics(49);
        icon = LoadImageW(0, Path.Combine(AppContext.BaseDirectory, "Assets", "Bound.ico"), 1, size, size, 0x10);
        // Explorer says this when it was started again. Then all the icons are gone.
        var taskbarIsNew = RegisterWindowMessageW("TaskbarCreated");
        hidden.Heard += (message, one, two) =>
        {
            if (message == taskbarIsNew) Show();
            if (message != Clicked) return;
            switch ((uint)two & 0xffff)
            {
                case Chosen or ChosenByKey:
                    open();
                    break;
                case RightClicked:
                    var choice = Ask((short)one, (short)(one >> 16));
                    if (choice == 1) open();
                    if (choice == 2) quit();
                    break;
            }
        };
        Show();
    }

    public void Hide() => Tell(Delete);

    private void Show()
    {
        Tell(Add);
        Tell(SetVersion);
    }

    private void Tell(uint what)
    {
        // The flags: it says when it's clicked, has an icon, and has a name that's shown.
        var data = new Data { Size = (uint)sizeof(Data), Window = window, Flags = 0x87, Message = Clicked, Icon = icon, Version = 4 };
        "Bound".CopyTo(new Span<char>(data.Name, 128));
        Shell_NotifyIconW(what, &data);
    }

    /// <summary>Returns 0 if nothing was chosen.</summary>
    private int Ask(int x, int y)
    {
        var menu = CreatePopupMenu();
        AppendMenuW(menu, 0, 1, "Open Bound");
        AppendMenuW(menu, 0, 2, "Quit");
        // What a click on the icon does is bold, as in other menus here.
        SetMenuDefaultItem(menu, 1, 0);
        // Otherwise a click elsewhere wouldn't close the menu.
        SetForegroundWindow(window);
        var choice = TrackPopupMenuEx(menu, 0x102, x, y, window, 0);
        DestroyMenu(menu);
        return choice;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Data
    {
        public uint Size;
        public nint Window;
        public uint Id, Flags, Message;
        public nint Icon;
        public fixed char Name[128];
        public uint State, StateMask;
        public fixed char Info[256];
        public uint Version;
        public fixed char InfoTitle[64];
        public uint InfoFlags;
        public Guid Item;
        public nint BalloonIcon;
    }

    [DllImport("shell32.dll")]
    private static extern int Shell_NotifyIconW(uint what, Data* data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern uint RegisterWindowMessageW(string name);
    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int which);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern nint LoadImageW(nint module, string name, uint type, int width, int height, uint how);
    [DllImport("user32.dll")]
    private static extern nint CreatePopupMenu();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int AppendMenuW(nint menu, uint flags, nuint id, string text);
    [DllImport("user32.dll")]
    private static extern int SetMenuDefaultItem(nint menu, uint item, uint isPosition);
    [DllImport("user32.dll")]
    private static extern int SetForegroundWindow(nint window);
    [DllImport("user32.dll")]
    private static extern int TrackPopupMenuEx(nint menu, uint flags, int x, int y, nint window, nint area);
    [DllImport("user32.dll")]
    private static extern int DestroyMenu(nint menu);
}
