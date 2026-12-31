//! Finds out which of Bound's keys a PC's security chip can hold. It makes a few keys, tries what Bound needs
//! of them, and deletes them again. It sends nothing anywhere.
#![cfg_attr(not(windows), allow(unused))]

#[cfg(not(windows))]
fn main() {
    println!("Run this on Windows.");
}

#[cfg(windows)]
fn main() {
    probe::run();
}

#[cfg(windows)]
mod probe {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Security::Cryptography::*;

    /// A provider, and whether its keys are in hardware.
    const PROVIDERS: [(&str, &str); 2] =
        [("Security chip (TPM)", "Microsoft Platform Crypto Provider"), ("Windows, in software", "Microsoft Software Key Storage Provider")];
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

    fn make(provider: NCRYPT_PROV_HANDLE, algorithm: &str, parameters: Option<&str>) -> Result<Key, String> {
        let (algorithm, name) = (wide(algorithm), wide(&format!("bound-probe-{algorithm}")));
        let mut handle = 0;
        // SAFETY: the strings end with a zero and outlive the calls.
        unsafe {
            check(NCryptCreatePersistedKey(provider, &mut handle, algorithm.as_ptr(), name.as_ptr(), 0, OVERWRITE))?;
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
        let (hash, mut signature, mut size) = ([7u8; 32], [0u8; 5000], 0);
        // SAFETY: both buffers have the lengths that are given.
        unsafe { check(NCryptSignHash(key.0, null(), hash.as_ptr(), 32, signature.as_mut_ptr(), 5000, &mut size, SILENT))? };
        Ok(size as usize)
    }

    /// What Bound needs: the shared secret itself, not something that Windows derived from it.
    fn agree(provider: NCRYPT_PROV_HANDLE, key: &Key, other: &Key) -> Result<[u8; 32], String> {
        let (blob, kind, raw) = (export(other, "ECCPUBLICBLOB")?, wide("ECCPUBLICBLOB"), wide("TRUNCATE"));
        let (mut public, mut secret, mut shared, mut size) = (0, 0, [0u8; 32], 0);
        // SAFETY: the handles are valid until they're freed below, and the buffers have the lengths given.
        unsafe {
            check(NCryptImportKey(provider, 0, kind.as_ptr(), null(), &mut public, blob.as_ptr(), blob.len() as u32, SILENT)).map_err(|reason| format!("import: {reason}"))?;
            let agreed = check(NCryptSecretAgreement(key.0, public, &mut secret, SILENT)).map_err(|reason| format!("agreement: {reason}"));
            NCryptFreeObject(public);
            agreed?;
            let derived = check(NCryptDeriveKey(secret, raw.as_ptr(), null(), shared.as_mut_ptr(), 32, &mut size, SILENT)).map_err(|reason| format!("raw secret: {reason}"));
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
        for (title, provider) in PROVIDERS {
            println!("\n{title}:");
            let (name, mut handle) = (wide(provider), 0);
            // SAFETY: the name ends with a zero.
            let opened = check(unsafe { NCryptOpenStorageProvider(&mut handle, name.as_ptr(), 0) });
            if say("opens", opened).is_none() {
                continue;
            }
            if let Some(key) = say("P-256 key for signing", make(handle, "ECDSA_P256", None)) {
                say("  signs", sign(&key));
            }
            if let Some(key) = say("P-256 key for agreement", make(handle, "ECDH_P256", None)) {
                // One key is enough: agreeing with itself takes the same steps.
                say("  gives the shared secret", agree(handle, &key, &key));
                let refused = if export(&key, "ECCPRIVATEBLOB").is_err() { Ok(()) } else { Err("it can be exported".into()) };
                say("  never leaves", refused);
            }
            if let Some(key) = say("ML-DSA-65 key", make(handle, "ML-DSA", Some("65"))) {
                say("  signs", sign(&key));
            }
            say("ML-KEM-768 key", make(handle, "ML-KEM", Some("768")));
            say("AES key, to encrypt other keys with", make(handle, "AES", None));
            // SAFETY: the handle is valid, and every key made with it is gone.
            unsafe { NCryptFreeObject(handle) };
        }
    }
}
