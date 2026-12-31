use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("link")]
    Link,
    #[error("not_found")]
    NotFound,
    #[error("outside_project")]
    Outside,
}

#[derive(Debug, Clone)]
pub struct FileIdentity {
    pub final_path: PathBuf,
    pub nlink: u64,
    pub is_dir: bool,
    pub is_file: bool,
    pub readonly: bool,
}

pub enum OpenKind {
    Read,
    ReadWrite,
    CreateNew,
}

/// An opened handle. Later reads and writes use this handle only.
#[derive(Debug)]
pub struct Opened {
    pub file: File,
    pub identity: FileIdentity,
}

pub fn is_reparse_point(path: &Path) -> io::Result<bool> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        Ok(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        Ok(std::fs::symlink_metadata(path)?.file_type().is_symlink())
    }
}

pub fn open_nofollow(path: &Path, kind: OpenKind) -> Result<Opened, PathError> {
    #[cfg(windows)]
    {
        windows_open(path, kind)
    }
    #[cfg(not(windows))]
    {
        linux_open(path, kind)
    }
}

pub fn open_readwrite_exclusive(path: &Path) -> Result<Opened, PathError> {
    open_nofollow(path, OpenKind::ReadWrite)
}

pub fn identity(file: &File) -> Result<FileIdentity, PathError> {
    #[cfg(windows)]
    {
        windows_identity(file)
    }
    #[cfg(not(windows))]
    {
        linux_identity(file)
    }
}

pub fn path_is_within(child: &Path, parent: &Path) -> bool {
    let child = normalize(child);
    let parent = normalize(parent);
    if child == parent {
        return true;
    }
    let prefix = if parent.ends_with(std::path::MAIN_SEPARATOR) {
        parent.clone()
    } else {
        format!("{parent}{}", std::path::MAIN_SEPARATOR)
    };
    child.starts_with(&prefix)
}

fn normalize(path: &Path) -> String {
    let mut s = path
        .to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR);
    while s.ends_with(std::path::MAIN_SEPARATOR) && s.len() > 1 {
        s.pop();
    }
    s
}

#[cfg(not(windows))]
fn linux_open(path: &Path, kind: OpenKind) -> Result<Opened, PathError> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;

    if path.exists() && is_reparse_point(path)? {
        return Err(PathError::Link);
    }
    let file = match kind {
        OpenKind::Read => OpenOptions::new()
            .read(true)
            .custom_flags(libc_o_nofollow())
            .open(path)
            .map_err(map_open_err)?,
        OpenKind::ReadWrite => OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc_o_nofollow())
            .open(path)
            .map_err(map_open_err)?,
        OpenKind::CreateNew => OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(libc_o_nofollow())
            .open(path)
            .map_err(map_open_err)?,
    };
    let identity = linux_identity(&file)?;
    Ok(Opened { file, identity })
}

#[cfg(not(windows))]
fn libc_o_nofollow() -> i32 {
    0x20000 // O_NOFOLLOW on Linux
}

#[cfg(not(windows))]
fn map_open_err(err: io::Error) -> PathError {
    if err.kind() == io::ErrorKind::NotFound {
        PathError::NotFound
    } else {
        PathError::Io(err)
    }
}

#[cfg(not(windows))]
fn linux_identity(file: &File) -> Result<FileIdentity, PathError> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;

    let meta = file.metadata()?;
    let fd_path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    let final_path = std::fs::read_link(fd_path)?;
    Ok(FileIdentity {
        final_path,
        nlink: meta.nlink(),
        is_dir: meta.is_dir(),
        is_file: meta.is_file(),
        readonly: meta.permissions().readonly(),
    })
}

#[cfg(windows)]
fn windows_open(path: &Path, kind: OpenKind) -> Result<Opened, PathError> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let (access, disposition, share) = match kind {
        OpenKind::Read => (GENERIC_READ, OPEN_EXISTING, FILE_SHARE_READ),
        // Others may only read, so a concurrent writer is reported as in_use.
        OpenKind::ReadWrite => (GENERIC_READ | GENERIC_WRITE, OPEN_EXISTING, FILE_SHARE_READ),
        OpenKind::CreateNew => (GENERIC_READ | GENERIC_WRITE, CREATE_NEW, FILE_SHARE_READ),
    };
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            share,
            std::ptr::null(),
            disposition,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        return Err(if err.kind() == io::ErrorKind::NotFound {
            PathError::NotFound
        } else {
            PathError::Io(err)
        });
    }
    let file = unsafe { File::from_raw_handle(handle as _) };
    if is_name_surrogate(&file)? {
        return Err(PathError::Link);
    }
    let identity = windows_identity(&file)?;
    Ok(Opened { file, identity })
}

#[cfg(windows)]
fn is_name_surrogate(file: &File) -> Result<bool, PathError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };

    let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileAttributeTagInfo,
            &mut info as *mut _ as *mut _,
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(PathError::Io(io::Error::last_os_error()));
    }
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(false);
    }
    // Name surrogates (symlinks, junctions) have the high bit set.
    Ok(info.ReparseTag & 0x2000_0000 != 0)
}

#[cfg(windows)]
fn windows_identity(file: &File) -> Result<FileIdentity, PathError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY,
        GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_GUID,
    };

    let handle = file.as_raw_handle() as HANDLE;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 {
        return Err(PathError::Io(io::Error::last_os_error()));
    }
    let mut buf = vec![0u16; 512];
    let final_path = loop {
        let len = unsafe {
            GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, VOLUME_NAME_GUID)
        };
        if len == 0 {
            return Err(PathError::Io(io::Error::last_os_error()));
        }
        // A short buffer returns the required size, including the trailing NUL.
        if (len as usize) < buf.len() {
            break PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        }
        buf.resize(len as usize + 1, 0);
    };
    Ok(FileIdentity {
        final_path,
        nlink: info.nNumberOfLinks as u64,
        is_dir: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        is_file: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0,
        readonly: info.dwFileAttributes & FILE_ATTRIBUTE_READONLY != 0,
    })
}
