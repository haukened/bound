using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;
using VirtualKey = Windows.System.VirtualKey;

namespace Bound;

/// <summary>One screen: a title, one column of content, and its buttons. The main button is the last one, as on the Mac.</summary>
internal abstract class View
{
    private readonly TextBlock title = Part.Text("", "ScreenTitle"), subtitle = Part.Text("", "Subtitle");
    private readonly List<Button> all = [];
    private readonly StackPanel buttons = new() { Orientation = Orientation.Horizontal, Spacing = 8, HorizontalAlignment = HorizontalAlignment.Right };
    private readonly ScrollViewer scroller;
    private readonly Grid footer;
    private Button? main;

    public Grid Root { get; } = new();

    protected MainWindow Window { get; }

    /// <summary>What's between the title and the buttons.</summary>
    protected StackPanel Column { get; } = new() { Spacing = 24, MaxWidth = 560, Padding = new(32, 8, 32, 16) };

    /// <summary>What gets the keyboard first. Otherwise the main button does.</summary>
    protected TextBox? First { get; init; }

    /// <summary>Whether the owner can type something here.</summary>
    public bool HasFields => First is not null;

    /// <summary>What Escape does, unless it goes back.</summary>
    public Action? Cancel { get; protected set; }

    /// <summary>Whether it has recovery words, which stay out of pictures of the screen.</summary>
    public virtual bool IsSecret => false;

    /// <summary>What a screen reader hears news from.</summary>
    public FrameworkElement Voice => title;

    /// <summary>What a screen reader says once this screen is there.</summary>
    public string Spoken => $"{title.Text} {(subtitle.IsShown ? subtitle.Text : "")}".Trim();

    protected View(MainWindow window, string title = "", string? subtitle = null)
    {
        Window = window;
#if TESTING
        Try.Made(this);
#endif
        Column.Children.Add(Part.Stack(4, this.title, this.subtitle));
        ShowTitle(title, subtitle);
        // By itself, a column that's narrower than the window wouldn't be in its middle.
        scroller = new() { Content = new Grid { Children = { Column } } };
        footer = new() { MaxWidth = 560, Padding = new(32, 8, 32, 24), Children = { buttons } };
        Grid.SetRow(footer, 1);
        Root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        Root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        Root.Children.Add(scroller);
        Root.Children.Add(footer);
        footer.SizeChanged += (_, _) => Arrange();
    }

    /// <summary>Another screen takes its place.</summary>
    public virtual void Left() { }

    /// <summary>Shows how things are now.</summary>
    public virtual void Show(Shown shown) { }

    protected void ShowTitle(string title, string? subtitle = null)
    {
        this.title.Show(title);
        this.subtitle.Show(subtitle);
    }

    protected void StyleTitle(string title, string subtitle) => (this.title.Style, this.subtitle.Style) = (Part.Style(title), Part.Style(subtitle));

    protected void Add(params UIElement[] parts)
    {
        foreach (var part in parts) Column.Children.Add(part);
    }

    /// <summary>Adds a button. Add the main one first.</summary>
    protected Button AddButton(string title, Action pressed, string style = "SoftButton")
    {
        var button = Part.Button(title, pressed, style);
        if (style == "MainButton") main = button;
        buttons.Children.Insert(0, button);
        all.Insert(0, button);
        return button;
    }

    /// <summary>Adds a button that Escape presses too.</summary>
    protected void AddCancel(Action pressed, string title = "Cancel")
    {
        AddButton(title, pressed);
        Cancel = pressed;
    }

    /// <summary>A field in which Return presses the main button.</summary>
    protected Field AddField(string label, Action changed, int lines = 1)
    {
        var field = new Field(label, changed, lines);
        field.Box.KeyDown += (_, key) =>
        {
            if (key.Key != VirtualKey.Enter || main is not { IsEnabled: true }) return;
            key.Handled = true;
            new Microsoft.UI.Xaml.Automation.Peers.ButtonAutomationPeer(main).Invoke();
        };
        Add(field.Root);
        return field;
    }

    /// <summary>Lets the keyboard scroll a screen that has only text.</summary>
    protected void ScrollByKeyboard()
    {
        scroller.IsTabStop = true;
        scroller.SpokenName = title.Text;
    }

    public void TakeKeyboard()
    {
        var last = all.LastOrDefault(button => button.IsShown && button.IsEnabled);
        ((Control?)First ?? last)?.Focus(FocusState.Programmatic);
        First?.SelectAll();
    }

    /// <summary>Puts the buttons below each other if there's no room for a line.</summary>
    public void Arrange()
    {
        var shown = all.Where(button => button.IsShown).ToList();
        foreach (var button in shown) button.Measure(new(double.PositiveInfinity, double.PositiveInfinity));
        var fits = shown.Sum(button => button.DesiredSize.Width + 8) - 8 <= footer.ActualWidth - 64;
        buttons.Orientation = fits ? Orientation.Horizontal : Orientation.Vertical;
        buttons.HorizontalAlignment = fits ? HorizontalAlignment.Right : HorizontalAlignment.Stretch;
        foreach (var button in shown) button.HorizontalAlignment = fits ? HorizontalAlignment.Right : HorizontalAlignment.Stretch;
    }
}
