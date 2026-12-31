use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orchestre_protocol::{ContentBlock, Usage};
use serde_json::Value;

use crate::clock::Clock;

pub const API_VERSION: &str = "2026-10-21";
pub const API_HOST: &str = "https://api.anthropic.com";

#[derive(Debug, Clone)]
pub struct StreamOk {
    pub message_id: String,
    pub request_id: Option<String>,
    pub content: Vec<ContentBlock>,
    pub stop_reason: String,
    pub usage: Usage,
}

#[derive(Debug, Clone)]
pub struct CallFailure {
    pub class: String,
    pub http_status: Option<u16>,
    pub error_type: Option<String>,
    pub message: Option<String>,
    pub request_id: Option<String>,
    pub retry_after_seconds: Option<u64>,
    pub should_retry: Option<bool>,
    pub usage: Option<Usage>,
    pub estimated: bool,
}

pub trait Provider: Send + Sync {
    fn complete(
        &self,
        body: &[u8],
        cancel: &AtomicBool,
        clock: &dyn Clock,
        on_delta: &mut dyn FnMut(u32, &str),
    ) -> Result<StreamOk, Box<CallFailure>>;
}

/// Scripted provider for tests. Never talks to the network.
pub struct FakeProvider {
    pub replies: Mutex<Vec<FakeReply>>,
    pub bodies: Mutex<Vec<Vec<u8>>>,
    /// Set when a `HangUntilCancel` reply is waiting, so a test can cancel after the hang starts.
    pub hanging: Arc<AtomicBool>,
}

#[derive(Clone)]
pub enum FakeReply {
    Ok(StreamOk),
    Fail(CallFailure),
    HangUntilCancel,
}

impl FakeProvider {
    pub fn new(replies: Vec<FakeReply>) -> Self {
        Self {
            replies: Mutex::new(replies),
            bodies: Mutex::new(Vec::new()),
            hanging: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Provider for FakeProvider {
    fn complete(
        &self,
        body: &[u8],
        cancel: &AtomicBool,
        clock: &dyn Clock,
        on_delta: &mut dyn FnMut(u32, &str),
    ) -> Result<StreamOk, Box<CallFailure>> {
        self.bodies.lock().unwrap().push(body.to_vec());
        let reply = {
            let mut replies = self.replies.lock().unwrap();
            if replies.is_empty() {
                FakeReply::Ok(text_reply("done"))
            } else {
                replies.remove(0)
            }
        };
        match reply {
            FakeReply::Ok(ok) => {
                if let Some(ContentBlock::Text { text }) = ok.content.first() {
                    on_delta(0, text);
                }
                Ok(ok)
            }
            FakeReply::Fail(fail) => Err(Box::new(fail)),
            FakeReply::HangUntilCancel => {
                self.hanging.store(true, Ordering::SeqCst);
                // A missed cancel must fail the test. Waiting forever holds the whole CI job.
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                while !cancel.load(Ordering::SeqCst) {
                    if std::time::Instant::now() >= deadline {
                        self.hanging.store(false, Ordering::SeqCst);
                        return Err(Box::new(CallFailure {
                            class: "fake_hang_timeout".into(),
                            http_status: None,
                            error_type: None,
                            message: Some("hang was not cancelled".into()),
                            request_id: None,
                            retry_after_seconds: None,
                            should_retry: Some(false),
                            usage: None,
                            estimated: false,
                        }));
                    }
                    clock.sleep(Duration::from_millis(10));
                    if clock.unix_millis() == 0 {
                        break;
                    }
                    // System clock: wait a little so cancel can arrive.
                    std::thread::sleep(Duration::from_millis(5));
                }
                self.hanging.store(false, Ordering::SeqCst);
                Err(Box::new(CallFailure {
                    class: "cancelled".into(),
                    http_status: None,
                    error_type: None,
                    message: Some("cancelled".into()),
                    request_id: None,
                    retry_after_seconds: None,
                    should_retry: Some(false),
                    usage: None,
                    estimated: false,
                }))
            }
        }
    }
}

pub fn text_reply(text: &str) -> StreamOk {
    StreamOk {
        message_id: "msg_test".into(),
        request_id: Some("req_test".into()),
        content: vec![ContentBlock::Text { text: text.into() }],
        stop_reason: "end_turn".into(),
        usage: Usage {
            input: 100,
            cache_read: 0,
            output: 10,
            ..Usage::default()
        },
    }
}

pub fn tool_reply(id: &str, name: &str, input: Value, usage: Usage) -> StreamOk {
    StreamOk {
        message_id: "msg_tool".into(),
        request_id: Some("req_tool".into()),
        content: vec![ContentBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            input_json: serde_json::to_string(&input).unwrap(),
        }],
        stop_reason: "tool_use".into(),
        usage,
    }
}

pub struct AnthropicProvider {
    api_key: String,
    /// Tests may point this at a local server. Config can never change the host.
    base: String,
}

impl AnthropicProvider {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            base: API_HOST.into(),
        }
    }

    pub fn with_base(api_key: String, base: String) -> Self {
        Self { api_key, base }
    }
}

impl Provider for AnthropicProvider {
    fn complete(
        &self,
        body: &[u8],
        cancel: &AtomicBool,
        _clock: &dyn Clock,
        on_delta: &mut dyn FnMut(u32, &str),
    ) -> Result<StreamOk, Box<CallFailure>> {
        if cancel.load(Ordering::SeqCst) {
            return Err(Box::new(cancelled()));
        }
        let url = format!("{}/v1/messages", self.base.trim_end_matches('/'));
        let response = ureq::post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .send(body);
        match response {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let request_id = resp
                    .headers()
                    .get("request-id")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse().ok());
                let should_retry = resp
                    .headers()
                    .get("x-should-retry")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.eq_ignore_ascii_case("true"));
                let Ok(text) = resp.body_mut().read_to_string() else {
                    return Err(Box::new(CallFailure {
                        class: "stream".into(),
                        http_status: Some(status),
                        error_type: None,
                        message: Some("the response could not be read".into()),
                        request_id,
                        retry_after_seconds: retry_after,
                        should_retry,
                        usage: None,
                        estimated: true,
                    }));
                };
                if status != 200 {
                    return Err(Box::new(http_failure(
                        status,
                        &text,
                        request_id,
                        retry_after,
                        should_retry,
                    )));
                }
                parse_sse(&text, request_id, on_delta)
            }
            Err(err) => Err(Box::new(CallFailure {
                class: "connect".into(),
                http_status: None,
                error_type: None,
                message: Some(err.to_string()),
                request_id: None,
                retry_after_seconds: None,
                should_retry: Some(true),
                usage: None,
                estimated: false,
            })),
        }
    }
}

fn cancelled() -> CallFailure {
    CallFailure {
        class: "cancelled".into(),
        http_status: None,
        error_type: None,
        message: Some("cancelled".into()),
        request_id: None,
        retry_after_seconds: None,
        should_retry: Some(false),
        usage: None,
        estimated: false,
    }
}

fn http_failure(
    status: u16,
    body: &str,
    request_id: Option<String>,
    retry_after: Option<u64>,
    should_retry: Option<bool>,
) -> CallFailure {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let error_type = value["error"]["type"].as_str().map(str::to_string);
    let message = value["error"]["message"].as_str().map(str::to_string);
    let spend =
        value["error"]["details"]["error_code"].as_str() == Some("enforced_spend_limit_reached");
    CallFailure {
        class: "http".into(),
        http_status: Some(status),
        error_type,
        message,
        request_id,
        retry_after_seconds: retry_after,
        should_retry: if spend { Some(false) } else { should_retry },
        usage: None,
        estimated: false,
    }
}

pub fn parse_sse(
    text: &str,
    request_id: Option<String>,
    on_delta: &mut dyn FnMut(u32, &str),
) -> Result<StreamOk, Box<CallFailure>> {
    let mut message_id = String::new();
    let mut blocks: Vec<PartialBlock> = Vec::new();
    let mut stop_reason = String::new();
    let mut usage = Usage::default();
    let mut saw_stop = false;
    let mut saw_start = false;

    for raw in text.split('\n') {
        let line = raw.trim_end_matches('\r');
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        if data == "[DONE]" {
            continue;
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => continue,
        };
        match value["type"].as_str().unwrap_or("") {
            "message_start" => {
                saw_start = true;
                message_id = value["message"]["id"].as_str().unwrap_or("").to_string();
                usage = read_usage(&value["message"]["usage"]);
            }
            "content_block_start" => {
                let idx = value["index"].as_u64().unwrap_or(blocks.len() as u64) as usize;
                while blocks.len() <= idx {
                    blocks.push(PartialBlock::default());
                }
                blocks[idx] = PartialBlock::from_start(&value["content_block"]);
            }
            "content_block_delta" => {
                let idx = value["index"].as_u64().unwrap_or(0) as usize;
                if idx >= blocks.len() {
                    blocks.resize(idx + 1, PartialBlock::default());
                }
                blocks[idx].apply_delta(&value["delta"], idx as u32, on_delta);
            }
            "message_delta" => {
                if let Some(reason) = value["delta"]["stop_reason"].as_str() {
                    stop_reason = reason.to_string();
                }
                if value["usage"].is_object() {
                    let more = read_usage(&value["usage"]);
                    if more.output > 0 {
                        usage.output = more.output;
                    }
                    if more.reasoning.is_some() {
                        usage.reasoning = more.reasoning;
                    }
                }
            }
            "message_stop" => saw_stop = true,
            "error" => {
                return Err(Box::new(CallFailure {
                    class: "stream".into(),
                    http_status: Some(200),
                    error_type: value["error"]["type"].as_str().map(str::to_string),
                    message: value["error"]["message"].as_str().map(str::to_string),
                    request_id,
                    retry_after_seconds: None,
                    should_retry: Some(true),
                    usage: if saw_start { Some(usage) } else { None },
                    estimated: saw_start,
                }));
            }
            "ping" | "" => {}
            _ => {}
        }
    }
    if !saw_stop {
        return Err(Box::new(CallFailure {
            class: "stream".into(),
            http_status: Some(200),
            error_type: None,
            message: Some("the stream ended before message_stop".into()),
            request_id,
            retry_after_seconds: None,
            should_retry: Some(true),
            usage: if saw_start { Some(usage) } else { None },
            estimated: saw_start,
        }));
    }
    Ok(StreamOk {
        message_id,
        request_id,
        content: blocks.into_iter().map(PartialBlock::finish).collect(),
        stop_reason,
        usage,
    })
}

#[derive(Clone, Default)]
struct PartialBlock {
    kind: String,
    text: String,
    thinking: String,
    signature: String,
    data: String,
    id: String,
    name: String,
    input_json: String,
}

impl PartialBlock {
    fn from_start(value: &Value) -> Self {
        Self {
            kind: value["type"].as_str().unwrap_or("").to_string(),
            text: value["text"].as_str().unwrap_or("").to_string(),
            thinking: value["thinking"].as_str().unwrap_or("").to_string(),
            signature: value["signature"].as_str().unwrap_or("").to_string(),
            data: value["data"].as_str().unwrap_or("").to_string(),
            id: value["id"].as_str().unwrap_or("").to_string(),
            name: value["name"].as_str().unwrap_or("").to_string(),
            input_json: String::new(),
        }
    }

    fn apply_delta(&mut self, delta: &Value, index: u32, on_delta: &mut dyn FnMut(u32, &str)) {
        match delta["type"].as_str().unwrap_or("") {
            "text_delta" => {
                let piece = delta["text"].as_str().unwrap_or("");
                self.text.push_str(piece);
                on_delta(index, piece);
            }
            "thinking_delta" => self
                .thinking
                .push_str(delta["thinking"].as_str().unwrap_or("")),
            "signature_delta" => self
                .signature
                .push_str(delta["signature"].as_str().unwrap_or("")),
            "input_json_delta" => {
                self.input_json
                    .push_str(delta["partial_json"].as_str().unwrap_or(""));
            }
            _ => {}
        }
    }

    fn finish(self) -> ContentBlock {
        match self.kind.as_str() {
            "thinking" => ContentBlock::Thinking {
                thinking: self.thinking,
                signature: self.signature,
            },
            "redacted_thinking" => ContentBlock::RedactedThinking { data: self.data },
            "tool_use" => ContentBlock::ToolUse {
                id: self.id,
                name: self.name,
                input_json: if self.input_json.is_empty() {
                    "{}".into()
                } else {
                    self.input_json
                },
            },
            _ => ContentBlock::Text { text: self.text },
        }
    }
}

fn read_usage(value: &Value) -> Usage {
    let cache_creation = value["cache_creation"]["ephemeral_5m_input_tokens"]
        .as_u64()
        .or_else(|| value["cache_creation_input_tokens"].as_u64())
        .unwrap_or(0);
    Usage {
        input: value["input_tokens"].as_u64().unwrap_or(0),
        cache_write_5m: cache_creation,
        cache_write_1h: value["cache_creation"]["ephemeral_1h_input_tokens"]
            .as_u64()
            .unwrap_or(0),
        cache_read: value["cache_read_input_tokens"].as_u64().unwrap_or(0),
        output: value["output_tokens"].as_u64().unwrap_or(0),
        reasoning: value["output_tokens_details"]["thinking_tokens"].as_u64(),
    }
}

pub fn retry_decision(fail: &CallFailure) -> Retry {
    if let Some(flag) = fail.should_retry {
        return if flag { Retry::Retry } else { Retry::Stop };
    }
    if fail.class == "cancelled" {
        return Retry::Stop;
    }
    if fail.class == "connect" || fail.class == "stream" {
        return Retry::Retry;
    }
    match fail.http_status {
        Some(408 | 409 | 429 | 500 | 504 | 529) => Retry::Retry,
        Some(status) if status >= 500 => Retry::Retry,
        Some(_) => Retry::Stop,
        None => Retry::Retry,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    Retry,
    Stop,
}

pub fn wait_for(fail: &CallFailure, attempt: u32) -> Wait {
    if let Some(seconds) = fail.retry_after_seconds {
        if seconds > 60 {
            return Wait::Pause;
        }
        return Wait::Sleep(Duration::from_secs(seconds));
    }
    let base = 500u64.saturating_mul(1 << attempt.min(4));
    Wait::Sleep(Duration::from_millis(base.min(8_000)))
}

#[derive(Debug, Clone, Copy)]
pub enum Wait {
    Sleep(Duration),
    Pause,
}

/// Shared cancel flag used by the CLI.
pub fn new_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}
