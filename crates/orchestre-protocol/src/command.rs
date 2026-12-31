use serde::{Deserialize, Serialize};

/// A client's request. A connection is attached to at most one session, and every command that
/// acts on a session acts on the attached one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Command {
    /// First frame on a pipe connection.
    Hello {
        major: u32,
        minor: u32,
        client: String,
    },
    /// Creates a session and attaches to it.
    StartSession {
        workspace: String,
        #[serde(default)]
        eval: bool,
        #[serde(default)]
        overrides: Overrides,
        /// The user's answer to "do you trust this folder?". Leave empty to use a stored answer;
        /// with no stored answer the orchestrator replies with `trust_required`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trust: Option<bool>,
    },
    ResumeSession {
        session_id: String,
    },
    /// Attaches to a session and replays its durable events after `after_seq`.
    Attach {
        session_id: String,
        #[serde(default)]
        after_seq: u64,
    },
    ListSessions,
    DeleteSession {
        session_id: String,
    },
    SendMessage {
        text: String,
    },
    /// Repeats the model call after a pause or a raised budget.
    Continue,
    Cancel,
    RejectTurn {
        turn: u32,
    },
    RaiseBudget {
        limit: LimitKind,
        value: f64,
    },
    Answer {
        request_id: String,
        decision: Decision,
        #[serde(default)]
        scope: Scope,
    },
    /// Orchestrator git. The model has no git tool. The action waits for `answer`
    /// unless a session grant already covers the same exact action.
    GitAction {
        op: GitOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
}

/// Settings a client may choose for a new session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_turns: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Turn web tools on for this session. Absent uses the user config. Default is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<bool>,
    /// Turn app launch on for this session. Absent uses the user config. Default is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    SessionUsd,
    ModelTurns,
    ToolCalls,
    WallMinutes,
    ContextTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Once,
    /// The same exact action for the rest of the session. Refused where the request does not offer it.
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitOp {
    Commit,
    Push,
    Fetch,
    Pull,
}
