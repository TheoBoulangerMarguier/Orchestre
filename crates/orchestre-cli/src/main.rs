use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

mod protocol;

use clap::{Parser, Subcommand};
use orchestre_core::{
    AnthropicProvider, AskOutcome, Engine, EngineConfig, ExitKind, FakeProvider, FakeReply,
    GitRequest, GitStep, Provider, SystemClock, default_engine_homes, default_key_store, eval_root,
    load_api_key, run_context_sweep, run_fake_eval, text_reply,
};
use orchestre_protocol::{Decision, Overrides, Scope, ServerMessage};
use orchestre_win::api_key_target;

#[derive(Parser)]
#[command(name = "orchestre", about = "Headless coding orchestrator")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Run {
        task: String,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        budget_usd: Option<f64>,
        #[arg(long)]
        eval: bool,
        /// Use the scripted fake provider. Never calls a paid API.
        #[arg(long)]
        fake: bool,
        /// Enable web tools for this session. Off unless set or the user config enables them.
        #[arg(long)]
        web: bool,
        /// Enable app launch for this session. Off unless set or the user config enables them.
        #[arg(long)]
        launch: bool,
    },
    Chat {
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        fake: bool,
        #[arg(long)]
        web: bool,
        #[arg(long)]
        launch: bool,
    },
    Resume {
        session_id: String,
        #[arg(long)]
        fake: bool,
    },
    Sessions {
        #[command(subcommand)]
        cmd: SessionCmd,
    },
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
    /// Run the seed task set and print the KPI table.
    Eval {
        /// Use the scripted fake provider. Never calls a paid API.
        #[arg(long)]
        fake: bool,
        /// How many times to run each task. The baseline uses two.
        #[arg(long, default_value_t = 2)]
        passes: u32,
        /// Print a fake context-budget table. Does not change the session budget.
        #[arg(long)]
        context_sweep: bool,
    },
    /// Protocol 1.0 for the GUI. Named pipe when it can be created, otherwise stdio.
    Serve {
        /// Speak protocol frames on stdin and stdout.
        #[arg(long)]
        stdio: bool,
        /// Start the named-pipe daemon in the background if it is not already running.
        #[arg(long)]
        ensure: bool,
        #[arg(long)]
        fake: bool,
    },
    /// Fetch helper. Reads one JSON request and writes one JSON response.
    #[command(hide = true)]
    WebHelper,
    /// Local MCP fixture for tests. Speaks stdio and needs no network.
    #[command(hide = true)]
    McpFixture,
    /// Write whether a probe environment variable reached this process.
    #[command(hide = true)]
    LaunchEnvProbe { path: PathBuf },
    /// Print the cached public benchmark tables.
    Benchmarks,
    /// Correlate existing session traces. Does not call a model.
    Correlate {
        #[arg(long)]
        sessions: Option<PathBuf>,
        #[arg(long, default_value_t = 0.0)]
        budget_usd: f64,
        #[arg(long, default_value_t = 200)]
        max_sessions: usize,
    },
}

#[derive(Subcommand)]
enum SessionCmd {
    List,
    Show { id: String },
    Delete { id: String },
}

#[derive(Subcommand)]
enum KeyCmd {
    Set,
    Status,
    Delete,
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Commands::Run {
            task,
            workspace,
            budget_usd,
            eval,
            fake,
            web,
            launch,
        } => run_once(task, workspace, budget_usd, eval, fake, web, launch),
        Commands::Chat {
            workspace,
            fake,
            web,
            launch,
        } => chat(workspace, fake, web, launch),
        Commands::Resume { session_id, fake } => resume(&session_id, fake),
        Commands::Sessions { cmd } => sessions(cmd),
        Commands::Key { cmd } => key(cmd),
        Commands::Eval {
            fake,
            passes,
            context_sweep,
        } => eval(fake, passes, context_sweep),
        Commands::Serve {
            stdio,
            ensure,
            fake,
        } => serve(stdio, ensure, fake),
        Commands::WebHelper => web_helper(),
        Commands::McpFixture => mcp_fixture(),
        Commands::LaunchEnvProbe { path } => launch_env_probe(&path),
        Commands::Benchmarks => {
            print!("{}", orchestre_core::cached_tables());
            0
        }
        Commands::Correlate {
            sessions,
            budget_usd,
            max_sessions,
        } => correlate_cmd(sessions, budget_usd, max_sessions),
    };
    std::process::exit(code);
}

fn correlate_cmd(sessions: Option<PathBuf>, budget_usd: f64, max_sessions: usize) -> i32 {
    let root = sessions.unwrap_or_else(|| orchestre_core::default_engine_homes().sessions_dir());
    match orchestre_core::correlate(
        &root,
        &orchestre_core::CorrelateBudget {
            usd: budget_usd,
            max_sessions,
        },
    ) {
        Ok(report) => {
            print!("{}", report.render());
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn mcp_fixture() -> i32 {
    orchestre_core::mcp_fixture_stdio()
}

fn launch_env_probe(path: &PathBuf) -> i32 {
    let leaked = std::env::var_os("ORCHESTRE_LAUNCH_PROBE").is_some();
    let text = if leaked { "leaked" } else { "clean" };
    if std::fs::write(path, text).is_err() {
        return 1;
    }
    0
}

fn web_helper() -> i32 {
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return 1;
    }
    println!("{}", orchestre_core::helper_request(line.trim()));
    0
}

fn eval(fake: bool, passes: u32, context_sweep: bool) -> i32 {
    if !fake && std::env::var_os("ORCHESTRE_FAKE").is_none() {
        eprintln!(
            "the live baseline is on hold until a recorded model run is allowed. Re-run with --fake."
        );
        return 2;
    }
    let root = eval_root();
    if context_sweep {
        return match run_context_sweep(&root) {
            Ok(sweep) => {
                print!("{}", sweep.render());
                let _ = std::fs::remove_dir_all(&root);
                0
            }
            Err(err) => {
                eprintln!("{err}");
                let _ = std::fs::remove_dir_all(&root);
                1
            }
        };
    }
    match run_fake_eval(&root, passes) {
        Ok(report) => {
            print!("{}", report.render());
            let failed = report.runs.iter().any(|run| !run.passed);
            let _ = std::fs::remove_dir_all(&root);
            if failed { 1 } else { 0 }
        }
        Err(err) => {
            eprintln!("{err}");
            let _ = std::fs::remove_dir_all(&root);
            1
        }
    }
}

/// How long the daemon stays after the last client leaves. A reconnect in this window finds the same process.
const IDLE: std::time::Duration = std::time::Duration::from_secs(5);
/// How long a newly started daemon waits for its first client. `--ensure` returns before that client connects.
const STARTUP: std::time::Duration = std::time::Duration::from_secs(30);

fn serve(stdio: bool, ensure: bool, fake: bool) -> i32 {
    install_serve_log();
    if ensure {
        return ensure_daemon(fake);
    }
    if !stdio {
        match orchestre_win::listen_pipe() {
            Ok(mut server) => {
                serve_note(&format!(
                    "protocol pipe {}",
                    orchestre_win::pipe_name().unwrap_or_default()
                ));
                let mut state = protocol::ServeState::new(fake);
                let mut idle_since = std::time::Instant::now();
                let mut saw_client = false;
                loop {
                    let grace = if saw_client { IDLE } else { STARTUP };
                    if !state.busy() && idle_since.elapsed() >= grace {
                        return 0;
                    }
                    let stream =
                        match server.accept_timeout(Some(std::time::Duration::from_millis(200))) {
                            Ok(stream) => stream,
                            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => continue,
                            Err(err) if client_left(&err) => {
                                // A probe or a client can connect and leave before accept finishes.
                                server.disconnect();
                                idle_since = std::time::Instant::now();
                                continue;
                            }
                            Err(err) => {
                                serve_note(&format!("named pipe accept failed ({err})"));
                                return 1;
                            }
                        };
                    match stream.try_clone() {
                        Ok(writer) => {
                            let reader = std::io::BufReader::new(stream);
                            let code = protocol::serve_client(reader, writer, &mut state, false);
                            server.disconnect();
                            saw_client = true;
                            idle_since = std::time::Instant::now();
                            if code != 0 {
                                return code;
                            }
                        }
                        Err(err) => {
                            serve_note(&format!("named pipe not ready ({err})"));
                            server.disconnect();
                            return 1;
                        }
                    }
                }
            }
            Err(err) => {
                // A Windows pipe name means this platform has a pipe. A second
                // daemon must not fall back to stdio and pretend it started.
                if orchestre_win::pipe_name().is_some() {
                    serve_note(&format!("named pipe not ready ({err})"));
                    return 1;
                }
                serve_note(&format!("named pipe not ready ({err}); using stdio"));
            }
        }
    }
    protocol::serve_stdio(fake)
}

/// Copy daemon stderr to `ORCHESTRE_SERVE_LOG` when that variable is set.
/// The detached process has no console, so a failed start is otherwise silent.
fn install_serve_log() {
    let Some(path) = std::env::var_os("ORCHESTRE_SERVE_LOG") else {
        return;
    };
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(file, "panic: {info}");
        }
    }));
}

fn serve_note(message: &str) {
    eprintln!("{message}");
    let Some(path) = std::env::var_os("ORCHESTRE_SERVE_LOG") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn client_left(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        // ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED
        Some(109 | 232 | 233)
    )
}

/// Start `orchestre serve` in the background when the user pipe is not already up.
fn ensure_daemon(fake: bool) -> i32 {
    let Some(pipe) = orchestre_win::pipe_name() else {
        eprintln!("named pipe not ready (this platform has no named pipe)");
        return 1;
    };
    if orchestre_win::pipe_ready(&pipe) {
        eprintln!("protocol pipe {pipe}");
        return 0;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let mut args = vec!["serve"];
    if fake || std::env::var_os("ORCHESTRE_FAKE").is_some() {
        args.push("--fake");
    }
    // Do not use std::process::Command here. On Windows it lets the child inherit
    // this process's stderr. That handle is often the pipe the caller is reading,
    // so the caller waits until the daemon exits, and by then the pipe is gone.
    match orchestre_win::spawn_detached(&exe, &args) {
        Ok(pid) => eprintln!("daemon pid {pid}"),
        Err(err) => {
            eprintln!("could not start the daemon ({err})");
            return 1;
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if orchestre_win::pipe_ready(&pipe) {
            eprintln!("protocol pipe {pipe}");
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    eprintln!("named pipe not ready (the daemon did not start)");
    if let Some(path) = std::env::var_os("ORCHESTRE_SERVE_LOG")
        && let Ok(text) = std::fs::read_to_string(path)
        && !text.is_empty()
    {
        eprint!("{text}");
    }
    1
}

fn run_once(
    task: String,
    workspace: Option<PathBuf>,
    budget_usd: Option<f64>,
    eval: bool,
    fake: bool,
    web: bool,
    launch: bool,
) -> i32 {
    let workspace =
        workspace.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    let (provider, secrets) = match provider(fake) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let trusted = trust_folder(&workspace, eval);
    let mut engine = match Engine::start(
        EngineConfig {
            homes: default_engine_homes(),
            workspace,
            eval,
            trusted,
            overrides: Overrides {
                budget_usd,
                web: web.then_some(true),
                launch: launch.then_some(true),
                ..Overrides::default()
            },
            secrets,
        },
        provider,
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    ) {
        Ok(engine) => engine,
        Err(err) => {
            eprintln!("{err}");
            return if err.contains("config") || err.contains("unknown model") {
                2
            } else {
                1
            };
        }
    };
    eprintln!("session {}", engine.session_id());
    let cancel = engine.cancel.clone();
    install_cancel(cancel);
    let mut emit = printer();
    match engine.send_message(&task, &mut emit) {
        Ok(kind) => kind.code(),
        Err(_) => 1,
    }
}

fn chat(workspace: Option<PathBuf>, fake: bool, web: bool, launch: bool) -> i32 {
    let workspace =
        workspace.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    let (provider, secrets) = match provider(fake) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let trusted = trust_folder(&workspace, false);
    let mut engine = match Engine::start(
        EngineConfig {
            homes: default_engine_homes(),
            workspace,
            eval: false,
            trusted,
            overrides: Overrides {
                web: web.then_some(true),
                launch: launch.then_some(true),
                ..Overrides::default()
            },
            secrets,
        },
        provider,
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    ) {
        Ok(engine) => engine,
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };
    eprintln!("session {}", engine.session_id());
    install_cancel(engine.cancel.clone());
    let stdin = io::stdin();
    let mut last = ExitKind::Done;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut emit = printer();
        let result = match line {
            "/quit" => break,
            "/cancel" => {
                engine.cancel.store(true, Ordering::SeqCst);
                Ok(ExitKind::Cancelled)
            }
            "/continue" => engine.continue_turn(&mut emit),
            "/reject" => {
                let turn = engine
                    .events()
                    .iter()
                    .rev()
                    .find_map(|e| match &e.event {
                        orchestre_protocol::Event::UserMessage(m) => Some(m.turn),
                        _ => None,
                    })
                    .unwrap_or(1);
                engine.reject_turn(turn, &mut emit).map(|_| ExitKind::Done)
            }
            other if other.starts_with("/budget ") => {
                let parts: Vec<_> = other.split_whitespace().collect();
                if parts.len() != 3 {
                    eprintln!("usage: /budget session_usd 3.0");
                    continue;
                }
                let limit = match parts[1] {
                    "session_usd" => orchestre_protocol::LimitKind::SessionUsd,
                    "model_turns" => orchestre_protocol::LimitKind::ModelTurns,
                    "tool_calls" => orchestre_protocol::LimitKind::ToolCalls,
                    "wall_minutes" => orchestre_protocol::LimitKind::WallMinutes,
                    "context_tokens" => orchestre_protocol::LimitKind::ContextTokens,
                    _ => {
                        eprintln!("unknown limit");
                        continue;
                    }
                };
                let value: f64 = parts[2].parse().unwrap_or(0.0);
                engine
                    .raise_budget(limit, value, &mut emit)
                    .map(|_| ExitKind::Done)
            }
            other if other.starts_with("/git ") => match parse_git(other) {
                Ok(request) => run_chat_git(&mut engine, request, &mut emit),
                Err(err) => {
                    eprintln!("{err}");
                    continue;
                }
            },
            other if other.starts_with("/allow ") || other.starts_with("/deny ") => {
                match answer_chat(&mut engine, other, &mut emit) {
                    Ok(kind) => Ok(kind),
                    Err(err) => {
                        eprintln!("{err}");
                        continue;
                    }
                }
            }
            text => engine.send_message(text, &mut emit),
        };
        match result {
            Ok(kind) => last = kind,
            Err(err) => eprintln!("{err}"),
        }
    }
    let _ = last;
    0
}

fn resume(session_id: &str, fake: bool) -> i32 {
    let (provider, secrets) = match provider(fake) {
        Ok(v) => v,
        Err(code) => return code,
    };
    match Engine::resume(
        default_engine_homes(),
        session_id,
        provider,
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
        secrets,
    ) {
        Ok(engine) => {
            println!("resumed {}", engine.session_id());
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

fn sessions(cmd: SessionCmd) -> i32 {
    let root = default_engine_homes().sessions_dir();
    match cmd {
        SessionCmd::List => {
            for id in orchestre_core::list_sessions(&root) {
                println!("{id}");
            }
            0
        }
        SessionCmd::Show { id } => {
            let path = root.join(&id).join("events.jsonl");
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    print!("{text}");
                    0
                }
                Err(err) => {
                    eprintln!("{err}");
                    1
                }
            }
        }
        SessionCmd::Delete { id } => match orchestre_core::delete_session(&root, &id) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("{err}");
                1
            }
        },
    }
}

fn key(cmd: KeyCmd) -> i32 {
    let store = default_key_store();
    let target = api_key_target();
    match cmd {
        KeyCmd::Set => {
            eprint!("API key: ");
            let _ = io::stderr().flush();
            let Ok(line) = orchestre_win::read_hidden_line() else {
                return 2;
            };
            let key = line.trim();
            if key.is_empty() {
                eprintln!("no key entered");
                return 2;
            }
            if store.set(target, key).is_err() {
                eprintln!("the key could not be stored");
                return 1;
            }
            println!("stored");
            0
        }
        KeyCmd::Status => match store.get(target) {
            Ok(Some(_)) => {
                println!("a key is stored");
                0
            }
            Ok(None) => {
                println!("no key is stored");
                0
            }
            Err(_) => 1,
        },
        KeyCmd::Delete => {
            let _ = store.delete(target);
            println!("deleted");
            0
        }
    }
}

fn provider(fake: bool) -> Result<(Box<dyn Provider>, Vec<String>), i32> {
    if fake || std::env::var_os("ORCHESTRE_FAKE").is_some() {
        return Ok((
            Box::new(FakeProvider::new(vec![FakeReply::Ok(text_reply(
                "The fake provider is in use. No paid API was called.",
            ))])),
            Vec::new(),
        ));
    }
    let store = default_key_store();
    match load_api_key(store.as_ref(), api_key_target()) {
        Ok(key) => Ok((Box::new(AnthropicProvider::new(key.clone())), vec![key])),
        Err(err) => {
            eprintln!("{err}");
            Err(2)
        }
    }
}

fn trust_folder(workspace: &PathBuf, eval: bool) -> bool {
    if eval || !io::stdin().is_terminal() {
        return false;
    }
    let homes = default_engine_homes();
    let canon = std::fs::canonicalize(workspace)
        .unwrap_or_else(|_| workspace.clone())
        .to_string_lossy()
        .into_owned();
    let mut trusted = orchestre_core::trusted_folders(&homes.trusted_file());
    if trusted.iter().any(|p| p == &canon) {
        return true;
    }
    eprint!("Trust this folder and load its instructions? [y/N] ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    let yes = matches!(line.trim(), "y" | "Y" | "yes");
    if yes {
        trusted.push(canon);
        let _ = orchestre_core::save_trusted(&homes.trusted_file(), &trusted);
    }
    yes
}

fn parse_git(line: &str) -> Result<GitRequest, String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    match parts.as_slice() {
        ["/git", "commit", rest @ ..] if !rest.is_empty() => Ok(GitRequest::Commit {
            message: rest.join(" "),
        }),
        ["/git", "push", remote, branch] => Ok(GitRequest::Push {
            remote: (*remote).to_string(),
            branch: (*branch).to_string(),
        }),
        ["/git", "fetch", remote] => Ok(GitRequest::Fetch {
            remote: (*remote).to_string(),
        }),
        ["/git", "pull", remote, branch] => Ok(GitRequest::Pull {
            remote: (*remote).to_string(),
            branch: (*branch).to_string(),
        }),
        _ => Err(
            "usage: /git commit <message> | /git push <remote> <branch> | /git fetch <remote> | /git pull <remote> <branch>"
                .into(),
        ),
    }
}

fn run_chat_git(
    engine: &mut Engine,
    request: GitRequest,
    emit: &mut dyn FnMut(ServerMessage),
) -> Result<ExitKind, String> {
    match engine.request_git_action("chat-git", request, emit)? {
        GitStep::Waiting { request_id } => {
            eprintln!("approval {request_id}: /allow {request_id} or /deny {request_id}");
            Ok(ExitKind::Done)
        }
        GitStep::Denied => {
            eprintln!("git action denied");
            Ok(ExitKind::Done)
        }
        GitStep::Ran(output) => {
            if !output.stdout.is_empty() {
                print!("{}", output.stdout);
            }
            if !output.stderr.is_empty() {
                eprint!("{}", output.stderr);
            }
            Ok(if output.code == Some(0) {
                ExitKind::Done
            } else {
                ExitKind::Other
            })
        }
    }
}

fn answer_chat(
    engine: &mut Engine,
    line: &str,
    emit: &mut dyn FnMut(ServerMessage),
) -> Result<ExitKind, String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let (decision, request_id, scope) = match parts.as_slice() {
        ["/allow", id] => (Decision::Allow, *id, Scope::Once),
        ["/allow", id, "session"] => (Decision::Allow, *id, Scope::Session),
        ["/deny", id] => (Decision::Deny, *id, Scope::Once),
        _ => return Err("usage: /allow <request_id> [session] | /deny <request_id>".into()),
    };
    match engine
        .answer_approval(request_id, decision, scope, emit)
        .map_err(|err| format!("{err:?}"))?
    {
        AskOutcome::Denied | AskOutcome::Allowed if engine.tool_paused() => {
            engine.continue_turn(emit)
        }
        AskOutcome::Denied => {
            eprintln!("denied");
            Ok(ExitKind::Done)
        }
        AskOutcome::Allowed => {
            let output = engine.finish_git_action(request_id, emit)?;
            if !output.stdout.is_empty() {
                print!("{}", output.stdout);
            }
            if !output.stderr.is_empty() {
                eprint!("{}", output.stderr);
            }
            Ok(if output.code == Some(0) {
                ExitKind::Done
            } else {
                ExitKind::Other
            })
        }
        AskOutcome::Waiting { .. } => Ok(ExitKind::Done),
    }
}

fn printer() -> impl FnMut(ServerMessage) {
    |msg| match msg {
        ServerMessage::Live(orchestre_protocol::LiveEvent::TextDelta { text, .. }) => {
            print!("{text}");
            let _ = io::stdout().flush();
        }
        ServerMessage::Durable(env) => match &env.event {
            orchestre_protocol::Event::TurnEnded(end) => {
                println!();
                if let Some(detail) = &end.detail {
                    eprintln!("{detail}");
                }
            }
            orchestre_protocol::Event::PermissionRequest(request) => {
                eprintln!("approval {} {}", request.request_id, request.action.title);
            }
            _ => {}
        },
        _ => {}
    }
}

fn install_cancel(flag: Arc<std::sync::atomic::AtomicBool>) {
    let _ = ctrlc_install(flag);
}

fn ctrlc_install(flag: Arc<std::sync::atomic::AtomicBool>) -> Result<(), ()> {
    // Without a signal crate, tests and non-interactive runs cancel through the protocol.
    let _ = flag;
    Ok(())
}
