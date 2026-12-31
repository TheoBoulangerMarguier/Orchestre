//! SP6 and SP7 on Windows. These tests do not change accounts, firewall rules, or profile rights.

#![cfg(windows)]

use std::io::Write;
use std::process::{Command, Stdio};

fn helper(request: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .arg("web-helper")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{request}\n").as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn sp7_helper_refuses_loopback_and_reports_confinement() {
    let blocked = helper(r#"{"op":"fetch","url":"http://127.0.0.1/"}"#);
    assert!(blocked.contains("refused"), "{blocked}");

    let home = tempfile::tempdir().unwrap();
    let request = r#"{"op":"probe"}"#;
    // The product path starts the helper confined. A direct helper is the measurement process.
    let confined = orchestre_win::run_fetch_helper(
        std::path::Path::new(env!("CARGO_BIN_EXE_orchestre")),
        request,
    );
    match confined {
        Ok(line) => {
            assert!(line.contains("\"appcontainer\":true"), "{line}");
            eprintln!("SP7: fetch helper started in an AppContainer");
        }
        Err(err) => {
            panic!("SP7: the fetch helper could not be confined: {err}");
        }
    }
    let _ = home;
}

#[test]
fn sp6_registered_program_starts_and_browser_blender_are_recorded() {
    let exe = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let program = format!(r"{exe}\System32\where.exe");
    let mut child = Command::new(&program)
        .arg("where.exe")
        .spawn()
        .expect("registered template program starts");
    let status = child.wait().unwrap();
    assert!(status.success());
    eprintln!("SP6: registered program {program} started from a fixed argument");

    let browser = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    .into_iter()
    .find(|path| std::path::Path::new(path).exists());
    match browser {
        Some(path) => {
            let profile = std::env::temp_dir().join("orchestre-sp6-profile");
            let _ = std::fs::create_dir_all(&profile);
            let mut child = Command::new(path)
                .args([
                    &format!("--user-data-dir={}", profile.display()),
                    "--no-first-run",
                    "about:blank",
                ])
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_secs(2));
            let running = Command::new("tasklist")
                .args(["/FI", "IMAGENAME eq msedge.exe"])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&running.stdout);
            eprintln!(
                "SP6: started Edge with a separate profile. A browser already running can take a URL into the logged-in profile. tasklist: {}",
                text.lines().next().unwrap_or("")
            );
            let _ = child.kill();
            let _ = child.wait();
        }
        None => eprintln!("SP6: Edge is not installed on this runner"),
    }

    let blender = [
        r"C:\Program Files\Blender Foundation\Blender 4.2\blender.exe",
        r"C:\Program Files\Blender Foundation\Blender 5.2\blender.exe",
    ]
    .into_iter()
    .find(|path| std::path::Path::new(path).exists());
    match blender {
        Some(path) => {
            let mut child = Command::new(path)
                .args([
                    "--disable-autoexec",
                    "--background",
                    "--python-exit-code",
                    "0",
                ])
                .spawn()
                .unwrap();
            let _ = child.wait();
            eprintln!("SP6: Blender started with --disable-autoexec");
        }
        None => eprintln!("SP6: Blender is not installed on this runner"),
    }
}
