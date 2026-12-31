//! The GUI endpoint on stdio: hello, start a fake session, send one message.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn stdio_hello_and_fake_turn() {
    let home = tempfile_dir();
    let workspace = home.join("proj");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("hello.txt"), "hello\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":0,"client":"test"}}}}"#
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
    assert!(attached.contains("session_attached"), "{attached}");

    writeln!(
        stdin,
        r#"{{"type":"send_message","data":{{"text":"say hello"}}}}"#
    )
    .unwrap();
    let ended = read_until(&mut stdout, "turn_ended");
    assert!(ended.contains("turn_ended"), "{ended}");

    drop(stdin);
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&home);
}

fn read_line(stdout: &mut BufReader<std::process::ChildStdout>) -> String {
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    line
}

fn read_until(stdout: &mut BufReader<std::process::ChildStdout>, needle: &str) -> String {
    for _ in 0..40 {
        let line = read_line(stdout);
        if line.contains(needle) {
            return line;
        }
    }
    panic!("did not see {needle}");
}

#[test]
fn oversized_frame_closes_before_the_line_ends() {
    let home = tempfile_dir();
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":0,"client":"test"}}}}"#
    )
    .unwrap();
    let welcome = read_line(&mut stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");

    let chunk = vec![b'a'; 64 * 1024];
    let mut sent = 0usize;
    let cap = 8 * 1024 * 1024;
    while sent <= cap {
        if stdin.write_all(&chunk).is_err() {
            break;
        }
        sent += chunk.len();
    }
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > std::time::Duration::from_secs(20) {
            let _ = child.kill();
            panic!("server kept reading a frame past 8 MiB");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let _ = status;
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn protocol_trust_is_stored_for_the_next_session() {
    let home = tempfile_dir();
    let workspace = home.join("proj");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":0,"client":"test"}}}}"#
    )
    .unwrap();
    let _ = read_line(&mut stdout);
    let start = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":true,"trust":true}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{start}").unwrap();
    let attached = read_until(&mut stdout, "session_attached");
    assert!(attached.contains("session_attached"), "{attached}");
    drop(stdin);
    let _ = child.wait();
    let trusted =
        std::fs::read_to_string(home.join("Roaming").join("trusted-folders.json")).unwrap();
    let stored: Vec<String> = serde_json::from_str(&trusted).unwrap();
    let canon = std::fs::canonicalize(&workspace)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    // Compare the parsed path. A raw JSON search misses Windows paths because
    // backslashes are escaped in the file.
    assert!(stored.iter().any(|item| item == &canon), "{trusted}");

    // The next start, without a trust field, must use the stored folder.
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":0,"client":"test"}}}}"#
    )
    .unwrap();
    let _ = read_line(&mut stdout);
    let again = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":true}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{again}").unwrap();
    let second = read_until(&mut stdout, "session_attached");
    assert!(second.contains("session_attached"), "{second}");
    drop(stdin);
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn launched_app_does_not_inherit_the_parent_environment() {
    let dir = tempfile_dir();
    let probe = dir.join("probe.txt");
    let exe = env!("CARGO_BIN_EXE_orchestre");
    unsafe {
        std::env::set_var("ORCHESTRE_LAUNCH_PROBE", "present");
    }
    orchestre_core::start_app(
        exe,
        &[
            "launch-env-probe".into(),
            probe.to_string_lossy().into_owned(),
        ],
    )
    .unwrap();
    let started = std::time::Instant::now();
    while !probe.exists() {
        if started.elapsed() > std::time::Duration::from_secs(10) {
            panic!("launch probe did not write");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let text = std::fs::read_to_string(&probe).unwrap();
    assert_eq!(text, "clean");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_set_reads_a_piped_key_without_taking_it_from_argv() {
    let home = tempfile_dir();
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["key", "set"])
        .env("ORCHESTRE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "test-key-not-a-secret").unwrap();
    }
    let status = child.wait().unwrap();
    assert!(status.success());
    let stored = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["key", "status"])
        .env("ORCHESTRE_HOME", &home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&stored.stdout);
    assert!(text.contains("a key is stored"), "{text}");
    let _ = std::fs::remove_dir_all(&home);
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "orchestre-proto-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
