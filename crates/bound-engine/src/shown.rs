//! What the screens show, and what they can ask for. Screens hold no rules: whatever depends on one is here.

/// How far Bound is on this device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Stage {
    /// Nothing is known yet.
    #[default]
    Loading,
    /// It isn't set up.
    New,
    /// It belongs to an owner, and `Shown::home` is there.
    Ready,
    /// Another device removed this one.
    Removed,
    /// The data on this device can't be opened.
    Failed,
}

/// Why something didn't happen.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Problem {
    /// What didn't happen, and why.
    pub title: String,
    /// What to do about it, if there's anything.
    pub detail: Option<String>,
}

impl Problem {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), detail: None }
    }
    pub(crate) fn with(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { title: title.into(), detail: Some(detail.into()) }
    }
}

/// Everything that the screens show.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Shown {
    /// How far Bound is.
    pub stage: Stage,
    /// Something is going on that the owner has to wait for.
    pub is_busy: bool,
    /// What went wrong last. `Act::SawProblem` takes it away.
    pub problem: Option<Problem>,
    /// Have the system check that the owner is there, for this reason, and answer with `Act::Confirm`. Ask once for
    /// each number.
    pub asks_owner: Option<AsksOwner>,
    /// The recovery words, only while they're on screen.
    pub words: Option<Vec<String>>,
    /// Adding a device or a person, while that's on screen.
    pub adding: Option<Adding>,
    /// Files that were picked and wait for a receiver.
    pub to_send: Option<ToSend>,
    /// Only while this device belongs to an owner.
    pub home: Option<Home>,
    /// What the owner chose on this device.
    pub choices: Choices,

    /// Adding a relay, while that's on screen. Bound opens it by itself after the owner's second device was added.
    pub adding_relay: Option<AddingRelay>,
    /// Getting the owner's devices back, while that's on screen.
    pub recovery: Option<RecoveryStep>,
    /// The owner is deleting their identity. This fills the screen.
    pub deletion: Option<Deletion>,
    /// Bound can end and start again without the owner noticing, if its window is closed.
    pub is_idle: bool,
    /// Whether the relay tells this phone about files while Bound is closed, and what the app has to do for that.
    pub push: PushState,
}

/// How far the relay is with telling this phone about files through Google.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum PushState {
    /// That isn't known yet, so leave things as they are. Always so on a PC.
    #[default]
    Unknown,
    /// It doesn't, or the owner doesn't want it. End it at Google too. Files wait until Bound is open.
    Off,
    /// It would, and needs an ID from Google for that.
    Wanted,
    /// It does. Google wants to hear from the app again each time that it starts.
    On,
}

/// How the relay can reach this phone.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Reach {
    /// It can't: there's nothing of Google's here, or the system shows no notifications of Bound's.
    Never,
    /// It can once Google has given this phone an ID.
    Possible,
    /// Through Google.
    At {
        /// The ID.
        id: String,
    },
}

/// How far deleting the owner's identity is.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Deletion {
    /// Relays are asked.
    Running,
    /// Not everything is gone. `Act::DeleteIdentity` tries again, `Act::DeleteOnlyHere` doesn't wait for the
    /// relays, and `Act::StopDeleting` keeps the identity.
    Stopped {
        /// The relays that may still have it. Empty if that isn't known, as Bound was closed meanwhile.
        left: Vec<RelayLeft>,
    },
}

/// A relay that may still have something of the owner's.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RelayLeft {
    /// Its name.
    pub name: String,
    /// Why it couldn't be deleted there.
    pub why: String,
}

/// Something that the owner has to confirm, for example with Windows Hello.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AsksOwner {
    /// Tells it from the one before.
    pub number: u32,
    /// What it's for, to go after "Confirm to".
    pub what: String,
    /// Whether their yes has to open their key. If not, nothing is signed, and it's enough that the system says that
    /// they're there.
    pub opens_key: bool,
}

/// What the system said about the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Presence {
    /// They're there.
    Confirmed,
    /// They cancelled, or it was somebody else.
    Refused,
    /// There's no PIN to ask for.
    NoPin,
}

/// What belongs to the owner.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Home {
    /// The identity's permanent ID, in groups of four digits. Only for paper.
    pub id: String,
    /// Whether the owner has saved the recovery words.
    pub recovery_key_saved: bool,
    /// Whether this device may change the others.
    pub can_change_devices: bool,
    /// Whether there's anybody or anything to send to.
    pub can_send: bool,
    /// Whether the devices changed in two places. Nothing goes anywhere until that's settled.
    pub is_in_conflict: bool,
    /// Where this device's keys are.
    pub key_place: String,
    /// Why the owner can't confirm any change on this phone, and the way on. Nothing if they can, and on a PC.
    pub cannot_confirm: Option<CannotConfirm>,
    /// This one first.
    pub devices: Vec<ShownDevice>,
    /// Newest first.
    pub files: Vec<ShownFile>,
    /// What the icon's menu is about.
    pub menu: Menu,
    /// Somebody else, with devices of their own.
    pub people: ShownPeople,
    /// What changed in two places, if that's so. `Act::Settle` ends it.
    pub conflict: Option<ShownConflict>,

    /// The owner's relay, if there's one. Otherwise there's "Add a relay", and `recovery_key_saved` says whether
    /// that's possible yet.
    pub relay: Option<ShownRelay>,
}

/// A phone that the owner can't confirm changes on.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CannotConfirm {
    /// What's wrong.
    pub title: String,
    /// Why, or what comes of it.
    pub detail: String,
    /// What to do about it, if the title doesn't say so.
    pub way_on: Option<String>,
    /// The only button, if there's one.
    pub button: Option<ShownButton>,
}

/// A button, and what it does.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ShownButton {
    /// What's on it.
    pub label: String,
    /// What to ask the owner first, if there's anything. Only a yes leads to `act`.
    pub asks: Option<Question>,
    /// What to ask for.
    pub act: Act,
}

/// What the owner has to say yes to before something happens.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Question {
    /// The question.
    pub title: String,
    /// What they have to know for that.
    pub text: String,
}

/// The files in the icon's menu.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Menu {
    /// Asks for an answer, before anything else.
    pub waiting: Option<ShownFile>,
    /// Otherwise the latest ones.
    pub recent: Vec<ShownFile>,
}

/// The owner's relay.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownRelay {
    /// Where it is, without `https://`.
    pub address: String,
    /// Whether it can be used.
    pub state: RelayState,
    /// The same in a few words.
    pub status: String,
    /// What the owner can do about it, if there's anything.
    pub help: Option<String>,
    /// Such as "1.2 of 20 GB". `Act::AskRelayUsage` has it brought up to date.
    pub storage: Option<String>,
    /// Something else to know about it.
    pub note: Option<String>,
    /// Ask this before `Act::RemoveRelay`, which needs `can_change_devices`.
    pub remove_title: String,
    /// What removing it means.
    pub remove_detail: String,
}

/// Whether the relay can be used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum RelayState {
    /// It hasn't answered yet.
    #[default]
    Connecting,
    /// It answers.
    Online,
    /// It can't be reached.
    Offline,
    /// It doesn't let this device in.
    Refused,
    /// It doesn't know the owner any more.
    Unknown,
    /// This device's clock is wrong, or the relay's.
    WrongTime,
    /// The owner has to update it.
    TooOld,
    /// The owner keeps this device away from it.
    TurnedOff,
}

/// Adding a relay.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AddingRelay {
    /// Whether it's the last step of setting up, which the owner can skip with `Act::StopAddingRelay`.
    pub is_offered: bool,
    /// How far it is.
    pub step: AddingRelayStep,
}

/// How far adding a relay is.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AddingRelayStep {
    /// The camera looks for the code from the relay: `Act::TakeScanned`. `Act::TypeRelayCode` is for pasting it instead.
    /// Only on a phone.
    Scanning,
    /// What was scanned can't be used. `Act::AnswerRelay` with no starts again.
    Wrong {
        /// Why.
        title: String,
    },
    /// The owner pastes the code from the relay: `Act::TakeRelayCode`.
    Code {
        /// What's wrong with the last one. Hide it once the owner changes the text.
        problem: Option<String>,
    },
    /// Use this one? `Act::AnswerRelay`. Problems with it are in `Shown::problem`, and this stays.
    Asking {
        /// The question.
        title: String,
        /// What a relay does.
        detail: String,
    },
    /// The owner's devices use it now. `Act::StopAddingRelay` closes this.
    Added {
        /// Where it is, without `https://`.
        address: String,
        /// What to keep the address for.
        detail: String,
    },
}

/// Getting the owner's devices back after losing all of them.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RecoveryStep {
    /// The owner enters the words and the relay's address: `Act::FindDevices`.
    Asking {
        /// What's wrong with the address. Hide it once the owner changes it.
        address_problem: Option<String>,
    },
    /// The owner names this device and says which devices are lost: `Act::Recover`.
    Found {
        /// All that there are.
        devices: Vec<FoundDevice>,
    },
    /// This device is one of the owner's devices. `Act::StopRecovering` closes this.
    Recovered,
}

/// A device that the owner had.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FoundDevice {
    /// Names it in `Act::Recover`.
    pub id: Vec<u8>,
    /// What the owner called it.
    pub name: String,
}

/// Something that happened, and when.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Dated {
    /// What happened.
    pub text: String,
    /// In seconds since 1970.
    pub time: u64,
}

/// The people that the owner added.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownPeople {
    /// What they call the owner. Nobody can be added without it.
    pub own_name: Option<String>,
    /// Ask for that name now. `Act::SetOwnName` goes on with adding somebody, and `Act::StopAskingOwnName` doesn't.
    pub asks_own_name: bool,
    /// Whether this device may add and change them.
    pub can_change: bool,
    /// By name.
    pub all: Vec<ShownPerson>,
    /// Sending to some is paused until the owner says yes to this question: `Act::ApprovePeople`.
    pub to_approve: Option<String>,
    /// After a recovery, sending to everybody is paused until the owner looked through them: `Act::KeepPeople`.
    pub needs_check: bool,
    /// Somebody who was just added. `Act::FinishAddingPerson` takes this away.
    pub just_added: Option<JustAdded>,
}

/// Somebody who was just added.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct JustAdded {
    /// Names them in `Act`.
    pub id: Vec<u8>,
    /// What the owner calls them.
    pub name: String,
    /// Others with that name. Did this one replace one of them?
    pub same_name: Vec<Vec<u8>>,
}

/// Somebody that the owner added.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownPerson {
    /// Names them in `Act`.
    pub id: Vec<u8>,
    /// What the owner calls them.
    pub name: String,
    /// What they called themselves.
    pub their_name: String,
    /// What they call themselves now, if the owner hasn't taken that yet: `Act::UseNewName`.
    pub new_name: Option<String>,
    /// A few words for their row, if there's anything to say.
    pub status: Option<String>,
    /// Why nothing goes to them or comes from them, if that's so.
    pub paused: Option<Problem>,
    /// Whether `Act::ApprovePeople` ends that.
    pub needs_approval: bool,
    /// Whether one of their devices can be reached directly now.
    pub is_nearby: bool,
    /// Whether a file can go to them.
    pub can_send: bool,
    /// When they were added, in seconds since 1970.
    pub added: u64,
    /// Whether somebody else has the same name. Show when each was added, to tell them apart.
    pub has_namesake: bool,
    /// When something last came from them, in seconds since 1970.
    pub last_contact: Option<u64>,
    /// Their relay, or "Only nearby".
    pub sends_through: String,
    /// How many devices they have, such as "2 devices".
    pub devices: String,
    /// A device of theirs that the owner hasn't seen yet. `Act::SawPerson` takes it away.
    pub news: Option<Dated>,
    /// What happened to their devices, the newest first.
    pub changes: Vec<Dated>,
    /// What to read before `Act::RemovePerson`.
    pub if_removed: String,
}

/// Two of the owner's devices made changes while apart. The owner chooses which to keep.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownConflict {
    /// What this device knew.
    pub this_device: ShownVersion,
    /// What another device knew.
    pub other: ShownVersion,
    /// Why one or both can't be chosen. With neither, `Act::StartAgain` sets up this device again.
    pub note: Option<String>,
}

/// One of two versions of the owner's devices.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownVersion {
    /// What changed.
    pub changes: Vec<ShownListChange>,
    /// Whether it can be chosen.
    pub can_keep: bool,
}

/// A change to the owner's devices.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownListChange {
    /// What changed, such as "Removed My Mac".
    pub title: String,
    /// Where it was made, and when.
    pub origin: Dated,
}

/// One of the owner's devices.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownDevice {
    /// Names it in `Act`.
    pub id: Vec<u8>,
    /// What the owner calls it.
    pub name: String,
    /// Whether it's this device.
    pub is_this_device: bool,
    /// Whether it can be reached directly now.
    pub is_nearby: bool,
    /// When it was added, in seconds since 1970.
    pub added: u64,
    /// When it was last near, in seconds since 1970.
    pub last_contact: Option<u64>,
    /// Whether its keys are in secure hardware.
    pub in_hardware: bool,
    /// Whether it may not know yet that another was removed.
    pub is_outdated: bool,
    /// Whether the owner can send files to it now. If not, there's no "Send". It can still turn out that the two have to be
    /// near each other first.
    pub can_send: bool,
    /// What it may do.
    pub sends: bool,
    /// What it may do.
    pub receives: bool,
    /// What it may do.
    pub uses_relay: bool,
}

/// A file on its way, or that was.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ShownFile {
    /// Names it in `Act`, together with `is_sending`.
    pub id: Vec<u8>,
    /// Whether it goes from this device.
    pub is_sending: bool,
    /// Its name.
    pub name: String,
    /// Whoever is on the other side.
    pub other: String,
    /// The same in a sentence, such as "To any of my devices".
    pub way: String,
    /// A few words about where it is.
    pub status: String,
    /// What the owner can do about it, if there's anything.
    pub detail: Option<String>,
    /// How long it is, such as "3.2 MB".
    pub size: String,
    /// How much of it is there. Only while it moves.
    pub moved: Option<Moved>,
    /// When it was sent, in seconds since 1970.
    pub sent: u64,
    /// A small picture of it, if there's one.
    pub thumbnail: Option<String>,
    /// Where it is on this device, once it was saved.
    pub place: Option<String>,
    /// Whether that's in the phone's photo library. `place` is the library's name for it then.
    pub is_in_photos: bool,
    /// Whether it's a folder.
    pub is_folder: bool,
    /// Whether it failed.
    pub has_failed: bool,
    /// Whether the owner has to say yes or no: `Act::Save` or `Act::Decline`.
    pub asks: bool,
    /// Whether `Act::Cancel` can stop it.
    pub can_cancel: bool,
    /// Whether `Act::Retry` can send it again.
    pub can_retry: bool,
    /// Whether it waits for Wi-Fi, and `Act::GoNow` sends or gets it all the same: "Send now" or "Receive now".
    pub can_go_now: bool,
    /// Who can get it again once it was picked again, if this one is of no use any more.
    pub send_again_to: Option<Vec<u8>>,
    /// Whether it waits for another folder to be chosen: `Act::UseFolder`.
    pub needs_folder: bool,
    /// Whether nothing more happens to it.
    pub is_over: bool,
    /// Whether `Act::Clear` took it off Home. It stays in History.
    pub is_cleared: bool,
    /// The person on the other side, if it isn't one of the owner's devices.
    pub person: Option<Vec<u8>>,
    /// Whether a person sent a small picture along. It may be anything, so it's covered until the owner asks for
    /// it with `Act::Preview`.
    pub has_preview: bool,
    /// Where that picture is, while the owner wants to see it.
    pub preview: Option<String>,
}

/// How much of a file is there.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Moved {
    /// From 0 to 1.
    pub part: f64,
    /// Such as "1.2 MB of 3.2 MB".
    pub text: String,
}

/// A file or folder that the owner picked or dropped.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Picked {
    /// Where it is.
    pub path: String,
    /// A small JPEG of it, without anything that the original says about itself. Up to 64 KiB.
    pub thumbnail: Option<Vec<u8>>,
    /// A folder that's there only for this, with a copy of it. Bound deletes it once it doesn't need it anymore.
    pub copied_to: Option<String>,
}

/// Files that were picked, for "Send to".
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ToSend {
    /// The name of the only one, or how many there are.
    pub title: String,
    /// How large they are together, and what's in a folder.
    pub detail: String,
    /// A small picture of the first one, if there's one.
    pub thumbnail: Option<Vec<u8>>,
    /// Something in a folder that won't be sent.
    pub left_out: Option<String>,
    /// Whether one of them is a folder, which people can't get.
    pub has_folder: bool,
    /// Who was chosen already.
    pub receiver: Option<Vec<u8>>,
    /// Everybody who can get them. Devices first, then people.
    pub receivers: Vec<Receiver>,
    /// Why people can't be chosen now, if that's so.
    pub only_own_devices: Option<String>,
    /// The files were sent to a person whose devices left no keys here yet. They go once one is nearby, and until
    /// then only `Act::Unpick` makes sense. This fills the screen.
    pub waits: Option<Problem>,
    /// Tells it from what's picked before and after. Each has its own screen, as who was chosen for one wasn't for another.
    pub pick: u32,
}

/// Whoever a file can go to.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Receiver {
    /// Names them in `Act::Send`.
    pub id: Vec<u8>,
    /// What the owner calls them.
    pub name: String,
    /// A few more words, such as "Nearby".
    pub detail: String,
    /// What kind of receiver it is.
    pub kind: ReceiverKind,
    /// Why nothing can go to them now, if that's so.
    pub problem: Option<String>,
    /// When a person was added, in seconds since 1970. Only if somebody else has the same name.
    pub added: Option<u64>,
    /// What to say below once they're chosen. The files can be sent all the same, and wait.
    pub warning: Option<String>,
}

/// Who gets a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReceiverKind {
    /// Whichever of the owner's devices they save it on.
    Any,
    /// One of the owner's devices.
    Device,
    /// Somebody else.
    Person,
}

/// What's being added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Purpose {
    /// Another of the owner's devices.
    OwnDevice,
    /// This device, to an identity on another one.
    ThisDevice,
    /// Somebody else.
    Person,
}

/// Adding a device or a person.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Adding {
    /// What's being added.
    pub purpose: Purpose,
    /// How its code is shown or entered.
    pub entry: Entry,
    /// How far it is.
    pub step: AddingStep,
}

/// How far adding is.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AddingStep {
    /// A code is being made.
    Preparing,
    /// The other device scans this.
    Code {
        /// What the QR code says. It changes every few seconds.
        text: String,
    },
    /// The other device types these.
    Digits {
        /// Eight of them.
        digits: String,
    },
    /// The owner types the digits that the other device shows: `Act::TypeDigits`.
    Typing,
    /// The camera looks for the code that the other device shows: `Act::TakeScanned`. Only on a phone.
    Scanning,
    /// The other device isn't found yet.
    Connecting,
    /// Is this the right one? `Act::Answer`.
    Asking {
        /// The question.
        title: String,
        /// What a yes means.
        detail: Option<String>,
        /// What the button for yes says.
        yes: String,
    },
    /// The other side has to agree.
    WaitingFor {
        /// Who that is.
        name: String,
    },
    /// The owner is confirming, or something is being saved.
    Working,
    /// It's added. Did it replace one of these? `Act::RemoveDevice`, or `Act::StopAdding` to keep them all.
    Added {
        /// The new one.
        name: String,
        /// The owner's others, except for this one.
        others: Vec<ShownDevice>,
    },
    /// Somebody may be interfering. This fills the screen.
    Warning {
        /// What happened.
        title: String,
        /// What it means.
        detail: String,
    },
    /// It didn't work.
    Ended {
        /// Why.
        problem: Problem,
        /// Whether `Act::ChooseEntry` may help.
        can_start_again: bool,
    },
}

/// How a code is shown or entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Entry {
    /// This device shows a QR code.
    ShowCode,
    /// This device shows eight digits.
    ShowDigits,
    /// The owner types the digits that the other device shows.
    Type,
    /// The camera looks for the QR code that the other device shows. Only on a phone.
    Scan,
}

/// What the owner chose on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Choices {
    /// Where files go.
    pub folder: String,
    /// Whether that folder is there.
    pub has_folder: bool,
    /// Whether the owner has seen it, and kept or changed it. Setup ends with that. Always on a phone, where there's
    /// nothing to choose.
    pub has_chosen_folder: bool,
    /// Whether files from the owner's devices are saved without asking.
    pub saves_automatically: bool,
    /// How long a file waits to be delivered, in hours.
    pub hours: u32,
    /// Whether people nearby can see this device.
    pub shown_to_people: bool,
    /// Whether the system tells the owner about files.
    pub notifies: bool,
    /// Whether the log for finding out what's wrong is on.
    pub is_logging: bool,
    /// That log's file, if there's one. It has no names, files or addresses.
    pub log: Option<String>,
    /// How large files may be that go through a relay over a cellular network. Nothing on a PC, which has no such
    /// choice.
    pub cellular: Option<Cellular>,
}

/// How large a file may be to go to or come from a relay over a cellular network without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Cellular {
    /// Every file waits for Wi-Fi.
    Off,
    /// Larger ones wait.
    UpTo50MB,
    /// The same. This is what it is until the owner chooses.
    UpTo200MB,
    /// The same.
    UpTo1GB,
    /// None waits.
    AnySize,
}

/// Something that the system tells the owner while they don't look at Bound.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Notice {
    /// The file that it's about, as in `ShownFile::id`.
    pub file: Vec<u8>,
    /// Whether that goes from this device.
    pub is_sending: bool,
    /// What can be done about it.
    pub kind: NoticeKind,
    /// What happened.
    pub title: String,
    /// Which file it is.
    pub text: String,
    /// Whether it's worth a sound.
    pub has_sound: bool,
    /// Comes back with what the owner chooses, for `Engine::is_own`.
    pub proof: String,
}

/// What can be done about a notice. A click on it always opens Bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NoticeKind {
    /// Save or decline the file.
    Asks,
    /// Show where it was saved.
    Saved,
    /// Nothing. It was sent from here.
    Sent,
}

/// How much the owner sees of Bound's window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Sight {
    /// There's none, or it's minimized.
    #[default]
    Closed,
    /// It's behind the window that they use.
    Open,
    /// They use it.
    InFront,
}

/// What the owner wants.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Act {
    /// Start an identity with this device as its first.
    SetUp {
        /// What to call this device.
        name: String,
    },
    /// Join the identity that another device has.
    Join {
        /// What to call this device.
        name: String,
    },
    /// Show the recovery words again.
    ShowWords,
    /// The words are on paper.
    WordsSaved,
    /// Save the words another time.
    WordsLater,
    /// Make new recovery words.
    ReplaceRecoveryKey {
        /// The current ones.
        words: String,
    },
    /// What the system said about the owner.
    Confirm {
        /// The one from `AsksOwner`.
        number: u32,
        /// The answer.
        presence: Presence,
    },
    /// The owner saw the problem.
    SawProblem,
    /// Try again to open the data on this device.
    OpenAgain,
    /// Set this device up again, after another one removed it.
    StartAgain,

    /// Add another device.
    AddDevice,
    /// Show or enter another kind of code, or start again after a problem.
    ChooseEntry {
        /// Which.
        entry: Entry,
    },
    /// The eight digits that the other device shows.
    TypeDigits {
        /// What was typed.
        digits: String,
    },
    /// What a QR code says that the camera saw, for a device, a person or a relay. Codes that aren't Bound's change
    /// nothing, so scanning just goes on.
    TakeScanned {
        /// All of it.
        text: String,
    },
    /// Whether the other device is the right one.
    Answer {
        /// Yes or no.
        yes: bool,
    },
    /// Leave adding.
    StopAdding,
    /// Remove one of the owner's other devices.
    RemoveDevice {
        /// Which.
        device: Vec<u8>,
    },
    /// Change what a device may do.
    Limit {
        /// Which.
        device: Vec<u8>,
        /// Whether it may send.
        sends: bool,
        /// Whether it may receive.
        receives: bool,
        /// Whether it may use the relay.
        uses_relay: bool,
    },

    /// The owner picked or dropped files and folders.
    Pick {
        /// All of them.
        files: Vec<Picked>,
        /// Who was chosen already.
        receiver: Option<Vec<u8>>,
    },
    /// Send what was picked.
    Send {
        /// Who gets it.
        receiver: Vec<u8>,
        /// How long it may take to arrive, in hours.
        hours: u32,
        /// The pick that the owner saw, from `ToSend`. If something else was picked meanwhile, nothing goes.
        number: u32,
    },
    /// Send none of what was picked.
    Unpick,
    /// Stop sending a file.
    Cancel {
        /// Which.
        file: Vec<u8>,
    },
    /// Send a file again that failed.
    Retry {
        /// Which.
        file: Vec<u8>,
    },
    /// Save a file that another device sent.
    Save {
        /// Which.
        file: Vec<u8>,
    },
    /// Say no to a file that another device sent.
    Decline {
        /// Which.
        file: Vec<u8>,
    },
    /// Take files that are over off Home.
    Clear,

    /// Save files in this folder. Not on a phone.
    UseFolder {
        /// Where it is.
        folder: String,
    },
    /// Save files from the owner's devices without asking, or not.
    SaveAutomatically {
        /// Yes or no.
        on: bool,
    },
    /// How long a file waits to be delivered.
    ExpireAfter {
        /// How many.
        hours: u32,
    },

    /// How large files may be that go over a cellular network.
    UseCellular {
        /// The largest.
        most: Cellular,
    },
    /// Send or get a file now that waits for Wi-Fi.
    GoNow {
        /// Which.
        file: Vec<u8>,
    },
    /// The device went to a cellular network, or left it.
    Metered {
        /// Whether it's on one.
        on: bool,
    },

    /// Have the system tell the owner about files, or not.
    Notify {
        /// Yes or no.
        on: bool,
    },
    /// Say how the relay can reach this phone while Bound is closed: once at the start, and whenever that changes. A PC
    /// never does.
    SetReach {
        /// How.
        reach: Reach,
    },
    /// Start a new log, in place of any before. It ends after 24 hours.
    StartLog {
        /// Which Bound and which system this is, for its first line.
        version: String,
    },
    /// Turn the log off. It's still there to be shared.
    StopLog,
    /// The owner sees more or less of the window now. On a phone, `Closed` also ends adding a device or a person, so
    /// don't say that while a screen of the system is in front that Bound opened itself.
    See {
        /// How much.
        sight: Sight,
    },

    /// Add a relay.
    AddRelay,
    /// The code from the relay.
    TakeRelayCode {
        /// What was pasted.
        text: String,
    },
    /// Paste the code from the relay instead of scanning it.
    TypeRelayCode,
    /// Whether to use the relay that the code is from.
    AnswerRelay {
        /// Yes or no. After no, another code can be pasted or scanned.
        yes: bool,
    },
    /// Leave adding a relay.
    StopAddingRelay,
    /// Stop using the relay.
    RemoveRelay,
    /// Find out how much of the relay is in use, such as when its screen opens.
    AskRelayUsage,
    /// Find the owner's devices at their relay, after losing all of them.
    FindDevices {
        /// The 24 recovery words, with spaces between them. `are_recovery_words` finds typos first.
        words: String,
        /// Where the relay is.
        address: String,
    },
    /// Make this device one of the devices that were found.
    Recover {
        /// What to call this device.
        name: String,
        /// Those to remove.
        lost: Vec<Vec<u8>>,
    },
    /// Leave recovering.
    StopRecovering,

    /// The device was asleep.
    Woke,

    /// Show or cover the small picture that a person sent along.
    Preview {
        /// Which file.
        file: Vec<u8>,
        /// Whether to show it.
        on: bool,
    },
    /// Add somebody else.
    AddPerson,
    /// Change what people call the owner.
    SetOwnName {
        /// The new name.
        name: String,
    },
    /// Don't add anybody after all.
    StopAskingOwnName,
    /// Call a person something else.
    RenamePerson {
        /// Which.
        person: Vec<u8>,
        /// The new name, or nothing for the one they use themselves.
        name: Option<String>,
    },
    /// Call a person what they call themselves now.
    UseNewName {
        /// Which.
        person: Vec<u8>,
    },
    /// Remove a person. Nobody tells them.
    RemovePerson {
        /// Which.
        person: Vec<u8>,
    },
    /// Go on with everybody who was added by a device that's removed or limited now.
    ApprovePeople,
    /// After a recovery, go on with everybody who's shown.
    KeepPeople,
    /// The owner saw what's new about a person's devices.
    SawPerson {
        /// Which.
        person: Vec<u8>,
    },
    /// The owner saw who was just added.
    FinishAddingPerson,
    /// Let people nearby see this device, or not.
    ShowToPeople {
        /// Yes or no.
        on: bool,
    },

    /// Choose one of two versions of the owner's devices.
    Settle {
        /// Whether to keep what this device knew.
        keep_this: bool,
        /// The recovery words.
        words: String,
    },
    /// Delete the owner's identity, at relays and here. Other devices keep what they have until they hear of it.
    DeleteIdentity,
    /// Delete it only here, as a relay can't be asked.
    DeleteOnlyHere,
    /// Keep it after all.
    StopDeleting,
}
