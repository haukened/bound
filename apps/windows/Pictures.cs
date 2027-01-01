using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Foundation;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.FileProperties;
using Windows.Storage.Streams;

namespace Bound;

/// <summary>What a file looks like: its picture, or an icon for its kind.</summary>
internal sealed class Picture
{
    private readonly FontIcon icon;
    private readonly Image image = new() { Stretch = Stretch.UniformToFill };
    private object? shown;

    public Border Root { get; }

    public Picture(double size)
    {
        icon = Part.Icon(Glyph.File);
        (icon.FontSize, icon.IsTextScaleFactorEnabled) = (size * 0.4, false);
        Root = new() { Width = size, Height = size, HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top, Style = Part.Style("Soft"), Child = icon };
    }

    /// <param name="jpeg">Where the picture is, or the picture itself.</param>
    public async void Show(object? jpeg, bool isFolder)
    {
        icon.Glyph = isFolder ? Glyph.Folder : Glyph.File;
        if (jpeg is null || jpeg.Equals(shown)) return;
        shown = jpeg;
        try
        {
            if (jpeg is string path) jpeg = await File.ReadAllBytesAsync(path);
            image.Source = await Pictures.Open((byte[])jpeg);
            Root.Child = image;
        }
        // Without a picture, the icon stays.
        catch (Exception) { }
    }
}

internal static class Pictures
{
    /// <summary>It may come from another device, so it's opened only as what it should be, and never large.</summary>
    public static async Task<ImageSource> Open(byte[] jpeg)
    {
        using var stream = new InMemoryRandomAccessStream();
        await stream.WriteAsync(jpeg.AsBuffer());
        var picture = await BitmapDecoder.CreateAsync(BitmapDecoder.JpegDecoderId, stream);
        if (Math.Max(picture.PixelWidth, picture.PixelHeight) > 2048) throw new InvalidDataException();
        var source = new SoftwareBitmapSource();
        await source.SetBitmapAsync(await picture.GetSoftwareBitmapAsync(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied));
        return source;
    }

    /// <summary>
    /// A small JPEG of a file, up to 64 KiB, or <c>null</c> if Windows has no picture of it. It's made from the
    /// pixels alone, so it has no place or anything else that the original says about itself.
    /// </summary>
    public static async Task<byte[]?> Make(string path)
    {
        if (Directory.Exists(path)) return null;
        try
        {
            var file = await StorageFile.GetFileFromPathAsync(path);
            using var found = await file.GetThumbnailAsync(ThumbnailMode.SingleItem, 320);
#if TESTING
            Try.Say($"Windows' picture of {Path.GetFileName(path)}: {found?.Type}, {found?.Size} bytes");
#endif
            if (found is not { Type: ThumbnailType.Image }) return null;
            var pixels = await (await BitmapDecoder.CreateAsync(found)).GetSoftwareBitmapAsync(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Ignore);
            foreach (var quality in new[] { 0.7f, 0.4f, 0.1f })
                if (await Encode(pixels, quality) is { Length: <= 64 * 1024 } jpeg) return jpeg;
        }
        // A file can go without one.
#if TESTING
        catch (Exception error) { Try.Say($"no picture: {error}"); }
#else
        catch (Exception) { }
#endif
        return null;
    }

    private static async Task<byte[]> Encode(SoftwareBitmap pixels, float quality)
    {
        using var stream = new InMemoryRandomAccessStream();
        var options = new BitmapPropertySet { ["ImageQuality"] = new(quality, PropertyType.Single) };
        var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.JpegEncoderId, stream, options);
        encoder.SetSoftwareBitmap(pixels);
        await encoder.FlushAsync();
        var jpeg = new byte[stream.Size];
        stream.Seek(0);
        await stream.ReadAsync(jpeg.AsBuffer(), (uint)jpeg.Length, InputStreamOptions.None);
        return jpeg;
    }
}
