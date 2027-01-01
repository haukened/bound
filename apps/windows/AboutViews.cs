using Microsoft.UI.Xaml;
using uniffi.bound_windows;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace Bound;

// Long texts that Settings opens.

/// <summary>What Bound is made of. <c>scripts/licenses.py</c> writes the file.</summary>
internal sealed class LicensesView : View
{
    public LicensesView(MainWindow window) : base(window, "Licenses")
    {
        Add(
            Part.Text("Bound is free software under the GNU Affero General Public License 3.0. It comes without any warranty."),
            Part.Button("Source and license", () => _ = Launcher.LaunchUriAsync(new("https://github.com/haukened/bound"))),
            Part.Text("It includes these libraries."));
        ScrollByKeyboard();
        Read();
    }

    private async void Read()
    {
        var (texts, names) = (new List<string>(), new HashSet<int>());
        await Task.Run(() =>
        {
            var all = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Licenses.txt")).ReplaceLineEndings("\n");
            foreach (var license in all.Split("\n" + new string('-', 40) + "\n\n"))
            {
                // Its first paragraph names what it's for. One part for all of a long license would take much memory.
                names.Add(texts.Count);
                texts.AddRange(license.Split("\n\n", StringSplitOptions.RemoveEmptyEntries).Select(paragraph => paragraph.Trim('\n')));
            }
        });
        Add(LongList.Make(texts, 8, place => names.Contains(place) ? "GroupTitle" : "Secondary"));
    }
}

/// <summary>All of the log, before any of it leaves this PC.</summary>
internal sealed class DebugLogView : View
{
    private readonly string file;

    public DebugLogView(MainWindow window, string file) : base(window, "Log")
    {
        this.file = file;
        Add(Part.Text("It has no names, files or addresses. Anyone can read it once it's in a public report."));
        ScrollByKeyboard();
        AddButton("Share", Share, "MainButton");
        Read();
    }

    private async void Read()
    {
        try
        {
            Add(LongList.Make(await Task.Run(() => File.ReadLines(file).ToList()), 4, _ => "LogLine"));
        }
        // It was just deleted, or a new one begins.
        catch (IOException) { }
    }

    /// <summary>Opens Windows' own Share window.</summary>
    private async void Share()
    {
        try
        {
            var log = await StorageFile.GetFileFromPathAsync(ForOthers(file));
            var manager = DataTransferManagerInterop.GetForWindow(Window.Handle);
            void Give(DataTransferManager sender, DataRequestedEventArgs asks)
            {
                manager.DataRequested -= Give;
                asks.Request.Data.Properties.Title = log.Name;
                asks.Request.Data.SetStorageItems(new StorageFile[] { log });
            }
            manager.DataRequested += Give;
            DataTransferManagerInterop.ShowShareUIForWindow(Window.Handle);
        }
        // The file is gone, or Windows can't share now.
        catch (Exception error)
        {
            App.Note(error);
            _ = Window.Ask("Not shared", null, null);
        }
    }

    /// <summary>Windows keeps an installed app's data in a folder of its own, and only that app sees it where it put it.</summary>
    private static string ForOthers(string file)
    {
        if (!Program.IsInstalled) return file;
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var real = Path.Combine(ApplicationData.Current.LocalCacheFolder.Path, "Local", Path.GetRelativePath(local, file));
        return File.Exists(real) ? real : file;
    }
}
