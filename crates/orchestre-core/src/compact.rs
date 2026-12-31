//! Compaction and handoff. The lever stays off, so a session never calls this.
//! The helpers exist so a later measurement can turn them on without changing
//! the tool list or the system prompt.

use orchestre_protocol::{Envelope, Event};

/// Structured summary of the events a compaction would replace.
/// This is built from the log. It does not call a model.
pub fn structured_summary(events: &[Envelope]) -> String {
    let mut goal = String::new();
    let mut files = Vec::new();
    let mut failed = Vec::new();
    let mut decisions = Vec::new();
    for env in events {
        match &env.event {
            Event::UserMessage(msg) if goal.is_empty() => goal = msg.text.clone(),
            Event::FileChanged(change) => {
                if !files.iter().any(|path| path == &change.path) {
                    files.push(change.path.clone());
                }
            }
            Event::ToolResult(result)
                if !matches!(result.status, orchestre_protocol::ToolStatus::Ok) =>
            {
                failed.push(result.tool_use_id.clone());
            }
            Event::PermissionDecision(decision) => {
                decisions.push(format!("{:?}", decision.decision).to_lowercase());
            }
            _ => {}
        }
    }
    let files = if files.is_empty() {
        "(none)".into()
    } else {
        files.join(", ")
    };
    let failed = if failed.is_empty() {
        "(none)".into()
    } else {
        failed.join(", ")
    };
    let decisions = if decisions.is_empty() {
        "(none)".into()
    } else {
        decisions.join(", ")
    };
    format!(
        "goal: {goal}\ndecisions: {decisions}\nfiles touched: {files}\nfailed tool calls: {failed}\nnext step: continue the task from the files on disk"
    )
}

/// Text written for a new session. The lever stays off, so this is not written
/// during a run.
pub fn handoff_text(events: &[Envelope]) -> String {
    format!(
        "Handoff from the previous session.\n\n{}\n",
        structured_summary(events)
    )
}
