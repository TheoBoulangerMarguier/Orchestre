use std::fs;
use std::path::Path;

use orchestre_core::{
    Engine, EngineConfig, ExitKind, FakeProvider, FakeReply, SystemClock, build_prefix,
    build_prefix_for, request_bytes, text_reply, tool_reply,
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

fn start(
    home: &Path,
    ws: &Path,
    provider: FakeProvider,
    eval: bool,
    web: bool,
    launch: bool,
) -> Engine {
    Engine::start(
        EngineConfig {
            homes: homes(home),
            workspace: ws.to_path_buf(),
            eval,
            trusted: false,
            overrides: Overrides {
                web: Some(web),
                launch: Some(launch),
                ..Overrides::default()
            },
            secrets: Vec::new(),
        },
        Box::new(provider),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap()
}

#[test]
fn tools_stay_off_and_the_prefix_matches_the_old_one() {
    let off = build_prefix(None);
    let same = build_prefix_for(None, false, false);
    assert_eq!(
        request_bytes(&orchestre_core::build_request(
            &off,
            &[],
            "claude-sonnet-5-6",
            "medium",
            16000
        )),
        request_bytes(&orchestre_core::build_request(
            &same,
            &[],
            "claude-sonnet-5-6",
            "medium",
            16000
        ))
    );
    assert!(!off.has_tool("web_fetch"));
    assert!(!off.has_tool("launch_app"));
    let on = build_prefix_for(None, true, true);
    assert!(on.has_tool("web_fetch"));
    assert!(on.has_tool("web_search"));
    assert!(on.has_tool("launch_app"));
}

#[test]
fn eval_denies_fetch_and_does_not_connect() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let usage = Usage {
        input: 10,
        output: 4,
        ..Usage::default()
    };
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "web_fetch",
            json!({"url": "http://127.0.0.1/"}),
            usage.clone(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider, true, true, false);
    let kind = engine.send_message("fetch", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    let denied = engine.events().iter().any(|env| {
        matches!(&env.event, Event::ToolResult(result) if result.text.contains("not approved"))
    });
    assert!(denied);
}

#[test]
fn approval_shows_the_full_url_and_denial_is_stable() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let usage = Usage {
        input: 10,
        output: 4,
        ..Usage::default()
    };
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "web_fetch",
            json!({"url": "https://example.com/full-path"}),
            usage.clone(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider, false, true, false);
    let kind = engine.send_message("fetch", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Waiting);
    let request = engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => Some(request.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        request.action.url.as_deref(),
        Some("https://example.com/full-path")
    );
    assert!(
        request
            .action
            .title
            .contains("https://example.com/full-path")
    );
    assert_eq!(request.scopes, vec![Scope::Once]);
    engine
        .answer_approval(
            &request.request_id,
            Decision::Deny,
            Scope::Once,
            &mut |_| {},
        )
        .unwrap();
    let kind = engine.continue_turn(&mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    let text = engine
        .events()
        .iter()
        .rev()
        .find_map(|env| match &env.event {
            Event::ToolResult(result) => Some(result.text.clone()),
            _ => None,
        });
    assert!(text.unwrap().contains("not approved"));
}

#[test]
fn unlisted_app_and_model_flag_fail_before_launch() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::create_dir_all(home.path().join("Roaming")).unwrap();
    let exe = if cfg!(windows) {
        r"C:\Windows\System32\where.exe"
    } else {
        "/bin/echo"
    };
    fs::write(
        home.path().join("Roaming/apps.toml"),
        format!(
            "[[app]]\nid = \"viewer\"\nexe = '{}'\ntemplate = [\"{{target}}\"]\naccept = \"path\"\n",
            exe
        ),
    )
    .unwrap();
    let usage = Usage {
        input: 10,
        output: 4,
        ..Usage::default()
    };
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "launch_app",
            json!({"app": "missing", "target": "note.txt"}),
            usage.clone(),
        )),
        FakeReply::Ok(tool_reply(
            "t2",
            "launch_app",
            json!({"app": "viewer", "target": "note.txt", "args": ["--python"]}),
            usage.clone(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider, false, false, true);
    let kind = engine.send_message("launch", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Done);
    let texts: Vec<String> = engine
        .events()
        .iter()
        .filter_map(|env| match &env.event {
            Event::ToolResult(result) => Some(result.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text.contains("not in the registry")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.contains("only the app id")),
        "{texts:?}"
    );
}

#[test]
fn search_approval_shows_the_query_and_fixture_runs_after_allow() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let usage = Usage {
        input: 10,
        output: 4,
        ..Usage::default()
    };
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "web_search",
            json!({"query": "orchestre fixture"}),
            usage,
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider, false, true, false);
    assert_eq!(
        engine.send_message("search", &mut |_| {}).unwrap(),
        ExitKind::Waiting
    );
    let request_id = engine
        .events()
        .iter()
        .find_map(|env| match &env.event {
            Event::PermissionRequest(request) => {
                assert!(request.action.title.contains("orchestre fixture"));
                Some(request.request_id.clone())
            }
            _ => None,
        })
        .unwrap();
    engine
        .answer_approval(&request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    assert_eq!(engine.continue_turn(&mut |_| {}).unwrap(), ExitKind::Done);
    let found = engine.events().iter().any(|env| {
        matches!(&env.event, Event::ToolResult(result) if result.text.contains("orchestre-fixture"))
    });
    assert!(found);
}
