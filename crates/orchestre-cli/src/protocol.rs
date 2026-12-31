//! Protocol 1.0 endpoint. One JSON object per line.
//!
//! The GUI uses this on a named pipe, or on stdio when the pipe is not ready.
//! A turn runs on a worker so `cancel` can arrive while the model is streaming.

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use orchestre_core::{
    AnswerError, AskOutcome, Engine, EngineConfig, FakeProvider, FakeReply, GitRequest, Provider,
    SystemClock, default_engine_homes, list_sessions, text_reply, trusted_folders,
};
use orchestre_protocol::{
    ActionKind, Command, Envelope, ErrorCode, Event, GitOp, LiveEvent, MAX_FRAME_BYTES,
    PROTOCOL_MAJOR, PROTOCOL_MINOR, ServerMessage, SessionInfo,
};

pub fn serve_stdio(fake: bool) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_stream(stdin.lock(), stdout, fake)
}

pub fn serve_stream<R: BufRead, W: Write + Send + 'static>(
    mut input: R,
    output: W,
    fake: bool,
) -> i32 {
    let out = Arc::new(Mutex::new(output));
    let mut hello = false;
    let mut engine: Option<Engine> = None;
    let running = Arc::new(AtomicBool::new(false));
    let cancel = orchestre_core::provider_cancel();
    let (done_tx, done_rx) = mpsc::channel::<Engine>();

    loop {
        if let Ok(finished) = done_rx.try_recv() {
            engine = Some(finished);
            running.store(false, Ordering::SeqCst);
        }
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => {
                cancel.store(true, Ordering::SeqCst);
                if running.load(Ordering::SeqCst) {
                    let _ = done_rx.recv();
                    running.store(false, Ordering::SeqCst);
                }
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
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
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let path = std::path::PathBuf::from(&workspace);
                let trusted = match trust {
                    Some(value) => value,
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
                    cancel.clone(),
                ) {
                    Ok(started) => {
                        attach(&out, &started, 0);
                        engine = Some(started);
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
                resume_or_attach(&out, &mut engine, &running, fake, &cancel, &session_id, 0);
            }
            Command::Attach {
                session_id,
                after_seq,
            } => {
                resume_or_attach(
                    &out,
                    &mut engine,
                    &running,
                    fake,
                    &cancel,
                    &session_id,
                    after_seq,
                );
            }
            Command::SendMessage { text } => {
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(mut current) = engine.take() else {
                    write_live(
                        &out,
                        LiveEvent::Error {
                            code: ErrorCode::BadRequest,
                            message: "no session is attached".into(),
                        },
                    );
                    continue;
                };
                running.store(true, Ordering::SeqCst);
                cancel.store(false, Ordering::SeqCst);
                let out_thread = out.clone();
                let done = done_tx.clone();
                thread::spawn(move || {
                    let mut emit = |msg: ServerMessage| write_msg(&out_thread, &msg);
                    let _ = current.send_message(&text, &mut emit);
                    let _ = done.send(current);
                });
            }
            Command::Continue => {
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = engine.as_mut() else {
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
                cancel.store(true, Ordering::SeqCst);
            }
            Command::RejectTurn { turn } => {
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = engine.as_mut() else {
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
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = engine.as_mut() else {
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
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = engine.as_mut() else {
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
                reclaim(&mut engine, &running, &done_rx);
                if running.load(Ordering::SeqCst) {
                    write_busy(&out);
                    continue;
                }
                let Some(current) = engine.as_mut() else {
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

fn reclaim(engine: &mut Option<Engine>, running: &AtomicBool, done_rx: &mpsc::Receiver<Engine>) {
    if let Ok(finished) = done_rx.try_recv() {
        *engine = Some(finished);
        running.store(false, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
fn resume_or_attach(
    out: &Arc<Mutex<impl Write>>,
    engine: &mut Option<Engine>,
    running: &AtomicBool,
    fake: bool,
    cancel: &Arc<AtomicBool>,
    session_id: &str,
    after_seq: u64,
) {
    if running.load(Ordering::SeqCst) {
        write_busy(out);
        return;
    }
    let (provider, secrets) = match make_provider(fake) {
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
        cancel.clone(),
        secrets,
    ) {
        Ok(resumed) => {
            attach(out, &resumed, after_seq);
            *engine = Some(resumed);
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

fn attach(out: &Arc<Mutex<impl Write>>, engine: &Engine, after_seq: u64) {
    let last_seq = engine.events().last().map(|e| e.seq).unwrap_or(0);
    write_live(
        out,
        LiveEvent::SessionAttached {
            session_id: engine.session_id().to_string(),
            workspace: engine.project.root.to_string_lossy().into_owned(),
            trusted: engine.trusted,
            last_seq,
            running: false,
        },
    );
    for event in engine.events() {
        if event.seq > after_seq {
            write_msg(out, &ServerMessage::Durable(Box::new(event.clone())));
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
        return Ok((
            Box::new(FakeProvider::new(vec![FakeReply::Ok(text_reply(
                "The fake provider is in use. No paid API was called.",
            ))])),
            Vec::new(),
        ));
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
