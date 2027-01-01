using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.Windows.Storage.Pickers;
using uniffi.bound_windows;
using Windows.Storage;
using WinRT;
using WinRT.Interop;
using VirtualKey = Windows.System.VirtualKey;

namespace Bound;

/// <summary>Where the owner went from Home, or during setup. Whatever the engine has to say comes before that.</summary>
internal abstract record Place
{
    public record NameThis(bool Joins) : Place;
    public record CheckWords : Place;
    public record Recover : Place;
    public record FindDevices(string Words) : Place;
    /// <summary>Devices were found, so this PC needs a name.</summary>
    public record NameAgain : Place;
    public record LostDevices(string Name) : Place;
    public record History : Place;
    public record Devices : Place;
    public record Settings : Place;
    public record ReplaceKey : Place;
    public record Relay : Place;
    public record Device(string Id) : Place;
    public record File(string Id, bool IsSending) : Place;
    public record People : Place;
    public record Person(string Id) : Place;
    public record RenamePerson(string Id) : Place;
    public record PersonDevices(string Id) : Place;
    public record PersonFiles(string Id) : Place;
    public record ApprovePeople : Place;
    public record OwnName : Place;
    public record Conflict : Place;
    public record Settle(bool KeepsThis) : Place;
    public record DeleteIdentity : Place;
    public record Licenses : Place;
    public record DebugLog : Place;
}

/// <summary>The only window. It shows what the engine says, and tells it what the owner wants.</summary>
public sealed partial class MainWindow : Window
{
    private readonly Grid root = new() { Style = Part.Style("Background") };
    private readonly Grid bar = new() { Padding = new(16, 8, 16, 0), MinHeight = 48 };
    private readonly StackPanel icons = new() { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right };
    private readonly ProgressBar busy = new() { IsIndeterminate = true, VerticalAlignment = VerticalAlignment.Top, Style = Part.Style("Progress") };
    private readonly Border screen = new();
    private readonly Button back;

    private readonly TaskCompletionSource<Engine> started = new();
    private readonly List<Place> path = [];
    /// <summary>Done once the engine has read what it had saved.</summary>
    private readonly TaskCompletionSource isLoaded = new();
    private Shown? shown;
    private Sight sight = Sight.Closed;
    private bool hasFailed, isAsking;
    /// <summary>There's nothing in the window until it's opened again.</summary>
    private bool isResting;
    private readonly DispatcherQueueTimer calm;
    private View? view;
    /// <summary>Tells the screen from others. It changes only if this does.</summary>
    private object? key;
    /// <summary>What the owner was asked to confirm last, and the problem that they saw last.</summary>
    private uint confirmed;
    private Problem? seen;

    public MainWindow()
    {
        Title = "Bound";
        Content = root;
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "Bound.ico"));
        Arrange();
        calm = DispatcherQueue.CreateTimer();
        (calm.Interval, calm.IsRepeating) = (TimeSpan.FromSeconds(10), false);
        calm.Tick += (_, _) => Rest();

        back = IconButton("Back", Glyph.Back, GoBack);
        back.HorizontalAlignment = HorizontalAlignment.Left;
        back.KeyboardAccelerators.Add(new() { Key = VirtualKey.Left, Modifiers = Windows.System.VirtualKeyModifiers.Menu });
        icons.Children.Add(IconButton("History", Glyph.History, () => Go(new Place.History())));
        icons.Children.Add(IconButton("Devices", Glyph.Devices, () => Go(new Place.Devices())));
        icons.Children.Add(IconButton("People", Glyph.People, () => Go(new Place.People())));
        icons.Children.Add(IconButton("Settings", Glyph.Settings, () => Go(new Place.Settings())));
        busy.SpokenName = "Busy";
        bar.Children.Add(back);
        bar.Children.Add(icons);
        Grid.SetRow(screen, 1);
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(bar);
        root.Children.Add(screen);
        root.Children.Add(busy);

        root.KeyDown += KeyPressed;
        root.ActualThemeChanged += (_, _) => ColorTitleBar();
        ColorTitleBar();
        // Parts are put together differently for large text.
        Part.Windows.TextScaleFactorChanged += (_, _) => DispatcherQueue.TryEnqueue(() => Show(again: true));
        Explorer.TakeDrops(root, Take);
        Closed += (_, _) => Stop();
        Activated += (_, now) =>
        {
            See(now.WindowActivationState != WindowActivationState.Deactivated);
            // The owner may come back from Windows' settings.
            if (sight == Sight.InFront) Show();
        };
        AppWindow.Changed += (_, _) => See(sight == Sight.InFront);
        Show();
        _ = Start();
    }

    private static Button IconButton(string name, string glyph, Action pressed)
    {
        var button = Part.Button("", pressed, "IconButton");
        button.Content = Part.Icon(glyph);
        button.SpokenName = name;
        ToolTipService.SetToolTip(button, name);
        return button;
    }

    /// <summary>Opens in the middle of the screen, and never larger than it. Windows counts the screen's own dots here.</summary>
    [DynamicWindowsRuntimeCast(typeof(OverlappedPresenter))]
    private void Arrange()
    {
        var room = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Nearest).WorkArea;
        var scale = GetDpiForWindow(Handle) / 96.0;
        var (width, height) = (Math.Min((int)(640 * scale), room.Width), Math.Min((int)(680 * scale), room.Height));
        AppWindow.MoveAndResize(new(room.X + (room.Width - width) / 2, room.Y + (room.Height - height) / 2, width, height));
        if (AppWindow.Presenter is OverlappedPresenter window) (window.PreferredMinimumWidth, window.PreferredMinimumHeight) = ((int)(400 * scale), (int)(400 * scale));
    }

    /// <summary>The title bar has the color of the rest. In a contrast theme, Windows decides.</summary>
    [DynamicWindowsRuntimeCast(typeof(SolidColorBrush))]
    private void ColorTitleBar()
    {
        var bar = AppWindow.TitleBar;
        bar.PreferredTheme = root.ActualTheme == ElementTheme.Dark ? TitleBarTheme.Dark : TitleBarTheme.Light;
        Windows.UI.Color? color = new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast ? null : ((SolidColorBrush)root.Background).Color;
        bar.BackgroundColor = bar.InactiveBackgroundColor = bar.ButtonBackgroundColor = bar.ButtonInactiveBackgroundColor = color;
    }

    internal nint Handle => WindowNative.GetWindowHandle(this);

    // The engine

    private async Task Start()
    {
        hasFailed = false;
        // Tests stay out of the owner's folders.
        var test = Environment.GetEnvironmentVariable("BOUND_FOLDER");
        var folder = test ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Bound");
        var received = test is null ? Path.Combine(UserDataPaths.GetDefault().Downloads, "Bound") : Path.Combine(test, "Received");
        var bell = new Bell(DispatcherQueue, Look);
        try
        {
            started.SetResult(await Task.Run(() => Engine.Start(folder, received, bell)));
            Do(new Act.See(sight));
            Look();
        }
        catch (EngineException)
        {
            hasFailed = true;
            Show();
        }
    }

    /// <summary>Tells the window that something changed. The engine calls it on its own thread.</summary>
    private sealed class Bell(DispatcherQueue queue, Action act) : Screen
    {
        public void Changed() => queue.TryEnqueue(() => act());
        public void Tell(Notice notice) => Try(() => Notices.Show(notice));
        public void TakeBack(byte[] file) => Try(() => Notices.Remove(Notices.IdOf(file, false)));

        /// <summary>Without its notifications, Windows may still do everything else. The engine has to go on.</summary>
        private static void Try(Action tell)
        {
            try { tell(); }
            catch (Exception error) { App.Note(error); }
        }
    }

    private void Stop()
    {
        if (started.Task.IsCompletedSuccessfully) started.Task.Result.Stop();
    }

    private void Look()
    {
        if (!started.Task.IsCompletedSuccessfully) return;
        var before = shown;
        shown = started.Task.Result.Shown();
#if TESTING
        if (pretends is not null) shown = pretends(shown);
#endif
        if (before?.Stage != shown.Stage) path.Clear();
        if (shown.Stage != Stage.Loading) isLoaded.TrySetResult();
        // The owner deleted their identity, so Bound is as if new.
        if ((before?.Stage, shown.Stage) is (Stage.Ready, Stage.New))
        {
            Notices.RemoveAll();
            _ = StartWithWindows.Turn(false);
        }
        Show();
        News?.Invoke();
        if (sight == Sight.Closed) calm.Start();
        SayNews(before);
        if (shown.AsksOwner is { } asks && asks.Number != confirmed) _ = Confirm(asks);
        if (shown.Problem != seen) _ = ShowProblem(shown.Problem);
    }

#if TESTING
    private Func<Shown, Shown>? pretends;

    /// <summary>Shows something else than how things are, or stops that.</summary>
    internal void Pretend(Func<Shown, Shown>? pretends)
    {
        this.pretends = pretends;
        Look();
    }

    internal void GoHome()
    {
        path.Clear();
        Show();
    }
#endif

    /// <summary>How things are. Other threads may ask too.</summary>
    internal Shown? Now => shown;

    /// <summary>It changed.</summary>
    public event Action? News;

    internal void Do(Act act)
    {
        if (started.Task.IsCompletedSuccessfully) started.Task.Result.Act(act);
    }

    /// <summary>After Bound couldn't open its data.</summary>
    internal void TryAgain()
    {
        if (hasFailed) _ = Start(); else Do(new Act.OpenAgain());
    }

    /// <summary>Notices depend on whether the owner sees the window.</summary>
    [DynamicWindowsRuntimeCast(typeof(OverlappedPresenter))]
    private void See(bool isInFront)
    {
        var isClosed = !AppWindow.IsVisible || AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized };
        var now = isClosed ? Sight.Closed : isInFront ? Sight.InFront : Sight.Open;
        if (now == sight) return;
        sight = now;
        Do(new Act.See(now));
        if (now == Sight.Closed) calm.Start(); else Return();
    }

    /// <summary>
    /// Bound mostly runs without its window, and should need little then. Once nothing has happened for a while, this
    /// gives back what only the window needs, and what files left behind.
    /// </summary>
    private async void Rest()
    {
        if (sight != Sight.Closed || isAsking) return;
        // What the owner was typing stays.
        if (view is { HasFields: false } shows)
        {
            shows.Left();
            (view, key, screen.Child, isResting) = (null, null, null, true);
        }
        // Parts of the window are let go of on this thread, so another one waits for that.
        await Task.Run(Memory.GiveBack);
    }

    /// <summary>Before the window is opened.</summary>
    internal void Return()
    {
        calm.Stop();
        if (!isResting) return;
        isResting = false;
        Show();
    }

    /// <summary>Does what the owner chose in a notification. Returns whether they want to see the window.</summary>
    public async Task<bool> Answer(string id, string choice)
    {
        await isLoaded.Task;
        if (shown?.Home?.Files.FirstOrDefault(file => Notices.IdOf(file.Id, file.IsSending) == id) is not { } file) return true;
        switch (choice)
        {
            case Notices.Save when file.Asks:
                Do(new Act.Save(file.Id));
                return false;
            case Notices.Decline when file.Asks:
                Do(new Act.Decline(file.Id));
                return false;
            case Notices.ShowInFolder when file.Place is { } place:
                Folder.Show(place);
                return false;
        }
        path.Clear();
        if (file.IsSending) path.Add(new Place.File(IdOf(file), true));
        Show();
        return true;
    }

    /// <summary>The PC was asleep, and may be on another network now.</summary>
    public void Woke() => Do(new Act.Woke());

    private async Task Confirm(AsksOwner asks)
    {
        confirmed = asks.Number;
        Do(new Act.Confirm(asks.Number, await Hello.Ask(Handle, asks)));
    }

    // What's on the screen

    private void Show() => Show(again: false);

    private void Show(bool again)
    {
        // The words come and go by themselves.
        path.RemoveAll(place => shown?.Words is null ? place is Place.CheckWords : place is Place.ReplaceKey);
        path.RemoveAll(IsGone);
        if (isResting) return;
        var (next, make) = Choose();
        var isNew = again || !next.Equals(key);
        if (isNew)
        {
            view?.Left();
            (key, view) = (next, make());
        }
        if (shown is not null) view!.Show(shown);
        back.IsShown = next is Place;
        icons.IsShown = next is "home";
        bar.IsShown = next is not AddingStep.Warning;
        busy.IsShown = shown is { IsBusy: true, AsksOwner: null };
        if (isNew)
        {
            var made = view!;
            // Before it's there, it can't get the keyboard.
            made.Root.Loaded += (_, _) =>
            {
                made.TakeKeyboard();
                Say(made.Spoken);
            };
            screen.Child = made.Root;
            SetWindowDisplayAffinity(Handle, IsHidden(made) ? 0x11u : 0);
        }
        view!.Arrange();
    }

    /// <summary>Whether a screen is about something that isn't there any more.</summary>
    private bool IsGone(Place place)
    {
        var home = shown?.Home;
        return place switch
        {
            Place.LostDevices => shown?.Recovery is not RecoveryStep.Found,
            Place.Relay => home?.Relay is null,
            Place.Device(var id) => home?.Devices.Any(device => IdOf(device) == id) != true,
            Place.Person(var id) => !IsThere(id),
            Place.RenamePerson(var id) => !IsThere(id),
            Place.PersonDevices(var id) => !IsThere(id),
            Place.PersonFiles(var id) => !IsThere(id),
            Place.ApprovePeople => home?.People.ToApprove is null,
            Place.DebugLog => shown?.Choices.Log is null,
            Place.Conflict or Place.Settle => home?.Conflict is null,
            _ => false,
        };
        bool IsThere(string id) => home?.People.All.Any(person => IdOf(person) == id) == true;
    }

    /// <summary>Recovery words stay out of pictures of the screen.</summary>
    private static bool IsHidden(View view) =>
#if TESTING
        // The test takes pictures.
        false;
#else
        view.IsSecret;
#endif

    /// <summary>Which screen it is now, and how to make it.</summary>
    private (object, Func<View>) Choose()
    {
        if (hasFailed || shown?.Stage == Stage.Failed) return ("failed", () => new FailedView(this));
        switch (shown)
        {
            case null or { Stage: Stage.Loading }:
                return ("loading", () => new LoadingView(this));
            case { Stage: Stage.Removed }:
                return ("removed", () => new RemovedView(this));
            case { Deletion: Deletion.Running }:
                return ("deleting", () => new DeletingView(this));
            case { Deletion: Deletion.Stopped(var left) }:
                // Another try can find other relays.
                return ($"not deleted: {string.Join(", ", left.Select(relay => relay.Name + relay.Why))}", () => new NotDeletedView(this, left));
            case { Adding: { } adding }:
                // While its code changes, it's the same screen.
                object step = adding.Step switch
                {
                    AddingStep.Preparing => adding.Entry,
                    AddingStep.Code => Entry.ShowCode,
                    AddingStep.Digits => Entry.ShowDigits,
                    AddingStep.Typing => Entry.Type,
                    // Making a signature takes no time, so there's nothing else to say for it.
                    AddingStep.Working => new AddingStep.Connecting(),
                    var other => other,
                };
                return (step, () => AddingViews.Make(this, adding));
            case { Words: { } words }:
                return path.LastOrDefault() is Place.CheckWords check ? (check, () => new CheckWordsView(this, words)) : ("words", () => new WordsView(this, words, shown.Home?.Id ?? ""));
            case { Stage: Stage.New }:
                return ChooseSetup(shown.Recovery);
            case { Home.People.AsksOwnName: true }:
                return ("own name", () => new OwnNameView(this, true));
            case { Home.People.NeedsCheck: true }:
                return ("check people", () => new CheckPeopleView(this));
            case { Recovery: RecoveryStep.Recovered }:
                return ("recovered", () => new RecoveredView(this));
            case { AddingRelay: { } relay }:
                // What's wrong with a code doesn't make it another screen.
                return relay.Step switch
                {
                    AddingRelayStep.Asking asks => (asks, () => new UseRelayView(this, asks)),
                    AddingRelayStep.Added added => (added, () => new RelayAddedView(this, added, shown.Home?.Id ?? "")),
                    _ => ("relay code", () => new RelayCodeView(this, relay.IsOffered)),
                };
            case { Choices.HasChosenFolder: false }:
                return ("folder", () => new FolderView(this));
            case { Home.People.JustAdded: { } added }:
                return ($"added {Convert.ToHexString(added.Id)}", () => new AddedPersonView(this, added));
            case { ToSend.Waits: { } waits }:
                return (waits, () => new WaitsView(this, waits));
            case { ToSend: { } toSend }:
                return ("send", () => new SendView(this, toSend, shown.Choices.Hours));
            default:
                return path.LastOrDefault() is { } place ? (place, () => Make(place)) : ("home", () => new HomeView(this));
        }
    }

    /// <summary>The same before there's an identity.</summary>
    private (object, Func<View>) ChooseSetup(RecoveryStep? recovery) => (path.LastOrDefault(), recovery) switch
    {
        (Place.NameThis name, _) => (name, () => new NameView(this, name.Joins ? text => Do(new Act.Join(text)) : text => Do(new Act.SetUp(text)))),
        (Place.Recover words, _) => (words, () => new RecoverView(this)),
        (Place.FindDevices, RecoveryStep.Found) => (new Place.NameAgain(), () => new NameView(this, text => Go(new Place.LostDevices(text)))),
        (Place.FindDevices find, _) => (find, () => new FindDevicesView(this, find.Words)),
        (Place.LostDevices lost, RecoveryStep.Found(var devices)) => (lost, () => new LostDevicesView(this, devices, lost.Name)),
        _ => ("setup", () => new SetupView(this)),
    };

    private View Make(Place place) => place switch
    {
        Place.History => new HistoryView(this),
        Place.Devices => new DevicesView(this),
        Place.Settings => new SettingsView(this),
        Place.ReplaceKey => new ReplaceKeyView(this),
        Place.Relay => new RelayView(this),
        Place.Device(var id) => new DeviceView(this, id),
        Place.File(var id, var isSending) => new FileView(this, id, isSending),
        Place.People => new PeopleView(this),
        Place.Person(var id) => new PersonView(this, id),
        Place.RenamePerson(var id) => new RenamePersonView(this, id),
        Place.PersonDevices(var id) => new PersonDevicesView(this, id),
        Place.PersonFiles(var id) => new HistoryView(this, id),
        Place.ApprovePeople => new ApprovePeopleView(this),
        Place.OwnName => new OwnNameView(this, false),
        Place.Conflict => new ConflictView(this),
        Place.Settle(var keepsThis) => new SettleView(this, keepsThis),
        Place.DeleteIdentity => new DeleteIdentityView(this),
        Place.Licenses => new LicensesView(this),
        Place.DebugLog => new DebugLogView(this, shown!.Choices.Log!),
        _ => new HomeView(this),
    };

    internal static string IdOf(ShownDevice device) => Convert.ToHexString(device.Id);
    internal static string IdOf(ShownPerson person) => Convert.ToHexString(person.Id);
    internal static string IdOf(ShownFile file) => Convert.ToHexString(file.Id);

    internal void Go(Place place)
    {
        path.Add(place);
        Show();
    }

    internal void GoBack()
    {
        if (path.LastOrDefault() is Place.FindDevices)
        {
            Do(new Act.StopRecovering());
            // From the name, that leads to the address again.
            if (shown?.Recovery is RecoveryStep.Found) return;
        }
        if (path.Count > 0) path.RemoveAt(path.Count - 1);
        Show();
    }

    private void KeyPressed(object sender, KeyRoutedEventArgs key)
    {
        if (key.Key != VirtualKey.Escape) return;
        key.Handled = true;
        if (view?.Cancel is { } cancel) cancel(); else if (back.IsShown) GoBack();
    }

    /// <summary>Has a screen reader say something that nobody asked for.</summary>
    private void Say(string text)
    {
        var source = (FrameworkElement)(view?.Voice ?? (FrameworkElement)back);
        if (text != "") FrameworkElementAutomationPeer.CreatePeerForElement(source)?.RaiseNotificationEvent(AutomationNotificationKind.Other, AutomationNotificationProcessing.All, text, "news");
    }

    /// <summary>Says what became of files.</summary>
    private void SayNews(Shown? before)
    {
        if (before?.Home is not { } old || shown?.Home is not { } now) return;
        foreach (var file in now.Files)
            if (!old.Files.Any(one => one.IsSending == file.IsSending && one.Status == file.Status && one.Id.AsSpan().SequenceEqual(file.Id))) Say($"{file.Name}, {file.Status}, {file.Way}");
    }

    // Questions

    private async Task ShowProblem(Problem? problem)
    {
        if (problem is null)
        {
            seen = null;
            return;
        }
        // Windows shows one question at a time. This one comes up again after it.
        if (isAsking) return;
        seen = problem;
        await Ask(problem.Title, problem.Detail, null);
        Do(new Act.SawProblem());
    }

    /// <summary>Asks the owner before something that can't be undone. Without an answer to give, it only says it.</summary>
    internal async Task<bool> Ask(string title, string? detail, string? yes)
    {
        if (isAsking) return false;
        isAsking = true;
        var question = new ContentDialog
        {
            Title = title,
            Content = detail is null ? null : Part.Text(detail),
            CloseButtonText = yes is null ? "OK" : "Cancel",
            CloseButtonStyle = Part.Style(yes is null ? "MainButton" : "SoftButton"),
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = root.XamlRoot,
        };
        if (yes is not null) (question.PrimaryButtonText, question.PrimaryButtonStyle) = (yes, Part.Style("RemoveButton"));
        try
        {
            return await question.ShowAsync() == ContentDialogResult.Primary;
        }
        finally
        {
            isAsking = false;
            DispatcherQueue.TryEnqueue(Look);
        }
    }

    internal async void RemoveDevice(ShownDevice device)
    {
        if (await Ask($"Remove {device.Name}?", "Files it already saved stay on it.", "Remove")) Do(new Act.RemoveDevice(device.Id));
    }

    internal async void RemovePerson(ShownPerson person)
    {
        if (await Ask($"Remove {person.Name}?", person.IfRemoved, "Remove")) Do(new Act.RemovePerson(person.Id));
    }

    // Files

    /// <summary>Files from Explorer, or dropped on the window.</summary>
    public void Take(string[] files) => Pick(files, null);

    private async void Pick(string[] files, byte[]? receiver)
    {
        if (files is []) return;
        // Files can be what opened Bound.
        await started.Task;
        Do(await Explorer.Pick(files, receiver));
    }

    /// <summary>A button that picks files or a folder, as Windows has no window for both.</summary>
    /// <param name="before">Comes before the files are looked at.</param>
    internal void MakeSend(Button button, Func<byte[]?> receiver, Action? before = null)
    {
        var menu = new MenuFlyout();
        void Add(string title, Func<Task<string[]>> choose)
        {
            var item = new MenuFlyoutItem { Text = title };
            item.Click += async (_, _) =>
            {
                var (files, whom) = (await choose(), receiver());
                if (files is []) return;
                before?.Invoke();
                Pick(files, whom);
            };
            menu.Items.Add(item);
        }
        Add("Files", async () => [.. (await new FileOpenPicker(AppWindow.Id).PickMultipleFilesAsync()).Select(file => file.Path)]);
        Add("Folder", async () => await PickFolder() is { } folder ? [folder] : []);
        button.Flyout = menu;
    }

    private async Task<string?> PickFolder() => (await new FolderPicker(AppWindow.Id).PickSingleFolderAsync())?.Path;

    /// <summary>Lets the owner choose where files go.</summary>
    internal async void ChooseFolder()
    {
        if (await PickFolder() is { } folder) Do(new Act.UseFolder(folder));
    }

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(nint window);
    [DllImport("user32.dll")]
    private static extern int SetWindowDisplayAffinity(nint window, uint how);
}
