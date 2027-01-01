//! What the owner chose on this device, and a few notes that are no secrets. A text file with a line for each.
use std::{collections::BTreeMap, fs, io::Write, path::PathBuf};

use crate::failure::Done;

pub struct Settings {
    file: PathBuf,
    all: BTreeMap<String, String>,
}

impl Settings {
    pub fn open(file: PathBuf) -> Self {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let all = text.lines().filter_map(|line| line.split_once('\t')).map(|(name, value)| (name.into(), value.into())).collect();
        Self { file, all }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.all.get(name).map(String::as_str)
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.get(name) == Some("yes")
    }

    /// All of those whose names begin with this, without the beginning.
    pub fn all(&self, beginning: &str) -> impl Iterator<Item = (&str, &str)> {
        self.all.iter().filter_map(move |(name, value)| Some((name.strip_prefix(beginning)?, value.as_str())))
    }

    /// A value has no line breaks: what the system gives as a path or a number never does.
    pub fn set(&mut self, name: &str, value: Option<&str>) -> Done {
        match value {
            Some(value) => self.all.insert(name.into(), value.replace(['\n', '\r'], " ")),
            None => self.all.remove(name),
        };
        let text: String = self.all.iter().map(|(name, value)| format!("{name}\t{value}\n")).collect();
        let unfinished = self.file.with_extension("new");
        // Otherwise an empty file could be all that's there after a power cut.
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        Ok(fs::rename(unfinished, &self.file)?)
    }

    pub fn turn(&mut self, name: &str, on: bool) -> Done {
        self.set(name, on.then_some("yes"))
    }

    pub fn forget_all(&mut self) -> Done {
        self.all.clear();
        if self.file.exists() { Ok(fs::remove_file(&self.file)?) } else { Ok(()) }
    }
}
