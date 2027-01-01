using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using uniffi.bound_windows;
using WinRT.Interop;

namespace Bound;

public partial class App : Application
{
    private HiddenWindow? hidden;
    private Tray? tray;
    private MainWindow? window;
    private DispatcherQueueTimer? calm;
    private bool isEnding, wasOpen;

    public App()
    {
        UnhandledException += (_, what) => Note(what.Exception, what.Message);
        step = "reading App.xaml";
        InitializeComponent();
        // Windows decides. A build server's never says dark, so the test does.
        if (Environment.GetEnvironmentVariable("BOUND_DARK") is not null) RequestedTheme = ApplicationTheme.Dark;
        // Bound has colors for contrast themes, so Windows needn't put boxes behind its text.
        HighContrastAdjustment = ApplicationHighContrastAdjustment.None;
    }

    /// <summary>What Bound was doing last. Errors from Windows often don't say where they come from.</summary>
    private static string step = "starting";

    /// <summary>Windows only says that the app ended. This says why.</summary>
    /// <param name="message">What XAML said about it, which can be more than the error has.</param>
    public static void Note(object what, string? message = null)
    {
        if (Environment.GetEnvironmentVariable("BOUND_FOLDER") is not { } folder) return;
        var error = what as Exception;
        var more = error?.Data.Cast<System.Collections.DictionaryEntry>().Select(one => $"{one.Key}: {one.Value}") ?? [];
        File.AppendAllText($"{folder}-crash.log", $"{DateTime.Now:HH:mm:ss.fff}, {step}: {message}, 0x{error?.HResult:X8}\n{what}\n{string.Join('\n', more)}\n");
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        step = "making the window";
        window = new MainWindow();
        step = "making the icon";
        // Files arrive without a window too, so closing it only hides it.
        window.AppWindow.Closing += (_, closing) =>
        {
            closing.Cancel = !isEnding;
            window.AppWindow.Hide();
            WaitForCalm();
        };
        calm = window.DispatcherQueue.CreateTimer();
        (calm.Interval, calm.IsRepeating) = (TimeSpan.FromSeconds(20), false);
        calm.Tick += (_, _) => StartAgain();
        hidden = new HiddenWindow();
        tray = new Tray(hidden, () => Soon(() => Open([])), Menu);
        window.News += () =>
        {
            tray.Call(window.Now?.Home?.Menu.Waiting is null ? "Bound" : "Bound, a file is waiting");
            // While a file moves, that's all the time.
            WaitForCalm();
        };
        tray.Asked += () => Soon(WaitForCalm);
        OnlyOne.Listen(hidden, files => Soon(() => Open(files)), chosen => Soon(() => Answer(chosen)));
        Power.Listen(hidden, () => Soon(window.Woke), () =>
        {
            // Windows ends Bound once it has its answer.
            var isDone = new ManualResetEventSlim();
            Soon(() => { Quit(); isDone.Set(); });
            isDone.Wait(3000);
        });
        // The window needn't wait for that.
        Task.Run(() => Notices.Listen(chosen => Soon(() => Answer(chosen))));
        step = "opening the window";
        if (!Program.IsQuiet) Open(Program.Files);
        step = "running";
#if TESTING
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
        calm!.Stop();
        wasOpen = true;
        window!.AppWindow.Show();
        var handle = WindowNative.GetWindowHandle(window);
        if (IsIconic(handle) != 0) ShowWindow(handle, 9);
        window.Activate();
        SetForegroundWindow(handle);
        if (files.Length > 0) window.Take(files);
    }

    private async void Answer(Chosen chosen)
    {
#if TESTING
        Try.Say($"answer: {chosen.Choice}");
#endif
        if (await window!.Answer(chosen)) Open([]);
    }

    private void WaitForCalm()
    {
        if (wasOpen && !window!.AppWindow.IsVisible) calm!.Start();
    }

    /// <summary>
    /// Bound mostly runs without its window, and should need little then. Windows gives back what the window needed only
    /// once its program ends, which is most of it. So a while after the window was closed, and once nothing happens, a new
    /// Bound takes this one's place.
    /// </summary>
    private void StartAgain()
    {
        // With the menu open, it would close under the owner's mouse.
        if (isEnding || tray!.IsAsking || window!.AppWindow.IsVisible || window.IsInUse || window.Now is not { IsIdle: true }) return;
        // Only once for each time that the window was open, so it can't go round in circles.
        wasOpen = false;
        try
        {
            // It waits for this one's end.
            Process.Start(Environment.ProcessPath!, $"{Program.Again} {Environment.ProcessId}").Dispose();
        }
        catch (Exception error)
        {
            Note(error);
            return;
        }
        Quit();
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
