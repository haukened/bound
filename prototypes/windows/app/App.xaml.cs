using Microsoft.UI.Xaml;

namespace Bound;

public partial class App : Application
{
    private Window? window;

    public App()
    {
        UnhandledException += (_, what) => Note(what.Exception);
        AppDomain.CurrentDomain.UnhandledException += (_, what) => Note(what.ExceptionObject);
        InitializeComponent();
        // Bound has colors for contrast themes, so Windows needn't put boxes behind its text.
        // Windows decides. A build server's never says dark, so the test does.
        if (Environment.GetEnvironmentVariable("BOUND_DARK") is not null) RequestedTheme = ApplicationTheme.Dark;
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
        window.Activate();
    }
}
