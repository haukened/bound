using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;
using uniffi.bound_windows;

namespace Bound;

/// <summary>What the owner chose in a notification: its id, the button's name or "" for the notification itself, and the proof that it's from this Bound.</summary>
internal readonly record struct Chosen(string Id, string Choice, string Proof);

/// <summary>Windows' notifications. The engine decides what's worth one.</summary>
internal static class Notices
{
    public const string Save = "Save", Decline = "Decline", ShowInFolder = "Show in folder";

    private static bool isReady;

    /// <summary>
    /// Has to come before the first notification. <paramref name="chosen"/> is called on another thread. If Bound wasn't
    /// running, Windows starts it, and this is called then.
    /// </summary>
    public static void Listen(Action<Chosen> chosen)
    {
        // Windows has none for programs with administrator rights.
        if (!AppNotificationManager.IsSupported()) return;
        AppNotificationManager.Default.NotificationInvoked += (_, what) =>
        {
            string Said(string name) => what.Arguments.TryGetValue(name, out var value) ? value : "";
            chosen(new(Said("id"), Said("choice"), Said("proof")));
        };
        AppNotificationManager.Default.Register();
        isReady = true;
    }

    /// <summary>What the owner chose, in a Bound that Windows started only to tell it. It should come right away.</summary>
    public static Chosen? Wait()
    {
        var answer = new TaskCompletionSource<Chosen>();
        // Windows can't tell the main thread while that one waits.
        Task.Run(() => Listen(chosen => answer.TrySetResult(chosen))).Wait();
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
        var notice = new AppNotificationBuilder().AddArgument("id", id).AddArgument("choice", "").AddArgument("proof", what.Proof).AddText(what.Title).AddText(what.Text).SetTag(id);
        if (!what.HasSound) notice.MuteAudio();
        string[] buttons = what.Kind switch { NoticeKind.Asks => [Save, Decline], NoticeKind.Saved => [ShowInFolder], _ => [] };
        foreach (var button in buttons) notice.AddButton(new AppNotificationButton(button).AddArgument("id", id).AddArgument("choice", button).AddArgument("proof", what.Proof));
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
