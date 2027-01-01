using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Windows.ApplicationModel;
using Windows.ApplicationModel.Activation;

namespace Bound;

/// <summary>Finds out why Bound was started before anything of its window is loaded.</summary>
internal static class Program
{
    /// <summary>Bound starts itself with this and its process's number, to go on without its window.</summary>
    public const string Again = "--again";

    /// <summary>The files it was started with.</summary>
    public static string[] Files { get; private set; } = [];

    /// <summary>Windows started it when its owner signed in or chose something in a notification, or Bound did, so nobody asked for the window.</summary>
    public static bool IsQuiet { get; private set; }

    /// <summary>Otherwise it runs from a folder, and some parts of Windows aren't for it.</summary>
    public static bool IsInstalled { get; } = GetCurrentPackageFullName(out _, 0) != 15700;

    [STAThread]
    private static void Main(string[] words)
    {
        AppDomain.CurrentDomain.UnhandledException += (_, what) => App.Note(what.ExceptionObject);
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Files = Explorer.Files(words);
        // The main thread mustn't wait for Windows, so another one does.
        if (IsInstalled) Task.Run(AskWindows).Wait();
        // Windows starts programs with this if one of their notifications was used and it can't reach them.
        var isForNotice = words.Any(word => word.StartsWith("----AppNotificationActivated:"));
        var isAgain = words is [Again, _];
        if (isAgain && !OnlyOne.HasEnded(int.Parse(words[1]))) return;
        IsQuiet |= isForNotice || isAgain;
        if (!OnlyOne.IsFirst(Files, isForNotice, isAgain)) return;
        Application.Start(start =>
        {
            SynchronizationContext.SetSynchronizationContext(new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            new App();
        });
    }

    [WinRT.DynamicWindowsRuntimeCast(typeof(ShareTargetActivatedEventArgs))]
    private static async Task AskWindows()
    {
        var why = AppInstance.GetActivatedEventArgs();
        IsQuiet = why?.Kind == ActivationKind.StartupTask;
        if (why is ShareTargetActivatedEventArgs share) Files = await Explorer.Files(share.ShareOperation);
    }

    [DllImport("kernel32.dll")]
    private static extern int GetCurrentPackageFullName(out uint length, nint name);
}
