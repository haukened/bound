//! Names for files that others chose the name of.
use alloc::{format, string::String};

use bound_domain::without_invisible;

/// The longest name, in bytes. Leaves room for a number within the 255 that file systems allow.
const LONGEST: usize = 200;
/// Longer than this, what follows the last dot isn't a kind of file.
const LONGEST_EXTENSION: usize = 16;

/// Whether Windows takes this name for a device, such as a port. It does with any extension.
pub fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let is_number = |number: &str| matches!(number, "\u{b9}" | "\u{b2}" | "\u{b3}") || matches!(number.as_bytes(), [b'0'..=b'9']);
    let is_port = ["com", "lpt"].into_iter().filter_map(|kind| stem.strip_prefix(kind)).any(is_number);
    is_port || matches!(&*stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" | "clock$")
}

/// Turns a sender's name into one that's safe on every platform: it can't lead out of the folder,
/// hide the file, or look like another name than it is.
pub fn safe_file_name(name: &str) -> String {
    let replace = |c| match c {
        // The blank of Braille looks like a space, and is cut off like one.
        '\u{2800}' => ' ',
        c if is_unsafe(c) => '_',
        c => c,
    };
    let replaced: String = without_invisible(name).chars().map(replace).collect();
    let trimmed = replaced.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, extension) = split(trimmed);
    let mut stem = String::from(cut(stem, LONGEST - extension.len()).trim_end());
    if is_windows_device(&stem) {
        stem.insert(0, '_');
    }
    if stem.is_empty() { format!("File{extension}") } else { format!("{stem}{extension}") }
}

/// The name to use when `number - 1` files have this one already: "Photo (2).heic".
pub fn numbered_file_name(name: &str, number: u32) -> String {
    let (stem, extension) = split(name);
    if number < 2 { name.into() } else { format!("{stem} ({number}){extension}") }
}

/// The name, and its extension with the dot.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= LONGEST_EXTENSION => name.split_at(dot),
        _ => (name, ""),
    }
}

fn cut(text: &str, longest: usize) -> &str {
    let mut end = longest.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '\u{2028}' | '\u{2029}')
}
