using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>Adding a device or a person, from the code to the result.</summary>
internal static class AddingViews
{
    public static View Make(MainWindow window, Adding adding) => adding.Step switch
    {
        AddingStep.Asking(var title, var detail, var yes) => new AskingView(window, adding, title, detail, yes),
        AddingStep.WaitingFor(var name) => new WaitingView(window, adding, name),
        AddingStep.Connecting or AddingStep.Working => new ConnectingView(window),
        AddingStep.Added(var name, var others) => new AddedView(window, name, others),
        AddingStep.Warning(var title, var detail) => new WarningView(window, adding, title, detail),
        AddingStep.Ended(var problem, var canStartAgain) => new EndedView(window, adding, problem, canStartAgain),
        _ => adding.Entry switch
        {
            Entry.ShowCode => new CodeView(window, adding),
            Entry.ShowDigits => new DigitsView(window, adding),
            _ => new TypingView(window, adding),
        },
    };

    public static bool IsPerson(this Adding adding) => adding.Purpose == Purpose.Person;

    public static string Title(this Adding adding) => adding.IsPerson() ? "Add a person" : "Add a device";

    /// <summary>What's on the other side, as a large icon.</summary>
    public static Border Badge(this Adding adding)
    {
        var icon = Part.Icon(adding.IsPerson() ? Glyph.Person : Glyph.Phone);
        (icon.FontSize, icon.IsTextScaleFactorEnabled) = (28, false);
        return new() { Width = 72, Height = 72, CornerRadius = new(36), HorizontalAlignment = HorizontalAlignment.Left, Style = Part.Style("Soft"), Child = icon };
    }
}

internal sealed class CodeView : View
{
    private readonly MovingCode code = new();

    public CodeView(MainWindow window, Adding adding)
        : base(window, adding.Title(), adding.IsPerson() ? "Scan with Bound on their phone" : "Scan with Bound on your phone")
    {
        // It has its full size from the start.
        Add(code.Root);
        AddButton("Use a code instead", () => window.Do(new Act.ChooseEntry(Entry.ShowDigits)));
        AddCancel(() => window.Do(new Act.StopAdding()));
    }

    public override void Show(Shown shown)
    {
        if (shown.Adding?.Step is AddingStep.Code(var text)) code.Show(text);
    }
}

internal sealed class DigitsView : View
{
    private readonly TextBlock digits = Part.Text("", "Digits");

    public DigitsView(MainWindow window, Adding adding)
        : base(window, "Enter this code", adding.IsPerson() ? "On their device, to add a person." : "On your other device.")
    {
        // Never wider than the window, however large text is.
        Add(new Viewbox { Child = digits, StretchDirection = StretchDirection.DownOnly, MinHeight = 200 });
        AddButton("Show a QR code", () => window.Do(new Act.ChooseEntry(Entry.ShowCode)));
        AddButton("Enter a code", () => window.Do(new Act.ChooseEntry(Entry.Type)));
        AddCancel(() => window.Do(new Act.StopAdding()));
    }

    public override void Show(Shown shown)
    {
        if (shown.Adding?.Step is not AddingStep.Digits(var all)) return;
        digits.Show($"{all[..4]} {all[4..]}");
        digits.SpokenName = string.Join(' ', all.ToCharArray());
    }
}

/// <summary>Eight boxes, split four and four. Goes on by itself after the last digit.</summary>
internal sealed class TypingView : View
{
    private readonly (Border Box, TextBlock Digit)[] boxes = new (Border, TextBlock)[8];
    // The real field is invisible on top, so that the keyboard, pasting and a screen reader work as usual.
    private readonly TextBox field = new() { Opacity = 0, MinHeight = 52, VerticalAlignment = VerticalAlignment.Stretch };

    public TypingView(MainWindow window, Adding adding) : base(window, "Enter code", adding.IsPerson() ? "From the person you're adding." : null)
    {
        var line = new Grid { ColumnSpacing = 4, MaxWidth = 8 * 52 + 12, HorizontalAlignment = HorizontalAlignment.Stretch };
        for (var place = 0; place < 9; place++) line.ColumnDefinitions.Add(new() { Width = place == 4 ? new(8) : new(1, GridUnitType.Star) });
        for (var place = 0; place < 8; place++)
        {
            var digit = Part.Text("", "ScreenTitle");
            (digit.HorizontalAlignment, digit.VerticalAlignment) = (HorizontalAlignment.Center, VerticalAlignment.Center);
            var box = new Border { MinHeight = 52, Child = new Viewbox { Child = digit, StretchDirection = StretchDirection.DownOnly } };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetAccessibilityView(digit, Microsoft.UI.Xaml.Automation.Peers.AccessibilityView.Raw);
            Grid.SetColumn(box, place < 4 ? place : place + 1);
            line.Children.Add(box);
            boxes[place] = (box, digit);
        }
        Grid.SetColumnSpan(field, 9);
        line.Children.Add(field);
        field.SpokenName = "Code, 8 digits";
        field.InputScope = new() { Names = { new() { NameValue = Microsoft.UI.Xaml.Input.InputScopeNameValue.Number } } };
        field.TextChanged += (_, _) => Typed();
        field.GotFocus += (_, _) => Draw();
        field.LostFocus += (_, _) => Draw();
        Draw();
        Add(line);
        First = field;
        AddButton("Show a QR code", () => window.Do(new Act.ChooseEntry(Entry.ShowCode)));
        AddCancel(() => window.Do(new Act.StopAdding()));
    }

    private void Typed()
    {
        var digits = string.Concat(field.Text.Where(char.IsAsciiDigit).Take(8));
        if (digits != field.Text)
        {
            // This comes back here.
            field.Text = digits;
            field.SelectionStart = digits.Length;
            return;
        }
        Draw();
        if (digits.Length == 8) Window.Do(new Act.TypeDigits(digits));
    }

    private void Draw()
    {
        for (var place = 0; place < 8; place++)
        {
            boxes[place].Digit.Text = place < field.Text.Length ? field.Text[place].ToString() : "";
            boxes[place].Box.Style = Part.Style(place == field.Text.Length && field.FocusState != FocusState.Unfocused ? "NextDigitBox" : "DigitBox");
        }
    }
}

internal sealed class ConnectingView : View
{
    public ConnectingView(MainWindow window) : base(window, "Connecting")
    {
        var ring = new ProgressRing { Width = 32, Height = 32, HorizontalAlignment = HorizontalAlignment.Left };
        ring.SpokenName = "Connecting";
        Add(ring);
        AddCancel(() => window.Do(new Act.StopAdding()));
    }
}

/// <summary>Is this the right one?</summary>
internal sealed class AskingView : View
{
    public AskingView(MainWindow window, Adding adding, string title, string? detail, string yes) : base(window, title, detail)
    {
        Column.Children.Insert(0, adding.Badge());
        AddButton(yes, () => window.Do(new Act.Answer(true)), "MainButton");
        AddCancel(() => window.Do(new Act.Answer(false)));
    }
}

internal sealed class WaitingView : View
{
    public WaitingView(MainWindow window, Adding adding, string name) : base(window, adding.IsPerson() ? $"{name} has to approve" : $"Approve on {name}")
    {
        Column.Children.Insert(0, adding.Badge());
        AddCancel(() => window.Do(new Act.StopAdding()));
    }
}

/// <summary>Offers to remove the device that a new one took the place of.</summary>
internal sealed class AddedView : View
{
    public AddedView(MainWindow window, string name, ShownDevice[] others) : base(window, $"{name} added", "Did it replace one of these?")
    {
        Add(Part.Card([.. others.Select(device =>
        {
            var row = new Row(device.Name, pressed: () => window.RemoveDevice(device), valueStyle: "Problem");
            row.Show(value: "Remove");
            return row.Root;
        })]));
        AddButton("Keep all", () => window.Do(new Act.StopAdding()), "MainButton");
    }
}

/// <summary>It didn't work.</summary>
internal sealed class EndedView : View
{
    public EndedView(MainWindow window, Adding adding, Problem problem, bool canStartAgain) : base(window, problem.Title)
    {
        if (problem.Detail is { } detail) Add(Part.Text(detail));
        if (canStartAgain) AddButton("Start again", () => window.Do(new Act.ChooseEntry(adding.Entry)), "MainButton");
        AddCancel(() => window.Do(new Act.StopAdding()), "Close");
    }
}

/// <summary>Bound's one kind of loud warning. It fills the window, and there's no way to go on.</summary>
internal sealed class WarningView : View
{
    public WarningView(MainWindow window, Adding adding, string title, string detail) : base(window, title, detail)
    {
        Root.Style = Part.Style("Warning");
        Column.Padding = new(32, 56, 32, 16);
        StyleTitle("WarningTitle", "WarningText");
        Column.Children.Insert(0, Part.Icon(Glyph.Warning, "WarningIcon"));
        AddButton("Start again", () => window.Do(new Act.ChooseEntry(adding.Entry)), "WarningButton");
    }
}
