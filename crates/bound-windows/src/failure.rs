//! What can go wrong below the screens.
use std::{fmt, io};

use bound_ffi::BoundError;

#[derive(Debug)]
pub enum Failure {
    /// The core refused.
    Bound(BoundError),
    /// Windows or the disk refused. The text is for the log, and names no file.
    System(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bound(error) => error.fmt(f),
            Self::System(what) => f.write_str(what),
        }
    }
}

impl From<BoundError> for Failure {
    fn from(error: BoundError) -> Self {
        Self::Bound(error)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::StorageFull { Self::Bound(BoundError::DiskFull) } else { Self::System(error.to_string()) }
    }
}

impl From<String> for Failure {
    fn from(what: String) -> Self {
        Self::System(what)
    }
}

impl From<crate::web::Failure> for Failure {
    /// It says nothing about where the relay is.
    fn from(error: crate::web::Failure) -> Self {
        match error {
            crate::web::Failure::NoAnswer(error) => Self::System(error.to_string()),
            other => Self::System(format!("{other:?}")),
        }
    }
}

pub type Done<T = ()> = Result<T, Failure>;
