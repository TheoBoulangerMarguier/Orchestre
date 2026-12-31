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
