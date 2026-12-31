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

#[test]
fn tool_list_bytes_stay_the_same_after_an_mcp_tool_is_used() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join("Roaming")).unwrap();
    let exe = env!("CARGO_BIN_EXE_orchestre");
    let command = exe.replace('\\', "\\\\");
    fs::write(
        home.path().join("Roaming").join("mcp.toml"),
        format!(
            "[[server]]\nname = \"fixture\"\ndescription = \"Echoes text\"\ncommand = \"{command}\"\nargs = [\"mcp-fixture\"]\n"
        ),
    )
    .unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "mcp__fixture__echo",
            serde_json::json!({"text": "hello"}),
            Usage {
                input: 8,
                output: 3,
                ..Usage::default()
            },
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
    assert!(engine.prefix.has_tool("mcp__fixture__echo"));
    assert!(
        engine
            .prefix
            .tools
            .iter()
            .any(|tool| tool["name"] == "mcp__fixture__echo" && tool["defer_loading"] == true)
    );
    let kind = engine.send_message("echo", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Waiting);
    let request = engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => Some(request.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        request.action.title.contains("fixture/echo"),
        "{}",
        request.action.title
    );
    engine
        .answer_approval(
            &request.request_id,
            Decision::Allow,
            Scope::Once,
            &mut |_| {},
        )
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert_eq!(engine.prefix.to_blob(), before);
    let echoed = engine.events().iter().any(
        |env| matches!(&env.event, Event::ToolResult(result) if result.text.contains("hello")),
    );
    assert!(echoed);
}
