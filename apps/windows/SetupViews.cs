using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using uniffi.bound_windows;

namespace Bound;

internal sealed class LoadingView(MainWindow window) : View(window);

internal sealed class FailedView : View
{
    public FailedView(MainWindow window) : base(window, "Bound can't open its data")
    {
        Add(Part.Text("Restart this PC, then try again."));
        AddButton("Retry", window.TryAgain, "MainButton");
    }
}

internal sealed class RemovedView : View
{
    private readonly Button again;

    public RemovedView(MainWindow window) : base(window, "This PC was removed")
    {
        Add(Part.Text("Another of your devices removed it."));
        again = AddButton("Start again", () => window.Do(new Act.StartAgain()), "MainButton");
    }

    public override void Show(Shown shown) => again.IsEnabled = !shown.IsBusy;
}

/// <summary>The first start: a new identity, joining one that's on another device, or getting one back.</summary>
internal sealed class SetupView : View
{
    public SetupView(MainWindow window) : base(window)
    {
        var wordmark = new Image { Width = 220, Margin = new(0, 140, 0, 0), HorizontalAlignment = HorizontalAlignment.Center };
        wordmark.SpokenName = "Bound";
        void Draw() => wordmark.Source = new SvgImageSource(new(Path.Combine(
            AppContext.BaseDirectory, "Assets", wordmark.ActualTheme == ElementTheme.Dark ? "wordmark-dark.svg" : "wordmark-light.svg")));
        wordmark.Loaded += (_, _) => Draw();
        wordmark.ActualThemeChanged += (_, _) => Draw();
        Add(wordmark);
        AddButton("Set up", () => window.Go(new Place.NameThis(false)), "MainButton");
        AddButton("Add this PC", () => window.Go(new Place.NameThis(true)));
        AddButton("Use recovery key", () => window.Go(new Place.Recover()));
    }
}

internal sealed class NameView : View
{
    private readonly Field name;
    private readonly Button go;
    private bool isBusy;

    public NameView(MainWindow window, Action<string> named) : base(window, "Name this PC")
    {
        name = AddField("Name", Allow);
        name.Box.Text = "My PC";
        First = name.Box;
        go = AddButton("Continue", () => named(name.Text), "MainButton");
    }

    public override void Show(Shown shown)
    {
        isBusy = shown.IsBusy;
        Allow();
    }

    private void Allow()
    {
        // The first text comes before the button.
        if (go is not null) go.IsEnabled = !isBusy && BoundWindowsMethods.IsUsable(name.Text);
    }
}

/// <summary>The last step of setup: where files go.</summary>
internal sealed class FolderView : View
{
    private readonly FolderRow folder;
    private readonly SwitchRow saves;
    private Choices? choices;

    public FolderView(MainWindow window) : base(window, "Inbox folder")
    {
        folder = new(window);
        saves = SettingsView.SavesAutomatically(window);
        Add(Part.Card(folder.Root), Part.Card(saves.Root, new StartRow().Root));
        AddButton("Continue", () => window.Do(new Act.UseFolder(choices!.Folder)), "MainButton");
    }

    public override void Show(Shown shown)
    {
        choices = shown.Choices;
        folder.Show(choices);
        saves.Show(choices.SavesAutomatically, "Only from your own devices");
    }
}

/// <summary>Shows the recovery words, numbered and read down each column.</summary>
internal sealed class WordsView : View
{
    private readonly string[] words;
    private readonly Grid grid = new() { Padding = new(16), ColumnSpacing = 16, RowSpacing = 6 };

    public override bool IsSecret => true;

    public WordsView(MainWindow window, string[] words, string identity) : base(window, "Recovery key")
    {
        this.words = words;
        var card = Part.Card(grid);
        Add(Part.Text($"Write these {words.Length} words down. Bound can't recover them."), card);
        card.SizeChanged += (_, _) => Arrange(card.ActualWidth / Part.Windows.TextScaleFactor);
        ScrollByKeyboard();
        AddButton("Continue", () => window.Go(new Place.CheckWords()), "MainButton");
        AddButton("Print", () => Paper.PrintKey(window, words, identity));
        AddButton("Later", () => window.Do(new Act.WordsLater()));
    }

    /// <summary>In as many columns as there's room for.</summary>
    private void Arrange(double width)
    {
        var columns = width >= 330 ? 3 : width >= 230 ? 2 : 1;
        if (columns == grid.ColumnDefinitions.Count) return;
        grid.Children.Clear();
        grid.ColumnDefinitions.Clear();
        grid.RowDefinitions.Clear();
        var rows = words.Length / columns;
        for (var column = 0; column < columns; column++) grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        for (var row = 0; row < rows; row++) grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        for (var place = 0; place < words.Length; place++)
        {
            var (number, text) = (Part.Text($"{place + 1}", "Subtitle"), Part.Text(words[place], "Strong"));
            (number.MinWidth, number.TextAlignment, text.TextWrapping) = (20 * Part.Windows.TextScaleFactor, TextAlignment.Right, TextWrapping.NoWrap);
            // A screen reader says both together.
            AutomationProperties.SetAccessibilityView(number, AccessibilityView.Raw);
            text.SpokenName = $"{place + 1} {words[place]}";
            AutomationProperties.SetAutomationId(text, $"word-{place + 1}");
            var word = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { number, text } };
            Grid.SetColumn(word, place / rows);
            Grid.SetRow(word, place % rows);
            grid.Children.Add(word);
        }
    }
}

/// <summary>Asks for three of the words back.</summary>
internal sealed class CheckWordsView : View
{
    private readonly string[] words;
    private readonly int[] asked;
    private readonly Field[] answers;
    private readonly Button go;

    public override bool IsSecret => true;

    public CheckWordsView(MainWindow window, string[] words) : base(window)
    {
        this.words = words;
        var places = Enumerable.Range(0, words.Length).ToArray();
        Random.Shared.Shuffle(places);
        asked = [.. places.Take(3).Order()];
        ShowTitle($"Enter words {asked[0] + 1}, {asked[1] + 1} and {asked[2] + 1}");
        answers = [.. asked.Select(place => AddField($"Word {place + 1}", Allow))];
        First = answers[0].Box;
        go = AddButton("Continue", Check, "MainButton");
        Allow();
    }

    private void Allow() => go.IsEnabled = answers.All(answer => answer.Text != "");

    private void Check()
    {
        var wrong = answers.Where((answer, place) => answer.Text.Trim().ToLowerInvariant() != words[asked[place]]).ToList();
        foreach (var answer in wrong) answer.ShowProblem("Wrong word");
        if (wrong is [var first, ..]) first.Box.Focus(FocusState.Programmatic); else Window.Do(new Act.WordsSaved());
    }
}

/// <summary>Asks for the current words, then swaps them for new ones.</summary>
internal sealed class ReplaceKeyView : View
{
    private readonly Field words;
    private readonly Button replace;
    private bool isBusy;

    public override bool IsSecret => true;

    public ReplaceKeyView(MainWindow window) : base(window, "Replace recovery key")
    {
        Add(Part.Text("Your old recovery key will stop working."));
        words = AddField("Current 24 words", Allow, lines: 5);
        First = words.Box;
        Add(Part.Text("Without these words it can't be replaced. You'd have to set up Bound again.", "Secondary"));
        replace = AddButton("Replace", () => window.Do(new Act.ReplaceRecoveryKey(words.Text)), "MainButton");
    }

    public override void Show(Shown shown)
    {
        isBusy = shown.IsBusy;
        Allow();
    }

    private void Allow() => replace.IsEnabled = !isBusy && HasAll(words.Text);

    public static bool HasAll(string words) => words.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).Length >= 24;
}
