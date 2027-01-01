//! Keys that Windows holds. The post-quantum ones are isolated from Windows itself where the PC can do that.
//! The P-256 one can't be, because an isolated key doesn't give the shared secret that Bound needs. Whoever
//! opens something needs both, so taking that one alone is of no use.
#![allow(unsafe_code)] // Windows holds the keys, and its functions take pointers.

use std::{
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::Win32::Security::Cryptography::*;

const SILENT: u32 = 0x40;

pub struct Keys {
    signing: Key,
    admin: Key,
    ml_kem: Key,
    p256: Key,
    provider: NCRYPT_PROV_HANDLE,
    is_isolated: bool,
}

struct Key(NCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this is the only owner of a valid handle. The key itself stays.
        unsafe { NCryptFreeObject(self.0) };
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetProcAddress(module: *mut core::ffi::c_void, name: *const u8) -> *const core::ffi::c_void;
    fn GetModuleHandleA(name: *const u8) -> *mut core::ffi::c_void;
}
type Decapsulate = unsafe extern "system" fn(NCRYPT_KEY_HANDLE, *const u8, u32, *mut u8, u32, *mut u32, u32) -> i32;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(what: &str, code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("{what}: 0x{:08X}", code as u32)) }
}

/// Opens the key with this name, or makes it.
fn key(provider: NCRYPT_PROV_HANDLE, name: &str, algorithm: &str, parameters: Option<&str>, flags: u32) -> Result<Key, String> {
    let (name, algorithm, mut handle) = (wide(name), wide(algorithm), 0);
    // SAFETY: the strings end with a zero and outlive the calls.
    unsafe {
        if NCryptOpenKey(provider, &mut handle, name.as_ptr(), 0, SILENT) == 0 {
            return Ok(Key(handle));
        }
        check("new key", NCryptCreatePersistedKey(provider, &mut handle, algorithm.as_ptr(), name.as_ptr(), 0, flags))?;
        let key = Key(handle);
        if let Some(parameters) = parameters {
            let (property, value) = (wide("ParameterSetName"), wide(parameters));
            check("parameters", NCryptSetProperty(handle, property.as_ptr(), value.as_ptr().cast(), value.len() as u32 * 2, 0))?;
        }
        check("finish key", NCryptFinalizeKey(handle, SILENT))?;
        Ok(key)
    }
}

fn export(key: &Key, kind: &str) -> Result<Vec<u8>, String> {
    let (kind, mut size) = (wide(kind), 0);
    // SAFETY: the first call only asks for the size, and the second gets a buffer of that size.
    unsafe {
        check("export", NCryptExportKey(key.0, 0, kind.as_ptr(), null(), null_mut(), 0, &mut size, SILENT))?;
        let mut blob = vec![0; size as usize];
        check("export", NCryptExportKey(key.0, 0, kind.as_ptr(), null(), blob.as_mut_ptr(), size, &mut size, SILENT))?;
        blob.truncate(size as usize);
        Ok(blob)
    }
}

/// The key itself is the end of what Windows exports.
fn ending(blob: Vec<u8>, bytes: usize) -> Result<Vec<u8>, String> {
    let start = blob.len().checked_sub(bytes).ok_or("too short a key")?;
    Ok(blob[start..].to_vec())
}

fn sign(key: &Key, message: &[u8]) -> Result<Vec<u8>, String> {
    let (mut signature, mut size) = (vec![0; 3309], 0);
    // SAFETY: the buffers have the lengths given.
    check("sign", unsafe { NCryptSignHash(key.0, null(), message.as_ptr(), message.len() as u32, signature.as_mut_ptr(), 3309, &mut size, SILENT) })?;
    signature.truncate(size as usize);
    Ok(signature)
}

impl Keys {
    pub fn open(folder: &Path) -> Result<Self, String> {
        // Several devices can be tried out on one PC.
        let device = folder.file_name().ok_or("no folder")?.to_string_lossy().into_owned();
        let (name, mut provider) = (wide("Microsoft Software Key Storage Provider"), 0);
        // SAFETY: the name ends with a zero.
        check("provider", unsafe { NCryptOpenStorageProvider(&mut provider, name.as_ptr(), 0) })?;
        let named = |what: &str| format!("bound-prototype-{device}-{what}");
        let all = |flags| {
            Ok::<_, String>((
                key(provider, &named("signing"), "ML-DSA", Some("65"), flags)?,
                key(provider, &named("admin"), "ML-DSA", Some("65"), flags)?,
                key(provider, &named("ml-kem"), "ML-KEM", Some("768"), flags)?,
            ))
        };
        let (signing, admin, ml_kem) = all(NCRYPT_USE_VIRTUAL_ISOLATION_FLAG).or_else(|_| all(0))?;
        let is_isolated = [&signing, &admin, &ml_kem].into_iter().all(|key| {
            let (mut answer, mut size) = ([0u8; 4], 0);
            // SAFETY: the buffer has the length that's given.
            let asked = unsafe { NCryptGetProperty(key.0, NCRYPT_USE_VIRTUAL_ISOLATION_PROPERTY, answer.as_mut_ptr(), 4, &mut size, 0) };
            asked == 0 && answer != [0; 4]
        });
        let p256 = key(provider, &named("p256"), "ECDH_P256", None, 0)?;
        Ok(Self { signing, admin, ml_kem, p256, provider, is_isolated })
    }

    pub fn place(&self) -> &'static str {
        if self.is_isolated { "isolated from Windows" } else { "in Windows, in software" }
    }
    pub fn signing_public(&self) -> Result<Vec<u8>, String> {
        export(&self.signing, "PQDSAPUBLICBLOB").and_then(|blob| ending(blob, 1952))
    }
    pub fn admin_public(&self) -> Result<Vec<u8>, String> {
        export(&self.admin, "PQDSAPUBLICBLOB").and_then(|blob| ending(blob, 1952))
    }
    pub fn ml_kem_public(&self) -> Result<Vec<u8>, String> {
        export(&self.ml_kem, "MLKEMPUBLICBLOB").and_then(|blob| ending(blob, 1184))
    }
    pub fn point(&self) -> Result<Vec<u8>, String> {
        let ends = export(&self.p256, "ECCPUBLICBLOB").and_then(|blob| ending(blob, 64))?;
        Ok([vec![4], ends].concat())
    }
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        sign(&self.signing, message)
    }
    pub fn sign_as_admin(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        sign(&self.admin, message)
    }

    pub fn decapsulate(&self, share: &[u8]) -> Result<Vec<u8>, String> {
        let (mut secret, mut size) = (vec![0; 32], 0);
        // SAFETY: the function has these parameters in ncrypt.h, and the buffers have the lengths given.
        unsafe {
            let open = GetProcAddress(GetModuleHandleA(c"ncrypt.dll".as_ptr().cast()), c"NCryptDecapsulate".as_ptr().cast());
            if open.is_null() {
                return Err("this Windows can't open post-quantum secrets".into());
            }
            let open: Decapsulate = std::mem::transmute(open);
            check("decapsulate", open(self.ml_kem.0, share.as_ptr(), share.len() as u32, secret.as_mut_ptr(), 32, &mut size, 0))?;
        }
        Ok(secret)
    }

    pub fn agree(&self, point: &[u8]) -> Result<Vec<u8>, String> {
        if point.len() != 65 || point[0] != 4 {
            return Err("not a point".into());
        }
        let blob = [&BCRYPT_ECDH_PUBLIC_P256_MAGIC.to_le_bytes()[..], &32u32.to_le_bytes(), &point[1..]].concat();
        let (kind, raw) = (wide("ECCPUBLICBLOB"), wide("TRUNCATE"));
        let (mut public, mut agreed, mut secret, mut size) = (0, 0, vec![0; 32], 0);
        // SAFETY: the handles are valid until they're freed below, and the buffers have the lengths given.
        unsafe {
            check("import", NCryptImportKey(self.provider, 0, kind.as_ptr(), null(), &mut public, blob.as_ptr(), blob.len() as u32, SILENT))?;
            let done = check("agree", NCryptSecretAgreement(self.p256.0, public, &mut agreed, SILENT));
            NCryptFreeObject(public);
            done?;
            let done = check("raw secret", NCryptDeriveKey(agreed, raw.as_ptr(), null(), secret.as_mut_ptr(), 32, &mut size, 0));
            NCryptFreeObject(agreed);
            done?;
        }
        // Windows gives the number with its last byte first.
        secret.reverse();
        Ok(secret)
    }
}
