using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>The owner's relay and whether it can be reached, or the way to add one.</summary>
internal sealed class RelayCard
{
    private readonly Row first = new("Add a relay"), add, open;

    public Border Root { get; }

    public RelayCard(MainWindow window)
    {
        add = Row.Opening("Add a relay", () => window.Do(new Act.AddRelay()));
        open = Row.Opening("Relay", () => window.Go(new Place.Relay()));
        // The relay is for the day when all devices are lost, and only the key helps then.
        first.Show("Save your recovery key first");
        Root = Part.Card(first.Root, add.Root, open.Root);
    }

    public void Show(Home? home)
    {
        var (relay, isKeySaved) = (home?.Relay, home?.RecoveryKeySaved == true);
        open.Root.IsShown = relay is not null;
        open.Show(value: relay?.Status);
        add.Root.IsShown = relay is null && isKeySaved;
        first.Root.IsShown = relay is null && !isKeySaved;
    }
}

internal sealed class RelayView : View
{
    private readonly Row address = new("Address"), status = new("Status"), storage = new("Storage");
    private readonly TextBlock help = Part.Text(""), note = Part.Text("");
    private readonly Button remove;
    private ShownRelay? relay;

    public RelayView(MainWindow window) : base(window, "Relay")
    {
        Add(Part.Card(address.Root, status.Root, storage.Root), help, note);
        remove = AddButton("Remove", Remove, "RemoveButton");
    }

    private async void Remove()
    {
        if (relay is { } now && await Window.Ask(now.RemoveTitle, now.RemoveDetail, "Remove")) Window.Do(new Act.RemoveRelay());
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { Relay: { } now } home) return;
        if (now.State == RelayState.Online && relay?.State != RelayState.Online) Window.Do(new Act.AskRelayUsage());
        relay = now;
        address.Show(value: now.Address);
        status.Show(value: now.Status);
        storage.Root.IsShown = now.Storage is not null;
        storage.Show(value: now.Storage);
        help.Show(now.Help);
        note.Show(now.Note);
        (remove.IsShown, remove.IsEnabled) = (home.CanChangeDevices, !shown.IsBusy);
    }
}

/// <summary>Takes the code that a relay shows.</summary>
internal sealed class RelayCodeView : View
{
    private readonly Field code;
    private readonly Button go;

    public RelayCodeView(MainWindow window, bool isOffered) : base(window, "Add a relay")
    {
        code = AddField("Code from your relay", Allow, lines: 4);
        First = code.Box;
        go = AddButton("Continue", () =>
        {
            code.SayAgain();
            window.Do(new Act.TakeRelayCode(code.Text));
        }, "MainButton");
        AddCancel(() => window.Do(new Act.StopAddingRelay()), isOffered ? "Skip" : "Cancel");
        Allow();
    }

    public override void Show(Shown shown) => code.Say((shown.AddingRelay?.Step as AddingRelayStep.Code)?.Problem);

    private void Allow() => go.IsEnabled = !string.IsNullOrWhiteSpace(code.Text);
}

/// <summary>Asks whether to use the relay that the code is from.</summary>
internal sealed class UseRelayView : View
{
    private readonly Button use;

    public UseRelayView(MainWindow window, AddingRelayStep.Asking asks) : base(window, asks.Title, asks.Detail)
    {
        use = AddButton("Use", () => window.Do(new Act.AnswerRelay(true)), "MainButton");
        AddCancel(() => window.Do(new Act.AnswerRelay(false)));
    }

    public override void Show(Shown shown) => use.IsEnabled = !shown.IsBusy;
}

internal sealed class RelayAddedView : View
{
    public RelayAddedView(MainWindow window, AddingRelayStep.Added added, string identity) : base(window, "Relay added", added.Address)
    {
        Add(Part.Text(added.Detail));
        AddButton("Done", () => window.Do(new Act.StopAddingRelay()), "MainButton");
        AddButton("Print", () => Paper.PrintRelay(window, added.Address, identity));
    }
}

// Getting the identity back after losing every device.

/// <summary>Takes the recovery words.</summary>
internal sealed class RecoverView : View
{
    private readonly Field words;
    private readonly Button go;

    public override bool IsSecret => true;

    public RecoverView(MainWindow window) : base(window, "Enter your 24 words")
    {
        words = AddField("Recovery key", Allow, lines: 5);
        First = words.Box;
        go = AddButton("Continue", () =>
        {
            // A typo is found here, before the relay hears anything.
            if (BoundWindowsMethods.AreRecoveryWords(words.Text)) window.Go(new Place.FindDevices(words.Text)); else words.ShowProblem("Wrong words");
        }, "MainButton");
        Allow();
    }

    private void Allow() => go.IsEnabled = ReplaceKeyView.HasAll(words.Text);
}

/// <summary>Asks where the relay is, and finds the owner's devices there.</summary>
internal sealed class FindDevicesView : View
{
    private readonly Field address;
    private readonly Button go;
    private bool isBusy;

    public FindDevicesView(MainWindow window, string words)
        : base(window, "Enter your relay's address", "Your relay has a list of your devices. Without a relay, you have to set up Bound again.")
    {
        address = AddField("Address", Allow);
        First = address.Box;
        go = AddButton("Continue", () =>
        {
            address.SayAgain();
            window.Do(new Act.FindDevices(words, address.Text));
        }, "MainButton");
    }

    public override void Show(Shown shown)
    {
        isBusy = shown.IsBusy;
        address.Say((shown.Recovery as RecoveryStep.Asking)?.AddressProblem);
        Allow();
    }

    private void Allow() => go.IsEnabled = !isBusy && address.Text != "";
}

/// <summary>The owner's old devices, to remove those that are lost while this PC joins.</summary>
internal sealed class LostDevicesView : View
{
    private readonly Button go;

    public LostDevicesView(MainWindow window, FoundDevice[] devices, string name) : base(window, "Remove lost devices", "They won't get any more of your files.")
    {
        var lost = devices.ToList();
        Add(Part.Card([.. devices.Select(device =>
        {
            SwitchRow? row = null;
            row = new(device.Name, isLost =>
            {
                if (isLost) lost.Add(device); else lost.Remove(device);
                row!.Show(isLost);
            });
            row.Show(true);
            return row.Root;
        })]));
        go = AddButton("Continue", () => window.Do(new Act.Recover(name, [.. lost.Select(device => device.Id)])), "MainButton");
    }

    public override void Show(Shown shown) => go.IsEnabled = !shown.IsBusy;
}

internal sealed class RecoveredView : View
{
    public RecoveredView(MainWindow window) : base(window, "Recovered")
    {
        Add(Part.Text("Files that were waiting are gone. Send them again."));
        AddButton("Done", () => window.Do(new Act.StopRecovering()), "MainButton");
    }
}
