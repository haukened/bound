//! How transfers end, and what the receiving device says about it.
use crate::{DeviceId, TransferId};

/// Why a file wasn't saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The receiving device no longer has the key for it. It must be sent as a new transfer.
    CannotOpen,
    /// What arrived isn't what the sender described.
    Damaged,
    /// The receiving device's disk is full.
    NoSpace,
}

/// What a device did with a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It checked and saved the file.
    Delivered,
    /// Its owner didn't want it.
    Declined,
    /// It couldn't save the file.
    Failed(Problem),
}

/// What a receiving device tells the sender, signed with its signing key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// The transfer.
    pub transfer: TransferId,
    /// The SHA-256 hash of the offer, so it covers everything the sender said about the file.
    pub offer: [u8; 32],
    /// What happened.
    pub outcome: Outcome,
    /// When, in seconds since 1970, as the device claims.
    pub time: u64,
    /// The device that received it.
    pub device: DeviceId,
}

/// Where a transfer is, on the device that sends or receives it. What's happening on a connection
/// right now isn't part of it, because that ends with the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferState {
    /// Sending: not received yet. Receiving: the owner hasn't answered yet.
    Waiting,
    /// Receiving: the owner wants it, and it isn't here yet.
    Accepted,
    /// The receiving device saved it.
    Delivered,
    /// The receiving device's owner didn't want it.
    Declined,
    /// Time ran out.
    Expired,
    /// The sender stopped it.
    Cancelled,
    /// Something went wrong. It can be tried again.
    Failed(Problem),
}

impl TransferState {
    /// Whether nothing more will happen by itself.
    pub fn is_over(self) -> bool {
        !matches!(self, Self::Waiting | Self::Accepted)
    }

    /// Whether the encrypted file or a partial one is still of use.
    pub fn needs_file(self) -> bool {
        matches!(self, Self::Waiting | Self::Accepted | Self::Failed(_))
    }

    /// Whether a transfer can go from this state to the other.
    pub fn can_become(self, next: Self) -> bool {
        match self {
            Self::Waiting => next != self,
            Self::Accepted => next.is_over(),
            // A failed one can be tried again, given up, or run out of time.
            Self::Failed(_) => next != self,
            // The receipt can come after the end. It proves that the file was saved before.
            // One of a person's devices can also decline what another has saved.
            Self::Expired | Self::Cancelled | Self::Declined => next == Self::Delivered,
            Self::Delivered => false,
        }
    }
}

impl From<Outcome> for TransferState {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Delivered => Self::Delivered,
            Outcome::Declined => Self::Declined,
            Outcome::Failed(problem) => Self::Failed(problem),
        }
    }
}
