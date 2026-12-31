use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use orchestre_protocol::{Envelope, Event, LOG_VERSION, ModelFailed, ToolResult, ToolStatus};
use orchestre_win::{FileLock, try_lock_exclusive};

use crate::clock::Clock;
use crate::hash::sha256_hex;
use crate::redact::{redact, redact_value};

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug)]
pub struct SessionLog {
    pub dir: PathBuf,
    pub session_id: String,
    file: File,
    events: Vec<Envelope>,
    next_seq: u64,
    _lock: FileLock,
}

/// A session id is one folder name. `..`, separators and absolute paths are refused
/// before the id is joined to the sessions folder.
pub fn session_id_ok(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 || id == "." || id == ".." {
        return false;
    }
    if id.contains('/') || id.contains('\\') || id.contains(':') {
        return false;
    }
    id.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
        && !id.ends_with('.')
        && !id.ends_with(' ')
}

fn session_dir(root: &Path, id: &str) -> Result<PathBuf, LogError> {
    if !session_id_ok(id) {
        return Err(LogError::Message("session id is not allowed".into()));
    }
    Ok(root.join(id))
}

impl SessionLog {
    pub fn create(sessions_root: &Path, session_id: &str) -> Result<Self, LogError> {
        let dir = session_dir(sessions_root, session_id)?;
        fs::create_dir_all(dir.join("blobs"))?;
        let lock = try_lock_exclusive(&dir.join("write.lock"))
            .map_err(|e| LogError::Message(e.to_string()))?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(dir.join("events.jsonl"))?;
        Ok(Self {
            dir,
            session_id: session_id.to_string(),
            file,
            events: Vec::new(),
            next_seq: 1,
            _lock: lock,
        })
    }

    pub fn open_for_resume(sessions_root: &Path, session_id: &str) -> Result<Self, LogError> {
        let dir = session_dir(sessions_root, session_id)?;
        if !dir.join("events.jsonl").exists() {
            return Err(LogError::Message(format!("unknown session {session_id}")));
        }
        let lock = try_lock_exclusive(&dir.join("write.lock"))
            .map_err(|_| LogError::Message(format!("session {session_id} is already open")))?;
        let (events, torn) = read_events(&dir.join("events.jsonl"))?;
        if let Some(bytes) = torn {
            fs::write(dir.join("events.jsonl.torn"), bytes)?;
            rewrite_events(&dir.join("events.jsonl"), &events)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(dir.join("events.jsonl"))?;
        let next_seq = events.last().map(|e| e.seq + 1).unwrap_or(1);
        Ok(Self {
            dir,
            session_id: session_id.to_string(),
            file,
            events,
            next_seq,
            _lock: lock,
        })
    }

    pub fn events(&self) -> &[Envelope] {
        &self.events
    }

    pub fn write_blob(&self, bytes: &[u8]) -> Result<String, LogError> {
        let hash = sha256_hex(bytes);
        let path = self.dir.join("blobs").join(&hash);
        if !path.exists() {
            let mut file = File::create(&path)?;
            file.write_all(bytes)?;
            file.sync_data()?;
        }
        Ok(hash)
    }

    pub fn read_blob(&self, hash: &str) -> Result<Vec<u8>, LogError> {
        Ok(fs::read(self.dir.join("blobs").join(hash))?)
    }

    pub fn append(
        &mut self,
        clock: &dyn Clock,
        mut event: Event,
        secrets: &[String],
    ) -> Result<Envelope, LogError> {
        redact_event(&mut event, secrets);
        let envelope = Envelope {
            v: LOG_VERSION,
            seq: self.next_seq,
            ts: clock.rfc3339_millis(),
            event,
        };
        let mut line = serde_json::to_string(&envelope)?;
        line = redact(&line, secrets);
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.file.sync_data()?;
        self.next_seq += 1;
        self.events.push(envelope.clone());
        Ok(envelope)
    }

    /// Charge an unfinished model call and mark unfinished tools as interrupted.
    pub fn recover_interrupted(
        &mut self,
        clock: &dyn Clock,
        secrets: &[String],
    ) -> Result<(), LogError> {
        let events = self.events.clone();
        let mut open_calls: Vec<(String, f64)> = Vec::new();
        let mut open_tools: Vec<String> = Vec::new();
        let mut open_approvals: Vec<String> = Vec::new();
        for env in &events {
            match &env.event {
                Event::ModelRequest(req) => {
                    open_calls.push((req.call_id.clone(), req.reserved_usd))
                }
                Event::ModelResponse(resp) => open_calls.retain(|(id, _)| id != &resp.call_id),
                Event::ModelFailed(fail) => open_calls.retain(|(id, _)| id != &fail.call_id),
                Event::ToolStarted(tool) => open_tools.push(tool.tool_use_id.clone()),
                Event::ToolResult(result) => {
                    open_tools.retain(|id| id != &result.tool_use_id);
                }
                Event::PermissionRequest(request) => {
                    open_approvals.push(request.tool_use_id.clone());
                }
                Event::PermissionDecision(decision) => {
                    if let Some(request) = events.iter().find_map(|item| match &item.event {
                        Event::PermissionRequest(request)
                            if request.request_id == decision.request_id =>
                        {
                            Some(request.tool_use_id.clone())
                        }
                        _ => None,
                    }) {
                        open_approvals.retain(|id| id != &request);
                    }
                }
                _ => {}
            }
        }
        // A tool that is waiting for approval is not interrupted. The answer can still arrive.
        open_tools.retain(|id| !open_approvals.iter().any(|open| open == id));
        for (call_id, reserved) in open_calls {
            self.append(
                clock,
                Event::ModelFailed(ModelFailed {
                    call_id,
                    class: "interrupted".into(),
                    http_status: None,
                    error_type: None,
                    message: Some("the process stopped before the call finished".into()),
                    request_id: None,
                    retry_after_seconds: None,
                    usage: None,
                    usd: reserved,
                    estimated: true,
                }),
                secrets,
            )?;
        }
        for tool_use_id in open_tools {
            self.append(
                clock,
                Event::ToolResult(ToolResult {
                    tool_use_id,
                    status: ToolStatus::Interrupted,
                    text: "interrupted: the process stopped; the tool was not run again. A patch may or may not have changed the file.".into(),
                    full_output_blob: None,
                    duration_ms: 0,
                }),
                secrets,
            )?;
        }
        Ok(())
    }
}

fn redact_event(event: &mut Event, secrets: &[String]) {
    match event {
        Event::UserMessage(msg) => {
            msg.text = redact(&msg.text, secrets);
            for note in &mut msg.notes {
                *note = redact(note, secrets);
            }
        }
        Event::ModelResponse(resp) => {
            for block in &mut resp.content {
                match block {
                    orchestre_protocol::ContentBlock::Text { text } => {
                        *text = redact(text, secrets);
                    }
                    orchestre_protocol::ContentBlock::Thinking { thinking, .. } => {
                        *thinking = redact(thinking, secrets);
                    }
                    orchestre_protocol::ContentBlock::ToolUse { input_json, .. } => {
                        *input_json = redact(input_json, secrets);
                    }
                    _ => {}
                }
            }
        }
        Event::ToolStarted(tool) => redact_value(&mut tool.input, secrets),
        Event::ToolResult(result) => result.text = redact(&result.text, secrets),
        Event::ModelFailed(fail) => {
            if let Some(message) = &mut fail.message {
                *message = redact(message, secrets);
            }
        }
        _ => {}
    }
}

fn read_events(path: &Path) -> Result<(Vec<Envelope>, Option<Vec<u8>>), LogError> {
    let bytes = fs::read(path)?;
    if bytes.is_empty() {
        return Ok((Vec::new(), None));
    }
    let mut events = Vec::new();
    let mut start = 0;
    let mut line_no = 0;
    while start < bytes.len() {
        line_no += 1;
        let nl = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| start + i);
        let (line, next, complete) = match nl {
            Some(end) => (&bytes[start..end], end + 1, true),
            None => (&bytes[start..], bytes.len(), false),
        };
        if line.is_empty() && complete {
            start = next;
            continue;
        }
        match serde_json::from_slice::<Envelope>(line) {
            Ok(env) => {
                if env.v > LOG_VERSION {
                    return Err(LogError::Message(format!(
                        "session log version {} is newer than this build",
                        env.v
                    )));
                }
                if env.seq != events.len() as u64 + 1 {
                    return Err(LogError::Message(format!(
                        "session log line {line_no} has seq {}, expected {}",
                        env.seq,
                        events.len() + 1
                    )));
                }
                events.push(env);
            }
            Err(_) if !complete || next == bytes.len() && !bytes.ends_with(b"\n") => {
                return Ok((events, Some(bytes[start..].to_vec())));
            }
            Err(_) if next >= bytes.len() => {
                return Ok((events, Some(bytes[start..].to_vec())));
            }
            Err(_) => {
                return Err(LogError::Message(format!(
                    "session log line {line_no} is not valid"
                )));
            }
        }
        start = next;
        if !complete {
            break;
        }
    }
    Ok((events, None))
}

fn rewrite_events(path: &Path, events: &[Envelope]) -> Result<(), LogError> {
    let mut file = File::create(path)?;
    for env in events {
        writeln!(file, "{}", serde_json::to_string(env)?)?;
    }
    file.sync_data()?;
    Ok(())
}

pub fn new_session_id(clock: &dyn Clock) -> String {
    let mut rnd = [0u8; 3];
    getrandom::fill(&mut rnd).expect("random");
    let ts = time::OffsetDateTime::from_unix_timestamp((clock.unix_millis() / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let stamp = ts
        .format(
            &time::format_description::parse_borrowed::<2>(
                "[year][month][day]T[hour][minute][second]Z",
            )
            .unwrap(),
        )
        .unwrap_or_else(|_| "19700101T000000Z".into());
    format!("{stamp}-{}", hex::encode(rnd))
}

pub fn list_sessions(root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && session_id_ok(name)
                && entry.path().join("events.jsonl").exists()
            {
                ids.push(name.to_string());
            }
        }
    }
    ids.sort();
    ids
}

pub fn delete_session(root: &Path, id: &str) -> Result<(), LogError> {
    let dir = session_dir(root, id)?;
    if dir.join("write.lock").exists() && try_lock_exclusive(&dir.join("write.lock")).is_err() {
        return Err(LogError::Message(format!("session {id} is open")));
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

pub fn retain_sessions(root: &Path, keep_days: u64, now_millis: u128) -> Result<(), LogError> {
    if !root.exists() {
        return Ok(());
    }
    let max_age = keep_days as u128 * 24 * 60 * 60 * 1000;
    for id in list_sessions(root) {
        let dir = root.join(&id);
        if try_lock_exclusive(&dir.join("write.lock")).is_err() {
            continue;
        }
        let started = session_started_millis(&dir).unwrap_or(0);
        if now_millis.saturating_sub(started) > max_age {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    Ok(())
}

fn session_started_millis(dir: &Path) -> Option<u128> {
    let file = File::open(dir.join("events.jsonl")).ok()?;
    let mut line = String::new();
    BufReader::new(file).read_line(&mut line).ok()?;
    let env: Envelope = serde_json::from_str(&line).ok()?;
    let ts = time::OffsetDateTime::parse(&env.ts, &time::format_description::well_known::Rfc3339)
        .ok()?;
    Some(ts.unix_timestamp() as u128 * 1000)
}
