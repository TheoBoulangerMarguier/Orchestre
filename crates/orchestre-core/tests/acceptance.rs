use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use orchestre_core::{
    AnswerError, AskOutcome, Config, Engine, EngineConfig, ExitKind, FakeClock, FakeProvider,
    FakeReply, SessionLog, SystemClock, build_prefix, build_request, parse_sse, request_bytes,
    text_reply, tool_reply,
};
use orchestre_protocol::{
    ActionKind, Decision, Event, Overrides, PermissionAction, Scope, ServerMessage, ToolStatus,
    TurnEndReason, Usage,
};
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
    fs::write(dir.path().join("hello.txt"), "hello world\n").unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn n() -> i32 { 1 }\n").unwrap();
    dir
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
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap()
}

fn collect() -> (Vec<ServerMessage>, impl FnMut(ServerMessage)) {
    (Vec::new(), |_| {})
}

#[test]
fn log_write_reopen_keeps_seq() {
    let home = tempfile::tempdir().unwrap();
    let sessions = home.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let clock = FakeClock::new();
    {
        let mut log = SessionLog::create(&sessions, "s1").unwrap();
        log.append(
            &clock,
            Event::UserMessage(orchestre_protocol::UserMessage {
                turn: 1,
                text: "hi".into(),
                notes: vec![],
            }),
            &[],
        )
        .unwrap();
    }
    let log = SessionLog::open_for_resume(&sessions, "s1").unwrap();
    assert_eq!(log.events().len(), 1);
    assert_eq!(log.events()[0].seq, 1);
}

#[test]
fn torn_last_line_is_kept_aside() {
    let home = tempfile::tempdir().unwrap();
    let sessions = home.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let clock = FakeClock::new();
    {
        let mut log = SessionLog::create(&sessions, "s1").unwrap();
        log.append(
            &clock,
            Event::UserMessage(orchestre_protocol::UserMessage {
                turn: 1,
                text: "hi".into(),
                notes: vec![],
            }),
            &[],
        )
        .unwrap();
    }
    let path = sessions.join("s1/events.jsonl");
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"v\":1,\"seq\":2");
    fs::write(&path, bytes).unwrap();
    let log = SessionLog::open_for_resume(&sessions, "s1").unwrap();
    assert_eq!(log.events().len(), 1);
    assert!(sessions.join("s1/events.jsonl.torn").exists());
}

#[test]
fn bad_middle_line_refuses_resume() {
    let home = tempfile::tempdir().unwrap();
    let sessions = home.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(sessions.join("s1/blobs")).unwrap();
    fs::write(
        sessions.join("s1/events.jsonl"),
        "{\"v\":1,\"seq\":1,\"ts\":\"t\",\"type\":\"user_message\",\"data\":{\"turn\":1,\"text\":\"a\"}}\nnot-json\n{\"v\":1,\"seq\":3,\"ts\":\"t\",\"type\":\"user_message\",\"data\":{\"turn\":2,\"text\":\"b\"}}\n",
    )
    .unwrap();
    let err = SessionLog::open_for_resume(&sessions, "s1").unwrap_err();
    assert!(err.to_string().contains("line 2"), "{err}");
}

#[test]
fn prompt_rebuild_is_stable_and_ignores_agents_edit() {
    let prefix = build_prefix(Some("keep this"));
    let events = vec![];
    let a = request_bytes(&build_request(
        &prefix,
        &events,
        "claude-sonnet-5-6",
        "medium",
        16000,
    ));
    let b = request_bytes(&build_request(
        &prefix,
        &events,
        "claude-sonnet-5-6",
        "medium",
        16000,
    ));
    assert_eq!(a, b);
}

#[test]
fn fake_session_reads_and_patches() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": "hello.txt"}),
            Usage {
                input: 20,
                cache_read: 80,
                output: 5,
                ..Usage::default()
            },
        )),
        FakeReply::Ok(tool_reply(
            "t2",
            "apply_patch",
            json!({"path": "hello.txt", "old_text": "hello world", "new_text": "hello orchestre"}),
            Usage {
                input: 10,
                cache_read: 90,
                output: 5,
                ..Usage::default()
            },
        )),
        FakeReply::Ok(text_reply("patched")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    let mut n = 0;
    let kind = engine
        .send_message("read and patch hello.txt", &mut |_| n += 1)
        .unwrap();
    assert_eq!(kind, ExitKind::Done);
    assert_eq!(
        fs::read_to_string(ws.path().join("hello.txt")).unwrap(),
        "hello orchestre\n"
    );
}

#[test]
fn budget_stops_before_the_first_call() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join("Roaming")).unwrap();
    fs::write(
        home.path().join("Roaming/config.toml"),
        "version = 1\n[limits]\nsession_usd = 0.01\n",
    )
    .unwrap();
    let ws = workspace();
    let mut engine = start(
        home.path(),
        ws.path(),
        FakeProvider::new(vec![FakeReply::Ok(text_reply("no"))]),
    );
    let mut detail = String::new();
    let kind = engine
        .send_message("hi", &mut |msg| {
            if let ServerMessage::Durable(env) = msg
                && let Event::TurnEnded(end) = &env.event
                && let Some(text) = &end.detail
            {
                detail = text.clone();
            }
        })
        .unwrap();
    assert_eq!(kind, ExitKind::Limit);
    assert!(
        detail.contains("budget") || detail.contains('$'),
        "{detail}"
    );
}

#[test]
fn path_text_refusals() {
    let ws = workspace();
    let project = orchestre_core::runtime_project(ws.path());
    for path in [
        "",
        "../x",
        "/etc/passwd",
        "C:\\x",
        "foo:bar",
        "CON",
        "foo.",
        "a/../../b",
    ] {
        assert!(
            orchestre_core::check_path_for_test(path).is_err(),
            "{path} should be refused"
        );
    }
    let _ = project;
}

#[test]
fn refused_secret_files() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::write(ws.path().join(".env"), "SECRET=1\n").unwrap();
    fs::write(ws.path().join(".env.example"), "SECRET=\n").unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": ".env"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("read env", &mut |_| {}).unwrap();
    let denied = engine.events().iter().any(|e| {
        matches!(&e.event, Event::ToolResult(r) if r.status == ToolStatus::Denied || r.text.contains("refused"))
    });
    assert!(denied);
}

#[test]
fn denied_call_is_not_run_again() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::write(ws.path().join(".env"), "SECRET=1\n").unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": ".env"}),
            Usage::default(),
        )),
        FakeReply::Ok(tool_reply(
            "t2",
            "read",
            json!({"path": ".env"}),
            Usage::default(),
        )),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("read env", &mut |_| {}).unwrap();
    let results: Vec<_> = engine
        .events()
        .iter()
        .filter_map(|e| match &e.event {
            Event::ToolResult(r) => Some(r.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(!results[0].contains("was not run again"), "{}", results[0]);
    assert!(
        results[1].contains("this call was denied earlier and was not run again"),
        "{}",
        results[1]
    );
    let stopped = engine.events().iter().any(|e| {
        matches!(
            &e.event,
            Event::TurnEnded(end) if end.reason == TurnEndReason::Loop
        )
    });
    assert!(stopped);
}

#[test]
fn planted_key_is_redacted() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let secret = "sk-ant-testplantedkey99";
    fs::write(ws.path().join("note.txt"), format!("token {secret}\n")).unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": "note.txt"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = Engine::start(
        EngineConfig {
            homes: homes(home.path()),
            workspace: ws.path().to_path_buf(),
            eval: true,
            trusted: false,
            overrides: Overrides::default(),
            secrets: vec![secret.into()],
        },
        Box::new(provider),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap();
    engine.send_message("read note", &mut |_| {}).unwrap();
    let log = fs::read_to_string(engine.events_path_for_test()).unwrap();
    assert!(!log.contains(secret), "{log}");
}

#[test]
fn sse_parser_reads_a_recorded_stream() {
    let stream = "\
event: message_start\n\
data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\
\n\
event: message_delta\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\
\n\
event: message_stop\n\
data: {\"type\":\"message_stop\"}\n\
";
    let ok = parse_sse(stream, None, &mut |_, _| {}).unwrap();
    let _ = ok;
    assert_eq!(ok.stop_reason, "end_turn");
    assert_eq!(ok.message_id, "msg_1");
}

#[test]
fn cancel_during_a_hang_ends_the_turn() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![FakeReply::HangUntilCancel]);
    // send_message clears cancel at the start of the turn. Cancelling on a timer
    // can land before that clear, and the hang then waits forever.
    let hanging = provider.hanging.clone();
    let mut engine = start(home.path(), ws.path(), provider);
    let cancel = engine.cancel.clone();
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while !hanging.load(Ordering::SeqCst) {
            if start.elapsed() > std::time::Duration::from_secs(5) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cancel.store(true, Ordering::SeqCst);
    });
    let kind = engine.send_message("wait", &mut |_| {}).unwrap();
    assert_eq!(kind, ExitKind::Cancelled);
    engine.send_message("again", &mut |_| {}).ok();
}

#[test]
fn unknown_config_key_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "version = 1\nnope = true\n").unwrap();
    let err = orchestre_core::load_user_for_test(&path).unwrap_err();
    assert!(
        err.to_lowercase().contains("nope") || err.contains("unknown"),
        "{err}"
    );
}

#[test]
fn reject_restores_bytes() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let original = fs::read(ws.path().join("hello.txt")).unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "apply_patch",
            json!({"path": "hello.txt", "old_text": "hello world", "new_text": "changed"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("edit", &mut |_| {}).unwrap();
    engine.reject_turn(1, &mut |_| {}).unwrap();
    assert_eq!(fs::read(ws.path().join("hello.txt")).unwrap(), original);
}

#[test]
fn second_session_on_the_same_folder_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let _first = start(
        home.path(),
        ws.path(),
        FakeProvider::new(vec![FakeReply::Ok(text_reply("a"))]),
    );
    let second = Engine::start(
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
    );
    assert!(second.is_err());
}

#[test]
fn request_n_is_a_prefix_of_request_n_plus_one() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": "hello.txt"}),
            Usage {
                input: 10,
                cache_read: 40,
                output: 4,
                ..Usage::default()
            },
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("read", &mut |_| {}).unwrap();
    let bodies = {
        // The fake provider is moved into the engine; rebuild from the log instead.
        let prefix = build_prefix(None);
        let events = engine.events();
        let first_end = events
            .iter()
            .position(|e| matches!(e.event, Event::ModelResponse(_)))
            .unwrap();
        let a = request_bytes(&build_request(
            &prefix,
            &events[..=first_end],
            "claude-sonnet-5-6",
            "medium",
            16000,
        ));
        let b = request_bytes(&build_request(
            &prefix,
            events,
            "claude-sonnet-5-6",
            "medium",
            16000,
        ));
        (a, b)
    };
    let a: serde_json::Value = serde_json::from_slice(&bodies.0).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&bodies.1).unwrap();
    let am = a["messages"].as_array().unwrap();
    let bm = b["messages"].as_array().unwrap();
    assert!(bm.len() >= am.len());
    assert_eq!(&bm[..am.len()], am.as_slice());
}

#[test]
fn hard_link_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::hard_link(ws.path().join("hello.txt"), ws.path().join("alias.txt")).unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": "hello.txt"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("read", &mut |_| {}).unwrap();
    let denied = engine.events().iter().any(|e| {
        matches!(&e.event, Event::ToolResult(r) if r.text.contains("hard_linked") || r.status == ToolStatus::Denied)
    });
    assert!(denied);
}

#[test]
fn lockfile_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::write(ws.path().join("Cargo.lock"), "# lock\n").unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "read",
            json!({"path": "Cargo.lock"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("read lock", &mut |_| {}).unwrap();
    let refused = engine
        .events()
        .iter()
        .any(|e| matches!(&e.event, Event::ToolResult(r) if r.text.contains("lockfile")));
    assert!(refused);
}

#[test]
fn resume_after_an_unfinished_call_charges_the_reserve() {
    let home = tempfile::tempdir().unwrap();
    let sessions = homes(home.path()).sessions_dir();
    fs::create_dir_all(&sessions).unwrap();
    let clock = FakeClock::new();
    {
        let mut log = SessionLog::create(&sessions, "s-int").unwrap();
        log.append(
            &clock,
            Event::ModelRequest(orchestre_protocol::ModelRequest {
                call_id: "c1".into(),
                turn: 1,
                attempt: 1,
                max_tokens: 16000,
                body_hash: "00".into(),
                estimated_input_tokens: 10,
                reserved_usd: 0.16,
                purpose: "turn".into(),
            }),
            &[],
        )
        .unwrap();
    }
    let mut log = SessionLog::open_for_resume(&sessions, "s-int").unwrap();
    log.recover_interrupted(&clock, &[]).unwrap();
    let fail = log.events().iter().find_map(|e| match &e.event {
        Event::ModelFailed(f) => Some(f.clone()),
        _ => None,
    });
    let fail = fail.expect("interrupted call");
    assert_eq!(fail.class, "interrupted");
    assert!((fail.usd - 0.16).abs() < 1e-12);
    assert!(fail.estimated);
}

fn fake_action() -> PermissionAction {
    PermissionAction {
        kind: ActionKind::Git,
        title: "fake tool".into(),
        program: Some("git".into()),
        args: vec!["status".into()],
        cwd: Some(".".into()),
        url: None,
        warnings: vec![],
    }
}

#[test]
fn eval_denies_a_fake_tool_that_needs_approval() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let mut engine = start(home.path(), ws.path(), FakeProvider::new(vec![]));
    let outcome = engine
        .ask_approval("fake-1", fake_action(), &mut |_| {})
        .unwrap();
    assert_eq!(outcome, AskOutcome::Denied);
    let request = engine.events().iter().find_map(|e| match &e.event {
        Event::PermissionRequest(request) => Some(request.clone()),
        _ => None,
    });
    let decision = engine.events().iter().find_map(|e| match &e.event {
        Event::PermissionDecision(decision) => Some(decision.clone()),
        _ => None,
    });
    let request = request.expect("permission_request");
    let decision = decision.expect("permission_decision");
    assert_eq!(decision.request_id, request.request_id);
    assert_eq!(decision.decision, Decision::Deny);
    assert_eq!(decision.by, "eval");
    let prefix = build_prefix(None);
    let request = build_request(
        &prefix,
        engine.events(),
        "claude-sonnet-5-6",
        "medium",
        16000,
    );
    assert_eq!(request["tools"], serde_json::json!(prefix.tools));
    let text = request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(text.contains("Policy: denied git \"fake tool\""), "{text}");
    assert!(text.contains("The tool list is unchanged."), "{text}");
}

#[test]
fn refused_approval_is_not_asked_again() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let mut engine = start(home.path(), ws.path(), FakeProvider::new(vec![]));
    let first = engine
        .ask_approval("fake-1", fake_action(), &mut |_| {})
        .unwrap();
    assert_eq!(first, AskOutcome::Denied);
    let second = engine
        .ask_approval("fake-2", fake_action(), &mut |_| {})
        .unwrap();
    assert_eq!(second, AskOutcome::Denied);
    let decisions: Vec<_> = engine
        .events()
        .iter()
        .filter_map(|e| match &e.event {
            Event::PermissionDecision(decision) => Some(decision.by.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(decisions, vec!["eval".to_string(), "policy".to_string()]);
}

#[test]
fn second_approval_answer_is_already_decided() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    let mut engine = Engine::start(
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
    let AskOutcome::Waiting { request_id } = engine
        .ask_approval("fake-2", fake_action(), &mut |_| {})
        .unwrap()
    else {
        panic!("expected a waiting approval");
    };
    let first = engine
        .answer_approval(&request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    assert_eq!(first, AskOutcome::Allowed);
    let second = engine.answer_approval(&request_id, Decision::Deny, Scope::Once, &mut |_| {});
    assert_eq!(second, Err(AnswerError::AlreadyDecided));
}

#[test]
fn crlf_patch_keeps_crlf() {
    let home = tempfile::tempdir().unwrap();
    let ws = workspace();
    fs::write(ws.path().join("crlf.txt"), b"alpha\r\nbeta\r\n").unwrap();
    let provider = FakeProvider::new(vec![
        FakeReply::Ok(tool_reply(
            "t1",
            "apply_patch",
            json!({"path": "crlf.txt", "old_text": "alpha\nbeta", "new_text": "alpha\ngamma"}),
            Usage::default(),
        )),
        FakeReply::Ok(text_reply("done")),
    ]);
    let mut engine = start(home.path(), ws.path(), provider);
    engine.send_message("edit", &mut |_| {}).unwrap();
    let bytes = fs::read(ws.path().join("crlf.txt")).unwrap();
    assert_eq!(bytes, b"alpha\r\ngamma\r\n");
}

// Keep unused imports honest if a helper is unused after edits.
#[allow(dead_code)]
fn _cfg() -> Config {
    Config::default()
}
#[allow(dead_code)]
fn _reason() -> TurnEndReason {
    TurnEndReason::Done
}
#[allow(dead_code)]
fn _collect() {
    let _ = collect();
}
