use serde::{Deserialize, Serialize, de::Error as _, ser::SerializeMap};
use serde_json::Value;

use crate::{Decision, LimitKind, Scope};

/// One line of the session log, and the form in which a client receives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub v: u32,
    pub seq: u64,
    /// UTC, RFC 3339 with milliseconds.
    pub ts: String,
    pub event: Event,
}

macro_rules! events {
    ($($variant:ident($data:ty) = $name:literal,)*) => {
        /// The body of a durable event.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Event {
            $($variant($data),)*
            /// A type this build does not know. Clients ignore it.
            Unknown { kind: String, data: Value },
        }

        impl Event {
            pub fn kind(&self) -> &str {
                match self {
                    $(Self::$variant(_) => $name,)*
                    Self::Unknown { kind, .. } => kind,
                }
            }

            fn data(&self) -> Result<Value, serde_json::Error> {
                match self {
                    $(Self::$variant(data) => serde_json::to_value(data),)*
                    Self::Unknown { data, .. } => Ok(data.clone()),
                }
            }

            fn from_parts(kind: String, data: Value) -> Result<Self, serde_json::Error> {
                Ok(match kind.as_str() {
                    $($name => Self::$variant(serde_json::from_value(data)?),)*
                    _ => Self::Unknown { kind, data },
                })
            }
        }
    };
}

events! {
    SessionStarted(SessionStarted) = "session_started",
    SessionResumed(SessionResumed) = "session_resumed",
    UserMessage(UserMessage) = "user_message",
    ModelRequest(ModelRequest) = "model_request",
    ModelResponse(ModelResponse) = "model_response",
    ModelFailed(ModelFailed) = "model_failed",
    ToolStarted(ToolStarted) = "tool_started",
    ToolResult(ToolResult) = "tool_result",
    FileChanged(FileChange) = "file_changed",
    TurnRejected(TurnRejected) = "turn_rejected",
    BudgetRaised(BudgetRaised) = "budget_raised",
    TurnEnded(TurnEnded) = "turn_ended",
    PermissionRequest(PermissionRequest) = "permission_request",
    PermissionDecision(PermissionDecision) = "permission_decision",
    Compacted(Compacted) = "compacted",
    GitStatus(GitStatus) = "git_status",
    GitFinished(GitFinished) = "git_finished",
}

impl Serialize for Envelope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let data = self.event.data().map_err(serde::ser::Error::custom)?;
        let mut map = serializer.serialize_map(Some(5))?;
        map.serialize_entry("v", &self.v)?;
        map.serialize_entry("seq", &self.seq)?;
        map.serialize_entry("ts", &self.ts)?;
        map.serialize_entry("type", self.event.kind())?;
        map.serialize_entry("data", &data)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for Envelope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            v: u32,
            seq: u64,
            ts: String,
            #[serde(rename = "type")]
            kind: String,
            #[serde(default)]
            data: Value,
        }
        let raw = Raw::deserialize(deserializer)?;
        let event = Event::from_parts(raw.kind, raw.data).map_err(D::Error::custom)?;
        Ok(Envelope {
            v: raw.v,
            seq: raw.seq,
            ts: raw.ts,
            event,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStarted {
    pub session_id: String,
    pub workspace: String,
    pub trusted: bool,
    pub eval: bool,
    pub app_version: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub max_tokens: u64,
    pub api_version: String,
    /// The price entry used for every call of this session.
    pub price: Price,
    pub limits: Limits,
    /// Hash of the blob holding the frozen system prompt and tool list.
    pub prefix_blob: String,
    /// Web tools were enabled when this session started. Old logs omit this.
    #[serde(default)]
    pub web: bool,
    /// App launch was enabled when this session started. Old logs omit this.
    #[serde(default)]
    pub launch: bool,
}

/// Dollars per million tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
    /// Rates for a prompt larger than `above_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<Box<Price>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above_tokens: Option<u64>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub session_usd: f64,
    pub model_turns: u64,
    pub tool_calls: u64,
    pub wall_minutes: u64,
    pub context_tokens: u64,
    pub tool_result_tokens: u64,
    pub read_file_bytes: u64,
    pub instruction_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionResumed {
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub turn: u32,
    pub text: String,
    /// Text the orchestrator added for the model, for example the files restored by a rejection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub call_id: String,
    pub turn: u32,
    pub attempt: u32,
    pub max_tokens: u64,
    pub body_hash: String,
    pub estimated_input_tokens: u64,
    pub reserved_usd: f64,
    /// `turn` for the agent loop, `summary` for a compaction call.
    #[serde(default = "turn_purpose")]
    pub purpose: String,
}

fn turn_purpose() -> String {
    "turn".into()
}

/// Token counts by class, as reported by the provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Input tokens that were neither read from nor written to the cache.
    pub input: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub output: u64,
    /// Part of `output`, when the provider reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

impl Usage {
    pub fn input_total(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
        /// The input exactly as streamed, so that it can be sent back byte for byte.
        input_json: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub call_id: String,
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub content: Vec<ContentBlock>,
    pub stop_reason: String,
    pub usage: Usage,
    pub usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFailed {
    pub call_id: String,
    /// `connect`, `http`, `stream`, `interrupted`, `cancelled`, `max_tokens`, `refusal`, or
    /// another discarded stop reason.
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    pub usd: f64,
    /// True when `usd` is a reservation, not a figure from reported usage.
    #[serde(default)]
    pub estimated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolStarted {
    pub tool_use_id: String,
    pub name: String,
    pub input: Value,
    pub side_effects: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    Error,
    Denied,
    NotRun,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_use_id: String,
    pub status: ToolStatus,
    /// The text sent to the model.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_output_blob: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub turn: u32,
    pub tool_use_id: String,
    /// Relative to the workspace, with `/` separators.
    pub path: String,
    /// Blob holding the bytes before the change. Empty for a new file.
    pub pre_image: Option<String>,
    pub hash_after: String,
    pub diff_blob: String,
    /// Unified diff for display, cut when large. The blob holds all of it.
    pub diff: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptFile {
    pub path: String,
    pub reason: String,
    /// Blob holding the bytes the file had before the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_copy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnRejected {
    pub turn: u32,
    pub restored: Vec<String>,
    pub left_alone: Vec<KeptFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetRaised {
    pub limit: LimitKind,
    pub old: f64,
    pub new: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Done,
    Budget,
    ContextLimit,
    OutputLimit,
    Loop,
    Refused,
    ProviderUnavailable,
    ProviderError,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnEnded {
    pub turn: u32,
    pub reason: TurnEndReason,
    /// Why, in words a user can act on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Shell,
    NetworkShell,
    Git,
    WebSearch,
    WebFetch,
    LaunchApp,
    Mcp,
}

/// Exactly what a permission request is about. Every string is already stripped of control and
/// bidirectional characters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionAction {
    pub kind: ActionKind,
    /// One line that names the action.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Consequences the prompt must show, for example that a network command can send out
    /// anything it can read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub request_id: String,
    pub turn: u32,
    pub tool_use_id: String,
    pub action: PermissionAction,
    /// Hash of `action`; the decision applies to nothing else.
    pub hash: String,
    /// Which scopes the client may offer.
    pub scopes: Vec<Scope>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionDecision {
    pub request_id: String,
    pub decision: Decision,
    pub scope: Scope,
    /// `user`, `session_grant`, `policy` or `eval`.
    pub by: String,
}

/// Summarized `git status` for the prompt. File names are omitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitStatus {
    pub summary: String,
}

/// Result of one approved orchestrator git action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitFinished {
    pub request_id: String,
    pub title: String,
    pub code: Option<i32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compacted {
    pub call_id: String,
    pub turn: u32,
    /// The structured summary that replaces earlier history in later requests.
    pub summary: String,
    /// Events up to and including this `seq` are no longer sent.
    pub replaced_through_seq: u64,
    /// The first user turn whose messages are still sent verbatim.
    pub kept_from_turn: u32,
}
