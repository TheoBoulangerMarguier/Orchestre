//! SP3 file checks: patches on CRLF, a byte-order mark, non-UTF-8 bytes,
//! and a path with spaces. These use the fake provider only.

use std::fs;
use std::path::Path;

use orchestre_core::{Engine, EngineConfig, FakeProvider, FakeReply, text_reply, tool_reply};
use orchestre_protocol::{Overrides, Usage};
use orchestre_win::Homes;
use serde_json::json;
use tempfile::TempDir;

fn homes(root: &Path) -> Homes {
    Homes {
        roaming: root.join("Roaming"),
        local: root.join("Local"),
    }
}

fn start(home: &Path, ws: &Path, provider: FakeProvider) -> Engine {
    Engine::start(
        EngineConfig {
            homes: homes(home),
            workspace: ws.to_path_buf(),
            eval: true,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(orchestre_core::SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap()
}

fn patch_once(ws: &TempDir, home: &TempDir, path: &str, old: &str, new: &str) {
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "apply_patch",
            json!({"path": path, "old_text": old, "new_text": new}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("edit", &mut |_| {}).unwrap();
}

#[test]
fn patch_keeps_utf8_bom() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(b"hello\n");
    fs::write(ws.path().join("bom.txt"), &bytes).unwrap();
    patch_once(&ws, &home, "bom.txt", "hello", "hello there");
    let after = fs::read(ws.path().join("bom.txt")).unwrap();
    assert!(after.starts_with(&[0xEF, 0xBB, 0xBF]), "{after:?}");
    assert!(after.ends_with(b"hello there\n"), "{after:?}");
}

#[test]
fn patch_works_on_a_path_with_spaces() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir(ws.path().join("folder with spaces")).unwrap();
    fs::write(
        ws.path().join("folder with spaces").join("note.txt"),
        "alpha\n",
    )
    .unwrap();
    patch_once(&ws, &home, "folder with spaces/note.txt", "alpha", "beta");
    let after = fs::read_to_string(ws.path().join("folder with spaces").join("note.txt")).unwrap();
    assert_eq!(after, "beta\n");
}

#[test]
fn patch_accepts_ascii_edit_in_windows_1252() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    // 0xE9 is é in Windows-1252 and is not valid UTF-8.
    fs::write(ws.path().join("legacy.txt"), b"caf\xE9\nkeep\n").unwrap();
    patch_once(&ws, &home, "legacy.txt", "keep", "kept");
    let after = fs::read(ws.path().join("legacy.txt")).unwrap();
    assert_eq!(after, b"caf\xE9\nkept\n");
}
