using uniffi.bound_windows;
using Windows.Security.Credentials.UI;

namespace Bound;

/// <summary>Has the owner confirm something with their face, finger or PIN.</summary>
internal static class Hello
{
    /// <summary>Windows asks in front of this window. If it can't just now, that's a no.</summary>
    public static async Task<Presence> Ask(nint window, AsksOwner asks)
    {
        UserConsentVerificationResult answer;
        try
        {
            answer = await UserConsentVerifierInterop.RequestVerificationForWindowAsync(window, $"Confirm to {asks.What}");
        }
        catch (Exception error)
        {
            App.Note(error);
            return Presence.Refused;
        }
#if TESTING
        // A build server has nobody to ask. Only builds for the test have this.
        Try.Say($"hello: {answer}");
        if (answer != UserConsentVerificationResult.Canceled) return Presence.Confirmed;
#endif
        return answer switch
        {
            UserConsentVerificationResult.Verified => Presence.Confirmed,
            UserConsentVerificationResult.DeviceNotPresent or UserConsentVerificationResult.NotConfiguredForUser
                or UserConsentVerificationResult.DisabledByPolicy => Presence.NoPin,
            _ => Presence.Refused,
        };
    }
}
