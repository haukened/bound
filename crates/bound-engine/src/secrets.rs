//! Small secrets, each in a file that only this app can open, as the system sealed it.
use std::{fs, io::Write, path::PathBuf, sync::Arc};

use crate::{
    failure::{Done, Failure},
    platform::Safe,
};

pub struct Secrets {
    folder: PathBuf,
    safe: Arc<dyn Safe>,
}

impl Secrets {
    /// Keeps them in this folder. It's made with the first one.
    pub fn new(folder: PathBuf, safe: Arc<dyn Safe>) -> Self {
        Self { folder, safe }
    }

    /// Those whose names begin with this, in order.
    pub fn names(&self, beginning: &str) -> Done<Vec<String>> {
        if !self.folder.exists() {
            return Ok(vec![]);
        }
        let mut names = vec![];
        for file in fs::read_dir(&self.folder)? {
            let name = file?.file_name().to_string_lossy().into_owned();
            if name.starts_with(beginning) && !name.ends_with(UNFINISHED) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn read(&self, name: &str) -> Done<Option<Vec<u8>>> {
        let file = self.folder.join(name);
        if !file.exists() {
            return Ok(None);
        }
        Ok(Some(self.safe.open(name, &fs::read(file)?)?))
    }

    /// Also replaces one. It keeps its name from then on, as that's sealed with it. Wherever this is stopped, the file
    /// has the old secret or the new one.
    pub fn save(&self, name: &str, secret: &[u8]) -> Done {
        fs::create_dir_all(&self.folder)?;
        let unfinished = self.folder.join(format!("{name}{UNFINISHED}"));
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(&self.safe.seal(name, secret)?)?;
        file.sync_all()?;
        drop(file);
        Ok(fs::rename(unfinished, self.folder.join(name))?)
    }

    pub fn delete(&self, name: &str) -> Done {
        match fs::remove_file(self.folder.join(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub fn delete_all(&self) -> Done {
        if self.folder.exists() { fs::remove_dir_all(&self.folder).map_err(Failure::from) } else { Ok(()) }
    }
}

const UNFINISHED: &str = ".new";

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_only_counts_under_its_own_name() {
        let folder = std::env::temp_dir().join(format!("bound-secrets-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        // On Windows, the real one can't tell.
        let secrets = Secrets::new(folder.clone(), crate::tests::stand_ins::platform().safe);
        secrets.save("one", b"first").unwrap();
        secrets.save("two", b"second").unwrap();
        secrets.save("one", b"third").unwrap();
        assert_eq!(secrets.names("").unwrap(), ["one", "two"]);
        assert_eq!((secrets.read("one").unwrap().unwrap(), secrets.read("two").unwrap().unwrap()), (b"third".to_vec(), b"second".to_vec()));
        fs::rename(folder.join("one"), folder.join("two")).unwrap();
        assert!(secrets.read("two").is_err());
        let _ = fs::remove_dir_all(&folder);
    }
}
