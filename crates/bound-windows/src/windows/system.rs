//! Keys that Windows holds. The post-quantum ones are isolated from Windows itself where the PC can do that.
//! The P-256 one can't be, because an isolated key doesn't give the shared secret that Bound needs. Whoever
//! opens something needs both, so taking that one alone is of no use.
#![allow(unsafe_code)]

use std::{
    fs, io,
    net::{Shutdown, TcpStream},
    os::windows::{ffi::OsStrExt, io::AsRawSocket},
    path::Path,
    ptr::{null, null_mut},
    sync::Arc,
};

use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree},
    Security::{
        ACL, ACL_REVISION,
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW},
        Cryptography::*,
        DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, UNPROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_HIDDEN, GetDiskFreeSpaceExW, SetFileAttributesW},
    System::IO::CancelIoEx,
};

use bound_engine::platform::{Done, Failure, Keys, Safe, System};

const SILENT: u32 = 0x40;

struct WindowsKeys {
    signing: Key,
    admin: Key,
    ml_kem: Key,
    p256: Key,
    provider: Provider,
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

fn check(what: &'static str, code: i32) -> Done {
    if code == 0 { Ok(()) } else { Err(Failure::Other(what, Some(code as u32))) }
}

struct Provider(NCRYPT_PROV_HANDLE);

impl Provider {
    fn open() -> Done<Self> {
        let (name, mut provider) = (wide("Microsoft Software Key Storage Provider"), 0);
        // SAFETY: the name ends with a zero.
        check("provider", unsafe { NCryptOpenStorageProvider(&mut provider, name.as_ptr(), 0) })?;
        Ok(Self(provider))
    }

    fn find(&self, name: &str) -> Done<Key> {
        let (name, mut handle) = (wide(name), 0);
        // SAFETY: the name ends with a zero and outlives the call.
        check("open key", unsafe { NCryptOpenKey(self.0, &mut handle, name.as_ptr(), 0, SILENT) })?;
        Ok(Key(handle))
    }

    fn make(&self, name: &str, algorithm: &str, parameters: Option<&str>, flags: u32) -> Done<Key> {
        let (name, algorithm, mut handle) = (wide(name), wide(algorithm), 0);
        // SAFETY: the strings end with a zero and outlive the calls.
        unsafe {
            check("new key", NCryptCreatePersistedKey(self.0, &mut handle, algorithm.as_ptr(), name.as_ptr(), 0, flags))?;
            let key = Key(handle);
            if let Some(parameters) = parameters {
                let (property, value) = (wide("ParameterSetName"), wide(parameters));
                check("parameters", NCryptSetProperty(handle, property.as_ptr(), value.as_ptr().cast(), value.len() as u32 * 2, 0))?;
            }
            check("finish key", NCryptFinalizeKey(handle, SILENT))?;
            Ok(key)
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: this is the only owner of a valid handle.
        unsafe { NCryptFreeObject(self.0) };
    }
}

/// Windows keeps the keys of all programs of one user together.
fn named(name: &str, what: &str) -> String {
    format!("bound-{name}-{what}")
}

fn export(key: &Key, kind: &str) -> Done<Vec<u8>> {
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
fn ending(blob: Vec<u8>, bytes: usize) -> Done<Vec<u8>> {
    let start = blob.len().checked_sub(bytes).ok_or(Failure::Other("too short a key", None))?;
    Ok(blob.get(start..).unwrap_or_default().to_vec())
}

fn sign(key: &Key, message: &[u8]) -> Done<Vec<u8>> {
    let (mut signature, mut size) = (vec![0; 3309], 0);
    // SAFETY: the buffers have the lengths given.
    check("sign", unsafe { NCryptSignHash(key.0, null(), message.as_ptr(), message.len() as u32, signature.as_mut_ptr(), 3309, &mut size, SILENT) })?;
    signature.truncate(size as usize);
    Ok(signature)
}

impl WindowsKeys {
    fn make(name: &str) -> Done<Self> {
        let provider = Provider::open()?;
        let all = |flags| {
            provider.make(&named(name, "signing"), "ML-DSA", Some("65"), flags)?;
            provider.make(&named(name, "admin"), "ML-DSA", Some("65"), flags)?;
            provider.make(&named(name, "ml-kem"), "ML-KEM", Some("768"), flags)
        };
        // A PC that can't isolate keys has them in software.
        if all(NCRYPT_USE_VIRTUAL_ISOLATION_FLAG).is_err() {
            Self::destroy(name)?;
            all(0)?;
        }
        provider.make(&named(name, "p256"), "ECDH_P256", None, 0)?;
        Self::open(name)
    }

    fn open(name: &str) -> Done<Self> {
        let provider = Provider::open()?;
        let find = |what| provider.find(&named(name, what));
        let (signing, admin, ml_kem, p256) = (find("signing")?, find("admin")?, find("ml-kem")?, find("p256")?);
        let is_isolated = [&signing, &admin, &ml_kem].into_iter().all(|key| {
            let (mut answer, mut size) = ([0u8; 4], 0);
            // SAFETY: the buffer has the length that's given.
            let asked = unsafe { NCryptGetProperty(key.0, NCRYPT_USE_VIRTUAL_ISOLATION_PROPERTY, answer.as_mut_ptr(), 4, &mut size, 0) };
            asked == 0 && answer != [0; 4]
        });
        Ok(Self { signing, admin, ml_kem, p256, provider, is_isolated })
    }

    /// Deletes whichever of them are there.
    fn destroy(name: &str) -> Done {
        let provider = Provider::open()?;
        for what in ["signing", "admin", "ml-kem", "p256"] {
            let Ok(key) = provider.find(&named(name, what)) else { continue };
            // SAFETY: the handle is valid. If it worked, Windows has freed it, so it isn't freed again.
            check("delete key", unsafe { NCryptDeleteKey(key.0, SILENT) })?;
            std::mem::forget(key);
        }
        Ok(())
    }
}

impl Keys for WindowsKeys {
    fn place(&self) -> String {
        if self.is_isolated { "isolated from Windows" } else { "in Windows, in software" }.into()
    }
    /// Isolated from Windows is less than secure hardware, so others are told that it's software.
    fn in_hardware(&self) -> bool {
        false
    }
    fn signing_public(&self) -> Done<Vec<u8>> {
        export(&self.signing, "PQDSAPUBLICBLOB").and_then(|blob| ending(blob, 1952))
    }
    fn admin_public(&self) -> Done<Vec<u8>> {
        export(&self.admin, "PQDSAPUBLICBLOB").and_then(|blob| ending(blob, 1952))
    }
    fn ml_kem_public(&self) -> Done<Vec<u8>> {
        export(&self.ml_kem, "MLKEMPUBLICBLOB").and_then(|blob| ending(blob, 1184))
    }
    fn point(&self) -> Done<Vec<u8>> {
        let ends = export(&self.p256, "ECCPUBLICBLOB").and_then(|blob| ending(blob, 64))?;
        Ok([vec![4], ends].concat())
    }
    fn sign(&self, message: &[u8]) -> Done<Vec<u8>> {
        sign(&self.signing, message)
    }
    fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>> {
        sign(&self.admin, message)
    }

    fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>> {
        let (mut secret, mut size) = (vec![0; 32], 0);
        // SAFETY: the function has these parameters in ncrypt.h, and the buffers have the lengths given.
        unsafe {
            let open = GetProcAddress(GetModuleHandleA(c"ncrypt.dll".as_ptr().cast()), c"NCryptDecapsulate".as_ptr().cast());
            if open.is_null() {
                return Err(Failure::Other("no post-quantum decapsulation", None));
            }
            let open: Decapsulate = std::mem::transmute(open);
            check("decapsulate", open(self.ml_kem.0, share.as_ptr(), share.len() as u32, secret.as_mut_ptr(), 32, &mut size, 0))?;
        }
        Ok(secret)
    }

    fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>> {
        let Some((4, ends)) = point.split_first().filter(|_| point.len() == 65) else { return Ok(None) };
        let blob = [&BCRYPT_ECDH_PUBLIC_P256_MAGIC.to_le_bytes()[..], &32u32.to_le_bytes(), ends].concat();
        let (kind, raw) = (wide("ECCPUBLICBLOB"), wide("TRUNCATE"));
        let (mut public, mut agreed, mut secret, mut size) = (0, 0, vec![0; 32], 0);
        // SAFETY: the handles are valid until they're freed below, and the buffers have the lengths given.
        unsafe {
            if NCryptImportKey(self.provider.0, 0, kind.as_ptr(), null(), &mut public, blob.as_ptr(), blob.len() as u32, SILENT) != 0 {
                return Ok(None);
            }
            let done = check("agree", NCryptSecretAgreement(self.p256.0, public, &mut agreed, SILENT));
            NCryptFreeObject(public);
            done?;
            let done = check("raw secret", NCryptDeriveKey(agreed, raw.as_ptr(), null(), secret.as_mut_ptr(), 32, &mut size, 0));
            NCryptFreeObject(agreed);
            done?;
        }
        // Windows gives the number with its last byte first.
        secret.reverse();
        Ok(Some(secret))
    }
}

pub struct WindowsSafe;

/// Windows keeps the keys itself, so nothing here needs the folder.
impl Safe for WindowsSafe {
    fn make_keys(&self, _: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        Ok(Arc::new(WindowsKeys::make(name)?))
    }

    fn open_keys(&self, _: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        Ok(Arc::new(WindowsKeys::open(name)?))
    }

    fn destroy_keys(&self, _: &Path, name: &str) -> Done {
        WindowsKeys::destroy(name)
    }

    /// Only the same Windows user on the same PC can open it. The name isn't sealed with it, because what was sealed
    /// before that was possible has to stay readable.
    fn seal(&self, _: &str, secret: &[u8]) -> Done<Vec<u8>> {
        protect(secret, |from, to| {
            // SAFETY: both point to valid blobs for the whole call.
            unsafe { CryptProtectData(from, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, to) }
        })
    }

    fn open(&self, _: &str, sealed: &[u8]) -> Done<Vec<u8>> {
        protect(sealed, |from, to| {
            // SAFETY: both point to valid blobs for the whole call.
            unsafe { CryptUnprotectData(from, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, to) }
        })
    }
}

fn protect(bytes: &[u8], act: impl Fn(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32) -> Done<Vec<u8>> {
    let from = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() };
    let mut to = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    if act(&from, &mut to) == 0 {
        return Err(Failure::Other("secret", io::Error::last_os_error().raw_os_error().map(|code| code as u32)));
    }
    // SAFETY: Windows made this many bytes here, and leaves it to us to wipe and free them.
    unsafe {
        let made = std::slice::from_raw_parts_mut(to.pbData, to.cbData as usize);
        let copy = made.to_vec();
        made.fill(0);
        LocalFree(to.pbData.cast());
        Ok(copy)
    }
}

/// A path as Windows takes it.
fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub struct WindowsSystem;

impl System for WindowsSystem {
    /// How much more this user may put on the disk that has this folder.
    fn free_space(&self, folder: &Path) -> Option<u64> {
        let (folder, mut free) = (wide_path(folder), 0);
        // SAFETY: the path ends with a zero, and Windows takes null for what nobody asks.
        (unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, null_mut(), null_mut()) } != 0).then_some(free)
    }

    /// Has Windows warn before it opens a file that came from elsewhere. A disk that can't note this, such as many
    /// USB sticks, is fine too.
    fn mark_as_downloaded(&self, file: &Path) -> io::Result<()> {
        let mut mark = file.as_os_str().to_owned();
        mark.push(":Zone.Identifier");
        match fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n") {
            // ERROR_INVALID_NAME, which is what such a disk says.
            Err(error) if error.raw_os_error() == Some(123) => Ok(()),
            result => result,
        }
    }

    /// Keeps a folder out of sight. It doesn't matter if the disk can't.
    fn hide(&self, folder: &Path) {
        let folder = wide_path(folder);
        // SAFETY: the path ends with a zero.
        unsafe { SetFileAttributesW(folder.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
    }

    /// Makes a folder that only the owner can open, besides administrators and Windows itself, whatever the one that it's
    /// in allows. A disk that knows no rights, such as many USB sticks, makes a usual one.
    fn private_folder(&self, folder: &Path) -> io::Result<()> {
        // In this form, a path can be of any length.
        let parent = folder.parent().and_then(|parent| fs::canonicalize(parent).ok());
        let folder = wide_path(&parent.zip(folder.file_name()).map_or(folder.into(), |(parent, name)| parent.join(name)));
        let (rights, mut descriptor) = (wide("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)"), null_mut());
        // SAFETY: the strings end with a zero, and what Windows makes of the rights stays until it's freed below.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(rights.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut()) == 0 {
                return Err(io::Error::last_os_error());
            }
            let attributes =
                SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
            let made = if CreateDirectoryW(folder.as_ptr(), &attributes) == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
            LocalFree(descriptor);
            made
        }
    }

    /// Gives something that was moved here, and all that's in it, the rights of the folder that it's in now. If that isn't
    /// possible, it stays the owner's alone.
    fn inherit_rights(&self, moved: &Path) {
        let moved = wide_path(&fs::canonicalize(moved).unwrap_or(moved.into()));
        let none = ACL { AclRevision: ACL_REVISION as u8, Sbz1: 0, AclSize: size_of::<ACL>() as u16, AceCount: 0, Sbz2: 0 };
        let what = DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION;
        // SAFETY: the path ends with a zero, the list has the length that it says, and null is for what doesn't change.
        unsafe { SetNamedSecurityInfoW(moved.as_ptr(), SE_FILE_OBJECT, what, null_mut(), null_mut(), &none, null()) };
    }

    /// Ends a connection at once, also for threads that wait for it.
    fn cut_off(&self, stream: &TcpStream) {
        let _ = stream.shutdown(Shutdown::Both);
        // SAFETY: the socket stays open for the whole call, and null stands for everything that waits for it.
        unsafe { CancelIoEx(stream.as_raw_socket() as HANDLE, null()) };
    }
}
