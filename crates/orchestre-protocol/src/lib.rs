//! Messages between the orchestrator and its clients, and the lines of the session log.
//!
//! One frame is one JSON object on one line. Clients send [`Command`]s. The orchestrator sends
//! [`ServerMessage`]s: durable [`Envelope`]s (the session log lines, with `seq`) and
//! [`LiveEvent`]s, which are not stored and may be dropped.

mod command;
mod event;
mod live;

pub use command::{Command, Decision, GitOp, LimitKind, Overrides, Scope};
pub use event::{
    ActionKind, BudgetRaised, Compacted, ContentBlock, Envelope, Event, FileChange, GitFinished,
    GitStatus, KeptFile, Limits, ModelFailed, ModelRequest, ModelResponse, PermissionAction,
    PermissionDecision, PermissionRequest, Price, SessionResumed, SessionStarted, ToolResult,
    ToolStarted, ToolStatus, TurnEndReason, TurnEnded, TurnRejected, Usage, UserMessage,
};
pub use live::{ErrorCode, LiveEvent, SessionInfo, Status, UsageSnapshot};

/// Clients and the orchestrator refuse to talk when this differs.
pub const PROTOCOL_MAJOR: u32 = 1;
/// A newer minor only adds fields and message types, which the other side ignores.
pub const PROTOCOL_MINOR: u32 = 2;
/// Schema version of a session log line.
pub const LOG_VERSION: u32 = 1;
/// A longer line closes the connection.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Anything the orchestrator sends.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Durable(Box<Envelope>),
    Live(LiveEvent),
}

impl ServerMessage {
    /// Parses one frame. Unknown message types and fields are accepted and ignored.
    pub fn parse(line: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(line)?;
        if value.get("seq").is_some() {
            Ok(Self::Durable(Box::new(serde_json::from_value(value)?)))
        } else {
            Ok(Self::Live(LiveEvent::from_value(value)?))
        }
    }

    /// The frame without its trailing newline.
    pub fn to_line(&self) -> String {
        let result = match self {
            Self::Durable(envelope) => serde_json::to_string(envelope),
            Self::Live(event) => serde_json::to_string(event),
        };
        result.expect("protocol types always serialize")
    }
}
