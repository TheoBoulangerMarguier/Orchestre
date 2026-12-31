//! Hidden console input for the API key prompt.
//!
//! The key is not taken from a command-line argument. When stdin is a console,
//! echo is turned off for the read and restored afterwards.

use std::io::{self, BufRead, Write};

/// Read one line without echoing it when stdin is a terminal.
pub fn read_hidden_line() -> io::Result<String> {
    let mut stderr = io::stderr();
    let _ = stderr.flush();
    #[cfg(windows)]
    {
        windows_hidden()
    }
    #[cfg(unix)]
    {
        unix_hidden()
    }
    #[cfg(not(any(windows, unix)))]
    {
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        Ok(line)
    }
}

#[cfg(windows)]
fn windows_hidden() -> io::Result<String> {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut mode = 0;
    let console = unsafe { GetConsoleMode(handle, &mut mode) } != 0;
    if console {
        let hidden = mode & !ENABLE_ECHO_INPUT;
        if unsafe { SetConsoleMode(handle, hidden) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line);
    if console {
        let _ = unsafe { SetConsoleMode(handle, mode) };
    }
    let _ = writeln!(io::stderr());
    read?;
    Ok(line)
}

#[cfg(unix)]
fn unix_hidden() -> io::Result<String> {
    use std::os::fd::AsRawFd;

    let fd = io::stdin().as_raw_fd();
    let mut original = unsafe { std::mem::zeroed::<libc::termios>() };
    let console = unsafe { libc::tcgetattr(fd, &mut original) } == 0;
    if console {
        let mut hidden = original;
        hidden.c_lflag &= !libc::ECHO;
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &hidden) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line);
    if console {
        let _ = unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &original) };
    }
    let _ = writeln!(io::stderr());
    read?;
    Ok(line)
}
