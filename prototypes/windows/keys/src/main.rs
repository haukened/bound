//! Finds out which of Bound's keys a PC's security chip can hold. It makes a few keys, tries what Bound needs
//! of them, and deletes them again. It sends nothing anywhere.
#![cfg_attr(not(windows), allow(unused))]

#[cfg(not(windows))]
fn main() {
    println!("Run this on Windows.");
}

#[cfg(windows)]
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("keep") => probe::keep(false),
        Some("later") => probe::keep(true),
        Some("several") => probe::several(std::env::args().nth(2).as_deref() == Some("later")),
        _ => probe::run(),
    }
}

#[cfg(windows)]
mod probe {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Security::Cryptography::*;

    /// Where keys can be: the provider, and what to ask of it when a key is made.
    const PLACES: [(&str, &str, u32); 3] = [
        ("Security chip (TPM)", "Microsoft Platform Crypto Provider", 0),
        // Windows itself can't read these either. A small second system next to it holds them.
        ("Isolated from Windows (VBS)", "Microsoft Software Key Storage Provider", NCRYPT_USE_VIRTUAL_ISOLATION_FLAG),
        ("Windows, in software", "Microsoft Software Key Storage Provider", 0),
    ];
    const OVERWRITE: u32 = 0x80;
    const SILENT: u32 = 0x40;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn check(code: i32) -> Result<(), String> {
        if code == 0 { Ok(()) } else { Err(format!("0x{:08X}", code as u32)) }
    }

    fn say<T>(what: &str, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => {
                println!("  yes  {what}");
                Some(value)
            }
            Err(reason) => {
                println!("  no   {what} ({reason})");
                None
            }
        }
    }

    struct Key(NCRYPT_KEY_HANDLE);

    /// A provider, and the flags for each new key.
    #[derive(Clone, Copy)]
    struct Place(NCRYPT_PROV_HANDLE, u32);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcAddress(module: *mut core::ffi::c_void, name: *const u8) -> *const core::ffi::c_void;
        fn GetModuleHandleA(name: *const u8) -> *mut core::ffi::c_void;
    }
    type Encapsulate = unsafe extern "system" fn(NCRYPT_KEY_HANDLE, *mut u8, u32, *mut u32, *mut u8, u32, *mut u32, u32) -> i32;
    type Decapsulate = unsafe extern "system" fn(NCRYPT_KEY_HANDLE, *const u8, u32, *mut u8, u32, *mut u32, u32) -> i32;

    /// Makes a secret for the key, and has the key find it again. Older versions of Windows can't.
    fn encapsulate(key: &Key) -> Result<(), String> {
        // SAFETY: both functions have these parameters in ncrypt.h, and the buffers have the lengths given.
        unsafe {
            let library = GetModuleHandleA(c"ncrypt.dll".as_ptr().cast());
            let (make, open) = (GetProcAddress(library, c"NCryptEncapsulate".as_ptr().cast()), GetProcAddress(library, c"NCryptDecapsulate".as_ptr().cast()));
            if make.is_null() || open.is_null() {
                return Err("this Windows has no such function".into());
            }
            let (make, open): (Encapsulate, Decapsulate) = (std::mem::transmute(make), std::mem::transmute(open));
            let (mut ours, mut theirs, mut share) = ([0u8; 32], [1u8; 32], [0u8; 1088]);
            let (mut size, mut share_size) = (0, 0);
            check(make(key.0, ours.as_mut_ptr(), 32, &mut size, share.as_mut_ptr(), 1088, &mut share_size, 0)).map_err(|reason| format!("making: {reason}"))?;
            check(open(key.0, share.as_ptr(), share_size, theirs.as_mut_ptr(), 32, &mut size, 0)).map_err(|reason| format!("opening: {reason}"))?;
            if ours == theirs { Ok(()) } else { Err("not the same secret".into()) }
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: this is the only owner of a valid handle. Deleting a key also frees it.
            unsafe {
                if NCryptDeleteKey(self.0, SILENT) != 0 {
                    NCryptFreeObject(self.0);
                }
            }
        }
    }

    fn make(place: Place, algorithm: &str, parameters: Option<&str>) -> Result<Key, String> {
        let (algorithm, name) = (wide(algorithm), wide(&format!("bound-probe-{algorithm}")));
        let mut handle = 0;
        // SAFETY: the strings end with a zero and outlive the calls.
        unsafe {
            check(NCryptCreatePersistedKey(place.0, &mut handle, algorithm.as_ptr(), name.as_ptr(), 0, OVERWRITE | place.1))?;
            if let Some(parameters) = parameters {
                let (property, value) = (wide("ParameterSetName"), wide(parameters));
                if let Err(reason) = check(NCryptSetProperty(handle, property.as_ptr(), value.as_ptr().cast(), value.len() as u32 * 2, 0)) {
                    NCryptFreeObject(handle);
                    return Err(format!("parameters: {reason}"));
                }
            }
            if let Err(reason) = check(NCryptFinalizeKey(handle, SILENT)) {
                NCryptFreeObject(handle);
                return Err(reason);
            }
        }
        Ok(Key(handle))
    }

    /// Asks Windows whether the key really is isolated.
    fn is_isolated(key: &Key) -> Result<(), String> {
        let (mut answer, mut size) = ([0u8; 4], 0);
        // SAFETY: the buffer has the length that's given.
        unsafe { check(NCryptGetProperty(key.0, NCRYPT_USE_VIRTUAL_ISOLATION_PROPERTY, answer.as_mut_ptr(), 4, &mut size, 0))? };
        if u32::from_le_bytes(answer) != 0 { Ok(()) } else { Err("it isn't".into()) }
    }

    /// Makes a key that stays, or uses the one that an earlier run made and deletes it.
    pub fn keep(is_later: bool) {
        let provider = wide("Microsoft Software Key Storage Provider");
        let (algorithm, name, mut handle, mut key) = (wide("ML-DSA"), wide("bound-probe-kept"), 0, 0);
        // SAFETY: the strings end with a zero and outlive the calls.
        let done = unsafe {
            check(NCryptOpenStorageProvider(&mut handle, provider.as_ptr(), 0)).and_then(|()| {
                if is_later {
                    return check(NCryptOpenKey(handle, &mut key, name.as_ptr(), 0, SILENT));
                }
                let (property, value) = (wide("ParameterSetName"), wide("65"));
                check(NCryptCreatePersistedKey(handle, &mut key, algorithm.as_ptr(), name.as_ptr(), 0, OVERWRITE | NCRYPT_USE_VIRTUAL_ISOLATION_FLAG))?;
                check(NCryptSetProperty(key, property.as_ptr(), value.as_ptr().cast(), value.len() as u32 * 2, 0))?;
                check(NCryptFinalizeKey(key, SILENT))
            })
        };
        if say(if is_later { "a later run finds the isolated key" } else { "makes an isolated key that stays" }, done).is_none() {
            return;
        }
        let key = Key(key);
        say("  it's isolated", is_isolated(&key));
        say("  it signs", sign(&key));
        if !is_later {
            // The next run needs it.
            std::mem::forget(key);
        }
    }

    /// Opens several isolated keys at once, as Bound does, and finds out which of them sign and when.
    pub fn several(is_later: bool) {
        let provider = wide("Microsoft Software Key Storage Provider");
        let mut handle = 0;
        // SAFETY: the name ends with a zero.
        if say("opens", check(unsafe { NCryptOpenStorageProvider(&mut handle, provider.as_ptr(), 0) })).is_none() {
            return;
        }
        let kept = [("one", "ML-DSA", "65"), ("two", "ML-DSA", "65"), ("three", "ML-KEM", "768")].map(|(name, algorithm, parameters)| {
            let (name, mut key) = (wide(&format!("bound-probe-several-{name}")), 0);
            // SAFETY: the strings end with a zero and outlive the calls.
            let done = unsafe {
                if is_later {
                    check(NCryptOpenKey(handle, &mut key, name.as_ptr(), 0, SILENT))
                } else {
                    let (algorithm, property, value) = (wide(algorithm), wide("ParameterSetName"), wide(parameters));
                    check(NCryptCreatePersistedKey(handle, &mut key, algorithm.as_ptr(), name.as_ptr(), 0, OVERWRITE | NCRYPT_USE_VIRTUAL_ISOLATION_FLAG))
                        .and_then(|()| check(NCryptSetProperty(key, property.as_ptr(), value.as_ptr().cast(), value.len() as u32 * 2, 0)))
                        .and_then(|()| check(NCryptFinalizeKey(key, SILENT)))
                }
            };
            say("has a key", done);
            std::mem::ManuallyDrop::new(Key(key))
        });
        let [one, two, _] = &kept;
        let try_out = |when: &str| {
            for (name, key) in [("one", one), ("two", two)] {
                for bytes in [32, 100, 146, 1000, 10_000, 100_000] {
                    for flags in [0, SILENT] {
                        let (message, mut signature, mut size) = (vec![7u8; bytes], vec![0u8; 3309], 0);
                        // SAFETY: the buffers have the lengths given.
                        let done = check(unsafe {
                            NCryptSignHash(key.0, null(), message.as_ptr(), bytes as u32, signature.as_mut_ptr(), 3309, &mut size, flags)
                        });
                        say(&format!("{when}: {name} signs {bytes} bytes, flags {flags:#x}"), done);
                    }
                }
            }
        };
        try_out("at first");
        say("one is exported", export(one, "PQDSAPUBLICBLOB"));
        try_out("after exporting one");
        say("one is isolated", is_isolated(one));
        try_out("after asking whether one is isolated");
        std::thread::scope(|scope| scope.spawn(|| try_out("on another thread")).join()).ok();
        std::thread::sleep(std::time::Duration::from_secs(3));
        try_out("after three seconds");
        // The first run leaves the keys for the later ones. The runner is thrown away afterwards.
        for key in &kept {
            // SAFETY: the handle isn't used after this.
            unsafe { NCryptFreeObject(key.0) };
        }
    }

    fn export(key: &Key, kind: &str) -> Result<Vec<u8>, String> {
        let (kind, mut size) = (wide(kind), 0);
        // SAFETY: the first call only asks for the size, and the second gets a buffer of that size.
        unsafe {
            check(NCryptExportKey(key.0, 0, kind.as_ptr(), null(), null_mut(), 0, &mut size, SILENT))?;
            let mut blob = vec![0; size as usize];
            check(NCryptExportKey(key.0, 0, kind.as_ptr(), null(), blob.as_mut_ptr(), size, &mut size, SILENT))?;
            blob.truncate(size as usize);
            Ok(blob)
        }
    }

    fn sign(key: &Key) -> Result<usize, String> {
        let (message, mut size) = ([7u8; 32], 0);
        // SAFETY: the first call only asks for the size, and the second gets a buffer of that size.
        unsafe {
            check(NCryptSignHash(key.0, null(), message.as_ptr(), 32, null_mut(), 0, &mut size, 0)).map_err(|reason| format!("size: {reason}"))?;
            let mut signature = vec![0; size as usize];
            check(NCryptSignHash(key.0, null(), message.as_ptr(), 32, signature.as_mut_ptr(), size, &mut size, 0))?;
        }
        Ok(size as usize)
    }

    /// What Bound needs: the shared secret itself, not something that Windows derived from it.
    fn agree(place: Place, key: &Key, other: &Key) -> Result<[u8; 32], String> {
        let (blob, kind, raw) = (export(other, "ECCPUBLICBLOB")?, wide("ECCPUBLICBLOB"), wide("TRUNCATE"));
        let (mut public, mut secret, mut shared, mut size) = (0, 0, [0u8; 32], 0);
        // SAFETY: the handles are valid until they're freed below, and the buffers have the lengths given.
        unsafe {
            check(NCryptImportKey(place.0, 0, kind.as_ptr(), null(), &mut public, blob.as_ptr(), blob.len() as u32, SILENT)).map_err(|reason| format!("import: {reason}"))?;
            let agreed = check(NCryptSecretAgreement(key.0, public, &mut secret, SILENT)).map_err(|reason| format!("agreement: {reason}"));
            NCryptFreeObject(public);
            agreed?;
            let derived = check(NCryptDeriveKey(secret, raw.as_ptr(), null(), shared.as_mut_ptr(), 32, &mut size, 0)).map_err(|reason| format!("raw secret: {reason}"));
            NCryptFreeObject(secret);
            derived?;
        }
        if size == 32 { Ok(shared) } else { Err(format!("{size} bytes")) }
    }

    fn software_algorithm(name: &str) -> Result<(), String> {
        let (name, mut handle) = (wide(name), null_mut());
        // SAFETY: the name ends with a zero, and the handle is closed if there is one.
        unsafe {
            check(BCryptOpenAlgorithmProvider(&mut handle, name.as_ptr(), null(), 0))?;
            BCryptCloseAlgorithmProvider(handle, 0);
        }
        Ok(())
    }

    pub fn run() {
        println!("Algorithms that Windows has:");
        for name in ["ML-KEM", "ML-DSA"] {
            say(name, software_algorithm(name));
        }
        for (title, provider, flags) in PLACES {
            println!("\n{title}:");
            let (name, mut handle) = (wide(provider), 0);
            // SAFETY: the name ends with a zero.
            let opened = check(unsafe { NCryptOpenStorageProvider(&mut handle, name.as_ptr(), 0) });
            if say("opens", opened).is_none() {
                continue;
            }
            let place = Place(handle, flags);
            if let Some(key) = say("P-256 key for signing", make(place, "ECDSA_P256", None)) {
                say("  signs", sign(&key));
            }
            if let Some(key) = say("P-256 key for agreement", make(place, "ECDH_P256", None)) {
                // One key is enough: agreeing with itself takes the same steps.
                say("  gives the shared secret", agree(place, &key, &key));
                let refused = if export(&key, "ECCPRIVATEBLOB").is_err() { Ok(()) } else { Err("it can be exported".into()) };
                say("  never leaves", refused);
            }
            if let Some(key) = say("ML-DSA-65 key", make(place, "ML-DSA", Some("65"))) {
                let signed = sign(&key).and_then(|size| if size == 3309 { Ok(()) } else { Err(format!("{size} bytes")) });
                say("  signs", signed);
            }
            if let Some(key) = say("ML-KEM-768 key", make(place, "ML-KEM", Some("768"))) {
                say("  finds the secret", encapsulate(&key));
                if flags != 0 {
                    say("  is isolated, says Windows", is_isolated(&key));
                }
            }
            say("AES key, to encrypt other keys with", make(place, "AES", None));
            // SAFETY: the handle is valid, and every key made with it is gone.
            unsafe { NCryptFreeObject(handle) };
        }
    }
}
