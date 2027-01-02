using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_engine;

namespace Bound;

/// <summary>"Send to": the files and folders that were picked, who can get them, and how long it may take.</summary>
internal sealed class SendView : View
{
    private readonly Picture picture = new(56);
    private readonly TextBlock title = Part.Text("", "Strong"), detail = Part.Text("", "Secondary"), leftOut = Part.Text(""), onlyOwnDevices = Part.Text(""), warning = Part.Text("");
    private readonly TextBlock devicesTitle = Part.Text("Devices", "GroupTitle");
    private readonly StackPanel leftOutGroup, devicesGroup, peopleGroup;
    private readonly Many<Receiver> devices, people;
    private readonly Field search;
    private readonly Border peopleCard;
    private ToSend toSend;
    private readonly ExpiryRow expires;
    private readonly Button send;
    private byte[]? chosen;

    public SendView(MainWindow window, ToSend toSend, uint hours) : base(window, "Send to")
    {
        (this.toSend, chosen) = (toSend, toSend.Receiver);
        var texts = Part.Stack(4, title, detail);
        texts.VerticalAlignment = VerticalAlignment.Center;
        Grid.SetColumn(texts, 1);
        leftOutGroup = Part.Stack(4, leftOut, Part.Text("Links that lead outside, for example.", "Secondary"));
        (devices, people) = (new(receiver => Convert.ToHexString(receiver.Id), Choice), new(receiver => Convert.ToHexString(receiver.Id), Choice));
        devicesGroup = Part.Stack(8, devicesTitle, Part.Card(devices.Root));
        search = new("Search", Find);
        peopleCard = Part.Card(people.Root);
        peopleGroup = Part.Stack(8, Part.Text("People", "GroupTitle"), onlyOwnDevices, search.Root, peopleCard, warning);
        expires = new("Expires", chosen => expires!.Show(chosen));
        expires.Show(hours);
        Add(
            new Grid { ColumnSpacing = 16, ColumnDefinitions = { new() { Width = GridLength.Auto }, new() { Width = new(1, GridUnitType.Star) } }, Children = { picture.Root, texts } },
            leftOutGroup, devicesGroup, peopleGroup, Part.Card(expires.Root));
        send = AddButton("Send", () => window.Do(new Act.Send(chosen!, expires.Hours, toSend.Pick)), "MainButton");
        AddCancel(() => window.Do(new Act.Unpick()));
    }

    private (FrameworkElement, Action<Receiver>) Choice(Receiver receiver)
    {
        var row = new Row(receiver.Name, receiver.Kind switch { ReceiverKind.Any => Glyph.Devices, ReceiverKind.Person => Glyph.Person, _ => Glyph.Phone });
        // The choice around it has the space already.
        row.Line.Padding = new(0);
        row.Line.MinHeight = 24;
        var choice = new RadioButton { GroupName = "receivers", Content = row.Root, Style = Part.Style("ChoiceRow"), IsChecked = IsChosen(receiver) };
        choice.Checked += (_, _) =>
        {
            chosen = receiver.Id;
            send.IsEnabled = true;
            warning.Show(receiver.Warning);
        };
        return (choice, now =>
        {
            row.Show(now.Problem ?? now.Detail, now.Added is { } added ? $"Added {Dates.Shown(Dates.Of(added))}" : null);
            choice.IsEnabled = CanGet(now);
            choice.SpokenName = (now.Problem ?? now.Detail) is { Length: > 0 } more ? $"{now.Name}, {more}" : now.Name;
        });
    }

    private bool CanGet(Receiver receiver) => receiver.Problem is null && (receiver.Kind != ReceiverKind.Person || toSend.OnlyOwnDevices is null);

    /// <summary>Whoever is chosen stays there.</summary>
    private void Find()
    {
        var found = People.Where(person => person.Name.Contains(search.Text.Trim(), StringComparison.CurrentCultureIgnoreCase) || IsChosen(person));
        people.Show(found);
        peopleCard.IsShown = people.Root.Children.Count > 0;
    }

    private IEnumerable<Receiver> People => toSend.Receivers.Where(receiver => receiver.Kind == ReceiverKind.Person);

    private bool IsChosen(Receiver receiver) => chosen is not null && receiver.Id.AsSpan().SequenceEqual(chosen);

    public override void Show(Shown shown)
    {
        if (shown.ToSend is null) return;
        toSend = shown.ToSend;
        picture.Show(toSend.Thumbnail, toSend.HasFolder);
        title.Show(toSend.Title);
        detail.Show(toSend.Detail);
        leftOutGroup.IsShown = toSend.LeftOut is not null;
        leftOut.Show(toSend.LeftOut);
        var count = People.Count();
        devices.Show(toSend.Receivers.Where(receiver => receiver.Kind != ReceiverKind.Person));
        onlyOwnDevices.Show(toSend.OnlyOwnDevices);
        // Fewer are found at a glance.
        search.Root.IsShown = count > 8;
        Find();
        warning.Show(toSend.Receivers.FirstOrDefault(IsChosen)?.Warning);
        devicesGroup.IsShown = count < toSend.Receivers.Length;
        // With nobody else, there's nothing to tell apart.
        devicesTitle.IsShown = peopleGroup.IsShown = count > 0;
        send.IsEnabled = !shown.IsBusy && toSend.Receivers.Any(receiver => CanGet(receiver) && IsChosen(receiver));
    }
}

/// <summary>Nothing can be encrypted for a person yet, so the files have to stay until it can.</summary>
internal sealed class WaitsView : View
{
    public WaitsView(MainWindow window, Problem waits) : base(window, waits.Title)
    {
        if (waits.Detail is { } detail) Add(Part.Text(detail));
        AddCancel(() => window.Do(new Act.Unpick()));
    }
}
