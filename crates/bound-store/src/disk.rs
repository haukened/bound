//! What differs between systems when folders are read and written.
pub(crate) use system::*;

#[cfg(unix)]
mod system {
    use std::{
        fs::{DirBuilder, Metadata, OpenOptions},
        io,
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        path::{Path, PathBuf},
    };

    pub(crate) use std::os::unix::fs::symlink;

    /// Which file it is, and when it was changed.
    pub(crate) fn stamp(about: &Metadata) -> ((u64, u64), (i64, i64)) {
        ((about.dev(), about.ino()), (about.mtime(), about.mtime_nsec()))
    }

    /// Where a link leads, as others are told. `None` if that can't be said.
    pub(crate) fn link_target(target: PathBuf) -> Option<String> {
        target.into_os_string().into_string().ok()
    }

    pub(crate) fn is_program(about: &Metadata) -> bool {
        about.mode() & 0o100 != 0
    }

    /// Makes a folder that only the owner can open.
    pub(crate) fn private_folder(path: &Path) -> io::Result<()> {
        DirBuilder::new().mode(0o700).create(path)
    }

    pub(crate) fn new_file(program: bool) -> OpenOptions {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(if program { 0o755 } else { 0o644 });
        options
    }

    /// Whether this system takes the name as it is. The disk itself refuses what it can't hold.
    pub(crate) fn takes(_: &str) -> bool {
        true
    }
}

#[cfg(windows)]
mod system {
    use std::{
        fs::{DirBuilder, Metadata, OpenOptions},
        io::{self, ErrorKind},
        os::windows::fs::MetadataExt,
        path::{Component, Path, PathBuf},
    };

    pub(crate) use super::windows_takes as takes;

    /// When it was made and when it was changed. Rust has no stable way to ask Windows which file it is.
    pub(crate) fn stamp(about: &Metadata) -> ((u64, u64), (i64, i64)) {
        ((about.creation_time(), 0), (about.last_write_time().cast_signed(), 0))
    }

    /// Where a link leads, as others are told. `None` if that can't be said, or if it begins at a disk: that leads
    /// outside, and may say who the owner is.
    pub(crate) fn link_target(target: PathBuf) -> Option<String> {
        let is_relative = !target.has_root() && !matches!(target.components().next(), None | Some(Component::Prefix(_)));
        is_relative.then(|| target.into_os_string().into_string().ok().map(|target| target.replace('\\', "/")))?
    }

    /// Windows tells programs by their names.
    pub(crate) fn is_program(_: &Metadata) -> bool {
        false
    }

    /// Makes a folder with the rights of the one that it's in, which has to be the owner's own.
    pub(crate) fn private_folder(path: &Path) -> io::Result<()> {
        DirBuilder::new().create(path)
    }

    pub(crate) fn new_file(_: bool) -> OpenOptions {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        options
    }

    /// Making links takes special rights there, and a link's kind depends on what it leads to. So a folder with
    /// links stays a ZIP.
    pub(crate) fn symlink(_: &str, _: impl AsRef<Path>) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }
}

/// Whether Windows takes a name as it is. It gives some a meaning: `..\a` and `C:a` lead elsewhere, `a:b` hides
/// something in `a`, `nul` is a device, and what ends with a dot or a space loses that.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_takes(name: &str) -> bool {
    let means_something = |c: char| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let is_port = |kind| stem.strip_prefix(kind).is_some_and(|number: &str| matches!(number.as_bytes(), [b'0'..=b'9'] | [0xC2, 0xB9 | 0xB2 | 0xB3]));
    let is_device = matches!(&*stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" | "clock$") || is_port("com") || is_port("lpt");
    !name.is_empty() && !name.contains(means_something) && !name.ends_with(['.', ' ']) && !is_device
}

#[cfg(test)]
mod tests {
    use super::windows_takes;

    #[test]
    fn windows_never_gets_a_name_that_it_gives_a_meaning() {
        for name in [
            "",
            ".",
            "..",
            "..\\a",
            "a\\b",
            "\\\\server\\a",
            "C:a",
            "C:",
            "a:b",
            "a.txt::$DATA",
            "a?",
            "a*",
            "a|b",
            "<a>",
            "\"",
            "a\u{1}",
            "a\0",
            "a.",
            "a ",
            "a. .",
            "nul",
            "NUL",
            "Con.txt",
            "con .txt",
            "aux.a.b",
            "com1",
            "COM9.log",
            "lpt0",
            "com\u{b9}",
            "LPT\u{b3}.x",
            "conin$",
            "CONOUT$",
        ] {
            assert!(!windows_takes(name), "{name:?}");
        }
        for name in ["a", ".git", "a.b.c", "a b", " a", "null", "console", "com", "com10", "comma", "Ünïcode 🎉", "nul_", "a..b", "lpt.txt"] {
            assert!(windows_takes(name), "{name:?}");
        }
    }
}
