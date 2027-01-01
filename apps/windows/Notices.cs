using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;

namespace Bound;

/// <summary>Windows' notifications. What's worth one is decided elsewhere.</summary>
internal static class Notices
{
    /// <summary>
    /// Has to come before the first notification. <paramref name="chosen"/> gets the notification's id, and the
    /// button's name or "" for the notification itself. It's called on another thread. If Bound wasn't running,
    /// Windows starts it, and this is called then.
    /// </summary>
    public static void Listen(Action<string, string> chosen)
    {
        AppNotificationManager.Default.NotificationInvoked += (_, what) => chosen(what.Arguments["id"], what.Arguments["choice"]);
        AppNotificationManager.Default.Register();
    }

    /// <summary>One with the same id takes the other's place. An id has up to 64 characters.</summary>
    public static void Show(string id, string title, string text, params string[] buttons)
    {
        var notice = new AppNotificationBuilder().AddArgument("id", id).AddArgument("choice", "").AddText(title).AddText(text).SetTag(id);
        foreach (var button in buttons) notice.AddButton(new AppNotificationButton(button).AddArgument("id", id).AddArgument("choice", button));
        AppNotificationManager.Default.Show(notice.BuildNotification());
    }

    public static void Remove(string id) => _ = AppNotificationManager.Default.RemoveByTagAsync(id);
}
