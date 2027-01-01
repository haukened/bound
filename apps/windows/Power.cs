using System.Runtime.InteropServices;

namespace Bound;

/// <summary>Says when the PC wakes, and when Windows wants Bound to end.</summary>
internal static class Power
{
    public static void Listen(HiddenWindow window, Action woke, Action ending)
    {
        WTSRegisterSessionNotification(window.Handle, 0);
        window.Heard += (message, one, _) =>
        {
            // A PC that only rests with its screen off may not say that it woke. Its owner unlocks it, though.
            const uint power = 0x218, wokeUp = 0x12, session = 0x2b1, unlocked = 8, ends = 0x16;
            if (message == power && one == wokeUp || message == session && one == unlocked) woke();
            // For signing out, and for updating Bound.
            if (message == ends && one != 0) ending();
        };
    }

    [DllImport("wtsapi32.dll")]
    private static extern int WTSRegisterSessionNotification(nint window, uint whose);
}
