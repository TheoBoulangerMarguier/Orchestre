//! Protocol git actions. The model has no shell. These tests do not claim the
//! network is off or that the user profile is fenced.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    fs::write(dir.path().join("readme.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "readme.txt"]);
    git(dir.path(), &["commit", "-q", "-m", "seed"]);
    dir
}

fn last_subject(repo: &Path) -> String {
    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&log.stdout).trim().to_string()
}

#[test]
fn eval_git_action_is_denied_and_does_not_commit() {
    let home = tempfile::tempdir().unwrap();
    let workspace = repo();
    fs::write(workspace.path().join("readme.txt"), "two\n").unwrap();
    git(workspace.path(), &["add", "readme.txt"]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    hello(&mut stdin, &mut stdout);
    start(&mut stdin, &mut stdout, workspace.path(), true);
    writeln!(
        stdin,
        r#"{{"type":"git_action","data":{{"op":"commit","message":"denied"}}}}"#
    )
    .unwrap();
    let decided = read_until(&mut stdout, "permission_decision");
    assert!(decided.contains("\"by\":\"eval\""), "{decided}");
    drop(stdin);
    let _ = child.wait();
    assert_eq!(last_subject(workspace.path()), "seed");
}

#[test]
fn allowed_git_action_commits() {
    let home = tempfile::tempdir().unwrap();
    let workspace = repo();
    fs::write(workspace.path().join("readme.txt"), "two\n").unwrap();
    git(workspace.path(), &["add", "readme.txt"]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["serve", "--stdio", "--fake"])
        .env("ORCHESTRE_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    hello(&mut stdin, &mut stdout);
    start(&mut stdin, &mut stdout, workspace.path(), false);
    writeln!(
        stdin,
        r#"{{"type":"git_action","data":{{"op":"commit","message":"from protocol"}}}}"#
    )
    .unwrap();
    let request = read_until(&mut stdout, "permission_request");
    let request_id = request
        .split("\"request_id\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("request id")
        .to_string();
    writeln!(
        stdin,
        r#"{{"type":"answer","data":{{"request_id":"{request_id}","decision":"allow","scope":"once"}}}}"#
    )
    .unwrap();
    let finished = read_until(&mut stdout, "git_finished");
    assert!(finished.contains("git_finished"), "{finished}");
    drop(stdin);
    let _ = child.wait();
    assert_eq!(last_subject(workspace.path()), "from protocol");
}

fn hello(stdin: &mut impl Write, stdout: &mut BufReader<std::process::ChildStdout>) {
    writeln!(
        stdin,
        r#"{{"type":"hello","data":{{"major":1,"minor":0,"client":"test"}}}}"#
    )
    .unwrap();
    let welcome = read_line(stdout);
    assert!(welcome.contains("\"type\":\"welcome\""), "{welcome}");
}

fn start(
    stdin: &mut impl Write,
    stdout: &mut BufReader<std::process::ChildStdout>,
    workspace: &Path,
    eval: bool,
) {
    let start = format!(
        r#"{{"type":"start_session","data":{{"workspace":{},"eval":{eval},"trust":true}}}}"#,
        serde_json::to_string(&workspace.to_string_lossy()).unwrap()
    );
    writeln!(stdin, "{start}").unwrap();
    let attached = read_until(stdout, "session_attached");
    assert!(attached.contains("session_attached"), "{attached}");
}

fn read_line(stdout: &mut BufReader<std::process::ChildStdout>) -> String {
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    line
}

fn read_until(stdout: &mut BufReader<std::process::ChildStdout>, needle: &str) -> String {
    for _ in 0..80 {
        let line = read_line(stdout);
        if line.contains(needle) {
            return line;
        }
    }
    panic!("did not see {needle}");
}
