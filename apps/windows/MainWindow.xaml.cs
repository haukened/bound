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
    private enum Step { None, NameNew, NameToJoin }

    private IEngine? engine;
    private Step step;
    private Shown? shown;
    private Action? main, second, third;
    private readonly HashSet<UIElement> revealed = [];
    private TextBox? typing;
    private string? cannotStart;
    private uint asked;
    /// <summary>Who gets what was picked, once the engine has looked at it.</summary>
    private byte[]? sendTo;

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
            ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Bound");
        var bell = new Bell(DispatcherQueue, () => { shown = engine?.Shown(); Look(); Show(); });
        try
        {
            engine = await Task.Run(() => Engine.Start(folder, Path.Combine(folder, "Received"), bell));
            engine.Act(new Act.SaveAutomatically(true));
            shown = engine.Shown();
        }
        catch (Exception error)
        {
            cannotStart = error.Message;
        }
        Show();
    }

    /// <summary>Answers what the engine asks for.</summary>
    private async void Look()
    {
        if (shown?.Words is not null) engine?.Act(new Act.WordsSaved());
        if (shown?.ToSend is not null && sendTo is { } receiver)
        {
            sendTo = null;
            engine?.Act(new Act.Send(receiver, 1));
        }
        if (shown?.AsksOwner is not { } asks || asks.Number == asked) return;
        asked = asks.Number;
        engine?.Act(new Act.Confirm(asks.Number, await Hello.Ask(WinRT.Interop.WindowNative.GetWindowHandle(this), asks)));
    }

    public async void Take(string[] files) => engine?.Act(await Explorer.Pick(files));

    /// <summary>The PC was asleep, and may be on another network now.</summary>
    public void Woke() => engine?.Act(new Act.Woke());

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
        var problem = cannotStart ?? shown?.Problem?.Title ?? (shown?.Adding?.Step as AddingStep.Ended)?.Problem.Title;
        Problem.IsOpen = problem is not null;
        Problem.Message = problem ?? "";
        revealed.Clear();
        (string, Action)? none = null;
        (string, Action) cancel = ("Cancel", () => { step = Step.None; engine?.Act(new Act.StopAdding()); });
        switch (shown)
        {
            case null or { Stage: Stage.Loading }:
                Buttons(none, none, none);
                break;
            case { Adding.Step: AddingStep.Digits { Number: var digits } }:
                SetTitle("Enter this code", "On your other device.");
                Reveal(Digits);
                Digits.Text = $"{digits[..4]} {digits[4..]}";
                AutomationProperties.SetName(Digits, string.Join(' ', digits.ToCharArray()));
                Buttons(none, none, cancel);
                break;
            case { Adding.Step: AddingStep.Typing }:
                SetTitle("Enter code");
                Reveal(CodeField);
                Buttons(("Continue", () =>
                {
                    engine?.Act(new Act.TypeDigits(CodeField.Text.Replace(" ", "")));
                    CodeField.Text = "";
                }), none, cancel);
                Main.IsEnabled = CodeField.Text.Count(char.IsAsciiDigit) == 8;
                break;
            case { Adding.Step: AddingStep.Asking { Title: var title, Detail: var detail, Yes: var yes } }:
                SetTitle(title, detail ?? "");
                Buttons((yes, () => engine?.Act(new Act.Answer(true))), none, ("Cancel", () => engine?.Act(new Act.Answer(false))));
                break;
            case { Adding.Step: AddingStep.WaitingFor { Name: var name } }:
                SetTitle($"Approve on {name}");
                Buttons(none, none, cancel);
                break;
            case { Adding: not null }:
                SetTitle("Connecting");
                Reveal(Busy);
                Buttons(none, none, cancel);
                break;
            case { Stage: Stage.New } when step == Step.None:
                Reveal(Wordmark);
                Buttons(("Set up", () => step = Step.NameNew), ("Add this PC", () => step = Step.NameToJoin), none);
                break;
            case { Stage: Stage.New }:
                SetTitle("Name this PC");
                Reveal(NameField);
                var isNew = step == Step.NameNew;
                Buttons(("Continue", () =>
                {
                    step = Step.None;
                    engine?.Act(isNew ? new Act.SetUp(NameField.Text) : new Act.Join(NameField.Text));
                    if (!isNew) engine?.Act(new Act.ChooseEntry(Entry.ShowDigits));
                }), none, cancel);
                Main.IsEnabled = NameField.Text.Trim() != "";
                break;
            default:
                if (shown.Home is { } home) Home(home, shown.ToSend);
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

    private void Home(Home home, ToSend? toSend)
    {
        var others = home.Devices.Where(device => !device.IsThisDevice).ToList();
        SetTitle(others.Count == 0 ? "No devices" : "Home", toSend?.Title ?? "");
        if (others.Count > 0) Reveal(DeviceGroup);
        Fill(DeviceList, others.Select(device => new DeviceRow(Convert.ToHexString(device.Id), device.Name, device.IsNearby ? "Nearby" : "")).ToList());
        if (DeviceList.SelectedItem is null && others.Count == 1) DeviceList.SelectedIndex = 0;
        if (home.Files.Length > 0) Reveal(FileGroup);
        Fill(FileRows, home.Files.Select(Row).ToList());
        (string, Action) add = ("Add device", () => { engine?.Act(new Act.AddDevice()); engine?.Act(new Act.ChooseEntry(Entry.Type)); });
        if (others.Count == 0) Buttons(add, null, null); else Buttons(("Send", () => _ = Send()), add, null);
        Chosen(this, null);
    }

    private static FileRow Row(ShownFile file) => new(
        file.Name, $"{(file.IsSending ? "To" : "From")} {file.Other}, {file.Status}",
        100 * (file.Moved?.Part ?? 0), file.Moved is null ? Visibility.Collapsed : Visibility.Visible);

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
        if (typing is not null) Show();
    }

    private void Chosen(object sender, SelectionChangedEventArgs? _)
    {
        if ("Send".Equals(Main.Content)) Main.IsEnabled = DeviceList.SelectedItem is not null;
    }

    private async Task Send()
    {
        if (DeviceList.SelectedItem is not DeviceRow device) return;
        if (shown?.ToSend is null)
        {
            if (await new FileOpenPicker(AppWindow.Id).PickSingleFileAsync() is not { } file) return;
            engine?.Act(await Explorer.Pick([file.Path]));
        }
        sendTo = Convert.FromHexString(device.Id);
        Look();
    }
}
