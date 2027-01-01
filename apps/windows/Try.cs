#if TESTING
using System.Diagnostics;
using System.Runtime.InteropServices;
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
            var file = new Notice([1], false, NoticeKind.Saved, "Received from My iPhone", "Photo.heic", false);
            Notices.Show(file);
            Notices.Show(file with { File = [2] });
            await Task.Delay(1000);
            Notices.Remove(Notices.IdOf([2], false));
            await Task.Delay(1000);
            var there = (await AppNotificationManager.Default.GetAllAsync()).Count;
            Notices.RemoveAll();
            return $"{AppNotificationManager.IsSupported()}, {AppNotificationManager.Default.Setting}, {there} there";
        });
        if (await Pictures.Make(picture) is { } jpeg) File.WriteAllBytes(photo, jpeg);
        foreach (var (name, pretends) in Screens())
        {
            (opens, last) = (null, null);
            window.GoHome();
            window.Pretend(shown =>
            {
                var pretended = pretends(shown);
                // A screen can only be opened once what it's about is there.
                if (opens != last) window.DispatcherQueue.TryEnqueue(() => window.Go((last = opens)!));
                return pretended;
            });
            // The test takes this away once it has a picture.
            var file = log + ".screen";
            File.WriteAllText(file, name);
            while (File.Exists(file)) await Task.Delay(100);
        }
        window.Pretend(null);
        window.GoHome();
        Say("done");
    }

    private static readonly string photo = log + ".jpg";
    private static Place? opens, last;

    private static Home People(Home home, Place? place)
    {
        opens = place;
        static ShownPerson One(byte id, string name) =>
            new([id], name, name, null, null, null, false, false, true, 1_790_000_000, true, 1_795_000_000, "bound.example.com", "2 devices", null, [], "You can't send each other files any more. Files already saved stay.");
        return home with
        {
            People = new("Sam", false, true,
            [
                One(1, "Anna") with { Status = "Sending paused", NeedsApproval = true, CanSend = false, Paused = new("Sending to Anna paused", "The device that added Anna was removed or limited.") },
                One(2, "Anna") with { Status = "Added a device", NewName = "Anna B", News = new("Added a device", 1_795_000_000), Changes = [new("Device added", 1_795_000_000), new("Recovery key replaced", 1_790_000_000)] },
            ], "Keep Anna?", false, null),
        };
    }

    private static Home Conflict(Home home, string? note, bool canKeep, Place place)
    {
        opens = place;
        return home with
        {
            IsInConflict = true,
            Conflict = new(
                new([new("Removed My Mac", new("On this PC", 1_795_000_000))], true),
                new([new("Added My iPad", new("On My iPhone", 1_795_000_500)), new("Replaced recovery key", new("With recovery key", 1_795_000_900))], canKeep), note),
        };
    }

    private static Home Relay(Home home, RelayState state, string status, string? help, Place? place)
    {
        opens = place;
        return home with { Relay = new("bound.example.com", state, status, help, "1.2 of 20 GB", null, "Remove bound.example.com?", "Your devices can then send only when they're near each other.") };
    }

    private static Func<Shown, Shown> Lost(Place place) => shown =>
    {
        opens = place;
        return shown with { Stage = Stage.New, Home = null, Recovery = new RecoveryStep.Found([new([1], "My iPhone"), new([2], "My Mac"), new([3], "Unnamed device")]) };
    };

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
            ("approve-person", Adding(Purpose.Person, new AddingStep.WaitingFor("Anna"))),
            ("connecting", Adding(Purpose.OwnDevice, new AddingStep.Connecting())),
            ("ended", Adding(Purpose.OwnDevice, new AddingStep.Ended(new("Not added, code expired", null), true))),
            ("added", shown => shown with { Adding = new(Purpose.OwnDevice, Entry.ShowCode, new AddingStep.Added("My iPhone", [.. shown.Home!.Devices.Where(one => !one.IsThisDevice)])) }),
            ("home", Home(home => home with
            {
                IsInConflict = true,
                RecoveryKeySaved = false,
                Files = [.. home.Files.Select((file, place) => place switch
                {
                    0 => file with { Name = "A name that is much longer than any line in this window could ever be.txt", Status = "Sending", Moved = new(0.4, "1.2 MB of 3 MB"), Place = null, IsOver = false },
                    1 => file with { Status = "Not saved, folder missing", NeedsFolder = true, IsSending = false, Place = null, HasFailed = true },
                    2 => file with { Name = "Covered.jpg", Status = "Photo, 2 MB", Other = "Anna", Asks = true, IsSending = false, HasPreview = true, Preview = null, Place = null },
                    3 => file with { Name = "Photo.jpg", Status = "Photo, 2 MB", Other = "Anna", Asks = true, IsSending = false, HasPreview = true, Preview = photo, Place = null },
                    _ => file,
                })],
            })),
            ("send", shown => shown with
            {
                ToSend = new("3 items", "12 MB", null, "2 items will be left out", true, null,
                [
                    new([1], "Any of my devices", "Save it on the one you want", ReceiverKind.Any, null, null, null),
                    new([2], "My iPhone", "Nearby", ReceiverKind.Device, null, null, null),
                    new([3], "Anna", "", ReceiverKind.Person, null, null, null),
                ], "Folders only go to your own devices. Compress it to send it to a person.", null),
            }),
            ("send-many", shown => shown with
            {
                ToSend = new("Photo.jpg", "2 MB", null, null, false, [3],
                [
                    new([2], "My iPhone", "Nearby", ReceiverKind.Device, null, null, null),
                    new([3], "Anna", "", ReceiverKind.Person, null, 1_790_000_000, "Anna has no relay. Open Bound near each other."),
                    new([4], "Anna", "", ReceiverKind.Person, "Sending paused, needs your approval", 1_780_000_000, null),
                    .. Enumerable.Range(5, 8).Select(number => new Receiver([(byte)number], $"Person {number}", "", ReceiverKind.Person, null, null, null)),
                ], null, null),
            }),
            ("waits", shown => shown with { ToSend = new("Photo.jpg", "2 MB", null, null, false, null, [], null, new("Not sent, waiting for Anna's devices", "Open Bound near each other, with its latest version on both. Leave this open until then.")) }),
            ("people", Home(home => People(home, new Place.People()))),
            ("person-paused", Home(home => People(home, new Place.Person("01")))),
            ("person-news", Home(home => People(home, new Place.Person("02")))),
            ("person-devices", Home(home => People(home, new Place.PersonDevices("02")))),
            ("approve-people", Home(home => People(home, new Place.ApprovePeople()))),
            ("check-people", Home(home => home with { People = People(home, null).People with { NeedsCheck = true } })),
            ("added-person", Home(home => home with { People = People(home, null).People with { JustAdded = new([2], "Anna", [[1]]) } })),
            ("conflict", Home(home => Conflict(home, null, true, new Place.Conflict()))),
            ("conflict-one", Home(home => Conflict(home, "Only the version with the newest recovery key can be kept.", false, new Place.Conflict()))),
            ("settle", Home(home => Conflict(home, null, true, new Place.Settle(true)))),
            ("relay", Home(home => Relay(home, RelayState.Online, "Online", null, new Place.Relay()))),
            ("relay-refused", Home(home => Relay(home, RelayState.Refused, "Not allowed", "Remove the relay, then add it again with a new code.", new Place.Relay()))),
            ("relay-unknown", Home(home => Relay(home, RelayState.Unknown, "Doesn't know you", null, null))),
            ("relay-settings", Home(home => Relay(home, RelayState.Offline, "Offline", null, new Place.Settings()))),
            ("words", shown => shown with { Words = [.. Enumerable.Repeat("abandon", 23), "art"] }),
            ("relay-use", shown => shown with { AddingRelay = new(true, new AddingRelayStep.Asking("Use bound.example.com?", "It keeps files until your devices get them. It can't read them.")) }),
            ("relay-added", shown => shown with { AddingRelay = new(true, new AddingRelayStep.Added("bound.example.com", "If you lose all your devices, you need this address and your recovery key.")) }),
            ("recover-name", Lost(new Place.FindDevices(""))),
            ("recover-lost", Lost(new Place.LostDevices("My PC"))),
            ("recovered", shown => shown with { Recovery = new RecoveryStep.Recovered() }),
            ("deleting", shown => shown with { Deletion = new Deletion.Running() }),
            ("not-deleted", shown => shown with { Deletion = new Deletion.Stopped([new("bound.example.com", "Offline")]) }),
            ("problem", shown => shown with { Problem = new("Not sent, names too long", "Use shorter names or fewer folders inside each other.") }),
        ];
    }

    private static readonly List<(string Name, WeakReference Screen)> made = [];

    public static void Made(View screen) => made.Add((screen.GetType().Name, new(screen)));

    /// <summary>Measures what the window takes, and what closing it gives back. Then it ends Bound.</summary>
    public static async Task Close(MainWindow window)
    {
        if (Environment.GetEnvironmentVariable("BOUND_CLOSE") is null) return;
        static async Task Settle(string when)
        {
            await Task.Delay(2000);
            await Task.Run(() => { Memory.Collect(); GC.WaitForPendingFinalizers(); Memory.Collect(); });
            await Task.Delay(1000);
            Measure(when);
        }
        await Settle("CLOSE home");
        foreach (var times in (int[])[1, 2])
        {
            window.Do(new Act.AddDevice());
            await Task.Delay(8000);
            Measure($"CLOSE code {times} is shown");
            window.Do(new Act.StopAdding());
            await Settle($"CLOSE after code {times}");
        }
        foreach (var times in (int[])[1, 2])
        {
            for (var time = 0; time < 20; time++)
            {
                window.Go(new Place.Settings());
                await Task.Delay(100);
                window.GoBack();
                await Task.Delay(100);
            }
            await Settle($"CLOSE after Settings 20 times, {times}");
        }
        window.Go(new Place.Licenses());
        await Task.Delay(2000);
        window.GoBack();
        await Settle("CLOSE after the licenses");
        Microsoft.UI.Xaml.Application.Current.DispatcherShutdownMode = Microsoft.UI.Xaml.DispatcherShutdownMode.OnExplicitShutdown;
        window.AppWindow.Hide();
        await Settle("CLOSE hidden");
        window.Content = null;
        await Settle("CLOSE without content");
        window.Close();
        await Settle("CLOSE closed");
        var next = new Microsoft.UI.Xaml.Window { Content = Bound.Part.Text("Hello") };
        next.Activate();
        await Settle("CLOSE another window");
        next.Close();
        await Settle("CLOSE that closed too");
        Environment.Exit(0);
    }

    /// <summary>Notes what the program's own memory is used for.</summary>
    public static unsafe void Measure(string when)
    {
        if (Environment.GetEnvironmentVariable("BOUND_FOLDER") is not { } folder) return;
        static string MB(double bytes) => $"{bytes / (1 << 20):0.0}";
        using var process = Process.GetCurrentProcess();
        var net = GC.GetGCMemoryInfo();
        var heaps = new nint[64];
        var texts = new List<string>();
        foreach (var heap in heaps.Take((int)GetProcessHeaps(64, heaps)))
        {
            var what = new HeapUse { Size = (uint)sizeof(HeapUse) };
            if (HeapSummary(heap, 0, &what) != 0) texts.Add($"{MB(what.Used)} of {MB(what.Committed)}");
        }
        // All that only this program has, by how large its parts are. What has a guard page is a thread's.
        var (at, large, small, stacks) = (0UL, new Dictionary<ulong, ulong>(), 0UL, 0UL);
        Region region;
        var guarded = new HashSet<ulong>();
        var all = new List<Region>();
        while (VirtualQuery(at, &region, (nuint)sizeof(Region)) != 0)
        {
            if (region is { State: 0x1000, Type: 0x20000 }) all.Add(region);
            if ((region.Protect & 0x100) != 0) guarded.Add(region.Whole);
            at = region.Start + region.Size;
        }
        foreach (var one in all)
        {
            if (guarded.Contains(one.Whole)) stacks += one.Size; else large[one.Whole] = large.GetValueOrDefault(one.Whole) + one.Size;
        }
        foreach (var size in large.Values.Where(size => size < 1 << 20)) small += size;
        File.AppendAllText($"{folder}-memory.log", $"""
            {DateTime.Now:HH:mm:ss} {when}: {MB(process.PrivateMemorySize64)} MB private, {process.Threads.Count} threads, {process.HandleCount} handles
              .NET: {MB(GC.GetTotalMemory(false))} used, {MB(net.TotalCommittedBytes)} kept, {GC.CollectionCount(0)}, {GC.CollectionCount(1)} and {GC.CollectionCount(2)} collections
              Screens not let go of: {string.Join(", ", made.ToArray().Where(one => one.Screen.IsAlive).GroupBy(one => one.Name).Select(one => $"{one.Key} {one.Count()}"))}, of {made.Count}
              Windows' heaps: {string.Join(", ", texts)}
              Stacks: {MB(stacks)}. Parts under 1 MB: {MB(small)}. Larger ones: {string.Join(", ", large.Values.Where(size => size >= 1 << 20).OrderDescending().Select(size => MB(size)))}

            """);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HeapUse
    {
        public uint Size;
        public nuint Used, Committed, Reserved, Most;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Region
    {
        public ulong Start, Whole;
        public uint FirstProtect, Partition;
        public ulong Size;
        public uint State, Protect, Type, End;
    }

    [DllImport("kernel32.dll")]
    private static extern uint GetProcessHeaps(uint count, [Out] nint[] heaps);
    [DllImport("kernel32.dll")]
    private static extern unsafe int HeapSummary(nint heap, uint flags, HeapUse* use);
    [DllImport("kernel32.dll")]
    private static extern unsafe nuint VirtualQuery(ulong at, Region* region, nuint size);

    private static async Task Part(string name, Func<Task<string>> part)
    {
        try { Say($"{name}: {await part()}"); }
        catch (Exception error) { Say($"{name}: failed, {error}"); }
    }
}
#endif
