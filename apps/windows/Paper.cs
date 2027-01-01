using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Printing;
using Windows.Foundation;
using Windows.Graphics.Printing;
using Windows.UI.Text;

namespace Bound;

/// <summary>Pages to print. They're always black on white, and Bound never writes them to a file.</summary>
internal static class Paper
{
    /// <summary>What the last page waits for. Windows has one place for it in each window.</summary>
    private static TypedEventHandler<PrintManager, PrintTaskRequestedEventArgs>? waits;

    public static void PrintKey(MainWindow window, string[] words, string identity)
    {
        var columns = new Grid { ColumnSpacing = 24 };
        foreach (var column in Enumerable.Range(0, 3))
        {
            var lines = new StackPanel { Spacing = 12 };
            foreach (var place in Enumerable.Range(column * 8, 8))
            {
                var number = Text($"{place + 1}", 18);
                (number.Width, number.TextAlignment) = (28, TextAlignment.Right);
                lines.Children.Add(new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { number, Text(words[place], 18, FontWeights.SemiBold) } });
            }
            Grid.SetColumn(lines, column);
            columns.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            columns.Children.Add(lines);
        }
        Print(window, "Bound recovery key", "Anyone with these words can control your devices in Bound. Keep this page somewhere safe.", columns, identity);
    }

    /// <summary>The words alone don't say where the relay is.</summary>
    public static void PrintRelay(MainWindow window, string address, string identity) =>
        Print(window, "Bound relay", "If you lose all your devices, you need this address and your recovery key. Keep both somewhere safe.",
            Text(address, 18, FontWeights.SemiBold), identity);

    private static TextBlock Text(string text, double size, FontWeight? weight = null) => new()
    {
        Text = text, FontSize = size, FontWeight = weight ?? FontWeights.Normal, TextWrapping = TextWrapping.Wrap,
        Foreground = new SolidColorBrush(Colors.Black), IsTextScaleFactorEnabled = false,
    };

    /// <summary>Opens Windows' own window for printing.</summary>
    private static async void Print(MainWindow window, string title, string detail, UIElement content, string identity)
    {
        var id = Text(identity, 12);
        id.FontFamily = new("Consolas");
        // It fits both A4 and US Letter.
        var sheet = new Border
        {
            Width = 595, Height = 792, Padding = new(54), Background = new SolidColorBrush(Colors.White), RequestedTheme = ElementTheme.Light,
            Child = Part.Stack(24, Text(title, 28, FontWeights.Bold), Text(detail, 14), content, Part.Stack(4, Text("Identity ID", 12), id)),
        };
        var page = new Viewbox { Child = sheet };
        var document = new PrintDocument();
        document.Paginate += (_, now) =>
        {
            var size = now.PrintTaskOptions.GetPageDescription(0).PageSize;
            (page.Width, page.Height) = (size.Width, size.Height);
            document.SetPreviewPageCount(1, PreviewPageCountType.Final);
        };
        document.GetPreviewPage += (_, now) => document.SetPreviewPage(now.PageNumber, page);
        document.AddPages += (_, _) =>
        {
            document.AddPage(page);
            document.AddPagesComplete();
        };
        var source = document.DocumentSource;
        try
        {
            var printers = PrintManagerInterop.GetForWindow(window.Handle);
            if (waits is not null) printers.PrintTaskRequested -= waits;
            TypedEventHandler<PrintManager, PrintTaskRequestedEventArgs>? mine = null;
            mine = (_, asks) => asks.Request.CreatePrintTask(title, now => now.SetSource(source)).Completed += (_, end) => window.DispatcherQueue.TryEnqueue(() =>
            {
                // Also if the owner cancelled. The page can have the recovery words, so it doesn't stay until the next one.
                printers.PrintTaskRequested -= mine!;
                if (waits == mine) waits = null;
                if (end.Completion == PrintTaskCompletion.Failed) Fail(window);
            });
            waits = mine;
            printers.PrintTaskRequested += mine;
            try { await PrintManagerInterop.ShowPrintUIForWindowAsync(window.Handle); }
            catch
            {
                printers.PrintTaskRequested -= mine;
                waits = null;
                throw;
            }
        }
        // Windows can't print now, or has its window open already.
        catch (Exception error)
        {
            App.Note(error);
            Fail(window);
        }
    }

    private static void Fail(MainWindow window) => _ = window.Ask("Not printed", null, null);
}
