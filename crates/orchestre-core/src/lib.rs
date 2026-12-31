//! Orchestre core: one agent loop whose request is a pure function of the session log.

mod approval;
mod bench;
mod cascade;
mod classify;
mod clock;
mod command;
mod compact;
mod config;
mod decode;
mod docs;
mod eval;
mod git;
mod hash;
mod launch;
mod levers;
mod local;
mod mcp;
mod names;
mod output;
pub mod paths;
mod prices;
mod prompt;
mod provider;
mod redact;
mod session;
mod symbols;
mod tools;
mod web;

pub mod runtime;

pub use approval::{AnswerError, AskOutcome};
pub use bench::{CorrelateBudget, CorrelateReport, cached_tables, correlate, spearman};
pub use cascade::{cascade_efforts, should_escalate};
pub use classify::{CommandClass, classify_command};
pub use clock::{Clock, FakeClock, SystemClock};
pub use command::{check_command, permission_action as command_permission, run_command};
pub use compact::{handoff_text, structured_summary};
pub use config::{Config, ConfigError};
pub use docs::{
    lookup as doc_lookup, pinned_version, rebuild as rebuild_docs, search as doc_search,
};
pub use eval::{
    ContextSweep, EvalReport, SeedTask, context_budgets, eval_root, run_context_sweep,
    run_fake_eval, seed_tasks,
};
pub use git::{
    GitOutput, GitRequest, local_program_overrides as git_program_overrides, remote_url,
    summarize_porcelain,
};
pub use launch::{AppEntry, load_registry, resolve_launch, start_app};
pub use levers::{Levers, NAMES as LEVER_NAMES, refuse_if_on};
pub use local::{LocalAdapter, local_failure_stops};
pub use mcp::{
    ListedTool, McpClient, McpMode, McpServer, catalog_text, defer_loading_supported,
    dispatch_tool_schemas, list_local_tools, load_servers, mcp_fixture_stdio, mode_for_model,
    qualified_name, registry_path as mcp_registry_path, validate_arguments,
};
pub use output::{filter_command_output, store_command_output, summarize_command_output};
pub use prompt::{
    Prefix, build_prefix, build_prefix_for, build_prefix_mcp, build_request, request_bytes,
};
pub use provider::{
    AnthropicProvider, CallFailure, FakeProvider, FakeReply, Provider, StreamOk, parse_sse,
    text_reply, tool_reply,
};
pub use runtime::{
    Engine, EngineConfig, ExitKind, GitStep, HomesOverride, default_engine_homes,
    default_key_store, load_api_key,
};
pub use session::{
    LogError, SessionLog, delete_session, list_sessions, new_session_id, session_id_ok,
};
pub use symbols::symbol_map;
pub use web::{address_blocked, fetch_url, helper_request, parse_fetch_url, search_fixture};

pub fn provider_cancel() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    provider::new_cancel()
}

pub fn trusted_folders(path: &std::path::Path) -> Vec<String> {
    config::trusted_folders(path)
}

pub fn save_trusted(path: &std::path::Path, folders: &[String]) -> std::io::Result<()> {
    config::save_trusted(path, folders)
}

pub fn check_path_for_test(path: &str) -> Result<(), String> {
    paths::check_path_text(path).map_err(|e| e.message)
}

pub fn load_user_for_test(path: &std::path::Path) -> Result<Config, String> {
    config::load_user(path)
        .map_err(|e| e.to_string())
        .and_then(|c| {
            if c.model.is_empty() {
                Err("empty".into())
            } else {
                Ok(c)
            }
        })
}

pub fn runtime_project(path: &std::path::Path) -> Result<(), String> {
    paths::Project::open(path, Vec::new())
        .map(|_| ())
        .map_err(|e| e.message)
}

pub fn open_project_for_test(path: &std::path::Path) -> paths::Project {
    paths::Project::open(path, Vec::new()).expect("project")
}
