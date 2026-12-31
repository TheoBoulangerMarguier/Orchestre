use std::fs;

use orchestre_core::{
    CorrelateBudget, McpMode, McpServer, build_prefix, build_prefix_mcp, cached_tables,
    catalog_text, correlate, defer_loading_supported, dispatch_tool_schemas, doc_lookup,
    mode_for_model, pinned_version, rebuild_docs, spearman, validate_arguments,
};
use serde_json::json;

#[test]
fn deferred_loading_matches_current_models_and_fallback_is_the_dispatcher() {
    assert!(defer_loading_supported("claude-sonnet-5-6"));
    assert_eq!(mode_for_model("claude-sonnet-5-6"), McpMode::Deferred);
    assert_eq!(mode_for_model("local-model"), McpMode::Dispatch);
    let tools = dispatch_tool_schemas();
    let prefix = build_prefix_mcp(None, false, false, " MCP servers: fixture — echo.", &tools);
    assert!(prefix.has_tool("mcp_dispatch"));
    assert!(prefix.has_tool("mcp_load"));
    assert!(!prefix.has_tool("mcp__fixture__echo"));
    let names: Vec<_> = prefix
        .tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
}

#[test]
fn default_prefix_keeps_doc_tools_and_omits_mcp_until_configured() {
    let prefix = build_prefix(None);
    assert!(prefix.has_tool("doc_search"));
    assert!(prefix.has_tool("doc_lookup"));
    assert!(!prefix.has_tool("mcp_dispatch"));
    assert!(!prefix.has_tool("shell"));
}

#[test]
fn dispatcher_rejects_bad_arguments() {
    let schema = json!({
        "type": "object",
        "properties": { "text": {"type": "string"} },
        "required": ["text"]
    });
    assert!(validate_arguments(&schema, &json!({"text": "hi"})).is_ok());
    assert!(validate_arguments(&schema, &json!({})).is_err());
    assert!(validate_arguments(&schema, &json!({"text": 1})).is_err());
    assert!(validate_arguments(&schema, &json!({"text": "hi", "extra": true})).is_err());
}

#[test]
fn network_server_stays_undecided() {
    let server = McpServer {
        name: "remote".into(),
        description: "needs the network".into(),
        command: std::path::PathBuf::from("/bin/false"),
        args: Vec::new(),
        network: true,
    };
    let text = catalog_text(&[server], McpMode::Deferred);
    assert!(text.contains("undecided"), "{text}");
    assert!(text.contains("not started"), "{text}");
}

#[test]
fn lookup_returns_the_changed_signature_after_rebuild() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join("src")).unwrap();
    fs::write(
        ws.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        ws.path().join("src/lib.rs"),
        "/// Adds one.\npub fn add_one(value: u32) -> u32 { value + 1 }\n",
    )
    .unwrap();
    rebuild_docs(ws.path(), home.path()).unwrap();
    let before = doc_lookup(ws.path(), home.path(), "demo::add_one").unwrap();
    assert!(
        before.contains("pub fn add_one(value: u32) -> u32"),
        "{before}"
    );
    fs::write(
        ws.path().join("src/lib.rs"),
        "/// Adds two values.\npub fn add_one(value: u32, extra: u32) -> u32 { value + extra }\n",
    )
    .unwrap();
    let after = doc_lookup(ws.path(), home.path(), "demo::add_one").unwrap();
    assert!(
        after.contains("pub fn add_one(value: u32, extra: u32) -> u32"),
        "{after}"
    );
    assert!(
        !after.contains("pub fn add_one(value: u32) -> u32"),
        "{after}"
    );
}

#[test]
fn dependency_docs_stay_pinned_to_the_lockfile() {
    let ws = tempfile::tempdir().unwrap();
    fs::write(
        ws.path().join("Cargo.lock"),
        "[[package]]\nname = \"serde\"\nversion = \"1.0.1\"\n",
    )
    .unwrap();
    assert_eq!(
        pinned_version(ws.path(), "serde", "1.0.1").unwrap(),
        "1.0.1"
    );
    assert!(pinned_version(ws.path(), "serde", "latest").is_err());
    assert!(pinned_version(ws.path(), "serde", "1.0.2").is_err());
}

#[test]
fn cached_tables_cover_context_compaction_and_search() {
    let tables = cached_tables();
    assert!(tables.contains("\"context\""));
    assert!(tables.contains("\"compaction\""));
    assert!(tables.contains("\"search\""));
    assert!(tables.contains("2026-12-30"));
}

#[test]
fn correlation_needs_enough_points_and_stays_within_budget() {
    assert!(spearman(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]).unwrap() > 0.9);
    let root = tempfile::tempdir().unwrap();
    for i in 0..4 {
        write_trace(root.path(), &format!("s{i}"), 1000 * (i as u64 + 1), true);
    }
    let small = correlate(
        root.path(),
        &CorrelateBudget {
            usd: 0.0,
            max_sessions: 200,
        },
    )
    .unwrap();
    assert!(small.correlation.is_none(), "{}", small.render());
    assert!(small.note.contains("internal curve only"), "{}", small.note);

    let capped = correlate(
        root.path(),
        &CorrelateBudget {
            usd: 0.0,
            max_sessions: 2,
        },
    )
    .unwrap();
    assert!(capped.stopped_for_budget);
    assert!(capped.correlation.is_none());
    assert_eq!(capped.spent_usd, 0.0);

    let wide = tempfile::tempdir().unwrap();
    for i in 0..30 {
        let context = 1_000 * (i as u64 + 1);
        write_trace(wide.path(), &format!("w{i}"), context, i < 20);
    }
    let report = correlate(
        wide.path(),
        &CorrelateBudget {
            usd: 0.0,
            max_sessions: 200,
        },
    )
    .unwrap();
    assert!(report.correlation.is_some(), "{}", report.render());
    assert_eq!(report.spent_usd, 0.0);
}

fn write_trace(root: &std::path::Path, id: &str, context: u64, success: bool) {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    let reason = if success { "done" } else { "budget" };
    let line = format!(
        "{{\"v\":1,\"seq\":1,\"ts\":\"t\",\"type\":\"model_response\",\"data\":{{\"usage\":{{\"input\":{context},\"cache_read\":0,\"cache_write_5m\":0,\"cache_write_1h\":0,\"output\":1}},\"usd\":0.0}}}}\n{{\"v\":1,\"seq\":2,\"ts\":\"t\",\"type\":\"turn_ended\",\"data\":{{\"reason\":\"{reason}\"}}}}\n"
    );
    fs::write(dir.join("events.jsonl"), line).unwrap();
}
