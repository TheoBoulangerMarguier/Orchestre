//! Start the named-pipe daemon so it outlives the process that asked for it.

use std::io;
use std::path::Path;

/// Start `exe` with `args` as a background process. Returns the child pid.
/// The child does not inherit the starter's standard handles. Those handles are
/// often a pipe the starter's caller is reading, and an inherited write end
/// keeps that read open until the daemon exits.
pub fn spawn_detached(exe: &Path, args: &[&str]) -> io::Result<u32> {
    #[cfg(windows)]
    {
        windows_spawn_detached(exe, args)
    }
    #[cfg(not(windows))]
    {
        let _ = (exe, args);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "detached start is not available",
        ))
    }
}

#[cfg(windows)]
fn windows_spawn_detached(exe: &Path, args: &[&str]) -> io::Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CreateProcessW, DETACHED_PROCESS,
        PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    };

    // The starter's stderr is often a pipe. If the daemon inherits it, the caller
    // waiting on that pipe does not see EOF until the daemon exits.
    for handle in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        if !handle.is_null() {
            unsafe { SetHandleInformation(handle as HANDLE, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    let nul = open_nul()?;
    let exe_w: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut cmd = command_line(exe, args);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: nul,
        hStdOutput: nul,
        hStdError: nul,
        ..STARTUPINFOW::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    let mut started = unsafe {
        CreateProcessW(
            exe_w.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            flags | CREATE_BREAKAWAY_FROM_JOB,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut info,
        )
    };
    if started == 0 {
        // Some jobs refuse breakaway. Start again inside the current job.
        cmd = command_line(exe, args);
        started = unsafe {
            CreateProcessW(
                exe_w.as_ptr(),
                cmd.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut info,
            )
        };
    }
    unsafe { CloseHandle(nul) };
    if started == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
    }
    Ok(info.dwProcessId)
}

#[cfg(windows)]
fn open_nul() -> io::Result<windows_sys::Win32::Foundation::HANDLE> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        GENERIC_READ, GENERIC_WRITE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let name: Vec<u16> = std::ffi::OsStr::new("NUL")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let inherit = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &inherit,
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let marked = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    if marked == 0 {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}

#[cfg(windows)]
fn command_line(exe: &Path, args: &[&str]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut line = format!("\"{}\"", exe.display());
    for arg in args {
        line.push(' ');
        line.push_str(arg);
    }
    std::ffi::OsStr::new(&line)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
