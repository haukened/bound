using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;
using uniffi.bound_windows;

namespace Bound;

/// <summary>Windows' notifications. The engine decides what's worth one.</summary>
internal static class Notices
{
    public const string Save = "Save", Decline = "Decline", ShowInFolder = "Show in folder";

    private static bool isReady;

    /// <summary>
    /// Has to come before the first notification. <paramref name="chosen"/> gets the notification's id, and the
    /// button's name or "" for the notification itself. It's called on another thread. If Bound wasn't running,
    /// Windows starts it, and this is called then.
    /// </summary>
    public static void Listen(Action<string, string> chosen)
    {
        // Windows has none for programs with administrator rights.
        if (!AppNotificationManager.IsSupported()) return;
        AppNotificationManager.Default.NotificationInvoked += (_, what) => chosen(what.Arguments["id"], what.Arguments["choice"]);
        AppNotificationManager.Default.Register();
        isReady = true;
    }

    /// <summary>What the owner chose, in a Bound that Windows started only to tell it. It should come right away.</summary>
    public static string[]? Wait()
    {
        var answer = new TaskCompletionSource<string[]>();
        // Windows can't tell the main thread while that one waits.
        Task.Run(() => Listen((id, choice) => answer.TrySetResult([id, choice]))).Wait();
        return isReady && answer.Task.Wait(10_000) ? answer.Task.Result : null;
    }

    /// <summary>Whether the owner turned Bound's off in Windows' settings.</summary>
    public static bool AreTurnedOff => isReady && AppNotificationManager.Default.Setting != AppNotificationSetting.Enabled;

    /// <summary>Names the notification about a file.</summary>
    public static string IdOf(byte[] file, bool isSending) => Convert.ToHexString(file) + (isSending ? "s" : "r");

    /// <summary>One about the same file takes the other's place.</summary>
    public static void Show(Notice what)
    {
        if (!isReady) return;
        var id = IdOf(what.File, what.IsSending);
        var notice = new AppNotificationBuilder().AddArgument("id", id).AddArgument("choice", "").AddText(what.Title).AddText(what.Text).SetTag(id);
        if (!what.HasSound) notice.MuteAudio();
        string[] buttons = what.Kind switch { NoticeKind.Asks => [Save, Decline], NoticeKind.Saved => [ShowInFolder], _ => [] };
        foreach (var button in buttons) notice.AddButton(new AppNotificationButton(button).AddArgument("id", id).AddArgument("choice", button));
        AppNotificationManager.Default.Show(notice.BuildNotification());
    }

    public static void Remove(string id)
    {
        if (isReady) _ = AppNotificationManager.Default.RemoveByTagAsync(id);
    }

    public static void RemoveAll()
    {
        if (isReady) _ = AppNotificationManager.Default.RemoveAllAsync();
    }
}
