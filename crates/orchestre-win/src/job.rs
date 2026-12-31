//! Job Object used to kill a process tree.
//!
//! The Windows job is the cancel path for a shell: closing it ends every
//! process assigned to it. The Linux stand-in uses a process group and is
//! not a security boundary.

use std::io;
use std::path::Path;
#[cfg(not(windows))]
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("process tree kill is not available")]
    Unavailable,
}

/// A kill-on-close job. Dropping it ends every process still inside.
///
/// The Windows handle is owned by this value. Moving that owner to the session
/// worker is safe: the handle is not shared, and Drop closes it once.
pub struct Job {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(not(windows))]
    group: Mutex<Option<i32>>,
}

#[cfg(windows)]
unsafe impl Send for Job {}

/// Enough state to see whether a started child is still alive.
pub struct ProcessProbe {
    pub pid: u32,
    #[cfg(not(windows))]
    child: Mutex<Option<std::process::Child>>,
}

impl Job {
    pub fn create() -> Result<Self, JobError> {
        #[cfg(windows)]
        {
            windows_create()
        }
        #[cfg(not(windows))]
        {
            Ok(Job {
                group: Mutex::new(None),
            })
        }
    }

    /// Start `program` with `args` inside this job. Returns the child pid.
    pub fn spawn(
        &self,
        program: &Path,
        args: &[&str],
        cwd: &Path,
    ) -> Result<ProcessProbe, JobError> {
        #[cfg(windows)]
        {
            windows_spawn(self, program, args, cwd)
        }
        #[cfg(not(windows))]
        {
            linux_spawn(self, program, args, cwd)
        }
    }

    /// End every process in the job.
    pub fn terminate(&self) -> Result<(), JobError> {
        #[cfg(windows)]
        {
            windows_terminate(self)
        }
        #[cfg(not(windows))]
        {
            linux_terminate(self)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.terminate();
        #[cfg(windows)]
        unsafe {
            if !self.handle.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

impl Job {
    /// Put an already started process in this job so cancel can end its tree.
    pub fn assign_pid(&self, pid: u32) -> Result<(), JobError> {
        #[cfg(windows)]
        {
            windows_assign(self, pid)
        }
        #[cfg(not(windows))]
        {
            // The Linux stand-in kills a process group. Record the child as that group.
            *self.group.lock().expect("job group") = Some(pid as i32);
            Ok(())
        }
    }
}

/// Wait briefly for `pid` to disappear. Returns true if it is gone.
pub fn wait_gone(pid: u32, attempts: u32) -> bool {
    for _ in 0..attempts {
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    !process_alive(pid)
}

pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        windows_alive(pid)
    }
    #[cfg(not(windows))]
    {
        // A zombie is already dead; /proc still lists it until the parent reaps.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if stat.is_empty() {
            return false;
        }
        let state = stat.rsplit(')').next().unwrap_or("").trim_start();
        !state.starts_with('Z')
    }
}

#[cfg(windows)]
fn windows_create() -> Result<Job, JobError> {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_LIMIT_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation = JOBOBJECT_BASIC_LIMIT_INFORMATION {
        LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        ..unsafe { std::mem::zeroed() }
    };
    let ok = unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        return Err(io::Error::last_os_error().into());
    }
    Ok(Job { handle })
}

#[cfg(windows)]
fn windows_spawn(
    job: &Job,
    program: &Path,
    args: &[&str],
    cwd: &Path,
) -> Result<ProcessProbe, JobError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, PROCESS_INFORMATION, ResumeThread, STARTUPINFOW,
        TerminateProcess,
    };
    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    let mut cmd = String::from("\"");
    cmd.push_str(&program.to_string_lossy());
    cmd.push('"');
    for arg in args {
        cmd.push(' ');
        cmd.push('"');
        cmd.push_str(arg);
        cmd.push('"');
    }
    let mut cmd_w: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let cwd_w = wide(cwd.as_os_str());
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // Suspended so the process cannot spawn a child before it is in the job.
    let ok = unsafe {
        CreateProcessW(
            std::ptr::null(),
            cmd_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_SUSPENDED,
            std::ptr::null(),
            cwd_w.as_ptr(),
            &startup,
            &mut info,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let assigned = unsafe { AssignProcessToJobObject(job.handle, info.hProcess) };
    if assigned == 0 {
        unsafe {
            TerminateProcess(info.hProcess, 1);
            CloseHandle(info.hThread);
            CloseHandle(info.hProcess);
        }
        return Err(io::Error::last_os_error().into());
    }
    unsafe { ResumeThread(info.hThread) };
    let pid = info.dwProcessId;
    unsafe {
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
    }
    Ok(ProcessProbe { pid })
}

#[cfg(windows)]
fn windows_assign(job: &Job, pid: u32) -> Result<(), JobError> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };
    let handle = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let assigned = unsafe { AssignProcessToJobObject(job.handle, handle) };
    unsafe { CloseHandle(handle) };
    if assigned == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn windows_terminate(job: &Job) -> Result<(), JobError> {
    let ok = unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(job.handle, 1) };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn windows_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    unsafe { CloseHandle(handle) };
    ok != 0 && code == STILL_ACTIVE as u32
}

#[cfg(not(windows))]
fn linux_spawn(
    job: &Job,
    program: &Path,
    args: &[&str],
    cwd: &Path,
) -> Result<ProcessProbe, JobError> {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).current_dir(cwd);
    unsafe {
        cmd.pre_exec(|| {
            if setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    let pid = child.id();
    *job.group.lock().expect("job group") = Some(pid as i32);
    Ok(ProcessProbe {
        pid,
        child: Mutex::new(Some(child)),
    })
}

#[cfg(not(windows))]
unsafe extern "C" {
    fn setsid() -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(not(windows))]
fn linux_terminate(job: &Job) -> Result<(), JobError> {
    let Some(group) = *job.group.lock().expect("job group") else {
        return Ok(());
    };
    // SIGKILL the whole group. ESRCH means it is already gone.
    let rc = unsafe { kill(-group, 9) };
    if rc == -1 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(3) {
            return Err(err.into());
        }
    }
    Ok(())
}

impl ProcessProbe {
    /// Reap the child on the Linux stand-in. Windows has no handle left.
    pub fn reap(&self) {
        #[cfg(not(windows))]
        {
            if let Some(mut child) = self.child.lock().expect("child").take() {
                let _ = child.wait();
            }
        }
    }
}
