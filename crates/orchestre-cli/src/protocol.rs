//! Protocol endpoint. One JSON object per line.
//!
//! The GUI uses this on a named pipe, or on stdio when the pipe is not ready.
//! A turn runs on a worker so `cancel` can arrive while the model is streaming.
//! Closing a pipe client leaves the turn running so the next client can attach.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use orchestre_core::{
    AnswerError, AskOutcome, Engine, EngineConfig, FakeProvider, FakeReply, GitRequest, Provider,
    SystemClock, default_engine_homes, list_sessions, save_trusted, text_reply, trusted_folders,
};
use orchestre_protocol::{
    ActionKind, Command, Envelope, ErrorCode, Event, GitOp, LiveEvent, MAX_FRAME_BYTES,
    PROTOCOL_MAJOR, PROTOCOL_MINOR, ServerMessage, SessionInfo,
};

/// Session state that outlives one client. Closing the client does not cancel a turn.
pub struct ServeState {
    engine: Option<Engine>,
    session_id: Option<String>,
    running: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    done_tx: mpsc::Sender<Engine>,
    done_rx: mpsc::Receiver<Engine>,
    fake: bool,
}

impl ServeState {
    pub fn new(fake: bool) -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self {
            engine: None,
            session_id: None,
            running: Arc::new(AtomicBool::new(false)),
            cancel: orchestre_core::provider_cancel(),
            done_tx,
            done_rx,
            fake,
        }
    }

    fn reclaim(&mut self) {
        if let Ok(finished) = self.done_rx.try_recv() {
            self.session_id = Some(finished.session_id().to_string());
            self.engine = Some(finished);
            self.running.store(false, Ordering::SeqCst);
        }
    }

    /// A turn is running, or an approval is waiting for an answer.
    pub fn busy(&mut self) -> bool {
        self.reclaim();
        if self.running.load(Ordering::SeqCst) {
            return true;
        }
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.approval_waiting())
    }
}

pub fn serve_stdio(fake: bool) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_stream(stdin.lock(), stdout, fake)
}

pub fn serve_stream<R: BufRead, W: Write + Send + 'static>(input: R, output: W, fake: bool) -> i32 {
    let mut state = ServeState::new(fake);
    // Stdio has one client. When that stream ends, the process is done, so cancel the turn.
    serve_client(input, output, &mut state, true)
}

/// Serve one client. When `cancel_on_disconnect` is false, a running turn keeps going.
pub fn serve_client<R: BufRead, W: Write + Send + 'static>(
    mut input: R,
    output: W,
    state: &mut ServeState,
    cancel_on_disconnect: bool,
) -> i32 {
    let out = Arc::new(Mutex::new(output));
    let mut hello = false;
    let fake = state.fake;

    loop {
        state.reclaim();
        let line = match read_frame(&mut input) {
            Ok(None) => {
                if cancel_on_disconnect {
                    state.cancel.store(true, Ordering::SeqCst);
                    if state.running.load(Ordering::SeqCst) {
                        if let Ok(finished) = state.done_rx.recv() {
                            state.engine = Some(finished);
                        }
                        state.running.store(false, Ordering::SeqCst);
                    }
                }
                break;
            }
            Ok(Some(line)) => line,
            Err(_) => break,
        };
        if line.len() > MAX_FRAME_BYTES {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let command: Command = match serde_json::from_str(line) {
            Ok(command) => command,
            Err(_) => {
                write_live(
                    &out,
                    LiveEvent::Error {
                        code: ErrorCode::BadRequest,
                        message: "the frame is not a command".into(),
                    },
                );
                continue;
            }
        };
        if !hello {
            match command {
                Command::Hello { major, minor, .. } => {
                    if major != PROTOCOL_MAJOR {
                        write_live(
                            &out,
                            LiveEvent::Error {
                                code: ErrorCode::VersionMismatch,
                                message: format!(
                                    "protocol {major}.{minor} is not {PROTOCOL_MAJOR}.{PROTOCOL_MINOR}"
                                ),
                            },
                        );
                        return 2;
                    }
                    hello = true;
                    write_live(
                        &out,
                        LiveEvent::Welcome {
                            major: PROTOCOL_MAJOR,
                            minor: PROTOCOL_MINOR,
                            sessions: session_infos(),
                        },
                    );
                }
                _ => write_live(
                    &out,
                    LiveEvent::Error {
                        code: ErrorCode::BadRequest,
                        message: "the first frame must be hello".into(),
                    },
                ),
            }
            continue;
        }
        match command {
            Command::Hello { .. } => write_live(
                &out,
                LiveEvent::Error {
                    code: ErrorCode::BadRequest,
                    message: "hello was already received".into(),
                },
            ),
            Command::ListSessions => write_live(
                &out,
                LiveEvent::Sessions {
                    sessions: session_infos(),
                },
            ),
            Command::DeleteSession { session_id } => {
                let root = default_engine_homes().sessions_dir();
                if orchestre_core::delete_session(&root, &session_id).is_err() {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::UnknownSession,
                            message: "that session could not be deleted".into(),
                        },
                    );
                } else {
                    write_live(
                        &out,
                        LiveEvent::Sessions {
                            sessions: session_infos(),
                        },
                    );
                }
            }
            Command::StartSession {
                workspace,
                eval,
                overrides,
                trust,
            } => {
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let path = std::path::PathBuf::from(&workspace);
                let trusted = match trust {
                    Some(value) => {
                        if value {
                            remember_trust(&path);
                        }
                        value
                    }
                    None => {
                        let canon = std::fs::canonicalize(&path)
                            .unwrap_or(path.clone())
                            .to_string_lossy()
                            .into_owned();
                        let stored = trusted_folders(&default_engine_homes().trusted_file());
                        if stored.iter().any(|p| p == &canon) {
                            true
                        } else {
                            write_live(
                                &out,
                                LiveEvent::Error {
                                    code: ErrorCode::TrustRequired,
                                    message: "send start_session again with trust true or false"
                                        .into(),
                                },
                            );
                            continue;
                        }
                    }
                };
                let (provider, secrets) = match make_provider(fake) {
                    Ok(v) => v,
                    Err(message) => {
                        write_live(
                            &out,
                            LiveEvent::Error {
                                code: ErrorCode::Config,
                                message,
                            },
                        );
                        continue;
                    }
                };
                match Engine::start(
                    EngineConfig {
                        homes: default_engine_homes(),
                        workspace: path,
                        eval,
                        trusted,
                        overrides,
                        secrets,
                    },
                    provider,
                    Box::new(SystemClock),
                    state.cancel.clone(),
                ) {
                    Ok(started) => {
                        state.session_id = Some(started.session_id().to_string());
                        attach(&out, &started, 0, false);
                        state.engine = Some(started);
                    }
                    Err(message) => write_live(
                        &out,
                        LiveEvent::Error {
                            code: if message.contains("already running") {
                                ErrorCode::SessionLocked
                            } else {
                                ErrorCode::Internal
                            },
                            message,
                        },
                    ),
                }
            }
            Command::ResumeSession { session_id } => {
                resume_or_attach(&out, state, &session_id, 0);
            }
            Command::Attach {
                session_id,
                after_seq,
            } => {
                resume_or_attach(&out, state, &session_id, after_seq);
            }
            Command::SendMessage { text } => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(mut current) = state.engine.take() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                state.session_id = Some(current.session_id().to_string());
                state.running.store(true, Ordering::SeqCst);
                state.cancel.store(false, Ordering::SeqCst);
                let out_thread = out.clone();
                let done = state.done_tx.clone();
                thread::spawn(move || {
                    let mut emit = |msg: ServerMessage| write_msg(&out_thread, &msg);
                    let _ = current.send_message(&text, &mut emit);
                    let _ = done.send(current);
                });
            }
            Command::Continue => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = state.engine.as_mut() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                let mut emit = |msg: ServerMessage| write_msg(&out, &msg);
                let _ = current.continue_turn(&mut emit);
            }
            Command::Cancel => {
                state.cancel.store(true, Ordering::SeqCst);
            }
            Command::RejectTurn { turn } => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = state.engine.as_mut() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                let mut emit = |msg: ServerMessage| write_msg(&out, &msg);
                let _ = current.reject_turn(turn, &mut emit);
            }
            Command::RaiseBudget { limit, value } => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = state.engine.as_mut() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                let mut emit = |msg: ServerMessage| write_msg(&out, &msg);
                let _ = current.raise_budget(limit, value, &mut emit);
            }
            Command::Answer {
                request_id,
                decision,
                scope,
            } => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = state.engine.as_mut() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                let mut emit = |msg: ServerMessage| write_msg(&out, &msg);
                match current.answer_approval(&request_id, decision, scope, &mut emit) {
                    Ok(AskOutcome::Allowed | AskOutcome::Denied) if current.tool_paused() => {
                        let mut engine = state.engine.take().expect("session checked above");
                        state.running.store(true, Ordering::SeqCst);
                        state.cancel.store(false, Ordering::SeqCst);
                        let out_thread = out.clone();
                        let done = state.done_tx.clone();
                        thread::spawn(move || {
                            let mut emit = |msg: ServerMessage| write_msg(&out_thread, &msg);
                            let _ = engine.continue_turn(&mut emit);
                            let _ = done.send(engine);
                        });
                    }
                    Ok(AskOutcome::Allowed) => {
                        let is_git = current.events().iter().any(|envelope| {
                            matches!(
                                &envelope.event,
                                Event::PermissionRequest(request)
                                    if request.request_id == request_id
                                        && request.action.kind == ActionKind::Git
                            )
                        });
                        if is_git
                            && let Err(message) = current.finish_git_action(&request_id, &mut emit)
                        {
                            write_live(
                                &out,
                                LiveEvent::Error {
                                    code: ErrorCode::Internal,
                                    message,
                                },
                            );
                        }
                    }
                    Ok(AskOutcome::Denied | AskOutcome::Waiting { .. }) => {}
                    Err(AnswerError::AlreadyDecided) => write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::AlreadyDecided,
                            message: "that approval is already decided".into(),
                        },
                    ),
                    Err(AnswerError::Unknown | AnswerError::ScopeRefused) => write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no approval is waiting".into(),
                        },
                    ),
                }
            }
            Command::GitAction {
                op,
                message,
                remote,
                branch,
            } => {
                state.reclaim();
                if state.running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = state.engine.as_mut() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                let request = match git_request(op, message, remote, branch) {
                    Ok(request) => request,
                    Err(message) => {
                        write_live(
                            &out,
                            LiveEvent::Error {
                                code: ErrorCode::BadRequest,
                                message,
                            },
                        );
                        continue;
                    }
                };
                let mut emit = |msg: ServerMessage| write_msg(&out, &msg);
                if let Err(message) = current.request_git_action("protocol-git", request, &mut emit)
                {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::Internal,
                            message,
                        },
                    );
                }
            }
        }
    }
    0
}

fn git_request(
    op: GitOp,
    message: Option<String>,
    remote: Option<String>,
    branch: Option<String>,
) -> Result<GitRequest, String> {
    match op {
        GitOp::Commit => {
            let message = message.unwrap_or_default();
            if message.trim().is_empty() {
                Err("commit message is empty".into())
            } else {
                Ok(GitRequest::Commit { message })
            }
        }
        GitOp::Push => Ok(GitRequest::Push {
            remote: remote.ok_or_else(|| "push needs a remote".to_string())?,
            branch: branch.ok_or_else(|| "push needs a branch".to_string())?,
        }),
        GitOp::Fetch => Ok(GitRequest::Fetch {
            remote: remote.ok_or_else(|| "fetch needs a remote".to_string())?,
        }),
        GitOp::Pull => Ok(GitRequest::Pull {
            remote: remote.ok_or_else(|| "pull needs a remote".to_string())?,
            branch: branch.ok_or_else(|| "pull needs a branch".to_string())?,
        }),
    }
}

fn resume_or_attach(
    out: &Arc<Mutex<impl Write>>,
    state: &mut ServeState,
    session_id: &str,
    after_seq: u64,
) {
    state.reclaim();
    if state.running.load(Ordering::SeqCst) {
        // The worker holds the engine. Replay the log so a reconnecting client can catch up.
        if state.session_id.as_deref() == Some(session_id) {
            replay_from_disk(out, session_id, after_seq, true);
        } else {
            write_busy(out);
        }
        return;
    }
    if let Some(current) = state.engine.as_ref()
        && current.session_id() == session_id
    {
        attach(out, current, after_seq, false);
        return;
    }
    let (provider, secrets) = match make_provider(state.fake) {
        Ok(v) => v,
        Err(message) => {
            write_live(
                out,
                LiveEvent::Error {
                    code: ErrorCode::Config,
                    message,
                },
            );
            return;
        }
    };
    match Engine::resume(
        default_engine_homes(),
        session_id,
        provider,
        Box::new(SystemClock),
        state.cancel.clone(),
        secrets,
    ) {
        Ok(resumed) => {
            attach(out, &resumed, after_seq, false);
            state.session_id = Some(resumed.session_id().to_string());
            state.engine = Some(resumed);
        }
        Err(message) => write_live(
            out,
            LiveEvent::Error {
                code: ErrorCode::UnknownSession,
                message,
            },
        ),
    }
}

fn attach(out: &Arc<Mutex<impl Write>>, engine: &Engine, after_seq: u64, running: bool) {
    let last_seq = engine.events().last().map(|e| e.seq).unwrap_or(0);
    write_live(
        out,
        LiveEvent::SessionAttached {
            session_id: engine.session_id().to_string(),
            workspace: engine.project.root.to_string_lossy().into_owned(),
            trusted: engine.trusted,
            last_seq,
            running,
        },
    );
    for event in engine.events() {
        if event.seq > after_seq {
            write_msg(out, &ServerMessage::Durable(Box::new(event.clone())));
        }
    }
}

fn replay_from_disk(out: &Arc<Mutex<impl Write>>, session_id: &str, after_seq: u64, running: bool) {
    if !orchestre_core::session_id_ok(session_id) {
        write_live(
            out,
            LiveEvent::Error {
                code: ErrorCode::UnknownSession,
                message: "that session could not be read".into(),
            },
        );
        return;
    }
    let path = default_engine_homes()
        .sessions_dir()
        .join(session_id)
        .join("events.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        write_live(
            out,
            LiveEvent::Error {
                code: ErrorCode::UnknownSession,
                message: "that session could not be read".into(),
            },
        );
        return;
    };
    let mut events = Vec::new();
    let mut workspace = String::new();
    let mut trusted = false;
    for line in text.lines() {
        let Ok(env) = serde_json::from_str::<Envelope>(line) else {
            continue;
        };
        if let Event::SessionStarted(started) = &env.event {
            workspace = started.workspace.clone();
            trusted = started.trusted;
        }
        events.push(env);
    }
    let last_seq = events.last().map(|e| e.seq).unwrap_or(0);
    write_live(
        out,
        LiveEvent::SessionAttached {
            session_id: session_id.to_string(),
            workspace,
            trusted,
            last_seq,
            running,
        },
    );
    for event in events {
        if event.seq > after_seq {
            write_msg(out, &ServerMessage::Durable(Box::new(event)));
        }
    }
}

fn session_infos() -> Vec<SessionInfo> {
    let root = default_engine_homes().sessions_dir();
    list_sessions(&root)
        .into_iter()
        .filter_map(|id| session_info(&root, &id))
        .collect()
}

fn session_info(root: &std::path::Path, id: &str) -> Option<SessionInfo> {
    let text = std::fs::read_to_string(root.join(id).join("events.jsonl")).ok()?;
    let mut workspace = String::new();
    let mut started = String::new();
    let mut turns = 0u32;
    let mut title = String::new();
    for line in text.lines() {
        let Ok(env) = serde_json::from_str::<Envelope>(line) else {
            continue;
        };
        if started.is_empty() {
            started = env.ts.clone();
        }
        match env.event {
            Event::SessionStarted(s) => workspace = s.workspace,
            Event::UserMessage(m) => {
                turns = turns.max(m.turn);
                if title.is_empty() {
                    title = m.text.chars().take(80).collect();
                }
            }
            _ => {}
        }
    }
    Some(SessionInfo {
        session_id: id.to_string(),
        workspace,
        started,
        running: false,
        turns,
        usd: 0.0,
        title,
    })
}

fn make_provider(fake: bool) -> Result<(Box<dyn Provider>, Vec<String>), String> {
    if fake || std::env::var_os("ORCHESTRE_FAKE").is_some() {
        let mut replies = Vec::new();
        // Tests set this so a turn stays open long enough to close the client.
        if std::env::var_os("ORCHESTRE_FAKE_HANG").is_some() {
            replies.push(FakeReply::HangUntilCancel);
        }
        replies.push(FakeReply::Ok(text_reply(
            "The fake provider is in use. No paid API was called.",
        )));
        return Ok((Box::new(FakeProvider::new(replies)), Vec::new()));
    }
    let store = orchestre_core::default_key_store();
    match orchestre_core::load_api_key(store.as_ref(), orchestre_win::api_key_target()) {
        Ok(key) => Ok((
            Box::new(orchestre_core::AnthropicProvider::new(key.clone())),
            vec![key],
        )),
        Err(err) => Err(err),
    }
}

/// Read one frame and stop at the 8 MiB cap before the rest of the line is buffered.
fn read_frame<R: BufRead>(input: &mut R) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len() + pos + 1 > MAX_FRAME_BYTES {
                return Err(std::io::Error::other("frame too long"));
            }
            buf.extend_from_slice(&available[..=pos]);
            input.consume(pos + 1);
            break;
        }
        if buf.len() + available.len() > MAX_FRAME_BYTES {
            return Err(std::io::Error::other("frame too long"));
        }
        let take = available.len();
        buf.extend_from_slice(available);
        input.consume(take);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| std::io::Error::other("frame is not utf-8"))
}

fn remember_trust(workspace: &Path) {
    let homes = default_engine_homes();
    let canon = std::fs::canonicalize(workspace)
        .unwrap_or_else(|_| workspace.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let mut trusted = trusted_folders(&homes.trusted_file());
    if trusted.iter().any(|item| item == &canon) {
        return;
    }
    trusted.push(canon);
    let _ = save_trusted(&homes.trusted_file(), &trusted);
}

fn write_busy(out: &Arc<Mutex<impl Write>>) {
    write_live(
        out,
        LiveEvent::Error {
            code: ErrorCode::Busy,
            message: "a turn is running".into(),
        },
    );
}

fn write_live(out: &Arc<Mutex<impl Write>>, event: LiveEvent) {
    write_msg(out, &ServerMessage::Live(event));
}

fn write_msg(out: &Arc<Mutex<impl Write>>, msg: &ServerMessage) {
    let line = msg.to_line();
    if let Ok(mut guard) = out.lock() {
        let _ = writeln!(guard, "{line}");
        let _ = guard.flush();
    }
}
