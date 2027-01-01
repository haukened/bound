using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Bound's icon in the notification area, with a menu. A click opens Bound.</summary>
internal sealed unsafe class Tray
{
    private const uint Clicked = 0x8001, RightClicked = 0x7b, Chosen = 0x400, ChosenByKey = 0x401;
    private const uint Add = 0, Modify = 1, Delete = 2, SetVersion = 4;

    private readonly nint window, icon;
    private string name = "Bound";

    /// <summary>Whether the menu is open.</summary>
    public bool IsAsking { get; private set; }

    /// <summary>The menu was closed. It's called on another thread.</summary>
    public event Action? Asked;

    /// <param name="items">What the menu has now, from the top. It's called on another thread.</param>
    public Tray(HiddenWindow hidden, Action open, Func<List<Item>> items)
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
                    var all = items();
                    IsAsking = true;
                    var choice = Ask(all, (short)one, (short)(one >> 16));
                    IsAsking = false;
                    if (choice > 0) all[choice - 1].Chosen!();
                    Asked?.Invoke();
                    break;
            }
        };
        Show();
    }

    /// <summary>A line of the menu. It can only be chosen if something happens then.</summary>
    /// <param name="Detail">Goes at the end of the line.</param>
    public readonly record struct Item(string Text, Action? Chosen = null, string? Detail = null, bool IsMain = false)
    {
        public static Item Line => new("");

        /// <summary>A name can be long, and menus give some characters a meaning.</summary>
        public string Shown
        {
            get
            {
                var text = Text.Length <= 48 ? Text : $"{Text[..32]}…{Text[^15..]}";
                return (Detail is null ? Clean(text) : $"{Clean(text)}\t{Clean(Detail)}");
                static string Clean(string text) => text.Replace('\t', ' ').Replace("&", "&&");
            }
        }
    }

    public void Hide() => Tell(Delete);

    /// <summary>What a screen reader says for the icon, and what's shown below the mouse.</summary>
    public void Call(string name)
    {
        if (name == this.name) return;
        this.name = name;
        Tell(Modify);
    }

    private void Show()
    {
        Tell(Add);
        Tell(SetVersion);
    }

    private void Tell(uint what)
    {
        // The flags: it says when it's clicked, has an icon, and has a name that's shown.
        var data = new Data { Size = (uint)sizeof(Data), Window = window, Flags = 0x87, Message = Clicked, Icon = icon, Version = 4 };
        name.CopyTo(new Span<char>(data.Name, 128));
        Shell_NotifyIconW(what, &data);
    }

    /// <summary>Returns 0 if nothing was chosen.</summary>
    private int Ask(List<Item> items, int x, int y)
    {
        var menu = CreatePopupMenu();
        for (var place = 0; place < items.Count; place++)
        {
            const uint gray = 1, line = 0x800;
            var item = items[place];
            AppendMenuW(menu, item == Item.Line ? line : item.Chosen is null ? gray : 0, (nuint)place + 1, item.Shown);
            // What a click on the icon does is bold, as in other menus here.
            if (item.IsMain) SetMenuDefaultItem(menu, (uint)place + 1, 0);
        }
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
