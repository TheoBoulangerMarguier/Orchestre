//! Named-pipe daemon: closing a client does not stop the turn, and a second client can attach.

#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Both tests start `orchestre serve`, which always creates the one user pipe.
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

fn connect(pipe: &str) -> (std::fs::File, BufReader<std::fs::File>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe)
        {
            Ok(file) => {
                let writer = file.try_clone().unwrap();
                return (writer, BufReader::new(file));
            }
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => panic!("connect {pipe}: {err}"),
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
