using Windows.ApplicationModel;

namespace Bound;

/// <summary>Whether Windows starts Bound when its owner signs in. Only an installed Bound can have that.</summary>
internal static class StartWithWindows
{
    /// <summary>What Windows says now, or <c>null</c> if this Bound isn't installed.</summary>
    public static async Task<StartupTaskState?> Ask() => Program.IsInstalled ? (await Find()).State : null;

    /// <summary>Returns how it is then. If the owner turned it off in Windows' settings, only they can turn it on there.</summary>
    public static async Task<StartupTaskState?> Turn(bool isOn)
    {
        if (!Program.IsInstalled) return null;
        var task = await Find();
        if (isOn) return await task.RequestEnableAsync();
        task.Disable();
        return task.State;
    }

    /// <summary>The name is in Package.appxmanifest too.</summary>
    private static async Task<StartupTask> Find() => await StartupTask.GetAsync("Start");
}
