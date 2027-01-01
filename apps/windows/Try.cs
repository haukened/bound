using Microsoft.Windows.AppNotifications;

namespace Bound;

/// <summary>
/// Uses the parts that the window doesn't use yet, so that the test on a build server can see that they work in the
/// finished program. Each goes from here once the window has it.
/// </summary>
internal static class Try
{
    public static async Task All(nint window)
    {
        if (Environment.GetEnvironmentVariable("BOUND_TRY") is not { } log) return;
        void Say(string what) => File.AppendAllText(log, what + "\n");
        async Task Part(string name, Func<Task<string>> part)
        {
            try { Say($"{name}: {await part()}"); }
            catch (Exception error) { Say($"{name}: failed, {error}"); }
        }
        Say($"installed: {Program.IsInstalled}");
        await Part("start with Windows", async () =>
            $"{await StartWithWindows.Ask()}, turned on {await StartWithWindows.Turn(true)}, turned off {await StartWithWindows.Turn(false)}");
        await Part("notice", async () =>
        {
            Notices.Listen((id, choice) => Say($"chosen: {id} '{choice}'"));
            Notices.Show("first", "From My iPhone", "Photo.heic", "Save", "Decline");
            Notices.Show("second", "Sent to My iPhone", "Notes.txt");
            await Task.Delay(1000);
            Notices.Remove("second");
            await Task.Delay(1000);
            return $"{AppNotificationManager.IsSupported()}, {AppNotificationManager.Default.Setting}, {(await AppNotificationManager.Default.GetAllAsync()).Count} there";
        });
        await Part("hello", async () => $"{await Hello.Ask(window, "Show your recovery key")}");
    }
}
