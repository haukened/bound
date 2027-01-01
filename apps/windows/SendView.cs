using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>"Send to": the files and folders that were picked, who can get them, and how long it may take.</summary>
internal sealed class SendView : View
{
    private readonly Picture picture = new(56);
    private readonly TextBlock title = Part.Text("", "Strong"), detail = Part.Text("", "Secondary"), leftOut = Part.Text("");
    private readonly TextBlock devicesTitle = Part.Text("Devices", "GroupTitle");
    private readonly StackPanel leftOutGroup, devicesGroup, peopleGroup;
    private readonly Many<Receiver> devices, people;
    private readonly ExpiryRow expires;
    private readonly Button send;
    private byte[]? chosen;

    public SendView(MainWindow window, ToSend toSend, uint hours) : base(window, "Send to")
    {
        chosen = toSend.Receiver;
        var texts = Part.Stack(4, title, detail);
        texts.VerticalAlignment = VerticalAlignment.Center;
        Grid.SetColumn(texts, 1);
        leftOutGroup = Part.Stack(4, leftOut, Part.Text("Links that lead outside, for example.", "Secondary"));
        (devices, people) = (new(receiver => Convert.ToHexString(receiver.Id), Choice), new(receiver => Convert.ToHexString(receiver.Id), Choice));
        devicesGroup = Part.Stack(8, devicesTitle, Part.Card(devices.Root));
        peopleGroup = Part.Group("People", Part.Card(people.Root));
        expires = new("Expires", chosen => expires!.Show(chosen));
        expires.Show(hours);
        Add(
            new Grid { ColumnSpacing = 16, ColumnDefinitions = { new() { Width = GridLength.Auto }, new() { Width = new(1, GridUnitType.Star) } }, Children = { picture.Root, texts } },
            leftOutGroup, devicesGroup, peopleGroup, Part.Card(expires.Root));
        send = AddButton("Send", () => window.Do(new Act.Send(chosen!, expires.Hours)), "MainButton");
        AddCancel(() => window.Do(new Act.Unpick()));
    }

    private (FrameworkElement, Action<Receiver>) Choice(Receiver receiver)
    {
        var row = new Row(receiver.Name, receiver.Kind switch { ReceiverKind.Any => Glyph.Devices, ReceiverKind.Person => Glyph.Person, _ => Glyph.Phone });
        // The choice around it has the space already.
        ((Grid)row.Root).Padding = new(0);
        ((Grid)row.Root).MinHeight = 24;
        var choice = new RadioButton { GroupName = "receivers", Content = row.Root, Style = Part.Style("ChoiceRow"), IsChecked = IsChosen(receiver) };
        choice.Checked += (_, _) =>
        {
            chosen = receiver.Id;
            send.IsEnabled = true;
        };
        return (choice, now =>
        {
            row.Show(now.Problem ?? now.Detail);
            choice.IsEnabled = now.Problem is null;
            choice.SpokenName = (now.Problem ?? now.Detail) is { Length: > 0 } more ? $"{now.Name}, {more}" : now.Name;
        });
    }

    private bool IsChosen(Receiver receiver) => chosen is not null && receiver.Id.AsSpan().SequenceEqual(chosen);

    public override void Show(Shown shown)
    {
        if (shown.ToSend is not { } toSend) return;
        picture.Show(toSend.Thumbnail, toSend.HasFolder);
        title.Show(toSend.Title);
        detail.Show(toSend.Detail);
        leftOutGroup.IsShown = toSend.LeftOut is not null;
        leftOut.Show(toSend.LeftOut);
        var persons = toSend.Receivers.Where(receiver => receiver.Kind == ReceiverKind.Person).ToList();
        devices.Show(toSend.Receivers.Where(receiver => receiver.Kind != ReceiverKind.Person));
        people.Show(persons);
        devicesGroup.IsShown = persons.Count < toSend.Receivers.Length;
        // With nobody else, there's nothing to tell apart.
        devicesTitle.IsShown = peopleGroup.IsShown = persons.Count > 0;
        send.IsEnabled = !shown.IsBusy && toSend.Receivers.Any(receiver => receiver.Problem is null && IsChosen(receiver));
    }
}
