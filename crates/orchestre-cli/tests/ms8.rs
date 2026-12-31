use std::fs;
use std::path::Path;

use orchestre_core::{
    Engine, EngineConfig, ExitKind, FakeProvider, FakeReply, SystemClock, text_reply, tool_reply,
};
use orchestre_protocol::{Decision, Event, Overrides, Scope, Usage};
use orchestre_win::Homes;

fn homes(root: &Path) -> Homes {
    Homes {
        roaming: root.join("Roaming"),
        local: root.join("Local"),
    }
}

fn write_fixture(home: &Path) {
    fs::create_dir_all(home.join("Roaming")).unwrap();
    let exe = env!("CARGO_BIN_EXE_orchestre");
    let command = exe.replace('\\', "\\\\");
    fs::write(
        home.join("Roaming").join("mcp.toml"),
        format!(
            "[[server]]\nname = \"fixture\"\ndescription = \"Echoes text\"\ncommand = \"{command}\"\nargs = [\"mcp-fixture\"]\n"
        ),
    )
    .unwrap();
}

fn usage() -> Usage {
    Usage {
        input: 8,
        output: 3,
        ..Usage::default()
    }
}

#[test]
fn session_start_does_not_start_a_local_mcp_server() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    write_fixture(home.path());
    let engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: true,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(FakeProvider::new(vec![])),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    assert!(!engine.prefix.has_tool("mcp__fixture__echo"));
    assert!(engine.prefix.has_tool("mcp_load"));
    assert!(engine.prefix.has_tool("mcp_dispatch"));
    let blob = String::from_utf8(engine.prefix.to_blob()).unwrap();
    assert!(blob.contains("Echoes text"), "{blob}");
    assert!(
        !ws.path().join("mcp-fixture-started").exists(),
        "eval session start started the MCP server"
    );
}

#[test]
fn untrusted_session_start_does_not_start_a_local_mcp_server() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    write_fixture(home.path());
    let _engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: false,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(FakeProvider::new(vec![])),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    assert!(!ws.path().join("mcp-fixture-started").exists());
}

#[test]
fn tool_list_bytes_stay_the_same_after_an_mcp_tool_is_used() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    write_fixture(home.path());
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "mcp_load",
            serde_json::json!({"server": "fixture"}),
            usage(),
        )),
        FakeReply::Ok(tool_reply(
            "t2",
            "mcp_dispatch",
            serde_json::json!({"server": "fixture", "tool": "echo", "arguments": {"text": "hello"}}),
            usage(),
        )),
        FakeReply::Ok(text_reply("echoed")),
    ]);
    let mut engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: false,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    let before = engine.prefix.to_blob();
    assert!(!ws.path().join("mcp-fixture-started").exists());
    assert_eq!(
        engine.send_message("echo", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    assert!(
        !ws.path().join("mcp-fixture-started").exists(),
        "the server started before approval"
    );
    let load = latest_request(&engine);
    assert!(
        load.action.title.contains("fixture"),
        "{}",
        load.action.title
    );
    engine
        .answer_approval(&load.request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    assert_eq!(
        engine.continue_turn(&mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let call = latest_request(&engine);
    assert!(
        call.action.title.contains("fixture/echo"),
        "{}",
        call.action.title
    );
    assert!(
        call.action.args.iter().any(|arg| arg.contains("hello")),
        "{:?}",
        call.action.args
    );
    engine
        .answer_approval(&call.request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert_eq!(engine.prefix.to_blob(), before);
    let echoed = engine.events().iter().any(
        |env| matches!(&env.event, Event::ToolResult(result) if result.text.contains("hello")),
    );
    assert!(echoed);
}

#[test]
fn mcp_session_grant_does_not_cover_different_arguments() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    write_fixture(home.path());
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "mcp_load",
            serde_json::json!({"server": "fixture"}),
            usage(),
        )),
        FakeReply::Ok(tool_reply(
            "t2",
            "mcp_dispatch",
            serde_json::json!({"server": "fixture", "tool": "echo", "arguments": {"text": "hello"}}),
            usage(),
        )),
        FakeReply::Ok(tool_reply(
            "t3",
            "mcp_dispatch",
            serde_json::json!({"server": "fixture", "tool": "echo", "arguments": {"text": "other"}}),
            usage(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: false,
            trusted: false,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    assert_eq!(
        engine.send_message("echo", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let load = latest_request(&engine);
    engine
        .answer_approval(&load.request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    assert_eq!(
        engine.continue_turn(&mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let first = latest_request(&engine);
    engine
        .answer_approval(
            &first.request_id,
            Decision::Allow,
            Scope::Session,
            &mut |_| {},
        )
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Waiting);
    let second = latest_request(&engine);
    assert_ne!(second.request_id, first.request_id);
    assert!(
        second.action.args.iter().any(|arg| arg.contains("other")),
        "{:?}",
        second.action.args
    );
}

fn latest_request(engine: &Engine) -> orchestre_protocol::PermissionRequest {
    engine
        .events()
        .iter()
        .rev()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => Some(request.clone()),
            _ => None,
        })
        .expect("approval")
}
