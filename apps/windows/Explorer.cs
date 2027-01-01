using Microsoft.UI.Xaml;
using Windows.ApplicationModel.DataTransfer;
using Windows.ApplicationModel.DataTransfer.ShareTarget;

namespace Bound;

/// <summary>Files that come from Explorer. Each way gives their paths, and folders' too.</summary>
internal static class Explorer
{
    /// <summary>What Bound was started with.</summary>
    public static string[] Files(string[] words) => [.. words.Where(Path.Exists).Select(Path.GetFullPath)];

    /// <summary>What was shared with Bound in Windows' own Share window.</summary>
    public static async Task<string[]> Files(ShareOperation share)
    {
        share.ReportStarted();
        var files = await Files(share.Data);
        share.ReportCompleted();
        return files;
    }

    /// <summary>Takes files that are dropped on this part of the window.</summary>
    public static void TakeDrops(UIElement area, Action<string[]> dropped)
    {
        area.AllowDrop = true;
        area.DragOver += (_, drag) =>
        {
            if (!drag.DataView.Contains(StandardDataFormats.StorageItems)) return;
            drag.AcceptedOperation = DataPackageOperation.Copy;
            drag.DragUIOverride.Caption = "Drop to send";
        };
        area.Drop += async (_, drop) =>
        {
            if (await Files(drop.DataView) is { Length: > 0 } files) dropped(files);
        };
    }

    /// <summary>Something that's in no folder, such as a file in a ZIP, has no path and is left out.</summary>
    private static async Task<string[]> Files(DataPackageView data) => !data.Contains(StandardDataFormats.StorageItems)
        ? []
        : [.. (await data.GetStorageItemsAsync()).Select(file => file.Path).Where(path => path != "")];
}
