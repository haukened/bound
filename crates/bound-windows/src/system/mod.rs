//! What only Windows can do.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "elsewhere.rs")]
mod this;

pub use this::*;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    /// What the system says about who can open this, without its name.
    fn rights(path: &std::path::Path) -> String {
        #[cfg(windows)]
        {
            let said = std::process::Command::new("icacls").arg(path).output().unwrap().stdout;
            String::from_utf8_lossy(&said).replace(&*path.to_string_lossy(), "").split_whitespace().collect::<Vec<_>>().join(" ")
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            format!("{:o}", fs::metadata(path).unwrap().permissions().mode() & 0o777)
        }
    }

    #[test]
    fn a_private_folder_is_the_owners_until_it_moves() {
        let here = std::env::temp_dir().join(format!("bound-rights-{}", std::process::id()));
        let (private, moved, usual) = (here.join("private"), here.join("moved"), here.join("usual"));
        fs::create_dir_all(&usual).unwrap();
        fs::write(usual.join("a"), "a").unwrap();
        super::private_folder(&private).unwrap();
        // It's never somebody else's.
        assert!(super::private_folder(&private).is_err());
        let alone = rights(&private);
        // Windows marks what comes from the folder above with an I.
        assert!(if cfg!(windows) { !alone.contains("(I)") } else { alone == "700" }, "{alone}");
        assert_ne!(alone, rights(&usual));

        fs::create_dir(private.join("folder")).unwrap();
        fs::write(private.join("folder/a"), "a").unwrap();
        if cfg!(windows) {
            assert_ne!(rights(&private.join("folder/a")), rights(&usual.join("a")));
        }
        fs::rename(private.join("folder"), &moved).unwrap();
        super::inherit_rights(&moved);
        // Who can do what is the same. Windows marks only some of it as coming from above.
        let same = |path: &std::path::Path| rights(path).replace("(I)", "");
        assert_eq!((same(&moved), same(&moved.join("a"))), (same(&usual), same(&usual.join("a"))));
        fs::remove_dir_all(here).unwrap();
    }
}
