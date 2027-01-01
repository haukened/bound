#if TESTING
using Microsoft.Windows.AppNotifications;
using uniffi.bound_windows;

namespace Bound;

/// <summary>
/// Uses the parts that the window doesn't use yet, so that the test on a build server can see that they work in the
/// finished program. Each goes from here once the window has it. What people get doesn't have this.
/// </summary>
internal static class Try
{
    private static readonly string? log = Environment.GetEnvironmentVariable("BOUND_TRY");

    public static void Say(string what)
    {
        if (log is not null) File.AppendAllText(log, what + "\n");
    }

    public static async Task All(string picture)
    {
        if (log is null) return;
        Say($"installed: {Program.IsInstalled}");
        await Part("start with Windows", async () =>
            $"{await StartWithWindows.Ask()}, turned on {await StartWithWindows.Turn(true)}, turned off {await StartWithWindows.Turn(false)}");
        await Part("picture", async () => $"{((Act.Pick)await Explorer.Pick([picture])).Files[0].Thumbnail?.Length} bytes, " +
            $"{(await (await Windows.Storage.StorageFile.GetFileFromPathAsync(picture)).GetThumbnailAsync(Windows.Storage.FileProperties.ThumbnailMode.SingleItem, 256))?.Type}");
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
        Say("done");
    }

    private static async Task Part(string name, Func<Task<string>> part)
    {
        try { Say($"{name}: {await part()}"); }
        catch (Exception error) { Say($"{name}: failed, {error}"); }
    }
}
#endif
