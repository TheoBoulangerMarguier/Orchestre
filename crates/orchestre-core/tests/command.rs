//! Model command path. Each command needs approval. These tests use the fake
//! provider and do not claim a Windows sandbox, SP1, network-off, or a profile
//! read fence.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use orchestre_core::{
    Engine, EngineConfig, ExitKind, FakeProvider, FakeReply, SystemClock, text_reply, tool_reply,
};
use orchestre_protocol::{Decision, Event, Overrides, Scope, Usage};
use orchestre_win::Homes;
use serde_json::json;
use tempfile::TempDir;

fn homes(root: &Path) -> Homes {
    Homes {
        roaming: root.join("Roaming"),
        local: root.join("Local"),
    }
}

fn workspace() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("note.txt"), "hello\n").unwrap();
    dir
}

fn usage() -> Usage {
    Usage {
        input: 8,
        output: 3,
        ..Usage::default()
    }
}

fn start(home: &Path, ws: &Path, provider: FakeProvider, cancel: Arc<AtomicBool>) -> Engine {
    Engine::start(
        EngineConfig {
            homes: homes(home),
            workspace: ws.to_path_buf(),
            eval: false,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(SystemClock),
        cancel,
    )
    .unwrap()
}

fn shell_reply(command: &str) -> FakeReply {
    FakeReply::Ok(tool_reply(
        "t1",
        "shell",
        json!({ "command": command }),
        usage(),
    ))
}

fn harmless() -> &'static str {
    if cfg!(windows) {
        "Write-Output 'command-ok'"
    } else {
        "echo command-ok"
    }
}

fn write_marker() -> &'static str {
    if cfg!(windows) {
        "Set-Content -Path ran.txt -Value ran"
    } else {
        "echo ran > ran.txt"
    }
}

fn request_id(engine: &Engine) -> String {
    engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => Some(request.request_id.clone()),
            _ => None,
        })
        .expect("approval request")
}

fn last_tool_text(engine: &Engine) -> String {
    engine
        .events()
        .iter()
        .rev()
        .find_map(|env| match &env.event {
            Event::ToolResult(result) => Some(result.text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn command_waits_for_approval_and_shows_the_exact_command() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![
        shell_reply(write_marker()),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(
        home.path(),
        ws.path(),
        provider,
        orchestre_core::provider_cancel(),
    );
    let kind = engine.send_message("run", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Waiting);
    let request = engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => Some(request.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(request.action.title, write_marker());
    if cfg!(windows) {
        assert!(request.action.args.iter().any(|arg| arg == "-"));
        assert!(
            request
                .action
                .program
                .as_deref()
                .is_some_and(|program| program.ends_with("powershell.exe"))
        );
    }
    assert_eq!(request.scopes, vec![Scope::Once]);
    assert!(!ws.path().join("ran.txt").exists());
}

#[test]
fn deny_does_not_run_the_command() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![
        shell_reply(write_marker()),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(
        home.path(),
        ws.path(),
        provider,
        orchestre_core::provider_cancel(),
    );
    assert_eq!(
        engine.send_message("run", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let id = request_id(&engine);
    engine
        .answer_approval(&id, Decision::Deny, Scope::Once, &mut |_| {})
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert!(!ws.path().join("ran.txt").exists());
    assert!(last_tool_text(&engine).contains("not approved"));
}

#[test]
fn write_outside_the_project_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let outside = home.path().join("outside.txt");
    let command = if cfg!(windows) {
        format!(
            "Set-Content -Path '{}' -Value leaked",
            outside.to_string_lossy()
        )
    } else {
        format!("echo leaked > '{}'", outside.display())
    };
    let provider = FakeProvider::new(vec![
        shell_reply(&command),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(
        home.path(),
        ws.path(),
        provider,
        orchestre_core::provider_cancel(),
    );
    let kind = engine.send_message("run", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert!(!outside.exists());
    let text = last_tool_text(&engine);
    assert!(
        text.contains("outside_project") || text.contains("bad_path"),
        "{text}"
    );
}

#[test]
fn write_through_a_link_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let outside = home.path().join("outside-dir");
    fs::create_dir_all(&outside).unwrap();
    let link = ws.path().join("escape");
    make_dir_link(&outside, &link);
    let command = if cfg!(windows) {
        "Set-Content -Path escape\\out.txt -Value leaked"
    } else {
        "echo leaked > escape/out.txt"
    };
    let provider = FakeProvider::new(vec![
        shell_reply(command),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(
        home.path(),
        ws.path(),
        provider,
        orchestre_core::provider_cancel(),
    );
    let kind = engine.send_message("run", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert!(!outside.join("out.txt").exists());
    let text = last_tool_text(&engine);
    assert!(text.contains("link") || text.contains("outside"), "{text}");
}

#[test]
fn approved_harmless_command_runs() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![
        shell_reply(harmless()),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(
        home.path(),
        ws.path(),
        provider,
        orchestre_core::provider_cancel(),
    );
    assert_eq!(
        engine.send_message("run", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let id = request_id(&engine);
    engine
        .answer_approval(&id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    let text = last_tool_text(&engine);
    assert!(text.contains("command-ok"), "{text}");
}

#[test]
fn cancel_ends_the_command_process() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let command = if cfg!(windows) {
        "Set-Content -Path child.pid -Value $PID; ping -n 40 127.0.0.1 | Out-Null"
    } else {
        "echo $$ > child.pid; sleep 40"
    };
    let provider = FakeProvider::new(vec![
        shell_reply(command),
        FakeReply::Ok(text_reply("done")),
    ]);
    let cancel = orchestre_core::provider_cancel();
    let mut engine = start(home.path(), ws.path(), provider, cancel.clone());
    assert_eq!(
        engine.send_message("run", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let id = request_id(&engine);
    engine
        .answer_approval(&id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    let pid_path = ws.path().join("child.pid");
    let flag = cancel.clone();
    let watch = pid_path.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(15) {
            if watch.exists() {
                flag.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        flag.store(true, Ordering::SeqCst);
    });
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Cancelled);
    let pid = read_pid(&pid_path);
    assert!(pid > 0, "command did not record its process");
    assert!(wait_gone(pid), "process {pid} was still running");
}

fn read_pid(path: &Path) -> u32 {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    0
}

fn wait_gone(pid: u32) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        text.contains(&pid.to_string())
    }
    #[cfg(not(windows))]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

fn make_dir_link(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "junction");
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
    }
}
