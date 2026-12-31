//! Fetch helper confinement.
//!
//! On Windows the helper is started in an AppContainer with only the
//! `internetClient` capability. If that start fails, the caller does not run
//! the helper unconfined. This is not the SP1 sandbox, and it is not a profile
//! read fence.

use std::io;
use std::path::Path;

/// Run `exe web-helper` with `request` on stdin and return one response line.
pub fn run_fetch_helper(exe: &Path, request: &str) -> io::Result<String> {
    #[cfg(windows)]
    {
        windows_run(exe, request)
    }
    #[cfg(not(windows))]
    {
        linux_run(exe, request)
    }
}

/// True when this process is inside an AppContainer.
pub fn process_in_appcontainer() -> bool {
    #[cfg(windows)]
    {
        windows_in_appcontainer()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(not(windows))]
fn linux_run(exe: &Path, request: &str) -> io::Result<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("web-helper")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(request.as_bytes())?;
        stdin.write_all(b"\n")?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "helper exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(windows)]
fn windows_in_appcontainer() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenIsAppContainer};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = std::ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return false;
    }
    let mut flag = 0u32;
    let mut len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenIsAppContainer,
            &mut flag as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
            &mut len,
        )
    };
    unsafe { CloseHandle(token) };
    ok != 0 && flag != 0
}

#[cfg(windows)]
fn windows_run(exe: &Path, request: &str) -> io::Result<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, FreeSid, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
        SID_IDENTIFIER_AUTHORITY,
    };
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    let sid = appcontainer_sid()?;
    grant_read_execute(exe, sid)?;
    if let Some(dir) = exe.parent() {
        grant_read_execute(dir, sid)?;
    }

    let mut cap_sid: PSID = std::ptr::null_mut();
    // S-1-15-3-1 is the internetClient capability.
    let authority = SID_IDENTIFIER_AUTHORITY {
        Value: [0, 0, 0, 0, 0, 15],
    };
    let made =
        unsafe { AllocateAndInitializeSid(&authority, 2, 3, 1, 0, 0, 0, 0, 0, 0, &mut cap_sid) };
    if made == 0 {
        unsafe { FreeSid(sid) };
        return Err(io::Error::last_os_error());
    }
    let mut capability = SID_AND_ATTRIBUTES {
        Sid: cap_sid,
        Attributes: 4,
    };
    let mut caps = SECURITY_CAPABILITIES {
        AppContainerSid: sid,
        Capabilities: &mut capability,
        CapabilityCount: 1,
        Reserved: 0,
    };

    let inherit = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let mut stdin_read: HANDLE = std::ptr::null_mut();
    let mut stdin_write: HANDLE = std::ptr::null_mut();
    let mut stdout_read: HANDLE = std::ptr::null_mut();
    let mut stdout_write: HANDLE = std::ptr::null_mut();
    unsafe {
        if CreatePipe(&mut stdin_read, &mut stdin_write, &inherit, 0) == 0
            || CreatePipe(&mut stdout_read, &mut stdout_write, &inherit, 0) == 0
        {
            FreeSid(cap_sid);
            FreeSid(sid);
            return Err(io::Error::last_os_error());
        }
        SetHandleInformation(stdin_write, HANDLE_FLAG_INHERIT, 0);
        SetHandleInformation(stdout_read, HANDLE_FLAG_INHERIT, 0);
    }

    let mut attr_size = 0usize;
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size) };
    let mut attr_buf = vec![0u8; attr_size];
    let attr_list = attr_buf.as_mut_ptr() as _;
    let started_attrs =
        unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) };
    if started_attrs == 0
        || unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                &mut caps as *mut _ as *const _,
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        } == 0
    {
        unsafe {
            CloseHandle(stdin_read);
            CloseHandle(stdin_write);
            CloseHandle(stdout_read);
            CloseHandle(stdout_write);
            FreeSid(cap_sid);
            FreeSid(sid);
        }
        return Err(io::Error::other("the fetch helper could not be confined"));
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdin_read;
    startup.StartupInfo.hStdOutput = stdout_write;
    startup.StartupInfo.hStdError = stdout_write;
    startup.lpAttributeList = attr_list;

    let exe_w: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut cmd: Vec<u16> = format!("\"{}\" web-helper", exe.display())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut env = match windows_env() {
        Ok(env) => env,
        Err(err) => {
            unsafe {
                DeleteProcThreadAttributeList(attr_list);
                CloseHandle(stdin_read);
                CloseHandle(stdin_write);
                CloseHandle(stdout_read);
                CloseHandle(stdout_write);
                FreeSid(cap_sid);
                FreeSid(sid);
            }
            return Err(err);
        }
    };
    // The helper's directory was granted read and execute. The caller's working
    // directory may be one the AppContainer cannot enter.
    let cwd_w: Vec<u16> = exe
        .parent()
        .unwrap_or(exe)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            exe_w.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            env.as_mut_ptr() as *mut _,
            cwd_w.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    // Read the error before any cleanup call can replace it.
    let create_error = io::Error::last_os_error();
    unsafe {
        DeleteProcThreadAttributeList(attr_list);
        CloseHandle(stdin_read);
        CloseHandle(stdout_write);
    }
    if created == 0 {
        unsafe {
            CloseHandle(stdin_write);
            CloseHandle(stdout_read);
            FreeSid(cap_sid);
            FreeSid(sid);
        }
        // Fail closed. An unconfined helper is not a substitute.
        return Err(io::Error::other(format!(
            "the fetch helper could not be confined: {create_error}"
        )));
    }

    let mut payload = request.as_bytes().to_vec();
    payload.push(b'\n');
    let mut written = 0u32;
    unsafe {
        WriteFile(
            stdin_write,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        );
        CloseHandle(stdin_write);
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let mut got = 0u32;
        let ok = unsafe {
            ReadFile(
                stdout_read,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || got == 0 {
            break;
        }
        out.extend_from_slice(&buf[..got as usize]);
        if out.len() > 2_000_000 {
            break;
        }
    }
    unsafe { CloseHandle(stdout_read) };
    let wait = unsafe { WaitForSingleObject(info.hProcess, 30_000) };
    let mut code = 1u32;
    unsafe {
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
        FreeSid(cap_sid);
        FreeSid(sid);
    }
    if wait != WAIT_OBJECT_0 {
        return Err(io::Error::other("the fetch helper did not finish"));
    }
    let text = String::from_utf8_lossy(&out).trim().to_string();
    if text.is_empty() {
        return Err(io::Error::other(format!(
            "the fetch helper returned no result (exit {code})"
        )));
    }
    Ok(text)
}

#[cfg(windows)]
fn appcontainer_sid() -> io::Result<windows_sys::Win32::Security::PSID> {
    use windows_sys::Win32::Security::Isolation::{
        CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
    };
    let name: Vec<u16> = "OrchestreFetchHelper"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let display: Vec<u16> = "Orchestre fetch helper"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut sid = std::ptr::null_mut();
    let created = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            display.as_ptr(),
            display.as_ptr(),
            std::ptr::null(),
            0,
            &mut sid,
        )
    };
    if created >= 0 {
        return Ok(sid);
    }
    // 0x800700B7 is already exists.
    let derived = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
    if derived >= 0 {
        Ok(sid)
    } else {
        Err(io::Error::other("the fetch helper could not be confined"))
    }
}

#[cfg(windows)]
fn grant_read_execute(path: &Path, sid: windows_sys::Win32::Security::PSID) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GENERIC_EXECUTE, GENERIC_READ, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SE_FILE_OBJECT, SetEntriesInAclW,
        SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut old_acl = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let got = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut old_acl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if got != 0 {
        return Err(io::Error::from_raw_os_error(got as i32));
    }
    let inherit = if path.is_dir() {
        SUB_CONTAINERS_AND_OBJECTS_INHERIT
    } else {
        0
    };
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: GENERIC_READ | GENERIC_EXECUTE,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: inherit,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: 0,
            ptstrName: sid as *mut u16,
        },
    };
    let mut new_acl = std::ptr::null_mut();
    let set = unsafe { SetEntriesInAclW(1, &entry, old_acl, &mut new_acl) };
    if set != 0 {
        unsafe { LocalFree(descriptor) };
        return Err(io::Error::from_raw_os_error(set as i32));
    }
    let applied = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_acl,
            std::ptr::null_mut(),
        )
    };
    unsafe {
        LocalFree(new_acl as _);
        LocalFree(descriptor);
    }
    if applied != 0 {
        return Err(io::Error::from_raw_os_error(applied as i32));
    }
    Ok(())
}

#[cfg(windows)]
fn windows_env() -> io::Result<Vec<u16>> {
    // CreateProcess resolves an AppContainer profile under LOCALAPPDATA.
    // Without that variable the call fails with error 203 and names nothing.
    let local = std::env::var("LOCALAPPDATA").map_err(|_| {
        io::Error::other("the fetch helper could not be confined: LOCALAPPDATA is missing")
    })?;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let mut pairs = [
        format!("LOCALAPPDATA={local}"),
        "PATH=C:\\Windows\\System32;C:\\Windows".into(),
        format!("SystemDrive={drive}"),
        format!("SystemRoot={root}"),
        format!("windir={root}"),
    ];
    pairs.sort_by_key(|pair| pair.to_ascii_lowercase());
    let mut block = String::new();
    for pair in pairs {
        block.push_str(&pair);
        block.push('\0');
    }
    block.push('\0');
    Ok(block.encode_utf16().collect())
}
