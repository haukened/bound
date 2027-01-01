using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using uniffi.bound_windows;
using WinRT.Interop;

namespace Bound;

public partial class App : Application
{
    private HiddenWindow? hidden;
    private Tray? tray;
    private MainWindow? window;
    private bool isEnding;

    public App()
    {
        UnhandledException += (_, what) => Note(what.Exception);
        InitializeComponent();
        // Windows decides. A build server's never says dark, so the test does.
        if (Environment.GetEnvironmentVariable("BOUND_DARK") is not null) RequestedTheme = ApplicationTheme.Dark;
        // Bound has colors for contrast themes, so Windows needn't put boxes behind its text.
        HighContrastAdjustment = ApplicationHighContrastAdjustment.None;
    }

    /// <summary>Windows only says that the app ended. This says why.</summary>
    public static void Note(object what)
    {
        if (Environment.GetEnvironmentVariable("BOUND_FOLDER") is { } folder) File.WriteAllText($"{folder}-crash.log", what.ToString());
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        window = new MainWindow();
        // Files arrive without a window too, so closing it only hides it.
        window.AppWindow.Closing += (_, closing) =>
        {
            closing.Cancel = !isEnding;
            window.AppWindow.Hide();
        };
        hidden = new HiddenWindow();
        tray = new Tray(hidden, () => Soon(() => Open([])), Menu);
        window.News += () => tray.Call(window.Now?.Home?.Menu.Waiting is null ? "Bound" : "Bound, a file is waiting");
        OnlyOne.Listen(hidden, files => Soon(() => Open(files)), (id, choice) => Soon(() => Answer(id, choice)));
        Power.Listen(hidden, () => Soon(window.Woke), () =>
        {
            // Windows ends Bound once it has its answer.
            var isDone = new ManualResetEventSlim();
            Soon(() => { Quit(); isDone.Set(); });
            isDone.Wait(3000);
        });
        // The window needn't wait for that.
        Task.Run(() => Notices.Listen((id, choice) => Soon(() => Answer(id, choice))));
        if (!Program.IsQuiet) Open(Program.Files);
#if TESTING
        _ = Try.Close(window);
        _ = Try.All(window, Environment.GetEnvironmentVariable("BOUND_PICTURE") ?? "");
#endif
    }

    /// <summary>The hidden window has its own thread, and only this one may use Bound's window.</summary>
    private void Soon(Action act) => window!.DispatcherQueue.TryEnqueue(() => act());

    /// <summary>What's in the icon's menu: the file that waits, or the latest ones.</summary>
    private List<Tray.Item> Menu()
    {
        List<Tray.Item> items = [];
        if (window!.Now?.Home is not { Menu: var now })
        {
            items.Add(new("Not set up"));
        }
        else if (now.Waiting is { } file)
        {
            items.Add(new(file.Way));
            items.Add(new(file.Name, null, file.Status));
            items.Add(new("Save", () => Soon(() => window.Do(new Act.Save(file.Id)))));
            items.Add(new("Decline", () => Soon(() => window.Do(new Act.Decline(file.Id)))));
        }
        else
        {
            items.Add(new(now.Recent is [] ? "No files" : "Recent"));
            items.AddRange(now.Recent.Select(file => new Tray.Item(file.Name, WhatShows(file), file.Status)));
        }
        items.Add(Tray.Item.Line);
        items.Add(new("Open Bound", () => Soon(() => Open([])), IsMain: true));
        items.Add(new("Quit", () => Soon(Quit)));
        return items;
    }

    /// <summary>One that was sent has a screen, one that was saved a place, and one that misses its folder a button for that on Home.</summary>
    private Action? WhatShows(ShownFile file) =>
        file.IsSending ? () => Soon(() =>
        {
            Open([]);
            window!.Go(new Place.File(MainWindow.IdOf(file), true));
        })
        : file.Place is { } place ? () => Soon(() => Folder.Show(place))
        : file.NeedsFolder ? () => Soon(() => Open([])) : null;

    /// <summary>Brings the window forward, with these files to send.</summary>
    private void Open(string[] files)
    {
        window!.Return();
        window.AppWindow.Show();
        var handle = WindowNative.GetWindowHandle(window);
        if (IsIconic(handle) != 0) ShowWindow(handle, 9);
        window.Activate();
        SetForegroundWindow(handle);
        if (files.Length > 0) window.Take(files);
    }

    private async void Answer(string id, string choice)
    {
#if TESTING
        Try.Say($"answer: {choice}");
#endif
        if (await window!.Answer(id, choice)) Open([]);
    }

    private void Quit()
    {
        if (isEnding) return;
        isEnding = true;
        tray!.Hide();
        // From here on, a new start waits for this one's end.
        hidden!.Close();
        window!.Close();
    }

    [DllImport("user32.dll")]
    private static extern int IsIconic(nint window);
    [DllImport("user32.dll")]
    private static extern int ShowWindow(nint window, int how);
    [DllImport("user32.dll")]
    private static extern int SetForegroundWindow(nint window);
}
