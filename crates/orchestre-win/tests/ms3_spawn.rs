//! The spawn path clears the environment and can be cancelled.
//! These tests do not claim the SP1 sandbox.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use orchestre_win::spawn::{SpawnRequest, run_child};

fn cwd() -> PathBuf {
    std::env::temp_dir()
}

#[test]
fn child_does_not_see_a_parent_secret() {
    // Parent environment only. The child must start from the allowlist.
    unsafe { std::env::set_var("ORCHESTRE_SPAWN_SECRET", "should-not-leak") };
    let cancel = AtomicBool::new(false);
    let dir = cwd();
    let output = if cfg!(windows) {
        let script =
            "if ($env:ORCHESTRE_SPAWN_SECRET) { Write-Output leak } else { Write-Output clean }\n";
        run_child(
            &SpawnRequest {
                program: &PathBuf::from(
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                ),
                args: &["-NoProfile", "-NonInteractive", "-Command", "-"],
                cwd: &dir,
                stdin: Some(script.as_bytes()),
                extra_env: &[],
            },
            &cancel,
        )
    } else {
        run_child(
            &SpawnRequest {
                program: &PathBuf::from("/bin/sh"),
                args: &[
                    "-c",
                    "if [ -n \"$ORCHESTRE_SPAWN_SECRET\" ]; then echo leak; else echo clean; fi",
                ],
                cwd: &dir,
                stdin: None,
                extra_env: &[],
            },
            &cancel,
        )
    }
    .expect("spawn");
    unsafe { std::env::remove_var("ORCHESTRE_SPAWN_SECRET") };
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("clean"), "{text}");
    assert!(!text.contains("leak"), "{text}");
}

#[test]
fn cancel_ends_a_sleeper() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(80));
        flag.store(true, Ordering::SeqCst);
    });
    let dir = cwd();
    let err = if cfg!(windows) {
        run_child(
            &SpawnRequest {
                // timeout exits at once when stdin is redirected. ping does not.
                program: &PathBuf::from(r"C:\Windows\System32\ping.exe"),
                args: &["-n", "20", "127.0.0.1"],
                cwd: &dir,
                stdin: None,
                extra_env: &[],
            },
            &cancel,
        )
    } else {
        run_child(
            &SpawnRequest {
                program: &PathBuf::from("/bin/sleep"),
                args: &["20"],
                cwd: &dir,
                stdin: None,
                extra_env: &[],
            },
            &cancel,
        )
    }
    .expect_err("cancel");
    assert!(matches!(err, orchestre_win::spawn::SpawnError::Cancelled));
}
