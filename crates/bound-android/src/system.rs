//! What Android does with files and connections. It's Linux below, so the app isn't needed for it.
use std::{
    fs::DirBuilder,
    io,
    net::{Shutdown, TcpStream},
    path::Path,
};

use bound_engine::platform::System;

pub struct AndroidSystem;

impl System for AndroidSystem {
    fn free_space(&self, folder: &Path) -> Option<u64> {
        #[cfg(unix)]
        return rustix::fs::statvfs(folder).ok().and_then(|disk| disk.f_bavail.checked_mul(disk.f_frsize));
        // This is also built on Windows, with all the other crates.
        #[cfg(not(unix))]
        {
            let _ = folder;
            None
        }
    }

    /// Android asks before it installs an app from a file, wherever that came from. It has no mark for others.
    fn mark_as_downloaded(&self, _: &Path) -> io::Result<()> {
        Ok(())
    }

    /// The folders that this is for have names that begin with a dot, and file managers leave those out.
    fn hide(&self, _: &Path) {}

    fn private_folder(&self, folder: &Path) -> io::Result<()> {
        let mut new = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
        new.recursive(false).create(folder)
    }

    /// Android decides by the place, not by rights that a file has.
    fn inherit_rights(&self, _: &Path) {}

    fn cut_off(&self, stream: &TcpStream) {
        let _ = stream.shutdown(Shutdown::Both);
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{fs, io::Read, net::TcpListener, os::unix::fs::PermissionsExt, thread, time::Duration};

    use super::*;

    #[test]
    fn a_private_folder_is_new_and_only_the_owners() {
        let folder = std::env::temp_dir().join(format!("bound-android-private-{}", std::process::id()));
        assert!(AndroidSystem.free_space(&folder).is_none());
        AndroidSystem.private_folder(&folder).unwrap();
        assert!(AndroidSystem.private_folder(&folder).is_err());
        assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(AndroidSystem.free_space(&folder).unwrap() > 0);
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn a_connection_ends_while_another_thread_waits_for_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_there, same) = (listener.accept().unwrap(), stream.try_clone().unwrap());
        let waiting = thread::spawn(move || stream.read(&mut [0]).unwrap());
        thread::sleep(Duration::from_millis(50));
        AndroidSystem.cut_off(&same);
        assert_eq!(waiting.join().unwrap(), 0);
    }
}
