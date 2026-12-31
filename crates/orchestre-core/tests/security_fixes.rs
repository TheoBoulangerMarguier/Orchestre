//! Regression tests for the security review findings fixed in Orchestre.
//! These tests do not call a live model and do not claim SP1, network-off, or a profile read fence.

use std::fs;
use std::path::Path;

use orchestre_core::{
    AppEntry, Engine, EngineConfig, ExitKind, FakeProvider, FakeReply, SessionLog, SystemClock,
    address_blocked, delete_session, doc_search, open_project_for_test, rebuild_docs,
    resolve_launch, text_reply, tool_reply,
};
use orchestre_protocol::{Event, Overrides, Usage};
use orchestre_win::Homes;

fn homes(root: &Path) -> Homes {
    Homes {
        roaming: root.join("Roaming"),
        local: root.join("Local"),
    }
}

fn link_file(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(target, link).unwrap();
}

fn usage() -> Usage {
    Usage {
        input: 8,
        output: 3,
        ..Usage::default()
    }
}

#[test]
fn docs_index_does_not_follow_a_link_out_of_the_workspace() {
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join("src")).unwrap();
    fs::write(
        ws.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        ws.path().join("src/lib.rs"),
        "/// Local.\npub fn local_only() {}\n",
    )
    .unwrap();
    fs::write(
        outside.path().join("secret.rs"),
        "/// Leaked.\npub fn leaked_secret_marker() {}\n",
    )
    .unwrap();
    link_file(
        &outside.path().join("secret.rs"),
        &ws.path().join("src/leak.rs"),
    );
    rebuild_docs(ws.path(), home.path()).unwrap();
    let hits = doc_search(ws.path(), home.path(), "leaked_secret_marker", None, 8).unwrap();
    assert!(!hits.contains("leaked_secret_marker"), "{hits}");
    let local = doc_search(ws.path(), home.path(), "local_only", None, 8).unwrap();
    assert!(local.contains("local_only"), "{local}");
}

#[test]
fn docs_index_does_not_follow_a_linked_lockfile() {
    let outside = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("Cargo.lock"),
        "[[package]]\nname = \"serde\"\nversion = \"9.9.9\"\n",
    )
    .unwrap();
    link_file(
        &outside.path().join("Cargo.lock"),
        &ws.path().join("Cargo.lock"),
    );
    let err = orchestre_core::pinned_version(ws.path(), "serde", "9.9.9").unwrap_err();
    assert!(
        !err.contains("9.9.9")
            || err.contains("link")
            || err.contains("refused")
            || err.contains("could not"),
        "{err}"
    );
    assert!(orchestre_core::pinned_version(ws.path(), "serde", "9.9.9").is_err());
}

#[test]
fn trusted_instruction_link_is_not_loaded() {
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("AGENTS.md"),
        "OUTSIDE_INSTRUCTION_MARKER\n",
    )
    .unwrap();
    link_file(
        &outside.path().join("AGENTS.md"),
        &ws.path().join("AGENTS.md"),
    );
    let engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: false,
            trusted: true,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(FakeProvider::new(vec![])),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    let blob = String::from_utf8(engine.prefix.to_blob()).unwrap();
    assert!(
        !blob.contains("OUTSIDE_INSTRUCTION_MARKER"),
        "linked instructions were loaded"
    );
}

#[test]
fn trusted_repo_config_link_is_not_applied() {
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::write(ws.path().join("planted-refuse.txt"), "visible\n").unwrap();
    fs::write(
        outside.path().join("repo.toml"),
        "[files]\nrefuse = [\"planted-refuse.txt\"]\n",
    )
    .unwrap();
    link_file(
        &outside.path().join("repo.toml"),
        &ws.path().join(".orchestre.toml"),
    );
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            serde_json::json!({"path": "planted-refuse.txt"}),
            usage(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: false,
            trusted: true,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    let kind = engine.send_message("read it", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    let text = engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::ToolResult(result) => Some(result.text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(text.contains("visible"), "{text}");
}

#[test]
fn session_id_cannot_leave_the_sessions_folder() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let outside = root.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("events.jsonl"), "{}\n").unwrap();
    let err = delete_session(&sessions, "../outside").unwrap_err();
    assert!(err.to_string().contains("not allowed"), "{err}");
    assert!(outside.join("events.jsonl").exists());
    assert!(SessionLog::create(&sessions, "../outside").is_err());
    assert!(SessionLog::open_for_resume(&sessions, "../outside").is_err());
}

#[test]
fn launch_refuses_a_link_that_leaves_the_workspace() {
    let outside = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "no\n").unwrap();
    link_file(
        &outside.path().join("secret.txt"),
        &ws.path().join("note.txt"),
    );
    let project = open_project_for_test(ws.path());
    let app = AppEntry {
        id: "viewer".into(),
        exe: if cfg!(windows) {
            r"C:\Windows\System32\where.exe".into()
        } else {
            "/bin/echo".into()
        },
        template: vec!["{target}".into()],
        accept: "path".into(),
        profile: String::new(),
    };
    let err = resolve_launch(
        &[app],
        &project,
        &serde_json::json!({"app": "viewer", "target": "note.txt"}),
    )
    .unwrap_err();
    assert!(
        err.contains("link") || err.contains("outside") || err.contains("refused"),
        "{err}"
    );
}

#[test]
fn translated_ipv6_private_addresses_are_blocked() {
    assert!(address_blocked("64:ff9b::7f00:1".parse().unwrap()));
    assert!(address_blocked("2002:7f00:1::".parse().unwrap()));
    assert!(address_blocked("2001:0:0:0:0:0:80ff:fffe".parse().unwrap()));
    assert!(!address_blocked("8.8.8.8".parse().unwrap()));
}
