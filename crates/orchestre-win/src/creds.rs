use std::fs;
use std::io;
use std::path::PathBuf;

use crate::dirs::default_homes;

pub fn api_key_target() -> &'static str {
    "Orchestre/anthropic-api-key"
}

pub fn test_api_key_target() -> &'static str {
    "Orchestre/test-anthropic-api-key"
}

/// Load and store the API key. The value is never written to logs.
pub trait CredentialStore: Send + Sync {
    fn get(&self, target: &str) -> io::Result<Option<String>>;
    fn set(&self, target: &str, secret: &str) -> io::Result<()>;
    fn delete(&self, target: &str) -> io::Result<()>;
}

/// File store used on Linux and in tests. Production Windows uses Credential Manager.
#[derive(Debug, Clone)]
pub struct FileCredentialStore {
    dir: PathBuf,
}

impl FileCredentialStore {
    pub fn new() -> Self {
        Self {
            dir: default_homes().local.join("credentials"),
        }
    }

    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path_for(&self, target: &str) -> PathBuf {
        let safe: String = target
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.dir.join(safe)
    }
}

impl Default for FileCredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialStore for FileCredentialStore {
    fn get(&self, target: &str) -> io::Result<Option<String>> {
        let path = self.path_for(target);
        match fs::read_to_string(&path) {
            Ok(value) => Ok(Some(value)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn set(&self, target: &str, secret: &str) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.path_for(target), secret)
    }

    fn delete(&self, target: &str) -> io::Result<()> {
        match fs::remove_file(self.path_for(target)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

#[cfg(windows)]
mod wincred {
    use super::CredentialStore;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };

    pub struct WindowsCredentialStore;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    impl CredentialStore for WindowsCredentialStore {
        fn get(&self, target: &str) -> io::Result<Option<String>> {
            let target = wide(target);
            let mut cred: *mut CREDENTIALW = ptr::null_mut();
            let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                    return Ok(None);
                }
                return Err(err);
            }
            let result = unsafe {
                let cred_ref = &*cred;
                let bytes = std::slice::from_raw_parts(
                    cred_ref.CredentialBlob,
                    cred_ref.CredentialBlobSize as usize,
                );
                let text = String::from_utf8_lossy(bytes).into_owned();
                CredFree(cred as *mut _);
                text
            };
            Ok(Some(result))
        }

        fn set(&self, target: &str, secret: &str) -> io::Result<()> {
            let mut target = wide(target);
            let mut blob = secret.as_bytes().to_vec();
            let cred = CREDENTIALW {
                Flags: 0,
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                Comment: ptr::null_mut(),
                LastWritten: unsafe { std::mem::zeroed() },
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                AttributeCount: 0,
                Attributes: ptr::null_mut(),
                TargetAlias: ptr::null_mut(),
                UserName: ptr::null_mut(),
            };
            let ok = unsafe { CredWriteW(&cred, 0) };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        fn delete(&self, target: &str) -> io::Result<()> {
            let target = wide(target);
            let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                    Ok(())
                } else {
                    Err(err)
                }
            } else {
                Ok(())
            }
        }
    }
}

/// Store used by the CLI. Tests may inject a file store.
pub fn default_store() -> Box<dyn CredentialStore> {
    #[cfg(windows)]
    {
        if std::env::var_os("ORCHESTRE_HOME").is_some() {
            Box::new(FileCredentialStore::new())
        } else {
            Box::new(wincred::WindowsCredentialStore)
        }
    }
    #[cfg(not(windows))]
    {
        Box::new(FileCredentialStore::new())
    }
}
