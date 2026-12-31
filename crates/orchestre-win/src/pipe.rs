//! Named-pipe endpoint for the protocol.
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

/// True when the named pipe exists. This does not connect, so a probe cannot
/// take the one client slot and then drop it before the daemon accepts.
pub fn pipe_ready(name: &str) -> bool {
    #[cfg(windows)]
    {
        windows_pipe_ready(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

/// A connected pipe. Reads and writes are the protocol byte stream.
pub struct PipeStream {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// Each clone is a separate handle on an overlapped pipe, so one thread can
// block in ReadFile while another thread writes the turn.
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
        self.accept_timeout(None)
    }

    /// Wait up to `timeout` for the next client. `None` waits until a client arrives.
    /// A timeout leaves the server listening, so the next call can wait again.
    pub fn accept_timeout(
        &mut self,
        timeout: Option<std::time::Duration>,
    ) -> io::Result<PipeStream> {
        #[cfg(windows)]
        {
            windows_accept(self, timeout)
        }
        #[cfg(not(windows))]
        {
            let _ = timeout;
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

#[cfg(windows)]
fn windows_pipe_ready(name: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

    let wide: Vec<u16> = std::ffi::OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // A 1 ms wait returns at once when the server is listening. It does not connect.
    let ready = unsafe { WaitNamedPipeW(wide.as_ptr(), 1) };
    if ready != 0 {
        return true;
    }
    // ERROR_SEM_TIMEOUT: the pipe exists, and the one instance is already serving a client.
    io::Error::last_os_error().raw_os_error() == Some(121)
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
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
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
    // A synchronous handle serializes ReadFile and WriteFile on duplicated
    // handles. The serve loop waits for cancel while the turn thread writes,
    // so the pipe has to allow those two operations at once.
    let handle = unsafe {
        CreateNamedPipeW(
            name_w.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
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
fn windows_accept(
    server: &mut PipeServer,
    timeout: Option<std::time::Duration>,
) -> io::Result<PipeStream> {
    if server.connected {
        return Err(io::Error::other("pipe already has a client"));
    }
    // The pipe was created with FILE_FLAG_OVERLAPPED, so ConnectNamedPipe needs
    // an OVERLAPPED structure. A null pointer is the synchronous path.
    windows_connect(server.handle, timeout)?;
    server.connected = true;
    // The stream gets its own handle so dropping the client does not close the server.
    windows_clone(server.handle)
}

#[cfg(windows)]
fn windows_connect(
    handle: windows_sys::Win32::Foundation::HANDLE,
    timeout: Option<std::time::Duration>,
) -> io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut overlapped = OVERLAPPED {
        hEvent: event,
        ..OVERLAPPED::default()
    };
    let connected = unsafe { ConnectNamedPipe(handle, &mut overlapped) };
    let result = if connected != 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            // The client arrived before ConnectNamedPipe.
            Some(535) => Ok(()),
            // ERROR_IO_PENDING
            Some(997) => {
                let wait_ms = timeout
                    .map(|duration| duration.as_millis().min(u32::MAX as u128) as u32)
                    .unwrap_or(0xFFFF_FFFF);
                let waited = unsafe { WaitForSingleObject(event, wait_ms) };
                if waited == 0 {
                    let mut done = 0u32;
                    let ok = unsafe { GetOverlappedResult(handle, &overlapped, &mut done, 0) };
                    if ok == 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                } else if waited == 258 {
                    // WAIT_TIMEOUT. Cancel so the next ConnectNamedPipe can start.
                    // A client can still arrive between the timeout and the cancel.
                    unsafe { CancelIoEx(handle, &overlapped) };
                    let mut done = 0u32;
                    let ok = unsafe { GetOverlappedResult(handle, &overlapped, &mut done, 1) };
                    if ok != 0 {
                        Ok(())
                    } else {
                        let err = io::Error::last_os_error();
                        // ERROR_OPERATION_ABORTED
                        if err.raw_os_error() == Some(995) {
                            Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "no client connected",
                            ))
                        } else {
                            Err(err)
                        }
                    }
                } else {
                    Err(io::Error::last_os_error())
                }
            }
            _ => Err(err),
        }
    };
    unsafe { CloseHandle(event) };
    result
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
    if buf.is_empty() {
        return Ok(0);
    }
    match overlapped_transfer(handle, false, buf.as_mut_ptr(), buf.len() as u32) {
        Ok(n) => Ok(n),
        Err(err) if matches!(err.raw_os_error(), Some(109 | 233)) => Ok(0),
        Err(err) => Err(err),
    }
}

#[cfg(windows)]
fn windows_write(handle: windows_sys::Win32::Foundation::HANDLE, buf: &[u8]) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    overlapped_transfer(handle, true, buf.as_ptr() as *mut u8, buf.len() as u32)
}

#[cfg(windows)]
fn overlapped_transfer(
    handle: windows_sys::Win32::Foundation::HANDLE,
    write: bool,
    buf: *mut u8,
    len: u32,
) -> io::Result<usize> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
    use windows_sys::Win32::System::IO::OVERLAPPED;
    use windows_sys::Win32::System::Threading::CreateEventW;

    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut overlapped = OVERLAPPED {
        hEvent: event,
        ..OVERLAPPED::default()
    };
    // With an OVERLAPPED pointer the immediate byte count is unreliable.
    // GetOverlappedResult is the count for both a completed call and a pending one.
    let started = unsafe {
        if write {
            WriteFile(handle, buf, len, std::ptr::null_mut(), &mut overlapped)
        } else {
            ReadFile(handle, buf, len, std::ptr::null_mut(), &mut overlapped)
        }
    };
    let result = if started != 0 {
        overlapped_count(handle, &overlapped)
    } else {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(997) {
            overlapped_count(handle, &overlapped)
        } else {
            Err(err)
        }
    };
    unsafe { CloseHandle(event) };
    result
}

#[cfg(windows)]
fn overlapped_count(
    handle: windows_sys::Win32::Foundation::HANDLE,
    overlapped: &windows_sys::Win32::System::IO::OVERLAPPED,
) -> io::Result<usize> {
    let mut done = 0u32;
    let ok = unsafe {
        windows_sys::Win32::System::IO::GetOverlappedResult(handle, overlapped, &mut done, 1)
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(done as usize)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn write_proceeds_while_another_thread_is_blocked_in_read() {
        let name = pipe_name().expect("pipe name");
        let server = thread::spawn(serve_pipe);
        let mut client = None;
        for _ in 0..100 {
            match OpenOptions::new().read(true).write(true).open(&name) {
                Ok(file) => {
                    client = Some(file);
                    break;
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
        let mut client = client.expect("client connected to the named pipe");
        let reader = server.join().expect("serve thread").expect("serve pipe");
        let mut writer = reader.try_clone().expect("clone the pipe");

        let (read_tx, read_rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 16];
            let result = reader.read(&mut buf).map(|n| buf[..n].to_vec());
            let _ = read_tx.send(result);
        });
        // The serve loop is blocked in read while the turn thread writes.
        thread::sleep(Duration::from_millis(50));

        let (write_tx, write_rx) = mpsc::channel();
        thread::spawn(move || {
            let result = writer.write_all(b"turn\n");
            let _ = write_tx.send(result);
        });
        write_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("write stayed blocked behind the pending read")
            .expect("pipe write");

        let mut got = [0u8; 16];
        let n = client.read(&mut got).expect("client read");
        assert_eq!(&got[..n], b"turn\n");

        client.write_all(b"cancel\n").expect("client write");
        let received = read_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("blocked read did not finish")
            .expect("pipe read");
        assert_eq!(received, b"cancel\n");
    }
}
