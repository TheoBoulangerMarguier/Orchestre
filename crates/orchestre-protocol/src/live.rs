use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LimitKind;

/// Events that are not logged and may be dropped, and replies to commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum LiveEvent {
    Welcome {
        major: u32,
        minor: u32,
        sessions: Vec<SessionInfo>,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    /// Sent after `start_session`, `resume_session` and `attach`, before any replayed event.
    SessionAttached {
        session_id: String,
        workspace: String,
        trusted: bool,
        /// The last durable `seq` at the time of attaching.
        last_seq: u64,
        running: bool,
    },
    TextDelta {
        call_id: String,
        block: u32,
        text: String,
    },
    Status {
        #[serde(flatten)]
        status: Status,
    },
    UsageSnapshot(UsageSnapshot),
    /// Sent once per limit when 80% of it is used.
    BudgetWarning {
        limit: LimitKind,
        used: f64,
        max: f64,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    /// A type this build does not know. Clients ignore it.
    #[serde(skip)]
    Unknown {
        kind: String,
        data: Value,
    },
}

impl LiveEvent {
    const KINDS: [&'static str; 8] = [
        "welcome",
        "sessions",
        "session_attached",
        "text_delta",
        "status",
        "usage_snapshot",
        "budget_warning",
        "error",
    ];

    pub(crate) fn from_value(value: Value) -> Result<Self, serde_json::Error> {
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if Self::KINDS.contains(&kind) {
            serde_json::from_value(value)
        } else {
            Ok(Self::Unknown {
                kind: kind.to_string(),
                data: value.get("data").cloned().unwrap_or(Value::Null),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Idle,
    CallingModel,
    RunningTool { name: String },
    WaitingRetry { seconds: f64 },
    WaitingApproval { request_id: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    pub usd: f64,
    /// Over all responses after the session's first; empty until there are two.
    pub cache_read_share: Option<f64>,
    pub context_tokens: u64,
    pub context_limit: u64,
    pub usd_limit: f64,
    pub model_turns: u64,
    pub model_turns_limit: u64,
    pub tool_calls: u64,
    pub tool_calls_limit: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub workspace: String,
    pub started: String,
    pub running: bool,
    pub turns: u32,
    pub usd: f64,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Busy,
    UnknownSession,
    SessionLocked,
    BadRequest,
    AlreadyDecided,
    /// The folder has no stored trust answer; repeat `start_session` with `trust`.
    TrustRequired,
    VersionMismatch,
    Config,
    Internal,
}
