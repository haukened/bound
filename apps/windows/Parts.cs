using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.UI.ViewManagement;
using WinRT;

namespace Bound;

// What screens are made of. Each part has its colors and sizes from App.xaml, so that it follows Windows' theme.

/// <summary>Short ways to make parts.</summary>
internal static class Part
{
    public static UISettings Windows { get; } = new();

    /// <summary>Whether text is so large that things go below each other instead of side by side.</summary>
    public static bool HasLargeText => Windows.TextScaleFactor >= 1.5;

    [DynamicWindowsRuntimeCast(typeof(Style))]
    public static Style Style(string name) => (Style)Application.Current.Resources[name];

    [DynamicWindowsRuntimeCast(typeof(DataTemplate))]
    public static DataTemplate Template(string name) => (DataTemplate)Application.Current.Resources[name];

    public static TextBlock Text(string text, string style = "Text") => new() { Text = text, Style = Style(style) };

    public static Button Button(string title, Action pressed, string style = "SoftButton")
    {
        var button = new Button { Content = title, Style = Style(style) };
        button.Click += (_, _) => pressed();
        return button;
    }

    public static FontIcon Icon(string glyph, string style = "Icon") => new() { Glyph = glyph, Style = Style(style) };

    /// <summary>Parts below each other.</summary>
    public static StackPanel Stack(double space, params UIElement[] parts)
    {
        var stack = new StackPanel { Spacing = space };
        foreach (var part in parts) stack.Children.Add(part);
        return stack;
    }

    /// <summary>Shows that something goes on.</summary>
    public static ProgressRing Ring(string name)
    {
        var ring = new ProgressRing { Width = 32, Height = 32, HorizontalAlignment = HorizontalAlignment.Left };
        ring.SpokenName = name;
        return ring;
    }

    /// <summary>A group of rows.</summary>
    public static Border Card(params UIElement[] rows) => new() { Child = Stack(0, rows), Style = Style("Card") };

    /// <summary>A title, and what belongs to it.</summary>
    public static StackPanel Group(string title, UIElement content) => Stack(8, Text(title, "GroupTitle"), content);

    extension(UIElement part)
    {
        public bool IsShown
        {
            get => part.Visibility == Visibility.Visible;
            set => part.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    extension(TextBlock block)
    {
        /// <summary>Shows a text, or nothing at all.</summary>
        public void Show(string? text)
        {
            block.IsShown = !string.IsNullOrEmpty(text);
            // Setting the same again would make a screen reader say it again.
            if (block.IsShown && block.Text != text) block.Text = text;
        }
    }

    extension(DependencyObject part)
    {
        /// <summary>What a screen reader calls it.</summary>
        public string SpokenName
        {
            set { if (AutomationProperties.GetName(part) != value) AutomationProperties.SetName(part, value); }
        }
    }
}

/// <summary>Icons in Windows' own font.</summary>
internal static class Glyph
{
    public const string Back = "\uE72B", Go = "\uE76C", History = "\uE81C", Devices = "\uE772", Settings = "\uE713";
    public const string Pc = "\uE7F8", Phone = "\uE8EA", Person = "\uE77B", People = "\uE716", Folder = "\uE8B7", File = "\uE8A5", Out = "\uE8A7", Warning = "\uE7BA";
}

/// <summary>A row in a card: a name, and below it a status if there is one.</summary>
internal sealed class Row
{
    private readonly TextBlock title, detail = Part.Text("", "Secondary"), value;
    private readonly Button? button;

    /// <summary>What's in the row, and the row itself unless it's a button.</summary>
    public Grid Line { get; } = new() { ColumnSpacing = 16 };

    public FrameworkElement Root => button ?? (FrameworkElement)Line;

    /// <param name="pressed">Makes the whole row a button.</param>
    /// <param name="end">Goes at the end of the line.</param>
    /// <param name="valueStyle">How the value looks, which is at the end of the line or, if text is very large, below the name.</param>
    public Row(string title, string? glyph = null, Action? pressed = null, FrameworkElement? end = null, string valueStyle = "Secondary", string titleStyle = "Strong")
    {
        this.title = Part.Text(title, titleStyle);
        value = Part.Text("", valueStyle);
        var texts = Part.Stack(2, this.title, detail);
        texts.VerticalAlignment = VerticalAlignment.Center;
        void Add(FrameworkElement part, GridLength width)
        {
            Line.ColumnDefinitions.Add(new() { Width = width });
            Grid.SetColumn(part, Line.ColumnDefinitions.Count - 1);
            Line.Children.Add(part);
        }
        if (glyph is not null) Add(Part.Icon(glyph), GridLength.Auto);
        Add(texts, new(1, GridUnitType.Star));
        if (Part.HasLargeText) texts.Children.Add(value); else Add(value, GridLength.Auto);
        value.VerticalAlignment = VerticalAlignment.Center;
        if (end is not null) Add(end, GridLength.Auto);
        if (pressed is null)
        {
            Line.Padding = new(16, 8, 16, 8);
            Line.MinHeight = 40;
        }
        else
        {
            button = Part.Button("", pressed, "RowButton");
            button.Content = Line;
        }
        Show();
    }

    /// <summary>A row that opens something.</summary>
    public static Row Opening(string title, Action pressed, string? glyph = null, string titleStyle = "Strong") =>
        new(title, glyph, pressed, Part.Icon(Glyph.Go, "SmallIcon"), titleStyle: titleStyle);

    /// <summary>Has the row open this menu.</summary>
    public MenuFlyout Menu { set => button!.Flyout = value; }

    /// <param name="title">Leave it out if it stays as it is.</param>
    public void Show(string? detail = null, string? value = null, string? title = null)
    {
        if (title is not null) this.title.Show(title);
        this.detail.Show(detail);
        this.value.Show(value);
        if (button is not null) button.SpokenName = string.Join(", ", new[] { this.title.Text, detail, value }.Where(text => !string.IsNullOrEmpty(text)));
    }
}

/// <summary>A row with a switch. It shows what is, and only asks for what the owner wants.</summary>
internal sealed class SwitchRow
{
    // Windows leaves 12 for the words next to a switch, which these don't have.
    private readonly ToggleSwitch control = new() { OnContent = "", OffContent = "", MinWidth = 0, Margin = new(0, 0, -12, 0) };
    private readonly Row row;
    private bool isOn, isSetting;

    public FrameworkElement Root => row.Root;

    public SwitchRow(string title, Action<bool> wanted)
    {
        row = new(title, end: control);
        control.SpokenName = title;
        control.Toggled += (_, _) =>
        {
            if (isSetting) return;
            var wants = control.IsOn;
            Set(isOn);
            wanted(wants);
        };
    }

    public void Show(bool isOn, string? detail = null, bool isEnabled = true)
    {
        Set(isOn);
        row.Show(detail);
        control.IsEnabled = isEnabled;
    }

    private void Set(bool isOn)
    {
        isSetting = true;
        control.IsOn = this.isOn = isOn;
        isSetting = false;
    }
}

/// <summary>A text field with its label above and any problem below.</summary>
internal sealed class Field
{
    private readonly string label;
    private readonly TextBlock problem = Part.Text("", "Problem");
    /// <summary>The text when the problem was shown or hidden.</summary>
    private string about = "";
    /// <summary>What the engine said last.</summary>
    private string? said;

    public StackPanel Root { get; }

    public TextBox Box { get; } = new() { CornerRadius = new(12), MinHeight = 36, Padding = new(12, 7, 12, 7), IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };

    public string Text => Box.Text;

    /// <param name="lines">More than one makes room for that many.</param>
    public Field(string label, Action changed, int lines = 1)
    {
        this.label = label;
        if (lines > 1)
        {
            Box.TextWrapping = TextWrapping.Wrap;
            Box.MinHeight = lines * 20 * Part.Windows.TextScaleFactor + 16;
        }
        Root = Part.Stack(8, Part.Text(label, "Secondary"), Box, problem);
        ShowProblem(null);
        Box.TextChanged += (_, _) =>
        {
            // Windows tells this late. The problem may already be about this text.
            if (Box.Text != about) ShowProblem(null);
            changed();
        };
    }

    public void ShowProblem(string? text)
    {
        about = Box.Text;
        problem.Show(text);
        Box.SpokenName = text is null ? label : $"{label}, {text}";
    }

    /// <summary>Shows a problem from the engine, until the text changes.</summary>
    public void Say(string? text)
    {
        if (text != said) ShowProblem(said = text);
    }

    /// <summary>Before the engine gets another text. It tells nothing new if that one has the same problem.</summary>
    public void SayAgain() => ShowProblem(said);
}

/// <summary>Many long texts below each other. Only those near what's on the screen are made.</summary>
internal static class LongList
{
    /// <param name="style">How the text in each place looks.</param>
    public static ItemsRepeater Make(List<string> texts, double space, Func<int, string> style)
    {
        var list = new ItemsRepeater { ItemsSource = texts, ItemTemplate = Part.Template("LongText"), Layout = new StackLayout { Spacing = space } };
        list.ElementPrepared += (_, next) => Fill(next, texts, style);
        return list;
    }

    [DynamicWindowsRuntimeCast(typeof(TextBlock))]
    private static void Fill(ItemsRepeaterElementPreparedEventArgs next, List<string> texts, Func<int, string> style)
    {
        var block = (TextBlock)next.Element;
        (block.Style, block.Text) = (Part.Style(style(next.Index)), texts[next.Index]);
    }
}

/// <summary>How much of something is there.</summary>
internal sealed class Progress
{
    private readonly ProgressBar bar = new() { Maximum = 1, Style = Part.Style("Progress") };

    public Border Root { get; }

    // The bar's own track has corners that aren't round.
    public Progress() => Root = new() { CornerRadius = new(3), Child = bar };

    public void Show(double? part, string name)
    {
        Root.IsShown = part is not null;
        bar.Value = part ?? 0;
        bar.SpokenName = name;
    }
}

/// <summary>
/// One part for each of several things. Those that are there already only change, so that the keyboard and a screen
/// reader stay where they are.
/// </summary>
/// <param name="key">Tells one thing from the others, and from itself once it needs another kind of part.</param>
/// <param name="make">Makes the part, and returns it with what shows a change in it.</param>
internal sealed class Many<T>(Func<T, object> key, Func<T, (FrameworkElement, Action<T>)> make)
{
    private readonly List<(object Key, FrameworkElement Part, Action<T> Show)> parts = [];

    public StackPanel Root { get; } = new();

    public void Show(IEnumerable<T> things)
    {
        var place = 0;
        foreach (var thing in things)
        {
            var key1 = key(thing);
            var old = parts.FindIndex(place, part => part.Key.Equals(key1));
            if (old != place)
            {
                (object, FrameworkElement, Action<T>) moved;
                if (old < 0)
                {
                    var (part, show) = make(thing);
                    moved = (key1, part, show);
                }
                else
                {
                    moved = parts[old];
                    parts.RemoveAt(old);
                    Root.Children.RemoveAt(old);
                }
                parts.Insert(place, moved);
                Root.Children.Insert(place, moved.Item2);
            }
            parts[place].Show(thing);
            place++;
        }
        while (parts.Count > place)
        {
            parts.RemoveAt(parts.Count - 1);
            Root.Children.RemoveAt(parts.Count);
        }
    }
}
