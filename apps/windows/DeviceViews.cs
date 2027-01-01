using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>This PC, then the owner's other devices, then the recovery key.</summary>
internal sealed class DevicesView : View
{
    private readonly Row paused = new("Sending paused"), key;
    private readonly Many<ShownDevice> devices;
    private readonly Border pausedCard;
    private readonly Button add;
    private bool isKeySaved;

    public DevicesView(MainWindow window) : base(window, "Devices")
    {
        devices = Rows(window);
        paused.Show("Devices changed twice");
        pausedCard = Part.Card(paused.Root);
        key = KeyRow(window, () => isKeySaved);
        Add(pausedCard, Part.Card(devices.Root), Part.Card(key.Root));
        add = AddButton("Add a device", () => window.Do(new Act.AddDevice()), "MainButton");
    }

    public static Many<ShownDevice> Rows(MainWindow window) => new(MainWindow.IdOf, device =>
    {
        var id = MainWindow.IdOf(device);
        var row = device.IsThisDevice ? new Row("This PC", Glyph.Pc) : Row.Opening(device.Name, () => window.Go(new Place.Device(id)), Glyph.Phone);
        return (row.Root, device => row.Show(device.IsOutdated ? "Not updated" : device.InHardware ? null : "Software keys", device.IsNearby ? "Nearby" : null));
    });

    /// <summary>Opens the words until they're saved. Afterwards, it replaces them.</summary>
    public static Row KeyRow(MainWindow window, Func<bool> isSaved) => Row.Opening("Recovery key", () =>
    {
        if (isSaved()) window.Go(new Place.ReplaceKey()); else window.Do(new Act.ShowWords());
    });

    public override void Show(Shown shown)
    {
        if (shown.Home is not { } home) return;
        isKeySaved = home.RecoveryKeySaved;
        pausedCard.IsShown = home.IsInConflict;
        devices.Show(home.Devices);
        key.Show(value: isKeySaved ? "Saved" : "Not saved");
        add.IsShown = home.CanChangeDevices;
    }
}

/// <summary>One of the owner's other devices.</summary>
internal sealed class DeviceView : View
{
    private readonly string id;
    private readonly Row contact = new("Last contact"), added = new("Added"), software = new("Software keys");
    private readonly SwitchRow sends, receives, usesRelay;
    private readonly TextBlock isLimited = Part.Text("This PC has limits, so it can't change your devices. Use another one.");
    private readonly Button send, remove;
    private ShownDevice? device;

    public DeviceView(MainWindow window, string id) : base(window)
    {
        this.id = id;
        sends = new("Can send", on => Limit(device! with { Sends = on }));
        receives = new("Can receive", on => Limit(device! with { Receives = on }));
        usesRelay = new("Can use a relay", on => Limit(device! with { UsesRelay = on }));
        Add(Part.Card(contact.Root, added.Root, software.Root), Part.Card(sends.Root, receives.Root, usesRelay.Root), isLimited);
        send = AddButton("Send", () => { }, "MainButton");
        window.MakeSend(send, () => device?.Id);
        remove = AddButton("Remove", () => window.RemoveDevice(device!), "RemoveButton");
    }

    private void Limit(ShownDevice wanted) => Window.Do(new Act.Limit(wanted.Id, wanted.Sends, wanted.Receives, wanted.UsesRelay));

    public override void Show(Shown shown)
    {
        if (shown.Home is not { } home || home.Devices.FirstOrDefault(device => MainWindow.IdOf(device) == id) is not { } now) return;
        device = now;
        ShowTitle(now.Name);
        contact.Root.IsShown = now.IsNearby || now.LastContact is not null;
        contact.Show(value: now.IsNearby ? "Nearby" : now.LastContact is { } last ? Dates.Contact(last) : null);
        added.Show(value: Dates.Shown(Dates.Of(now.Added)));
        software.Root.IsShown = !now.InHardware;
        var canChange = home.CanChangeDevices && !shown.IsBusy;
        sends.Show(now.Sends, isEnabled: canChange);
        receives.Show(now.Receives, isEnabled: canChange);
        usesRelay.Show(now.UsesRelay, now.UsesRelay ? null : "Only sends and receives nearby", canChange);
        isLimited.IsShown = !home.CanChangeDevices;
        send.IsShown = home.CanSend && now.Receives;
        send.IsEnabled = !home.IsInConflict;
        (remove.IsShown, remove.IsEnabled) = (home.CanChangeDevices, canChange);
    }
}
