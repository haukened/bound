using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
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
        AppDomain.CurrentDomain.UnhandledException += (_, what) => Note(what.ExceptionObject);
        InitializeComponent();
        // Windows decides. A build server's never says dark, so the test does.
        if (Environment.GetEnvironmentVariable("BOUND_DARK") is not null) RequestedTheme = ApplicationTheme.Dark;
        // Bound has colors for contrast themes, so Windows needn't put boxes behind its text.
        HighContrastAdjustment = ApplicationHighContrastAdjustment.None;
    }

    /// <summary>Windows only says that the app ended. This says why.</summary>
    private static void Note(object what)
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
        tray = new Tray(hidden, () => Open([]), Quit);
        OnlyOne.Listen(hidden, Open);
        Power.Listen(hidden, window.Woke, Quit);
        if (!Program.IsQuiet) Open(Program.Files);
#if TESTING
        _ = Try.All(window, Environment.GetEnvironmentVariable("BOUND_PICTURE") ?? "");
#endif
    }

    /// <summary>Brings the window forward, with these files to send.</summary>
    private void Open(string[] files)
    {
        window!.AppWindow.Show();
        var handle = WindowNative.GetWindowHandle(window);
        if (IsIconic(handle) != 0) ShowWindow(handle, 9);
        window.Activate();
        SetForegroundWindow(handle);
        if (files.Length > 0) window.Take(files);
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
