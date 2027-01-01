using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Says when the PC wakes, and when Windows wants Bound to end.</summary>
internal static class Power
{
    public static void Listen(HiddenWindow window, Action woke, Action ending)
    {
        // A PC that only rests with its screen off tells just those who ask. Locking it isn't sleep: files go on.
        RegisterSuspendResumeNotification(window.Handle, 0);
        window.Heard += (message, one, _) =>
        {
            const uint power = 0x218, wokeUp = 0x12, ends = 0x16;
            if (message == power && one == wokeUp) woke();
            // For signing out, and for updating Bound.
            if (message == ends && one != 0) ending();
        };
    }

    [DllImport("user32.dll")]
    private static extern nint RegisterSuspendResumeNotification(nint window, uint how);
}
