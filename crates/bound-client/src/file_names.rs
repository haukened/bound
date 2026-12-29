//! Names for files that others chose the name of.
use alloc::{format, string::String};

/// The longest name, in bytes. Leaves room for a number within the 255 that file systems allow.
const LONGEST: usize = 200;
/// Longer than this, what follows the last dot isn't a kind of file.
const LONGEST_EXTENSION: usize = 16;
/// Windows gives these a meaning, with any extension.
const RESERVED: &[&str] = &["con", "prn", "aux", "nul", "com", "lpt"];

/// Turns a sender's name into one that's safe on every platform: it can't lead out of the folder,
/// hide the file, or look like another name than it is.
pub fn safe_file_name(name: &str) -> String {
    let replaced: String = name.chars().filter(|c| !is_invisible(*c)).map(|c| if is_unsafe(c) { '_' } else { c }).collect();
    let trimmed = replaced.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, extension) = split(trimmed);
    let mut stem = String::from(cut(stem, LONGEST - extension.len()).trim_end());
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let is_port = first.len() == 4 && first.ends_with(|c: char| c.is_ascii_digit());
    if RESERVED.contains(&if is_port { first.get(..3).unwrap_or_default() } else { &first }) {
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

/// Some of these turn text around, so that "gpj.exe" shows as "exe.jpg". A joiner stays, since
/// emoji and some scripts need it.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}
