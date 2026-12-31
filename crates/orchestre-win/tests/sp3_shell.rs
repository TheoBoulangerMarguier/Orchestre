//! SP3 shell checks. These record which shells the machine has and whether
//! stdin plus UTF-8 output work. They do not start a model.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[test]
fn powershell_and_cmd_are_present() {
    if !cfg!(windows) {
        return;
    }
    assert!(PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe").exists());
    assert!(PathBuf::from(r"C:\Windows\System32\cmd.exe").exists());
}

#[test]
fn powershell_stdin_exit_and_utf8() {
    if !cfg!(windows) {
        return;
    }
    let script = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\nWrite-Output 'café'\nexit 7\n";
    let mut child = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("powershell");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait");
    assert_eq!(out.status.code(), Some(7));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("café"),
        "UTF-8 after forcing the console encoding, got {text:?}"
    );
}

#[test]
fn cmd_stdin_is_not_the_product_shell() {
    // Design 4.8: model text is never passed as a cmd.exe argument. This test
    // only records that cmd can take a script on stdin, which SP3 already saw.
    if !cfg!(windows) {
        return;
    }
    let mut child = Command::new(r"C:\Windows\System32\cmd.exe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("cmd");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo cmd-ok\r\nexit 9\r\n")
        .unwrap();
    let out = child.wait_with_output().expect("wait");
    assert_eq!(out.status.code(), Some(9));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("cmd-ok"), "{text:?}");
}
