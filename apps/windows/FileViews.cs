using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>What goes on now: files that wait for an answer, the devices, and the latest files.</summary>
internal sealed class HomeView : View
{
    private readonly Row key;
    private readonly ConflictCard conflict;
    private readonly Many<ShownFile> waiting, recent;
    private readonly Many<ShownDevice> devices;
    private readonly TextBlock devicesTitle = Part.Text("", "GroupTitle");
    private readonly StackPanel waitingGroup, devicesGroup, recentGroup;
    private readonly Border keyCard, forgotten;
    private readonly Button send, add, clear;
    private ShownFile[] files = [];

    public HomeView(MainWindow window) : base(window)
    {
        (waiting, recent, devices) = (FileRow.Many(window), FileRow.Many(window), DevicesView.Rows(window));
        conflict = new(window);
        waitingGroup = Part.Group("Waiting", Part.Card(waiting.Root));
        devicesGroup = Part.Stack(8, devicesTitle, Part.Card(devices.Root));
        clear = new() { Style = Part.Style("IconButton"), ContentTemplate = Part.Template("Sweep"), HorizontalAlignment = HorizontalAlignment.Right, Margin = new(0, -8, 0, -8) };
        clear.Click += (_, _) => window.Do(new Act.Clear());
        clear.SpokenName = "Clear";
        ToolTipService.SetToolTip(clear, "Clear");
        recentGroup = Part.Stack(8, new Grid { Children = { Part.Text("Recent", "GroupTitle"), clear } }, Part.Card(recent.Root));
        key = Row.Opening("Recovery key not saved", () => window.Do(new Act.ShowWords()));
        keyCard = Part.Card(key.Root);
        var relay = Row.Opening("Your relay doesn't know you", () => window.Go(new Place.Relay()));
        relay.Show("Did you delete your identity on another device?");
        forgotten = Part.Card(relay.Root);
        Add(conflict.Root, forgotten, waitingGroup, devicesGroup, recentGroup, keyCard);
        send = AddButton("Send", () => { }, "MainButton");
        window.MakeSend(send, () => null);
        add = AddButton("Add a device", () => window.Do(new Act.AddDevice()), "MainButton");
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { } home) return;
        files = home.Files;
        var others = home.Devices.Where(device => !device.IsThisDevice).ToList();
        var nearby = others.Where(device => device.IsNearby).ToList();
        var (asking, latest) = (home.Files.Where(file => file.Asks).ToList(), home.Files.Where(file => !file.Asks && !file.IsCleared).Take(5).ToList());
        ShowTitle(others.Count == 0 && !home.CanSend ? "No devices" : "Home");
        conflict.Show(home);
        forgotten.IsShown = home.Relay?.State == RelayState.Unknown;
        waitingGroup.IsShown = asking.Count > 0;
        waiting.Show(asking);
        devicesGroup.IsShown = others.Count > 0;
        devicesTitle.Show(nearby.Count > 0 ? "Nearby" : "Devices");
        devices.Show(nearby.Count > 0 ? nearby : others);
        recentGroup.IsShown = latest.Count > 0;
        recent.Show(latest);
        clear.IsShown = latest.Any(file => file.IsOver);
        keyCard.IsShown = !home.RecoveryKeySaved;
        send.IsShown = home.CanSend;
        send.IsEnabled = !home.IsInConflict;
        add.IsShown = others.Count == 0 && !home.CanSend && home.CanChangeDevices;
    }

    /// <summary>Pictures from people are covered again.</summary>
    public override void Left()
    {
        foreach (var file in files.Where(file => file.Preview is not null)) Window.Do(new Act.Preview(file.Id, false));
    }
}

/// <summary>Every file, or those to and from one person, grouped by day, the latest first.</summary>
internal sealed class HistoryView : View
{
    private readonly Many<IGrouping<DateTime, ShownFile>> days;

    private readonly string? person;

    public HistoryView(MainWindow window, string? person = null) : base(window, "History")
    {
        this.person = person;
        days = new(day => day.Key, day =>
        {
            var files = FileRow.Many(window);
            return (Part.Group(Dates.Name(day.Key), Part.Card(files.Root)), day => files.Show(day));
        });
        days.Root.Spacing = 24;
        Add(days.Root);
        ScrollByKeyboard();
    }

    public override void Show(Shown shown)
    {
        var files = (shown.Home?.Files ?? []).Where(file => person is null || file.Person is { } id && Convert.ToHexString(id) == person).ToList();
        if (person is null) ShowTitle(files.Count == 0 ? "No files" : "History");
        else ShowTitle("Files", shown.Home?.People.All.FirstOrDefault(one => MainWindow.IdOf(one) == person)?.Name);
        days.Show(files.GroupBy(file => Dates.Of(file.Sent).Date).OrderByDescending(day => day.Key));
    }
}

/// <summary>Days as the owner reads them.</summary>
internal static class Dates
{
    /// <summary>Other devices choose some times, and .NET has none after the year 9999.</summary>
    public static DateTime Of(ulong time) => DateTimeOffset.FromUnixTimeSeconds((long)Math.Min(time, 253_402_214_400UL)).LocalDateTime;

    public static string Shown(DateTime day) => day.ToString("MMM d, yyyy");

    /// <summary>The time if it's today, otherwise the day too.</summary>
    public static string Moment(ulong time) => Of(time).ToString(Of(time).Date == DateTime.Today ? "t" : "MMM d, h:mm tt");

    /// <summary>"Today", or the date.</summary>
    public static string Contact(ulong time) => Of(time).Date == DateTime.Today ? "Today" : Shown(Of(time));

    public static string Name(DateTime day) => day == DateTime.Today ? "Today" : day == DateTime.Today.AddDays(-1) ? "Yesterday" : Shown(day);
}

/// <summary>One file in a list: its name, where it is, and the device. One that was sent opens its own screen, and one that was saved its folder.</summary>
internal sealed class FileRow
{
    private readonly Picture picture = new(40);
    private readonly TextBlock name = Part.Text("", "Strong"), status = Part.Text("", "Secondary"), other = Part.Text("", "Secondary");
    private readonly Progress progress = new();
    private readonly FrameworkElement root;
    private readonly Button? button;
    /// <summary>A picture that a person sent along. It may be anything, so the owner asks for it first.</summary>
    private readonly Picture preview = new(160);
    private Button? showPreview;
    private ShownFile file;

    private enum Kind { Plain, Asks, NeedsFolder, Opens, InFolder }

    private static Kind KindOf(ShownFile file) =>
        file.IsSending ? Kind.Opens : file.Asks ? Kind.Asks : file.NeedsFolder ? Kind.NeedsFolder : file.Place is not null ? Kind.InFolder : Kind.Plain;

    public static Many<ShownFile> Many(MainWindow window) =>
        new(file => (MainWindow.IdOf(file), KindOf(file)), file =>
        {
            var row = new FileRow(window, file);
            return (row.root, row.Show);
        });

    private FileRow(MainWindow window, ShownFile file)
    {
        this.file = file;
        name.MaxLines = Part.HasLargeText ? 3 : 1;
        name.TextTrimming = other.TextTrimming = TextTrimming.CharacterEllipsis;
        var texts = Part.Stack(2, name, status);
        texts.VerticalAlignment = other.VerticalAlignment = VerticalAlignment.Center;
        var line = new Grid { ColumnSpacing = 16, ColumnDefinitions = { new() { Width = GridLength.Auto }, new() { Width = new(1, GridUnitType.Star) }, new() { Width = GridLength.Auto } } };
        Grid.SetColumn(texts, 1);
        line.Children.Add(picture.Root);
        line.Children.Add(texts);
        if (Part.HasLargeText)
        {
            texts.Children.Add(other);
        }
        else
        {
            // A long name leaves room for the file's.
            (other.MaxWidth, other.MaxLines) = (112, 1);
            Grid.SetColumn(other, 2);
            line.Children.Add(other);
        }
        progress.Root.Margin = new(0, 4, 0, 4);
        texts.Children.Add(progress.Root);

        var kind = KindOf(file);
        if (kind is Kind.Opens or Kind.InFolder)
        {
            button = Part.Button("", kind == Kind.Opens ? () => window.Go(new Place.File(MainWindow.IdOf(this.file), true)) : () => Folder.Show(this.file.Place!), "RowButton");
            button.Content = line;
            if (kind == Kind.InFolder) ToolTipService.SetToolTip(button, "Show in folder");
            root = button;
            return;
        }
        var parts = Part.Stack(8, line);
        parts.Padding = new(16, 8, 16, 8);
        root = parts;
        if (kind == Kind.Plain) return;
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, HorizontalAlignment = HorizontalAlignment.Right };
        void Add(string title, Action pressed)
        {
            var button = Part.Button(title, pressed);
            button.SpokenName = $"{title} {file.Name}";
            buttons.Children.Add(button);
        }
        if (kind == Kind.NeedsFolder)
        {
            Add("Choose folder", window.ChooseFolder);
        }
        else
        {
            if (file.HasPreview)
            {
                showPreview = Part.Button("Show preview", () => window.Do(new Act.Preview(file.Id, true)));
                showPreview.SpokenName = $"Show preview of {file.Name}";
                preview.Root.SpokenName = "Preview";
                parts.Children.Add(preview.Root);
                parts.Children.Add(showPreview);
            }
            Add("Decline", () => window.Do(new Act.Decline(file.Id)));
            Add("Save", () => window.Do(new Act.Save(file.Id)));
        }
        parts.Children.Add(buttons);
    }

    private void Show(ShownFile file)
    {
        this.file = file;
        picture.Show(file.Thumbnail, file.IsFolder);
        if (showPreview is not null)
        {
            (preview.Root.IsShown, showPreview.IsShown) = (file.Preview is not null, file.Preview is null);
            preview.Show(file.Preview, file.IsFolder);
        }
        name.Show(file.Name);
        status.Style = Part.Style(file.HasFailed || file.NeedsFolder ? "Problem" : "Secondary");
        // A file that was received has no screen of its own, so there's nowhere else for more.
        status.Show(file.IsSending || file.Detail is null ? file.Status : $"{file.Status}\n{file.Detail}");
        other.Show(file.Other);
        progress.Show(file.Moved?.Part, file.Status);
        if (button is not null) button.SpokenName = $"{file.Name}, {file.Status}, {file.Other}";
    }
}

/// <summary>One file that was sent, and what can be done about it.</summary>
internal sealed class FileView : View
{
    private readonly string id;
    private readonly bool isSending;
    private readonly Picture picture = new(160);
    private readonly TextBlock name = Part.Text("", "Strong"), way = Part.Text("", "Secondary"), moved = Part.Text("", "Secondary"), detail = Part.Text("");
    private readonly Progress progress = new();
    private readonly StackPanel movement;
    private readonly Button again, retry, cancel;
    private ShownFile? file;

    public FileView(MainWindow window, string id, bool isSending) : base(window)
    {
        (this.id, this.isSending) = (id, isSending);
        movement = Part.Stack(8, progress.Root, moved);
        Add(picture.Root, Part.Stack(4, name, way), movement, detail);
        again = AddButton("Send again", () => { }, "MainButton");
        window.MakeSend(again, () => file?.SendAgainTo);
        retry = AddButton("Retry", () => window.Do(new Act.Retry(file!.Id)), "MainButton");
        cancel = AddButton("Cancel", () => window.Do(new Act.Cancel(file!.Id)));
    }

    public override void Show(Shown shown)
    {
        file = shown.Home?.Files.FirstOrDefault(file => file.IsSending == isSending && MainWindow.IdOf(file) == id) ?? file;
        if (file is null) return;
        ShowTitle(file.Status);
        picture.Show(file.Thumbnail, file.IsFolder);
        name.Show(file.Name);
        way.Show(file.Way);
        movement.IsShown = file.Moved is not null;
        progress.Show(file.Moved?.Part, "Progress");
        moved.Show(file.Moved?.Text);
        detail.Show(file.Detail);
        again.IsShown = file.SendAgainTo is not null;
        retry.IsShown = file.CanRetry;
        cancel.IsShown = file.CanCancel;
    }
}

/// <summary>Shows files in Explorer. It never opens the file itself.</summary>
internal static class Folder
{
    public static void Show(string place)
    {
        // If it was moved, its folder is the next best thing.
        var item = ILCreateFromPathW(place);
        if (item == 0) item = ILCreateFromPathW(Path.GetDirectoryName(place) ?? "");
        if (item == 0) return;
        _ = SHOpenFolderAndSelectItems(item, 0, 0, 0);
        ILFree(item);
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern nint ILCreateFromPathW(string path);
    [DllImport("shell32.dll")]
    private static extern void ILFree(nint item);
    [DllImport("shell32.dll")]
    private static extern int SHOpenFolderAndSelectItems(nint item, uint count, nint items, uint how);
}
