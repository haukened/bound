using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Bound runs once. A second start tells the first one which files it got, and ends.</summary>
internal static unsafe class OnlyOne
{
    private const uint CopyData = 0x4a;

    private static Mutex? mutex;

    /// <summary>Whether this is the first. If it isn't, the first one has the files now, and may come forward.</summary>
    public static bool IsFirst(string[] files)
    {
        // Another Bound may be just starting, or just ending.
        for (var tries = 0; tries < 100; tries++)
        {
            mutex = new Mutex(false, @"Local\Bound", out var isNew);
            if (isNew) return true;
            mutex.Dispose();
            if (FindWindowW(HiddenWindow.Kind, null) is var window and not 0)
            {
                Tell(window, files);
                return false;
            }
            Thread.Sleep(100);
        }
        return false;
    }

    private static void Tell(nint window, string[] files)
    {
        GetWindowThreadProcessId(window, out var process);
        AllowSetForegroundWindow(process);
        var text = string.Join('\0', files);
        fixed (char* start = text)
        {
            var data = new Data { Size = (uint)text.Length * sizeof(char), Start = start };
            SendMessageTimeoutW(window, CopyData, 0, &data, 0, 10_000, out _);
        }
    }

    /// <summary>Calls <paramref name="started"/> with the files of each later start.</summary>
    public static void Listen(HiddenWindow window, Action<string[]> started) =>
        window.Heard += (message, _, two) =>
        {
            if (message != CopyData) return;
            var data = (Data*)two;
            started(new string(data->Start, 0, (int)data->Size / sizeof(char)).Split('\0', StringSplitOptions.RemoveEmptyEntries));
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
