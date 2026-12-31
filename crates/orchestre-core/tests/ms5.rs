//! MS5 levers stay off. These tests do not call a model.

use std::fs;
use std::sync::atomic::AtomicBool;

use orchestre_core::{
    Config, LocalAdapter, Provider, SystemClock, build_prefix, build_request, cascade_efforts,
    handoff_text, refuse_if_on, request_bytes, run_context_sweep, should_escalate,
    structured_summary, symbol_map,
};
use orchestre_protocol::{Compacted, Envelope, Event, ToolResult, ToolStatus, UserMessage};
use tempfile::TempDir;

fn user_event(text: &str) -> Envelope {
    Envelope {
        v: 1,
        seq: 1,
        ts: "2026-12-31T00:00:00.000Z".into(),
        event: Event::UserMessage(UserMessage {
            turn: 1,
            text: text.into(),
            notes: Vec::new(),
        }),
    }
}

#[test]
fn levers_default_off() {
    let config = Config::default();
    assert!(!config.levers.any_on());
    assert!(refuse_if_on("compaction", false).is_ok());
    let err = refuse_if_on("compaction", true).unwrap_err();
    assert!(err.contains("stays off"), "{err}");
}

#[test]
fn config_cannot_turn_a_lever_on() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "version = 1\n[levers]\ncompaction = true\n").unwrap();
    let err = orchestre_core::load_user_for_test(&path).unwrap_err();
    assert!(err.contains("compaction"), "{err}");
}

#[test]
fn summary_and_handoff_are_built_from_the_log() {
    let events = vec![
        user_event("rename the file"),
        Envelope {
            v: 1,
            seq: 2,
            ts: "2026-12-31T00:00:00.000Z".into(),
            event: Event::ToolResult(ToolResult {
                tool_use_id: "t1".into(),
                status: ToolStatus::Error,
                text: "no".into(),
                full_output_blob: None,
                duration_ms: 1,
            }),
        },
    ];
    let summary = structured_summary(&events);
    assert!(summary.contains("goal: rename the file"), "{summary}");
    assert!(summary.contains("failed tool calls: t1"), "{summary}");
    assert!(handoff_text(&events).contains("Handoff"));
}

#[test]
fn symbol_map_lists_a_function_and_stays_local() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "pub fn n() -> i32 { 1 }\n").unwrap();
    let map = symbol_map(dir.path());
    assert!(map.contains("pub fn n"), "{map}");
}

#[test]
fn cascade_does_not_escalate_while_off() {
    assert_eq!(cascade_efforts(), ("low", "high"));
    assert!(!should_escalate(false, false));
    assert!(should_escalate(true, false));
}

#[test]
fn local_adapter_sends_nothing() {
    let adapter = LocalAdapter;
    let cancel = AtomicBool::new(false);
    let err = adapter
        .complete(b"{}", &cancel, &SystemClock, &mut |_, _| {})
        .unwrap_err();
    assert_eq!(err.class, "local_adapter_off");
    assert!(orchestre_core::local_failure_stops(&err.class));
}

#[test]
fn compacted_request_keeps_the_prefix_and_drops_replaced_history() {
    let events = vec![
        user_event("phrase-only-in-replaced-history"),
        Envelope {
            v: 1,
            seq: 2,
            ts: "2026-12-31T00:00:00.000Z".into(),
            event: Event::Compacted(Compacted {
                call_id: "c1".into(),
                turn: 1,
                summary: "goal: old goal".into(),
                replaced_through_seq: 1,
                kept_from_turn: 2,
            }),
        },
        Envelope {
            v: 1,
            seq: 3,
            ts: "2026-12-31T00:00:00.000Z".into(),
            event: Event::UserMessage(UserMessage {
                turn: 2,
                text: "next task".into(),
                notes: Vec::new(),
            }),
        },
    ];
    let prefix = build_prefix(None);
    let request = build_request(&prefix, &events, "claude-sonnet-5-6", "medium", 100);
    let bytes = String::from_utf8(request_bytes(&request)).unwrap();
    assert!(bytes.contains("Compacted history"), "{bytes}");
    assert!(bytes.contains("next task"), "{bytes}");
    assert!(
        !bytes.contains("phrase-only-in-replaced-history"),
        "{bytes}"
    );
    assert_eq!(request["tools"], serde_json::json!(prefix.tools));
}

#[test]
fn context_sweep_does_not_claim_a_measurement() {
    let root = tempfile::tempdir().unwrap();
    let sweep = run_context_sweep(root.path()).expect("sweep");
    assert_eq!(sweep.rows.len(), 3);
    let text = sweep.render();
    assert!(text.contains("not a measurement"), "{text}");
    assert!(text.contains("live baseline is not recorded"), "{text}");
}
