using System.Diagnostics;
using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Bound runs once. A second start tells the first one what it was started for, and ends.</summary>
internal static unsafe class OnlyOne
{
    private const uint CopyData = 0x4a;
    /// <summary>Marks an answer to a notification. Without it, it's files.</summary>
    private const nuint Answer = 1;

    private static Mutex? mutex;

    /// <summary>Whether this is the first. If it isn't, the first one has the files or the answer now.</summary>
    /// <param name="isForNotice">Windows started it only to tell it what the owner chose in a notification.</param>
    /// <param name="isAgain">The one before started it, and has ended. If the owner started another since, that one needn't hear of it.</param>
    public static bool IsFirst(string[] files, bool isForNotice, bool isAgain)
    {
        // Another Bound may be just starting, or just ending.
        for (var tries = 0; tries < 100; tries++)
        {
            mutex = new Mutex(false, @"Local\Bound", out var isNew);
            if (isNew) return true;
            mutex.Dispose();
            if (FindWindowW(HiddenWindow.Kind, null) is var window and not 0)
            {
                if (isAgain) return false;
                // The first one comes forward only if the answer needs that.
                if (!isForNotice) Tell(window, 0, files); else if (Notices.Wait() is { } answer) Tell(window, Answer, [answer.Id, answer.Choice, answer.Proof]);
                return false;
            }
            Thread.Sleep(100);
        }
        return false;
    }

    /// <summary>Waits until the Bound with this number has ended, and returns whether it has.</summary>
    public static bool HasEnded(int id)
    {
        try
        {
            using var old = Process.GetProcessById(id);
            // Windows may have given its number to another program since.
            if (old.ProcessName != "Bound" || old.WaitForExit(60_000)) return true;
        }
        // It's gone already.
        catch (Exception error) when (error is ArgumentException or InvalidOperationException) { return true; }
        App.Note("The Bound before this one doesn't end.");
        return false;
    }

    private static void Tell(nint window, nuint kind, string[] texts)
    {
        GetWindowThreadProcessId(window, out var process);
        AllowSetForegroundWindow(process);
        var text = string.Join('\0', texts);
        fixed (char* start = text)
        {
            var data = new Data { Kind = kind, Size = (uint)text.Length * sizeof(char), Start = start };
            SendMessageTimeoutW(window, CopyData, 0, &data, 0, 10_000, out _);
        }
    }

    /// <summary>Calls <paramref name="started"/> with the files of each later start, or <paramref name="answered"/> as in <see cref="Notices.Listen"/>.</summary>
    public static void Listen(HiddenWindow window, Action<string[]> started, Action<Chosen> answered) =>
        window.Heard += (message, _, two) =>
        {
            if (message != CopyData) return;
            var data = (Data*)two;
            var texts = new string(data->Start, 0, (int)data->Size / sizeof(char)).Split('\0');
#if TESTING
            Try.Say($"started again, kind {data->Kind}");
#endif
            if (data->Kind != Answer) started([.. texts.Where(text => text != "")]); else if (texts is [var id, var choice, var proof]) answered(new(id, choice, proof));
        };

    [StructLayout(LayoutKind.Sequential)]
    private struct Data
    {
        public nuint Kind;
        public uint Size;
        public char* Start;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern nint FindWindowW(string kind, string? title);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(nint window, out uint process);
    [DllImport("user32.dll")]
    private static extern int AllowSetForegroundWindow(uint process);
    [DllImport("user32.dll")]
    private static extern nint SendMessageTimeoutW(nint window, uint message, nuint one, Data* two, uint how, uint wait, out nuint result);
}
