#if TESTING
using Microsoft.Windows.AppNotifications;
using uniffi.bound_windows;

namespace Bound;

/// <summary>
/// Uses the parts that the window doesn't use yet, and shows screens that are hard to bring about, so that the test on
/// a build server can see them in the finished program. What people get doesn't have this.
/// </summary>
internal static class Try
{
    private static readonly string? log = Environment.GetEnvironmentVariable("BOUND_TRY");

    public static void Say(string what)
    {
        if (log is not null) File.AppendAllText(log, what + "\n");
    }

    public static async Task All(MainWindow window, string picture)
    {
        if (log is null) return;
        Say($"installed: {Program.IsInstalled}");
        await Part("start with Windows", async () =>
            $"{await StartWithWindows.Ask()}, turned on {await StartWithWindows.Turn(true)}, turned off {await StartWithWindows.Turn(false)}");
        await Part("picture", async () => $"{((Act.Pick)await Explorer.Pick([picture])).Files[0].Thumbnail?.Length} bytes");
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
        foreach (var (name, pretends) in Screens())
        {
            window.Pretend(pretends);
            // The test takes this away once it has a picture.
            var file = log + ".screen";
            File.WriteAllText(file, name);
            while (File.Exists(file)) await Task.Delay(100);
        }
        window.Pretend(null);
        Say("done");
    }

    private static (string, Func<Shown, Shown>)[] Screens()
    {
        static Func<Shown, Shown> Adding(Purpose purpose, AddingStep step) => shown => shown with { Adding = new(purpose, Entry.Type, step) };
        static Func<Shown, Shown> Home(Func<Home, Home> change) => shown => shown.Home is { } home ? shown with { Home = change(home) } : shown;
        return
        [
            ("failed", shown => shown with { Stage = Stage.Failed }),
            ("removed", shown => shown with { Stage = Stage.Removed }),
            ("person", Adding(Purpose.Person, new AddingStep.Asking("Add Anna?", "You can send each other files.", "Add"))),
            ("approve", Adding(Purpose.OwnDevice, new AddingStep.WaitingFor("My iPhone"))),
            ("connecting", Adding(Purpose.OwnDevice, new AddingStep.Connecting())),
            ("ended", Adding(Purpose.OwnDevice, new AddingStep.Ended(new("Not added, code expired", null), true))),
            ("added", shown => shown with { Adding = new(Purpose.OwnDevice, Entry.ShowCode, new AddingStep.Added("My iPhone", [.. shown.Home!.Devices.Where(one => !one.IsThisDevice)])) }),
            ("conflict", Home(home => home with { IsInConflict = true, RecoveryKeySaved = false })),
            ("files", Home(home => home with
            {
                Files = [.. home.Files.Select((file, place) => place switch
                {
                    0 => file with { Name = "A name that is much longer than any line in this window could ever be.txt", Status = "Sending", Moved = new(0.4, "1.2 MB of 3 MB"), Place = null, IsOver = false },
                    1 => file with { Status = "Not saved, folder missing", NeedsFolder = true, IsSending = false, Place = null, HasFailed = true },
                    _ => file,
                })],
            })),
            ("people", shown => shown with
            {
                ToSend = new("3 files and folders", "12 MB", null, "2 items won't be sent", true, null,
                [
                    new([1], "Any of my devices", "Save it on the one you want", ReceiverKind.Any, null),
                    new([2], "My iPhone", "Nearby", ReceiverKind.Device, null),
                    new([3], "Anna", "", ReceiverKind.Person, "Can't get folders"),
                ]),
            }),
            ("problem", shown => shown with { Problem = new("Not sent, names too long", "Use shorter names or fewer folders inside each other.") }),
        ];
    }

    private static async Task Part(string name, Func<Task<string>> part)
    {
        try { Say($"{name}: {await part()}"); }
        catch (Exception error) { Say($"{name}: failed, {error}"); }
    }
}
#endif
