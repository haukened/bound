//! What the screens show, and what they can ask for. Screens hold no rules: whatever depends on one is here.

/// How far Bound is on this PC.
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
    /// The data on this PC can't be opened.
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
    /// Have Windows check that the owner is there, for this reason, and answer with `Act::Confirm`. Ask once for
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
    /// What the owner chose on this PC.
    pub choices: Choices,

    /// Adding a relay, while that's on screen. Bound opens it by itself after the owner's second device was added.
    pub adding_relay: Option<AddingRelay>,
    /// Getting the owner's devices back, while that's on screen.
    pub recovery: Option<RecoveryStep>,
}

/// Something that the owner has to confirm with Windows Hello.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AsksOwner {
    /// Tells it from the one before.
    pub number: u32,
    /// What it's for, to go after "Confirm to".
    pub what: String,
}

/// What Windows said about the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Presence {
    /// They're there.
    Confirmed,
    /// They cancelled, or it was somebody else.
    Refused,
    /// This PC has no PIN to ask for.
    NoPin,
}

/// What belongs to the owner.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Home {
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
    /// This one first.
    pub devices: Vec<ShownDevice>,
    /// Newest first.
    pub files: Vec<ShownFile>,

    /// The owner's relay, if there's one. Otherwise there's "Add a relay", and `recovery_key_saved` says whether
    /// that's possible yet.
    pub relay: Option<ShownRelay>,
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
    /// This PC's clock is wrong, or the relay's.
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
    /// The owner names this PC and says which devices are lost: `Act::Recover`.
    Found {
        /// All that there are.
        devices: Vec<FoundDevice>,
    },
    /// This PC is one of the owner's devices. `Act::StopRecovering` closes this.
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

/// One of the owner's devices.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownDevice {
    /// Names it in `Act`.
    pub id: Vec<u8>,
    /// What the owner calls it.
    pub name: String,
    /// Whether it's this PC.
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
    /// Where it is on this PC, once it was saved.
    pub place: Option<String>,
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
    /// Whether nothing more happens to it.
    pub is_over: bool,
    /// Whether `Act::Clear` took it off Home. It stays in History.
    pub is_cleared: bool,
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
}

/// Files that were picked, for "Send to".
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ToSend {
    /// The name of the only one, or how many there are.
    pub title: String,
    /// How large they are together, and what's in a folder.
    pub detail: String,
    /// Something in a folder that won't be sent.
    pub left_out: Option<String>,
    /// Whether one of them is a folder, which people can't get.
    pub has_folder: bool,
    /// Who was chosen already.
    pub receiver: Option<Vec<u8>>,
    /// Everybody who can get them.
    pub receivers: Vec<Receiver>,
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
    },
}

/// How a code is shown or entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Entry {
    /// This PC shows a QR code.
    ShowCode,
    /// This PC shows eight digits.
    ShowDigits,
    /// The owner types the digits that the other device shows.
    Type,
}

/// What the owner chose on this PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Choices {
    /// Where files go.
    pub folder: String,
    /// Whether that folder is there.
    pub has_folder: bool,
    /// Whether files from the owner's devices are saved without asking.
    pub saves_automatically: bool,
    /// How long a file waits to be delivered, in days.
    pub days: u32,
}

/// What the owner wants.
#[derive(Clone, Debug, uniffi::Enum)]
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
    /// What Windows said about the owner.
    Confirm {
        /// The one from `AsksOwner`.
        number: u32,
        /// The answer.
        presence: Presence,
    },
    /// The owner saw the problem.
    SawProblem,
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
        /// How long it may take to arrive, in days.
        days: u32,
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

    /// Save files in this folder.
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
    Days {
        /// How many.
        days: u32,
    },

    /// Add a relay.
    AddRelay,
    /// The code from the relay.
    TakeRelayCode {
        /// What was pasted.
        text: String,
    },
    /// Whether to use the relay that the code is from.
    AnswerRelay {
        /// Yes or no. After no, another code can be pasted.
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
    /// Make this PC one of the devices that were found.
    Recover {
        /// What to call this device.
        name: String,
        /// Those to remove.
        lost: Vec<Vec<u8>>,
    },
    /// Leave recovering.
    StopRecovering,

    /// The PC was asleep.
    Woke,
}
