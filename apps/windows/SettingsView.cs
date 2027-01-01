using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;
using Windows.ApplicationModel;
using Windows.Storage;
using Windows.System;

namespace Bound;

internal sealed class SettingsView : View
{
    private readonly FolderRow folder;
    private readonly SwitchRow saves, notifies;
    private readonly ExpiryRow expiry;
    private readonly Row key, ownName = new("Your name"), changeOwnName;
    private readonly SwitchRow shownToPeople, logs;
    private readonly Row shareLog;
    private readonly TextBlock isHidden = Part.Text("People can reach you only through your relay.", "Secondary");
    private readonly RelayCard relay;
    private bool isKeySaved;

    public SettingsView(MainWindow window) : base(window, "Settings")
    {
        folder = new(window, "Inbox folder");
        saves = SavesAutomatically(window);
        expiry = new("Files expire after", hours => window.Do(new Act.ExpireAfter(hours)));
        notifies = new("Notifications", on =>
        {
            window.Do(new Act.Notify(on));
            if (on && Notices.AreTurnedOff) _ = Launcher.LaunchUriAsync(new("ms-settings:notifications"));
        });
        key = DevicesView.KeyRow(window, () => isKeySaved);
        relay = new(window);
        logs = new("Debug logging", on => window.Do(on ? new Act.StartLog(FullVersion) : new Act.StopLog()));
        shareLog = Row.Opening("Share log", () => window.Go(new Place.DebugLog()));
        var version = new Row("Version");
        version.Show(value: Version);
        changeOwnName = Row.Opening("Your name", () => window.Go(new Place.OwnName()));
        shownToPeople = new("Show me to people nearby", on => window.Do(new Act.ShowToPeople(on)));
        Add(
            Part.Card(ownName.Root, changeOwnName.Root),
            Part.Card(folder.Root, saves.Root, new StartRow().Root, expiry.Root, notifies.Root),
            Part.Stack(8, Part.Card(shownToPeople.Root), isHidden),
            Part.Card(key.Root),
            relay.Root,
            Part.Card(
                Page("Help", "help"), Page("Privacy policy", "privacy"), Row.Opening("Licenses", () => window.Go(new Place.Licenses())).Root,
                logs.Root, shareLog.Root, version.Root),
            Part.Card(Row.Opening("Delete my identity", () => window.Go(new Place.DeleteIdentity()), titleStyle: "StrongProblem").Root));
    }

    public static SwitchRow SavesAutomatically(MainWindow window) => new("Save automatically", on => window.Do(new Act.SaveAutomatically(on)));

    /// <summary>As reports need it: "Bound 0.5.0 (85), Windows 11 (26100)".</summary>
    private static string Version => $"{OwnVersion}, Windows 11 ({Environment.OSVersion.Version.Build})";

    /// <summary>What a log starts with, with all of Windows' version.</summary>
    private static string FullVersion => $"{OwnVersion}, Windows {Environment.OSVersion.Version}, {RuntimeInformation.ProcessArchitecture}";

    private static string OwnVersion
    {
        get
        {
            var version = typeof(App).Assembly.GetName().Version!;
            return $"Bound {version.ToString(3)} ({version.Revision})";
        }
    }

    private static FrameworkElement Page(string title, string name) =>
        new Row(title, pressed: () => _ = Launcher.LaunchUriAsync(new($"https://github.com/haukened/bound/blob/main/docs/{name}.md")), end: Part.Icon(Glyph.Out, "SmallIcon")).Root;

    public override void Show(Shown shown)
    {
        folder.Show(shown.Choices);
        saves.Show(shown.Choices.SavesAutomatically, "Only from your own devices");
        expiry.Show(shown.Choices.Hours);
        var areOff = Notices.AreTurnedOff;
        notifies.Show(shown.Choices.Notifies && !areOff, areOff ? "Turned off in Windows settings" : null);
        var people = shown.Home?.People;
        (ownName.Root.IsShown, changeOwnName.Root.IsShown) = (people?.CanChange == false, people?.CanChange != false);
        ownName.Show(value: people?.OwnName);
        changeOwnName.Show(value: people?.OwnName);
        shownToPeople.Show(shown.Choices.ShownToPeople, "On this PC");
        isHidden.IsShown = !shown.Choices.ShownToPeople;
        isKeySaved = shown.Home?.RecoveryKeySaved == true;
        key.Show(value: isKeySaved ? "Saved" : "Not saved");
        relay.Show(shown.Home);
        logs.Show(shown.Choices.IsLogging, shown.Choices.IsLogging ? "Off after 24 hours" : null);
        shareLog.Root.IsShown = shown.Choices.Log is not null;
    }
}

/// <summary>The inbox folder, and a button to change it.</summary>
internal sealed class FolderRow
{
    private readonly string? title;
    private readonly Button change;
    private readonly Border root = new();
    private Row? row;
    private string? name;

    public FrameworkElement Root => root;

    /// <param name="title">Leave it out to show the folder's own name.</param>
    public FolderRow(MainWindow window, string? title = null)
    {
        this.title = title;
        change = Part.Button("Change", window.ChooseFolder);
    }

    public void Show(Choices choices)
    {
        var (own, parent) = (Path.GetFileName(choices.Folder), Path.GetFileName(Path.GetDirectoryName(choices.Folder)));
        // A whole disk has neither.
        if (own == "") own = choices.Folder;
        // Everybody knows where Downloads is.
        if (choices.Folder == UserDataPaths.GetDefault().Downloads) parent = null;
        if (row is null || name != (title ?? own))
        {
            name = title ?? own;
            row?.Line.Children.Remove(change);
            row = new(name, title is null ? Glyph.Folder : null, end: change);
            root.Child = row.Root;
        }
        change.Content = choices.HasFolder ? "Change" : "Choose folder";
        row.Show(!choices.HasFolder ? "Folder missing" : title is null ? parent : string.IsNullOrEmpty(parent) ? own : $"{parent}, {own}");
    }
}

/// <summary>How long a file may take to arrive.</summary>
internal sealed class ExpiryRow
{
    private static readonly (uint Hours, string Name)[] Choices = [(1, "1 hour"), (24, "1 day"), (7 * 24, "7 days"), (30 * 24, "30 days")];

    private readonly Row row;

    public FrameworkElement Root => row.Root;

    public uint Hours { get; private set; }

    public ExpiryRow(string title, Action<uint> chosen)
    {
        row = Row.Opening(title, () => { });
        var menu = new MenuFlyout();
        menu.Opening += (_, _) =>
        {
            menu.Items.Clear();
            foreach (var (hours, name) in Choices)
            {
                var item = new RadioMenuFlyoutItem { Text = name, IsChecked = hours == Hours };
                item.Click += (_, _) => chosen(hours);
                menu.Items.Add(item);
            }
        };
        row.Menu = menu;
    }

    public void Show(uint hours)
    {
        Hours = hours;
        row.Show(value: Choices.FirstOrDefault(choice => choice.Hours == hours).Name);
    }
}

/// <summary>Whether Windows starts Bound. It's only there for an installed Bound.</summary>
internal sealed class StartRow
{
    private readonly SwitchRow row;

    public FrameworkElement Root => row.Root;

    public StartRow()
    {
        row = new("Start with Windows", async on => Show(await StartWithWindows.Turn(on)));
        Root.IsShown = false;
        // It can be changed in Windows' settings at any time.
        Root.Loaded += async (_, _) => Show(await StartWithWindows.Ask());
    }

    private void Show(StartupTaskState? state)
    {
        Root.IsShown = state is not null;
        var isOn = state is StartupTaskState.Enabled or StartupTaskState.EnabledByPolicy;
        var detail = state switch { StartupTaskState.DisabledByUser => "Turned off in Windows settings", StartupTaskState.DisabledByPolicy => "Turned off for this PC", _ => null };
        row.Show(isOn, detail, state is StartupTaskState.Enabled or StartupTaskState.Disabled);
    }
}
