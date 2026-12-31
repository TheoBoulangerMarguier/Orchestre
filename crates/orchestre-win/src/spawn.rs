//! The only path that starts a child process.
//!
//! The child gets a cleared environment plus a short allowlist. The parent's
//! variables, including any secret, are not copied. On Windows the child is
//! placed in a Job Object so cancel can end the tree. This is not the SP1
//! sandbox: it does not switch accounts, block the network, or fence reads.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::job::{Job, JobError};

#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Job(#[from] JobError),
    #[error("cancelled")]
    Cancelled,
}

pub struct SpawnRequest<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    pub cwd: &'a Path,
    pub stdin: Option<&'a [u8]>,
    /// Added after the allowlist. The sandboxed spawn path passes none.
    /// Orchestrator git uses this for the user's home and credential socket.
    pub extra_env: &'a [(&'a str, &'a str)],
}

#[derive(Debug)]
pub struct SpawnOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Names a child may see. Everything else is dropped.
pub fn child_env() -> Vec<(String, String)> {
    let mut env = Vec::new();
    #[cfg(windows)]
    {
        push_env(&mut env, "SystemRoot", r"C:\Windows");
        push_env(&mut env, "windir", r"C:\Windows");
        push_env(
            &mut env,
            "PATH",
            r"C:\Windows\System32;C:\Windows;C:\Windows\System32\WindowsPowerShell\v1.0",
        );
        push_env(&mut env, "PATHEXT", ".COM;.EXE;.BAT;.CMD");
        push_env(&mut env, "ComSpec", r"C:\Windows\System32\cmd.exe");
        // PowerShell 5.1 stalls when its module path is missing from a cleared environment.
        push_env(
            &mut env,
            "PSModulePath",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules",
        );
        let temp = std::env::temp_dir();
        // Without the prebuilt module cache, the first cmdlet analyzes every
        // installed module and can run past the spawn timeout on windows-latest.
        if let Some(cache) = std::env::var_os("PSModuleAnalysisCachePath") {
            push_env(
                &mut env,
                "PSModuleAnalysisCachePath",
                &cache.to_string_lossy(),
            );
        } else {
            let cache = temp.join("orchestre-ps-module-cache");
            push_env(
                &mut env,
                "PSModuleAnalysisCachePath",
                &cache.to_string_lossy(),
            );
        }
        push_env(&mut env, "TEMP", &temp.to_string_lossy());
        push_env(&mut env, "TMP", &temp.to_string_lossy());
    }
    #[cfg(not(windows))]
    {
        push_env(&mut env, "PATH", "/usr/bin:/bin");
        push_env(&mut env, "LANG", "C.UTF-8");
        let temp = std::env::temp_dir();
        push_env(&mut env, "TMPDIR", &temp.to_string_lossy());
    }
    env
}

fn push_env(env: &mut Vec<(String, String)>, key: &str, value: &str) {
    env.push((key.to_string(), value.to_string()));
}

/// Start `program`, wait for it, and collect output. Cancel ends the job.
pub fn run_child(req: &SpawnRequest<'_>, cancel: &AtomicBool) -> Result<SpawnOutput, SpawnError> {
    run_child_for(req, cancel, Duration::from_secs(30))
}

/// Same spawn path as [`run_child`], with a caller-chosen time limit.
/// A build or a test can need longer than the default 30 seconds.
pub fn run_child_for(
    req: &SpawnRequest<'_>,
    cancel: &AtomicBool,
    limit: Duration,
) -> Result<SpawnOutput, SpawnError> {
    let job = Job::create()?;
    let mut cmd = Command::new(req.program);
    cmd.args(req.args)
        .current_dir(req.cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in child_env() {
        cmd.env(key, value);
    }
    for (key, value) in req.extra_env {
        cmd.env(key, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc_setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn()?;
    // Assign after start. A child that races a grandchild before this call is a
    // known gap until the suspended CreateProcess path is the only starter.
    let _ = job.assign_pid(child.id());
    // Write stdin off the wait loop and close it. A child that never reads must
    // not block cancel, and PowerShell `-Command -` waits until stdin ends.
    let stdin_bytes = req.stdin.map(|bytes| bytes.to_vec());
    let stdin_pipe = child.stdin.take();
    let stdin_thread = std::thread::spawn(move || {
        if let (Some(mut stdin), Some(bytes)) = (stdin_pipe, stdin_bytes) {
            let _ = stdin.write_all(&bytes);
        }
    });
    // Drain the pipes while the child runs. Waiting first can fill a pipe and stall the child.
    let stdout_thread = child.stdout.take().map(read_pipe);
    let stderr_thread = child.stderr.take().map(read_pipe);
    let started = Instant::now();
    let finished = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = job.terminate();
            let _ = child.kill();
            let _ = child.wait();
            break Err(SpawnError::Cancelled);
        }
        if let Some(status) = child.try_wait()? {
            break Ok(status.code());
        }
        if started.elapsed() > limit {
            let _ = job.terminate();
            let _ = child.kill();
            let _ = child.wait();
            break Err(SpawnError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "child ran longer than the time limit",
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = stdin_thread.join();
    let stdout = join_pipe(stdout_thread);
    let stderr = join_pipe(stderr_thread);
    match finished {
        Ok(code) => Ok(SpawnOutput {
            code,
            stdout,
            stderr,
        }),
        Err(err) => Err(err),
    }
}

fn read_pipe(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    })
}

fn join_pipe(thread: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

/// A child that stays up for a stdio conversation. Same cleared environment and job as `run_child`.
pub struct HeldChild {
    child: Child,
    job: Job,
    stdin: Option<ChildStdin>,
    frames: Receiver<Result<Vec<u8>, String>>,
}

/// Start `program` and leave its pipes open. The caller speaks the protocol.
pub fn spawn_held(program: &Path, args: &[String], cwd: &Path) -> Result<HeldChild, SpawnError> {
    let job = Job::create()?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in child_env() {
        cmd.env(key, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc_setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn()?;
    let _ = job.assign_pid(child.id());
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    if let Some(stderr) = child.stderr.take() {
        // Drain stderr so a noisy server cannot fill the pipe and stall.
        std::thread::spawn(move || {
            let mut stderr = stderr;
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
        });
    }
    let (tx, frames) = mpsc::channel();
    if let Some(stdout) = stdout {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(frame)) => {
                        if tx.send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });
    }
    Ok(HeldChild {
        child,
        job,
        stdin,
        frames,
    })
}

impl HeldChild {
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), SpawnError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| SpawnError::Io(std::io::Error::other("server stdin is closed")))?;
        stdin.write_all(bytes)?;
        stdin.flush()?;
        Ok(())
    }

    pub fn read_frame(&self, timeout: Duration) -> Result<Vec<u8>, SpawnError> {
        match self.frames.recv_timeout(timeout) {
            Ok(Ok(frame)) => Ok(frame),
            Ok(Err(err)) => Err(SpawnError::Io(std::io::Error::other(err))),
            Err(_) => {
                let _ = self.job.terminate();
                Err(SpawnError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the MCP server did not answer",
                )))
            }
        }
    }
}

impl Drop for HeldChild {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.job.terminate();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Read one MCP stdio frame. Content-Length is preferred; a single JSON line is accepted.
fn read_frame(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, String> {
    let mut header = String::new();
    let read = reader.read_line(&mut header).map_err(|e| e.to_string())?;
    if read == 0 {
        return Ok(None);
    }
    let trimmed = header.trim_end_matches(['\r', '\n']);
    if let Some(len) = trimmed.strip_prefix("Content-Length:") {
        let len: usize = len
            .trim()
            .parse()
            .map_err(|_| "bad Content-Length".to_string())?;
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("MCP frame ended in the header".into());
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
        return Ok(Some(body));
    }
    if trimmed.starts_with('{') {
        return Ok(Some(trimmed.as_bytes().to_vec()));
    }
    Err("MCP frame was not Content-Length or JSON".into())
}

/// Write one MCP stdio frame with a Content-Length header.
pub fn mcp_frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

#[cfg(unix)]
fn libc_setsid() -> i32 {
    unsafe extern "C" {
        fn setsid() -> i32;
    }
    unsafe { setsid() }
}
