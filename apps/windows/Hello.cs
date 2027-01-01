using Windows.Security.Credentials.UI;

namespace Bound;

/// <summary>Has the owner confirm something with their face, finger or PIN.</summary>
internal static class Hello
{
    public enum Answer
    {
        Confirmed,
        /// <summary>The owner didn't, or Windows couldn't ask just now.</summary>
        Refused,
        /// <summary>This PC can't, or its owner hasn't set up Windows Hello.</summary>
        NotSetUp,
    }

    /// <summary>Windows asks in front of this window.</summary>
    public static async Task<Answer> Ask(nint window, string why) =>
        await UserConsentVerifierInterop.RequestVerificationForWindowAsync(window, why) switch
        {
            UserConsentVerificationResult.Verified => Answer.Confirmed,
            UserConsentVerificationResult.DeviceNotPresent or UserConsentVerificationResult.NotConfiguredForUser
                or UserConsentVerificationResult.DisabledByPolicy => Answer.NotSetUp,
            _ => Answer.Refused,
        };
}
