using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.bound_windows;

namespace Bound;

/// <summary>Everybody the owner added.</summary>
internal sealed class PeopleView : View
{
    private readonly Row approve;
    private readonly Border approveCard, card;
    private readonly ConflictCard conflict;
    private readonly Many<ShownPerson> people;
    private readonly TextBlock isLimited = Part.Text("This PC has limits, so it can't add people. Use another one.");
    private readonly Button add;

    public PeopleView(MainWindow window) : base(window)
    {
        conflict = new(window);
        approve = Row.Opening("Sending paused", () => window.Go(new Place.ApprovePeople()));
        approve.Show("Some people need your approval");
        approveCard = Part.Card(approve.Root);
        people = new(person => MainWindow.IdOf(person), person =>
        {
            var id = MainWindow.IdOf(person);
            // A name can change, and then the row's has to.
            var row = Row.Opening(person.Name, () => window.Go(new Place.Person(id)), Glyph.Person);
            return (row.Root, person => row.Show(person.Status, person.HasNamesake ? $"Added {Dates.Shown(Dates.Of(person.Added))}" : null, person.Name));
        });
        card = Part.Card(people.Root);
        Add(conflict.Root, approveCard, card, isLimited);
        add = AddButton("Add a person", () => window.Do(new Act.AddPerson()), "MainButton");
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { } home) return;
        var all = home.People.All;
        if (all.Length == 0) ShowTitle("No people", "Add someone who's with you."); else ShowTitle("People");
        conflict.Show(home);
        approveCard.IsShown = home.People.ToApprove is not null;
        card.IsShown = all.Length > 0;
        people.Show(all);
        isLimited.IsShown = !home.People.CanChange;
        add.IsShown = home.People.CanChange;
    }
}

/// <summary>A screen about one person. The window leaves it once they're gone.</summary>
internal abstract class OnePersonView(MainWindow window, string id, string title = "", string? subtitle = null) : View(window, title, subtitle)
{
    protected string Id { get; } = id;

    public sealed override void Show(Shown shown)
    {
        if (shown.Home is { } home && home.People.All.FirstOrDefault(person => MainWindow.IdOf(person) == Id) is { } person) Show(shown, home, person);
    }

    protected abstract void Show(Shown shown, Home home, ShownPerson person);
}

/// <summary>One person, and what can be changed about them.</summary>
internal sealed class PersonView : OnePersonView
{
    private readonly Border pausedCard = Part.Card();
    private readonly StackPanel rows = new();
    private readonly Row sendsThrough = new("Sends through"), files;
    private readonly Button send, remove;
    private ShownPerson? person;
    /// <summary>What decides which rows open something.</summary>
    private (bool, bool, bool)? made;
    private Row paused = new(""), name = new("Name"), newName = new(""), devices = new("Devices");

    public PersonView(MainWindow window, string id) : base(window, id)
    {
        files = Row.Opening("Files", () => window.Go(new Place.PersonFiles(id)));
        Add(pausedCard, Part.Card(rows));
        send = AddButton("Send", () => { }, "MainButton");
        window.MakeSend(send, () => person?.Id);
        remove = AddButton("Remove", () => window.RemovePerson(person!), "RemoveButton");
    }

    private void Make(bool canChange, bool needsApproval, bool hasChanges)
    {
        if (made == (canChange, needsApproval, hasChanges)) return;
        made = (canChange, needsApproval, hasChanges);
        paused = canChange && needsApproval ? Row.Opening("", () => Window.Go(new Place.ApprovePeople())) : new("");
        name = canChange ? Row.Opening("Name", () => Window.Go(new Place.RenamePerson(Id))) : new("Name");
        newName = canChange ? new("", pressed: () => Window.Do(new Act.UseNewName(person!.Id)), valueStyle: "Link") : new("");
        devices = hasChanges ? Row.Opening("Devices", () => Window.Go(new Place.PersonDevices(Id))) : new("Devices");
        pausedCard.Child = paused.Root;
        rows.Children.Clear();
        foreach (var row in new[] { name, newName, sendsThrough, devices, files }) rows.Children.Add(row.Root);
    }

    protected override void Show(Shown shown, Home home, ShownPerson person)
    {
        this.person = person;
        var canChange = home.People.CanChange;
        Make(canChange, person.NeedsApproval, person.Changes.Length > 0);
        ShowTitle(person.Name, person.IsNearby ? "Nearby" : person.LastContact is { } last ? $"Last contact: {Dates.Contact(last)}" : null);
        pausedCard.IsShown = person.Paused is not null;
        if (person.Paused is { } why) paused.Show(why.Detail, title: why.Title);
        name.Show(value: person.Name);
        newName.Root.IsShown = person.NewName is not null;
        newName.Show(value: canChange ? "Use" : null, title: $"Now called {person.NewName}");
        sendsThrough.Show(value: person.SendsThrough);
        devices.Show(person.News is { } news ? $"{news.Text}: {Dates.Contact(news.Time)}" : null, person.Devices);
        var count = home.Files.Count(file => file.Person is { } other && other.AsSpan().SequenceEqual(person.Id));
        files.Root.IsShown = count > 0;
        files.Show(value: $"{count:N0}");
        send.IsShown = person.CanSend;
        send.IsEnabled = !home.IsInConflict;
        (remove.IsShown, remove.IsEnabled) = (canChange, !shown.IsBusy);
    }

    /// <summary>Until then, the row says what's new.</summary>
    public override void Left()
    {
        if (person?.News is not null) Window.Do(new Act.SawPerson(person.Id));
    }
}

/// <summary>What to call somebody, only on the owner's own devices.</summary>
internal sealed class RenamePersonView : OnePersonView
{
    private readonly Field name;
    private readonly Button save, useTheirs;
    private ShownPerson? person;
    private bool isBusy;

    public RenamePersonView(MainWindow window, string id) : base(window, id, "Name", "Only your devices show it.")
    {
        name = AddField("Name", Allow);
        First = name.Box;
        save = AddButton("Save", () => Rename(name.Text), "MainButton");
        useTheirs = AddButton("", () => Rename(null));
    }

    private void Rename(string? name)
    {
        Window.Do(new Act.RenamePerson(person!.Id, name));
        Window.GoBack();
    }

    private void Allow()
    {
        // The first text comes before the button.
        if (save is not null) save.IsEnabled = !isBusy && BoundWindowsMethods.IsUsable(name.Text);
    }

    protected override void Show(Shown shown, Home home, ShownPerson now)
    {
        if (person is null) name.Box.Text = now.Name;
        (person, isBusy) = (now, shown.IsBusy);
        useTheirs.Content = $"Use {now.TheirName}";
        useTheirs.IsShown = now.Name != now.TheirName;
        useTheirs.IsEnabled = !isBusy;
        Allow();
    }
}

/// <summary>What changed about somebody's devices, newest first.</summary>
internal sealed class PersonDevicesView : OnePersonView
{
    private readonly Many<(int, Dated)> changes = new(change => change, change =>
    {
        var row = new Row(change.Item2.Text);
        return (row.Root, change => row.Show(Dates.Contact(change.Item2.Time)));
    });

    public PersonDevicesView(MainWindow window, string id) : base(window, id, "Devices")
    {
        Add(Part.Card(changes.Root));
        ScrollByKeyboard();
    }

    protected override void Show(Shown shown, Home home, ShownPerson person)
    {
        ShowTitle("Devices", person.Name);
        changes.Show(person.Changes.Select((change, place) => (place, change)));
    }
}

/// <summary>People with when they were added, since several can have the same name, and a way to remove each.</summary>
internal sealed class PeopleToRemove(MainWindow window)
{
    private readonly Many<ShownPerson> people = new(person => MainWindow.IdOf(person), person =>
    {
        var row = new Row(person.Name, pressed: () => window.RemovePerson(person), valueStyle: "Problem");
        row.Show($"Added {Dates.Shown(Dates.Of(person.Added))}", "Remove");
        return (row.Root, _ => { });
    });

    private Border? root;

    public Border Root => root ??= Part.Card(people.Root);

    public void Show(IEnumerable<ShownPerson> people)
    {
        this.people.Show(people);
        Root.IsShown = this.people.Root.Children.Count > 0;
    }
}

/// <summary>Confirms the people that a device had added which is gone or limited now.</summary>
internal sealed class ApprovePeopleView : View
{
    private readonly PeopleToRemove people;
    private readonly Button keep;

    public ApprovePeopleView(MainWindow window) : base(window)
    {
        people = new(window);
        Add(people.Root);
        keep = AddButton("", () => window.Do(new Act.ApprovePeople()), "MainButton");
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { People: { ToApprove: { } question } all }) return;
        ShowTitle(question, "The device that added them was removed or limited.");
        var waiting = all.All.Where(person => person.NeedsApproval).ToList();
        people.Show(waiting);
        keep.Content = waiting.Count == 1 ? "Keep" : "Keep all";
        keep.IsEnabled = !shown.IsBusy;
    }
}

/// <summary>After a recovery, the owner looks through their people before anything goes to them.</summary>
internal sealed class CheckPeopleView : View
{
    private readonly PeopleToRemove people;
    private readonly Button keep;
    private int? before;

    public CheckPeopleView(MainWindow window) : base(window, "Your people", "Remove anyone who shouldn't be here.")
    {
        people = new(window);
        Add(people.Root);
        keep = AddButton("Keep all", () => window.Do(new Act.KeepPeople()), "MainButton");
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { } home) return;
        before ??= home.People.All.Length;
        people.Show(home.People.All);
        keep.Content = home.People.All.Length < before ? "Continue" : "Keep all";
        keep.IsEnabled = !shown.IsBusy;
    }
}

/// <summary>Says who was added, and asks whether they took the place of somebody with the same name.</summary>
internal sealed class AddedPersonView : View
{
    private readonly PeopleToRemove people;
    private readonly Button done, send;

    public AddedPersonView(MainWindow window, JustAdded added) : base(window)
    {
        Column.Children.Insert(0, AddingViews.Badge(Glyph.Person));
        people = new(window);
        Add(people.Root);
        done = AddButton("Done", () => window.Do(new Act.FinishAddingPerson()), "MainButton");
        send = AddButton("Send a file", () => { });
        window.MakeSend(send, () => added.Id, () => window.Do(new Act.FinishAddingPerson()));
    }

    public override void Show(Shown shown)
    {
        if (shown.Home is not { People: { JustAdded: { } added } all }) return;
        var others = all.All.Where(person => added.SameName.Any(id => id.AsSpan().SequenceEqual(person.Id))).ToList();
        ShowTitle($"{added.Name} added", others.Count > 0 ? "Did they replace one of these?" : null);
        people.Show(others);
        done.Content = others.Count switch { 0 => "Done", 1 => "Keep both", _ => "Keep all" };
        send.IsShown = others.Count == 0 && all.All.Any(person => person.CanSend && person.Id.AsSpan().SequenceEqual(added.Id));
    }
}

/// <summary>What other people call the owner. Comes before the first person is added, and is in the settings.</summary>
internal sealed class OwnNameView : View
{
    private readonly Field name;
    private readonly Button save;
    private bool isBusy, isFilled;

    public OwnNameView(MainWindow window, bool isFirst) : base(window, "Your name", "People see it when you add each other.")
    {
        name = AddField("Name", Allow);
        First = name.Box;
        save = AddButton(isFirst ? "Continue" : "Save", () =>
        {
            window.Do(new Act.SetOwnName(name.Text));
            if (!isFirst) window.GoBack();
        }, "MainButton");
        if (isFirst) AddCancel(() => window.Do(new Act.StopAskingOwnName()));
    }

    public override void Show(Shown shown)
    {
        if (!isFilled) name.Box.Text = shown.Home?.People.OwnName ?? "";
        (isFilled, isBusy) = (true, shown.IsBusy);
        Allow();
    }

    private void Allow()
    {
        // The first text comes before the button.
        if (save is not null) save.IsEnabled = !isBusy && BoundWindowsMethods.IsUsable(name.Text);
    }
}
