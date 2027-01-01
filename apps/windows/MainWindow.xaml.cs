using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.Windows.Storage.Pickers;
using uniffi.bound_windows;
using VirtualKey = Windows.System.VirtualKey;

namespace Bound;

/// <summary>One of the owner's devices, as the list shows it.</summary>
public sealed partial record DeviceRow(string Id, string Name, string Detail)
{
    /// <summary>What a screen reader says.</summary>
    public override string ToString() => Detail == "" ? Name : $"{Name}, {Detail}";
}

/// <summary>A file, as the list shows it.</summary>
public sealed partial record FileRow(string Name, string Detail, double Percent, Visibility Bar)
{
    public override string ToString() => $"{Name}, {Detail}";
}

/// <summary>The only window. It shows what the engine says, and tells it what the owner wants.</summary>
public sealed partial class MainWindow : Window
{
    /// <summary>What the owner is about to do, while the engine isn't doing it yet.</summary>
    private enum Step { None, NameNew, NameToJoin, EnterCode }

    private IEngine? engine;
    private Step step;
    private Shown? shown;
    private Action? main, second, third;
    private readonly HashSet<UIElement> revealed = [];
    private TextBox? typing;
    /// <summary>Files from Explorer. Send takes these instead of asking for one.</summary>
    private string[] toSend = [];

    public MainWindow()
    {
        InitializeComponent();
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "Bound.ico"));
        Place();
        // Left alone, the column would be as wide as what's in it, and move from screen to screen.
        Root.SizeChanged += (_, _) => Column.Width = Footer.Width = Math.Min(560, Root.ActualWidth);
        Root.ActualThemeChanged += (_, _) => SetWordmark();
        SetWordmark();
        AppWindow.TitleBar.PreferredTheme = Application.Current.RequestedTheme == ApplicationTheme.Dark ? TitleBarTheme.Dark : TitleBarTheme.UseDefaultAppMode;
        Show();
        Explorer.TakeDrops(Root, Take);
        Closed += (_, _) => engine?.Stop();
        _ = Start();
    }

    /// <summary>Opens in the middle of the screen, and never larger than it. Windows counts the screen's own dots here.</summary>
    private void Place()
    {
        var room = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Nearest).WorkArea;
        var scale = GetDpiForWindow(Win32Interop.GetWindowFromWindowId(AppWindow.Id)) / 96.0;
        var (width, height) = (Math.Min((int)(960 * scale), room.Width), Math.Min((int)(760 * scale), room.Height));
        AppWindow.MoveAndResize(new(room.X + (room.Width - width) / 2, room.Y + (room.Height - height) / 2, width, height));
    }

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(nint window);

    private async Task Start()
    {
        var folder = Environment.GetEnvironmentVariable("BOUND_FOLDER")
            ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Bound prototype");
        var bell = new Bell(DispatcherQueue, () => { shown = engine?.Shown(); Show(); });
        try
        {
            // Making keys takes a moment.
            engine = await Task.Run(() => Engine.Start(folder, bell));
            shown = engine.Shown();
        }
        catch (Exception error)
        {
            shown = new Shown(false, "", [], [], null, error.Message);
        }
        Show();
    }

    public void Take(string[] files)
    {
        toSend = files;
        Show();
    }

    /// <summary>The PC was asleep, and may be on another network now.</summary>
    public void Woke() => engine?.Wake();

    /// <summary>Tells the window that something changed. The engine calls it on its own thread.</summary>
    private sealed class Bell(DispatcherQueue queue, Action act) : Screen
    {
        public void Changed() => queue.TryEnqueue(() => act());
    }

    private void SetWordmark() =>
        Wordmark.Source = new SvgImageSource(new Uri(Path.Combine(
            AppContext.BaseDirectory, "Assets", Root.ActualTheme == ElementTheme.Dark ? "wordmark-dark.svg" : "wordmark-light.svg")));

    // What's on the screen

    private void Show()
    {
        Problem.IsOpen = shown?.Problem is not null;
        Problem.Message = shown?.Problem ?? "";
        revealed.Clear();
        (string, Action)? none = null;
        (string, Action) cancel = ("Cancel", () => { step = Step.None; engine?.StopAdding(); });
        switch (shown)
        {
            case null:
                Buttons(none, none, none);
                break;
            case { Adding: Adding.Digits { Code: var digits } }:
                SetTitle("Enter this code", "On your other device.");
                Reveal(Digits);
                Digits.Text = $"{digits[..4]} {digits[4..]}";
                AutomationProperties.SetName(Digits, string.Join(' ', digits.ToCharArray()));
                Buttons(none, none, cancel);
                break;
            case { Adding: Adding.Looking }:
                SetTitle("Connecting");
                Reveal(Busy);
                Buttons(none, none, cancel);
                break;
            case { Adding: Adding.Asking { Name: var name } }:
                if (shown.IsSetUp) SetTitle($"Add {name}?", "It joins your devices."); else SetTitle($"Join {name}?");
                Buttons((shown.IsSetUp ? "Add" : "Join", () => engine?.Answer(true)), none, ("Cancel", () => engine?.Answer(false)));
                break;
            case { Adding: Adding.WaitingFor { Name: var name } }:
                SetTitle($"Approve on {name}");
                Buttons(none, none, cancel);
                break;
            case { IsSetUp: false } when step == Step.None:
                Reveal(Wordmark);
                Buttons(("Set up", () => step = Step.NameNew), ("Add this PC", () => step = Step.NameToJoin), none);
                break;
            case { IsSetUp: false }:
                SetTitle("Name this PC");
                Reveal(NameField);
                var isNew = step == Step.NameNew;
                Buttons(("Continue", () =>
                {
                    step = Step.None;
                    if (isNew) engine?.SetUp(NameField.Text); else engine?.ShowDigits(NameField.Text);
                }), none, cancel);
                Main.IsEnabled = NameField.Text.Trim() != "";
                break;
            case { IsSetUp: true } when step == Step.EnterCode:
                SetTitle("Enter code");
                Reveal(CodeField);
                Buttons(("Continue", () =>
                {
                    step = Step.None;
                    engine?.TypeDigits(CodeField.Text.Replace(" ", ""), "");
                    CodeField.Text = "";
                }), none, cancel);
                Main.IsEnabled = CodeField.Text.Count(char.IsAsciiDigit) == 8;
                break;
            default:
                Home(shown);
                break;
        }
        // Hiding a field even for a moment would take the keyboard away from it.
        foreach (var part in new UIElement[] { Wordmark, Heading, NameField, CodeField, Digits, Busy, DeviceGroup, FileGroup })
            part.Visibility = revealed.Contains(part) ? Visibility.Visible : Visibility.Collapsed;
        // A field that has just come up gets the keyboard, and Return presses the main button.
        TextBox? field = revealed.Contains(NameField) ? NameField : revealed.Contains(CodeField) ? CodeField : null;
        if (field is not null && field != typing) DispatcherQueue.TryEnqueue(() => { field.Focus(FocusState.Programmatic); field.SelectAll(); });
        typing = field;
    }

    private void KeyPressed(object sender, KeyRoutedEventArgs key)
    {
        if (key.Key != VirtualKey.Enter || !Main.IsEnabled) return;
        key.Handled = true;
        Pressed(Main, key);
    }

    private void Home(Shown shown)
    {
        var others = shown.Devices.Where(device => !device.IsThisDevice).ToList();
        SetTitle(others.Count == 0 ? "No devices" : "Home", string.Join(", ", toSend.Select(Path.GetFileName)));
        if (others.Count > 0) Reveal(DeviceGroup);
        Fill(DeviceList, others.Select(device => new DeviceRow(Convert.ToHexString(device.Id), device.Name, device.IsNearby ? "Nearby" : "")).ToList());
        if (DeviceList.SelectedItem is null && others.Count == 1) DeviceList.SelectedIndex = 0;
        if (shown.Files.Length > 0) Reveal(FileGroup);
        Fill(FileRows, shown.Files.Select(Row).ToList());
        (string, Action) add = ("Add device", () => step = Step.EnterCode);
        if (others.Count == 0) Buttons(add, null, null); else Buttons(("Send", () => _ = Send()), add, null);
        Chosen(this, null);
    }

    private static FileRow Row(ShownFile file)
    {
        var state = file.State switch
        {
            FileState.Moving => $"{100 * file.Done / Math.Max(file.Size, 1)}%",
            FileState.Done => file.IsSending ? "Delivered" : "Received",
            FileState.Failed => "Not delivered",
            _ => "Waiting",
        };
        var detail = $"{(file.IsSending ? "To" : "From")} {file.Device}, {state}";
        return new(file.Name, detail, 100.0 * file.Done / Math.Max(file.Size, 1), file.State == FileState.Moving ? Visibility.Visible : Visibility.Collapsed);
    }

    /// <summary>Changes only the rows that are different, so that the choice and a screen reader stay where they are.</summary>
    private static void Fill<T>(ListView list, List<T> rows) where T : class
    {
        for (var place = 0; place < rows.Count; place++)
        {
            if (place >= list.Items.Count) list.Items.Add(rows[place]);
            else if (!rows[place].Equals(list.Items[place]))
            {
                var isChosen = list.SelectedIndex == place;
                list.Items[place] = rows[place];
                if (isChosen) list.SelectedIndex = place;
            }
        }
        while (list.Items.Count > rows.Count) list.Items.RemoveAt(list.Items.Count - 1);
    }

    private void SetTitle(string title, string subtitle = "")
    {
        Reveal(Heading);
        (ScreenTitle.Text, Subtitle.Text) = (title, subtitle);
        Subtitle.Visibility = subtitle == "" ? Visibility.Collapsed : Visibility.Visible;
    }

    private void Reveal(UIElement part) => revealed.Add(part);

    private void Buttons((string, Action)? main, (string, Action)? second, (string, Action)? third)
    {
        (this.main, this.second, this.third) = (main?.Item2, second?.Item2, third?.Item2);
        foreach (var (button, title) in new[] { (Main, main?.Item1), (Second, second?.Item1), (Third, third?.Item1) })
        {
            button.Visibility = title is null ? Visibility.Collapsed : Visibility.Visible;
            button.IsEnabled = true;
            // Setting it again would make a screen reader say it again.
            if (title is not null && !title.Equals(button.Content)) button.Content = title;
        }
    }

    // What the owner does

    private void Pressed(object sender, RoutedEventArgs _)
    {
        (ReferenceEquals(sender, Main) ? main : ReferenceEquals(sender, Second) ? second : third)?.Invoke();
        Show();
    }

    private void Typed(object sender, TextChangedEventArgs _)
    {
        if (step != Step.None) Show();
    }

    private void Chosen(object sender, SelectionChangedEventArgs? _)
    {
        if ("Send".Equals(Main.Content)) Main.IsEnabled = DeviceList.SelectedItem is not null;
    }

    private async Task Send()
    {
        if (DeviceList.SelectedItem is not DeviceRow device) return;
        if (toSend is [] && await new FileOpenPicker(AppWindow.Id).PickSingleFileAsync() is { } file) toSend = [file.Path];
        foreach (var path in toSend) engine?.Send(Convert.FromHexString(device.Id), path);
        toSend = [];
        Show();
    }
}
