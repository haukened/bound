//! What can go wrong below the screens. None of it names a file, a device or a relay, as it can be in the log.
use std::{fmt, io};

use bound_ffi::{BoundError, CodeError};

/// Why something didn't work.
#[derive(Debug)]
pub enum Failure {
    /// The core refused.
    Bound(BoundError),
    /// A code can't be used.
    Code(CodeError),
    /// The disk or the network refused.
    Io(io::Error),
    /// Another part of the system or a library did, with its number if it gave one.
    Other(&'static str, Option<u32>),
    /// The owner's key isn't open, as if they hadn't confirmed.
    NotConfirmed,
}

impl fmt::Display for Failure {
    /// As the log has it. The full texts can name files and folders.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bound(error) => write!(f, "BoundError.{error:?}"),
            Self::Code(error) => write!(f, "CodeError.{error:?}"),
            Self::Io(error) => match error.raw_os_error() {
                Some(code) => write!(f, "io {code}"),
                None => write!(f, "io {:?}", error.kind()),
            },
            Self::Other(what, Some(code)) => write!(f, "{what} 0x{code:08X}"),
            Self::Other(what, None) => f.write_str(what),
            Self::NotConfirmed => f.write_str("not confirmed"),
        }
    }
}

impl From<BoundError> for Failure {
    fn from(error: BoundError) -> Self {
        Self::Bound(error)
    }
}

impl From<CodeError> for Failure {
    fn from(error: CodeError) -> Self {
        Self::Code(error)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::StorageFull { Self::Bound(BoundError::DiskFull) } else { Self::Io(error) }
    }
}

impl From<getrandom::Error> for Failure {
    fn from(_: getrandom::Error) -> Self {
        Self::Other("random", None)
    }
}

impl From<mdns_sd::Error> for Failure {
    /// Its texts can have names and addresses.
    fn from(error: mdns_sd::Error) -> Self {
        Self::Other(if matches!(error, mdns_sd::Error::Again) { "mdns busy" } else { "mdns" }, None)
    }
}

impl From<crate::web::Failure> for Failure {
    fn from(error: crate::web::Failure) -> Self {
        match error {
            crate::web::Failure::NoAnswer(error) => Self::Io(error),
            crate::web::Failure::Cancelled => Self::Other("web cancelled", None),
            crate::web::Failure::TooLarge => Self::Other("web too large", None),
            crate::web::Failure::WrongPart => Self::Other("web wrong part", None),
        }
    }
}

/// How something went.
pub type Done<T = ()> = Result<T, Failure>;
