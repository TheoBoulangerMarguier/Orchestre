//! Named-pipe daemon: closing a client does not stop the turn, and a second client can attach.

#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// These tests start `orchestre serve`, which always creates the one user pipe.
/// Cargo runs tests in parallel, so the second process would see the pipe busy.
static USER_PIPE: Mutex<()> = Mutex::new(());

fn lock_user_pipe() -> MutexGuard<'static, ()> {
    USER_PIPE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn client_close_keeps_the_turn_and_attach_replays() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let workspace = home.join("proj");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("hello.txt"), "hello\n").unwrap();

    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .env("ORCHESTRE_HOME", &home)
            .env("ORCHESTRE_FAKE_HANG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(child.0.stderr.take().unwrap());
    let pipe = read_pipe_name(&mut stderr);

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"test"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");

    let start = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":true,"trust":false}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{start}").unwrap();
    let attached = read_until(&mut stdout, "session_attached");
    let session_id = session_id_of(&attached);

    writeln!(
        stdin,
        r#"{{"type":"send_message","data":{{"text":"keep going"}}}}"#
    )
    .unwrap();
    let _ = read_until(&mut stdout, "calling_model");

    drop(stdin);
    drop(stdout);
    std::thread::sleep(Duration::from_millis(200));

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"test-2"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    writeln!(
        stdin,
        r#"{{"type":"attach","data":{{"session_id":"{session_id}","after_seq":0}}}}"#
    )
    .unwrap();
    let replay = read_until(&mut stdout, "user_message");
    assert!(replay.contains("user_message"), "{replay}");
    assert!(
        !replay.contains("turn_ended"),
        "the turn should still be open: {replay}"
    );

    writeln!(stdin, r#"{{"type":"cancel"}}"#).unwrap();
    let ended = read_until(&mut stdout, "turn_ended");
    assert!(ended.contains("turn_ended"), "{ended}");

    drop(stdin);
    drop(stdout);
    drop(child);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn second_daemon_does_not_start() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let mut first = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .env("ORCHESTRE_HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(first.0.stderr.take().unwrap());
    let _pipe = read_pipe_name(&mut stderr);

    let second = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("second");
    assert!(
        !second.status.success(),
        "second daemon exited {}",
        second.status
    );
    let err = String::from_utf8_lossy(&second.stderr);
    assert!(err.contains("named pipe not ready"), "{err}");

    drop(first);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn ensure_starts_the_daemon() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let serve_log = home.join("serve.log");
    let started = Instant::now();
    let ensured = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--ensure", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .env("ORCHESTRE_SERVE_LOG", &serve_log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("ensure");
    let ensure_elapsed = started.elapsed();
    let err = String::from_utf8_lossy(&ensured.stderr).into_owned();
    assert!(
        ensured.status.success(),
        "ensure exited {} after {ensure_elapsed:?}\n{err}",
        ensured.status
    );
    let pipe = err
        .lines()
        .find_map(|line| line.strip_prefix("protocol pipe "))
        .unwrap_or("")
        .trim()
        .to_string();
    assert!(!pipe.is_empty(), "{err}");

    let (mut stdin, mut stdout) =
        connect_or_report(&pipe, &ensured.status, &err, ensure_elapsed, &serve_log);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"ensure"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    drop(stdin);
    drop(stdout);

    let again = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--ensure", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .output()
        .expect("ensure again");
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );

    wait_for_daemon_exit();
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn idle_daemon_exits_when_nothing_is_running() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .env("ORCHESTRE_HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(child.0.stderr.take().unwrap());
    let pipe = read_pipe_name(&mut stderr);
    let (stdin, stdout) = connect(&pipe);
    drop(stdin);
    drop(stdout);

    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success(), "idle daemon exited {status}");
            break;
        }
        if Instant::now() >= deadline {
            panic!("idle daemon stayed up");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = pipe;
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn hanging_turn_keeps_the_daemon_after_disconnect() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let workspace = home.join("proj");
    std::fs::create_dir_all(&workspace).unwrap();

    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .env("ORCHESTRE_HOME", &home)
            .env("ORCHESTRE_FAKE_HANG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(child.0.stderr.take().unwrap());
    let pipe = read_pipe_name(&mut stderr);

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"hang"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    let start = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":true,"trust":false}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{start}").unwrap();
    let _ = read_until(&mut stdout, "session_attached");
    writeln!(
        stdin,
        r#"{{"type":"send_message","data":{{"text":"keep going"}}}}"#
    )
    .unwrap();
    let _ = read_until(&mut stdout, "calling_model");
    drop(stdin);
    drop(stdout);

    // Longer than the idle grace. The turn is still running, so the process stays.
    std::thread::sleep(Duration::from_secs(6));
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "daemon exited while a turn was running"
    );

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"hang-2"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    writeln!(stdin, r#"{{"type":"cancel"}}"#).unwrap();
    let ended = read_until(&mut stdout, "turn_ended");
    assert!(ended.contains("turn_ended"), "{ended}");
    drop(stdin);
    drop(stdout);
    drop(child);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn waiting_approval_keeps_the_daemon_after_disconnect() {
    let _pipe_guard = lock_user_pipe();
    let home = tempfile_dir();
    let workspace = git_repo(&home);

    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .env("ORCHESTRE_HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(child.0.stderr.take().unwrap());
    let pipe = read_pipe_name(&mut stderr);

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"approval"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    let start = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":false,"trust":false}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{start}").unwrap();
    let _ = read_until(&mut stdout, "session_attached");
    writeln!(
        stdin,
        r#"{{"type":"git_action","data":{{"op":"commit","message":"wait"}}}}"#
    )
    .unwrap();
    let request = read_until(&mut stdout, "permission_request");
    let request_id = request
        .split("\"request_id\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("request id")
        .to_string();
    drop(stdin);
    drop(stdout);

    std::thread::sleep(Duration::from_secs(6));
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "daemon exited while an approval was waiting"
    );

    let (mut stdin, mut stdout) = connect(&pipe);
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":1,"client":"approval-2"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
    writeln!(
        stdin,
        r#"{{"type":"answer","data":{{"request_id":"{request_id}","decision":"deny","scope":"once"}}}}"#
    )
    .unwrap();
    let decided = read_until(&mut stdout, "permission_decision");
    assert!(decided.contains("permission_decision"), "{decided}");
    drop(stdin);
    drop(stdout);
    drop(child);
    let _ = std::fs::remove_dir_all(&home);
}

/// Opening the pipe would reconnect and reset the idle timer. A second `serve`
/// can create the pipe only after the previous daemon has exited.
fn wait_for_daemon_exit() {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let mut probe = Command::new(env!("CARGO_BIN_EXE_orchestre"))
            .args(["serve", "--fake"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("probe");
        std::thread::sleep(Duration::from_millis(400));
        match probe.try_wait().unwrap() {
            Some(_) => {
                if Instant::now() >= deadline {
                    panic!("daemon pipe stayed up");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            None => {
                let _ = probe.kill();
                let _ = probe.wait();
                return;
            }
        }
    }
}

fn git_repo(home: &std::path::Path) -> std::path::PathBuf {
    let workspace = home.join("proj");
    std::fs::create_dir_all(&workspace).unwrap();
    for args in [
        ["init", "-q"].as_slice(),
        ["config", "user.name", "Test"].as_slice(),
        ["config", "user.email", "test@example.com"].as_slice(),
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&workspace)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    std::fs::write(workspace.join("readme.txt"), "one\n").unwrap();
    for args in [
        ["add", "readme.txt"].as_slice(),
        ["commit", "-q", "-m", "seed"].as_slice(),
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&workspace)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    std::fs::write(workspace.join("readme.txt"), "two\n").unwrap();
    let status = Command::new("git")
        .args(["add", "readme.txt"])
        .current_dir(&workspace)
        .status()
        .unwrap();
    assert!(status.success());
    workspace
}

fn connect(pipe: &str) -> (std::fs::File, BufReader<std::fs::File>) {
    match try_connect(pipe) {
        Ok(pair) => pair,
        Err(err) => panic!("connect {pipe}: {err}"),
    }
}

/// Same 5 second connect as the other tests. On failure, keep the starter
/// result and the daemon log so a missing pipe is not silent.
fn connect_or_report(
    pipe: &str,
    status: &std::process::ExitStatus,
    starter_stderr: &str,
    ensure_elapsed: Duration,
    serve_log: &std::path::Path,
) -> (std::fs::File, BufReader<std::fs::File>) {
    match try_connect(pipe) {
        Ok(pair) => pair,
        Err(err) => {
            let daemon = std::fs::read_to_string(serve_log).unwrap_or_else(|read_err| {
                format!("(no daemon log at {}: {read_err})", serve_log.display())
            });
            panic!(
                "connect {pipe}: {err}\nensure exited {status} after {ensure_elapsed:?}\nstarter stderr:\n{starter_stderr}\ndaemon stderr:\n{daemon}"
            );
        }
    }
}

fn try_connect(pipe: &str) -> std::io::Result<(std::fs::File, BufReader<std::fs::File>)> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe)
        {
            Ok(file) => {
                let writer = file.try_clone()?;
                return Ok((writer, BufReader::new(file)));
            }
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err),
        }
    }
}

fn read_pipe_name(stderr: &mut BufReader<std::process::ChildStderr>) -> String {
    let deadline_line = read_line_err(stderr);
    let name = deadline_line
        .strip_prefix("protocol pipe ")
        .unwrap_or("")
        .trim()
        .to_string();
    assert!(!name.is_empty(), "{deadline_line}");
    name
}

fn session_id_of(line: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(line).unwrap();
    value["data"]["session_id"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn read_line(stdout: &mut BufReader<std::fs::File>) -> String {
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    line
}

fn read_line_err(stderr: &mut BufReader<std::process::ChildStderr>) -> String {
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    line
}

fn read_until(stdout: &mut BufReader<std::fs::File>, needle: &str) -> String {
    for _ in 0..80 {
        let line = read_line(stdout);
        if line.contains(needle) {
            return line;
        }
    }
    panic!("did not see {needle}");
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "orchestre-pipe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
