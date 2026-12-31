use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("already locked")]
    Busy,
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// Exclusive lock held for the life of the file handle.
#[derive(Debug)]
pub struct FileLock {
    _file: File,
}

pub fn try_lock_exclusive(path: &Path) -> Result<FileLock, LockError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    lock_file(&file)?;
    Ok(FileLock { _file: file })
}

#[cfg(windows)]
fn lock_file(file: &File) -> Result<(), LockError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let handle = file.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        LockFileEx(
            handle,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if ok == 0 {
        Err(LockError::Busy)
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn lock_file(file: &File) -> Result<(), LockError> {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc_flock(file.as_raw_fd(), 2 | 4) }; // LOCK_EX | LOCK_NB
    if rc != 0 {
        Err(LockError::Busy)
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
unsafe fn libc_flock(fd: i32, op: i32) -> i32 {
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    unsafe { flock(fd, op) }
}
