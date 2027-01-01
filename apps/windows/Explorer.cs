using Microsoft.UI.Xaml;
using uniffi.bound_windows;
using Windows.ApplicationModel.DataTransfer;
using Windows.ApplicationModel.DataTransfer.ShareTarget;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.FileProperties;
using Windows.Storage.Streams;

namespace Bound;

/// <summary>Files and folders that come from Explorer.</summary>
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

    /// <summary>Takes what's dropped on this part of the window.</summary>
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

    /// <summary>Tells the engine to send these, with the small pictures that Explorer shows for them.</summary>
    public static async Task<Act> Pick(string[] paths) =>
        new Act.Pick(await Task.WhenAll(paths.Select(async path => new Picked(path, await Picture(path)))), null);

    /// <summary>Something that's in no folder, such as a file in a ZIP, has no path and is left out.</summary>
    private static async Task<string[]> Files(DataPackageView data) => !data.Contains(StandardDataFormats.StorageItems)
        ? []
        : [.. (await data.GetStorageItemsAsync()).Select(file => file.Path).Where(path => path != "")];

    /// <summary>A new JPEG, so nothing that the file says about itself is in it.</summary>
    private static async Task<byte[]?> Picture(string path)
    {
        try
        {
            using var small = await (await StorageFile.GetFileFromPathAsync(path)).GetThumbnailAsync(ThumbnailMode.SingleItem, 256);
            // Otherwise it's only the icon of its kind.
            if (small is not { Type: ThumbnailType.Image }) return null;
            using var picture = await (await BitmapDecoder.CreateAsync(small)).GetSoftwareBitmapAsync(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Ignore);
            using var stream = new InMemoryRandomAccessStream();
            var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.JpegEncoderId, stream);
            encoder.SetSoftwareBitmap(picture);
            await encoder.FlushAsync();
            if (stream.Size > 64 << 10) return null;
            var bytes = new byte[stream.Size];
            using var reader = new DataReader(stream.GetInputStreamAt(0));
            await reader.LoadAsync((uint)bytes.Length);
            reader.ReadBytes(bytes);
            return bytes;
        }
        // A folder, or something that Windows can't show. It's sent without a picture.
        catch (Exception) { return null; }
    }
}
