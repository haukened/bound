//! Errors and how adding went, for whoever looks into a problem. Never names, words, keys or anything else about the owner.
use std::{
    fmt::Display,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use crate::vault::now;

/// The log before this one is kept too.
const LONGEST: u64 = 256 << 10;

pub struct Log(PathBuf);

impl Log {
    pub fn new(file: PathBuf) -> Self {
        Self(file)
    }

    /// Times in it still say something about an owner who's gone.
    pub fn forget(&self) {
        for file in [self.0.clone(), self.0.with_extension("old")] {
            let _ = fs::remove_file(file);
        }
    }

    pub fn note(&self, what: &str, error: &dyn Display) {
        if fs::metadata(&self.0).is_ok_and(|file| file.len() > LONGEST) {
            let _ = fs::rename(&self.0, self.0.with_extension("old"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.0) {
            let _ = writeln!(file, "{} {what}: {error}", now());
        }
    }
}
