//! Named-pipe endpoint for protocol 1.0.
//!
//! Windows creates `\\.\pipe\orchestre-<user SID>` with a DACL that allows only
//! that user. Other platforms have no named pipe; the caller falls back to stdio.

use std::io::{self, Read, Write};

/// The pipe name for the current user, when this platform can host one.
pub fn pipe_name() -> Option<String> {
    #[cfg(windows)]
    {
        current_user_sid().map(|sid| format!(r"\\.\pipe\orchestre-{sid}"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// A connected pipe. Reads and writes are the protocol byte stream.
pub struct PipeStream {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// The handle is only used for ReadFile, WriteFile and CloseHandle. Those calls
// may run on two threads when each thread holds its own duplicated handle.
#[cfg(windows)]
unsafe impl Send for PipeStream {}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            windows_read(self.handle, buf)
        }
        #[cfg(not(windows))]
        {
            let _ = buf;
            Err(io::Error::new(io::ErrorKind::Unsupported, "no named pipe"))
        }
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            windows_write(self.handle, buf)
        }
        #[cfg(not(windows))]
        {
            let _ = buf;
            Err(io::Error::new(io::ErrorKind::Unsupported, "no named pipe"))
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

impl PipeStream {
    /// A second handle on the same connection, so one thread can read while another writes.
    pub fn try_clone(&self) -> io::Result<Self> {
        #[cfg(windows)]
        {
            windows_clone(self.handle)
        }
        #[cfg(not(windows))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "named pipes are not available",
            ))
        }
    }
}

/// Create the pipe, wait for one client, and return the connected stream.
/// Fails when the platform has no pipe or the pipe cannot be created.
pub fn serve_pipe() -> io::Result<PipeStream> {
    listen_pipe()?.accept()
}

/// The named-pipe server. The handle stays open between clients so a second
/// daemon cannot take the name while this process is waiting for the next client.
pub struct PipeServer {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    connected: bool,
}

impl PipeServer {
    /// Wait for the next client. Call [`PipeServer::disconnect`] after that client leaves.
    pub fn accept(&mut self) -> io::Result<PipeStream> {
        #[cfg(windows)]
        {
            windows_accept(self)
        }
        #[cfg(not(windows))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "named pipes are not available",
            ))
        }
    }

    /// Drop the current client so the next `accept` can wait again.
    pub fn disconnect(&mut self) {
        #[cfg(windows)]
        {
            if self.connected {
                unsafe {
                    windows_sys::Win32::System::Pipes::DisconnectNamedPipe(self.handle);
                }
                self.connected = false;
            }
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// Create the user pipe and keep it. Fails when the platform has no pipe.
pub fn listen_pipe() -> io::Result<PipeServer> {
    #[cfg(windows)]
    {
        windows_listen()
    }
    #[cfg(not(windows))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "named pipes are not available",
        ))
    }
}

#[cfg(windows)]
fn current_user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 {
        return None;
    }
    let mut needed = 0u32;
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
    let mut buf = vec![0u8; needed as usize];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut _,
            needed,
            &mut needed,
        )
    };
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return None;
    }
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    sid_to_string(user.User.Sid)
}

#[cfg(windows)]
fn sid_to_string(sid: windows_sys::Win32::Security::PSID) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    let mut wide: *mut u16 = std::ptr::null_mut();
    let ok = unsafe { ConvertSidToStringSidW(sid, &mut wide) };
    if ok == 0 || wide.is_null() {
        return None;
    }
    let mut len = 0;
    unsafe {
        while *wide.add(len) != 0 {
            len += 1;
        }
    }
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, len) });
    unsafe { LocalFree(wide as _) };
    Some(text)
}

#[cfg(windows)]
fn windows_listen() -> io::Result<PipeServer> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    let sid = current_user_sid().ok_or_else(|| io::Error::other("user SID unavailable"))?;
    let name = format!(r"\\.\pipe\orchestre-{sid}");
    let sddl = format!("D:P(A;;GA;;;{sid})");
    let sddl_w: Vec<u16> = std::ffi::OsStr::new(&sddl)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_w.as_ptr(),
            1, // SDDL_REVISION_1
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let name_w: Vec<u16> = std::ffi::OsStr::new(&name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateNamedPipeW(
            name_w.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            &sa,
        )
    };
    unsafe { LocalFree(sd as _) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(PipeServer {
        handle,
        connected: false,
    })
}

#[cfg(windows)]
fn windows_accept(server: &mut PipeServer) -> io::Result<PipeStream> {
    use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
    if server.connected {
        return Err(io::Error::other("pipe already has a client"));
    }
    let connected = unsafe { ConnectNamedPipe(server.handle, std::ptr::null_mut()) };
    if connected == 0 {
        let err = io::Error::last_os_error();
        // ERROR_PIPE_CONNECTED means the client arrived before ConnectNamedPipe.
        if err.raw_os_error() != Some(535) {
            return Err(err);
        }
    }
    server.connected = true;
    // The stream gets its own handle so dropping the client does not close the server.
    windows_clone(server.handle)
}

#[cfg(windows)]
fn windows_clone(handle: windows_sys::Win32::Foundation::HANDLE) -> io::Result<PipeStream> {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut dup = std::ptr::null_mut();
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle,
            GetCurrentProcess(),
            &mut dup,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PipeStream { handle: dup })
}

#[cfg(windows)]
fn windows_read(
    handle: windows_sys::Win32::Foundation::HANDLE,
    buf: &mut [u8],
) -> io::Result<usize> {
    let mut read = 0u32;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::ReadFile(
            handle,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut read,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(109) {
            return Ok(0); // broken pipe
        }
        return Err(err);
    }
    Ok(read as usize)
}

#[cfg(windows)]
fn windows_write(handle: windows_sys::Win32::Foundation::HANDLE, buf: &[u8]) -> io::Result<usize> {
    let mut written = 0u32;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::WriteFile(
            handle,
            buf.as_ptr(),
            buf.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(written as usize)
}
