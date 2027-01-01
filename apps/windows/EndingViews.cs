using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>Leads to the choice between two versions of the owner's devices, if there are two.</summary>
internal sealed class ConflictCard
{
    public Border Root { get; }

    public ConflictCard(MainWindow window)
    {
        var row = Row.Opening("Sending paused", () => window.Go(new Place.Conflict()));
        row.Show("Devices changed twice");
        Root = Part.Card(row.Root);
    }

    public void Show(Home home) => Root.IsShown = home.IsInConflict;
}

/// <summary>Two devices made changes while apart. The owner chooses which to keep.</summary>
internal sealed class ConflictView : View
{
    private readonly StackPanel versions = new() { Spacing = 24 };
    private readonly TextBlock note = Part.Text("");
    private readonly Button keep, again;
    private ShownConflict? conflict;
    private bool? keepsThis;

    public ConflictView(MainWindow window) : base(window, "Sending paused, devices changed twice")
    {
        Add(Part.Text("If you didn't make both changes, someone else may have one of your devices.", "Subtitle"), versions, note);
        keep = AddButton("Keep this one", () => window.Go(new Place.Settle(keepsThis == true)), "MainButton");
        again = AddButton("Set up again", SetUpAgain, "RemoveButton");
    }

    private async void SetUpAgain()
    {
        if (await Window.Ask("Set up this PC again?", "Remove it on your other device, then add it again.", "Set up again")) Window.Do(new Act.StartAgain());
    }

    public override void Show(Shown shown)
    {
        if (shown.Home?.Conflict is not { } now) return;
        if (!Same(now, conflict)) Make(now);
        var canChoose = now.ThisDevice.CanKeep || now.Other.CanKeep;
        note.Show(now.Note);
        (keep.IsShown, keep.IsEnabled) = (canChoose, keepsThis is not null);
        (again.IsShown, again.IsEnabled) = (!canChoose, !shown.IsBusy);
    }

    private static bool Same(ShownConflict one, ShownConflict? other) => other is not null && Same(one.ThisDevice, other.ThisDevice) && Same(one.Other, other.Other);
    private static bool Same(ShownVersion one, ShownVersion other) => one.CanKeep == other.CanKeep && one.Changes.SequenceEqual(other.Changes);

    private void Make(ShownConflict now)
    {
        conflict = now;
        // With only one to choose from, there's nothing to click.
        keepsThis = now.ThisDevice.CanKeep == now.Other.CanKeep ? null : now.ThisDevice.CanKeep;
        versions.Children.Clear();
        versions.Children.Add(Version(now.ThisDevice, true));
        versions.Children.Add(Version(now.Other, false));
    }

    private Border Version(ShownVersion version, bool isThis)
    {
        var texts = version.Changes.Select(change => (change.Title, Origin: $"{change.Origin.Text}, {Dates.Moment(change.Origin.Time)}")).ToList();
        var rows = Part.Stack(8, [.. texts.Select(text => Part.Stack(2, Part.Text(text.Title, "Strong"), Part.Text(text.Origin, "Secondary")))]);
        // What can't be kept can't be chosen, but it still says what it is.
        if (!version.CanKeep) return Part.Card(new Border { Padding = new(16, 8, 16, 8), Child = rows });
        var choice = new RadioButton { GroupName = "versions", Content = rows, Style = Part.Style("ChoiceRow"), IsChecked = keepsThis == isThis };
        choice.SpokenName = string.Join(", ", texts.Select(text => $"{text.Title}, {text.Origin}"));
        choice.Checked += (_, _) => (keepsThis, keep.IsEnabled) = (isThis, true);
        return Part.Card(choice);
    }
}

/// <summary>Confirms the choice with the recovery key.</summary>
internal sealed class SettleView : View
{
    private readonly Field words;
    private readonly Button go;
    private bool isBusy;

    public override bool IsSecret => true;

    public SettleView(MainWindow window, bool keepsThis) : base(window, "Enter your 24 words")
    {
        words = AddField("Recovery key", Allow, lines: 5);
        First = words.Box;
        go = AddButton("Continue", () => window.Do(new Act.Settle(keepsThis, words.Text)), "MainButton");
    }

    public override void Show(Shown shown)
    {
        isBusy = shown.IsBusy;
        Allow();
    }

    private void Allow() => go.IsEnabled = !isBusy && ReplaceKeyView.HasAll(words.Text);
}

/// <summary>Says what goes and what stays, before the owner confirms it.</summary>
internal sealed class DeleteIdentityView : View
{
    private readonly Row relay = new("At your relay"), others = new("Your other devices");
    private readonly Button delete;

    public DeleteIdentityView(MainWindow window) : base(window, "Delete your identity?", "Nobody can undo this, not even with your recovery key.")
    {
        var (here, stays) = (new Row("On this PC"), new Row("What stays"));
        here.Show("Your keys, people, history and settings are deleted.");
        relay.Show("Everything about you is deleted, also files that still wait.");
        others.Show("They have the same identity, so it ends for them too. Then delete it on each. To drop only one device, remove it instead.");
        stays.Show("Files saved to your inbox folder, and what people already have from you.");
        Add(Part.Card(here.Root, relay.Root, others.Root), Part.Card(stays.Root));
        delete = AddButton("Delete", () => window.Do(new Act.DeleteIdentity()), "RemoveButton");
    }

    public override void Show(Shown shown)
    {
        relay.Root.IsShown = shown.Home?.Relay is not null;
        others.Root.IsShown = shown.Home?.Devices.Any(device => !device.IsThisDevice) == true;
        delete.IsEnabled = !shown.IsBusy;
    }
}

internal sealed class DeletingView : View
{
    public DeletingView(MainWindow window) : base(window, "Deleting", "Keep Bound open.") => Add(Part.Ring("Deleting"));
}

/// <summary>A relay couldn't delete everything, or Bound was closed meanwhile.</summary>
internal sealed class NotDeletedView : View
{
    private readonly Button[] buttons;

    public NotDeletedView(MainWindow window, RelayLeft[] left) : base(window, "Not deleted yet", left.Length == 0 ? "It didn't finish." : null)
    {
        if (left.Length > 0)
            Add(Part.Card([.. left.Select(relay =>
            {
                var row = new Row(relay.Name);
                row.Show(relay.Why);
                return row.Root;
            })]));
        Add(Part.Text($"If you delete it only on this PC, {(left.Length > 1 ? "these relays keep" : "your relay may keep")} your IDs and waiting files until the operator removes you."));
        buttons =
        [
            AddButton("Try again", () => window.Do(new Act.DeleteIdentity()), "MainButton"),
            AddButton("Delete only on this PC", () => window.Do(new Act.DeleteOnlyHere()), "RemoveButton"),
            AddButton("Cancel", () => window.Do(new Act.StopDeleting())),
        ];
        Cancel = () => window.Do(new Act.StopDeleting());
    }

    public override void Show(Shown shown)
    {
        foreach (var button in buttons) button.IsEnabled = !shown.IsBusy;
    }
}
