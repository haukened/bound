//! Small secrets, each in a file that only this Windows user can open.
use std::{fs, io::Write, path::PathBuf};

use crate::{
    failure::{Done, Failure},
    system,
};

pub struct Secrets(PathBuf);

impl Secrets {
    /// Keeps them in this folder. It's made with the first one.
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// Those whose names begin with this, in order.
    pub fn names(&self, beginning: &str) -> Done<Vec<String>> {
        if !self.0.exists() {
            return Ok(vec![]);
        }
        let mut names = vec![];
        for file in fs::read_dir(&self.0)? {
            let name = file?.file_name().to_string_lossy().into_owned();
            if name.starts_with(beginning) && !name.ends_with(UNFINISHED) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn read(&self, name: &str) -> Done<Option<Vec<u8>>> {
        let file = self.0.join(name);
        if !file.exists() {
            return Ok(None);
        }
        Ok(Some(system::open(&fs::read(file)?)?))
    }

    /// Also replaces one. Wherever this is stopped, the file has the old secret or the new one.
    pub fn save(&self, name: &str, secret: &[u8]) -> Done {
        fs::create_dir_all(&self.0)?;
        let unfinished = self.0.join(format!("{name}{UNFINISHED}"));
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(&system::seal(secret)?)?;
        file.sync_all()?;
        drop(file);
        Ok(fs::rename(unfinished, self.0.join(name))?)
    }

    pub fn delete(&self, name: &str) -> Done {
        match fs::remove_file(self.0.join(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub fn delete_all(&self) -> Done {
        if self.0.exists() { fs::remove_dir_all(&self.0).map_err(Failure::from) } else { Ok(()) }
    }
}

const UNFINISHED: &str = ".new";
