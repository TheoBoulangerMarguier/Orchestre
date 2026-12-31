use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use orchestre_protocol::{
    ActionKind, BudgetRaised, ContentBlock, Decision, Envelope, Event, FileChange, GitFinished,
    GitStatus, LimitKind, LiveEvent, ModelFailed, ModelRequest, ModelResponse, Overrides,
    PermissionAction, PermissionDecision, PermissionRequest, Scope, ServerMessage, SessionResumed,
    SessionStarted, Status, ToolResult, ToolStarted, ToolStatus, TurnEndReason, TurnEnded,
    TurnRejected, Usage, UsageSnapshot, UserMessage,
};
use orchestre_win::{CredentialStore, Homes, default_homes, default_store, try_lock_exclusive};

use crate::approval::{
    AnswerError, ApprovalBook, AskOutcome, action_hash, new_request_id, scopes_for, strip_action,
};
use crate::clock::Clock;
use crate::command::{check_command, permission_action as command_permission, run_command};
use crate::config::{self, Config};
use crate::git::{self, GitOutput, GitRequest};
use crate::hash::sha256_hex;
use crate::launch::{load_registry, registry_path, resolve_launch, start_app};
use crate::mcp::{
    ListedTool, McpClient, McpMode, McpServer, catalog_text, deferred_tool_schemas,
    dispatch_tool_schemas, load_servers, registry_path as mcp_registry_path, validate_arguments,
};
use crate::paths::Project;
use crate::prices;
use crate::prompt::{Prefix, build_prefix_mcp, build_request, request_bytes};
use crate::provider::{
    API_VERSION, CallFailure, Provider, Retry, StreamOk, Wait, retry_decision, wait_for,
};
use crate::session::{SessionLog, new_session_id, retain_sessions};
use crate::tools::{commit_patch, run_tool, unified_diff};
use crate::web::{LiveNet, fetch_url, search_fixture, tool_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitKind {
    Done,
    Usage,
    Limit,
    Provider,
    Cancelled,
    Other,
    /// A web or launch call is waiting for approval. The turn is not finished.
    Waiting,
}

impl ExitKind {
    pub fn code(self) -> i32 {
        match self {
            Self::Done | Self::Waiting => 0,
            Self::Other => 1,
            Self::Usage => 2,
            Self::Limit => 3,
            Self::Provider => 4,
            Self::Cancelled => 5,
        }
    }
}

pub struct HomesOverride {
    pub homes: Homes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitStep {
    Ran(GitOutput),
    Denied,
    Waiting { request_id: String },
}

type Restore = (Vec<String>, Vec<orchestre_protocol::KeptFile>, Vec<String>);

enum Gated {
    Done(crate::tools::ToolOutput),
    Waiting,
}

fn use_helper_process() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy() == "orchestre")
        })
        .unwrap_or(false)
}

pub struct EngineConfig {
    pub homes: Homes,
    pub workspace: PathBuf,
    pub eval: bool,
    pub trusted: bool,
    pub overrides: Overrides,
    pub secrets: Vec<String>,
}

pub struct Engine {
    pub homes: Homes,
    pub config: Config,
    pub log: SessionLog,
    pub project: Project,
    pub prefix: Prefix,
    pub provider: Box<dyn Provider>,
    pub clock: Box<dyn Clock>,
    pub cancel: Arc<AtomicBool>,
    pub secrets: Vec<String>,
    pub eval: bool,
    pub trusted: bool,
    pub model: String,
    pub effort: String,
    pub max_tokens: u64,
    pub price: orchestre_protocol::Price,
    turn: u32,
    spent: f64,
    model_turns: u64,
    tool_calls: u64,
    first_usage: bool,
    cache_read_after_first: u64,
    input_after_first: u64,
    last_input_total: u64,
    wall_started: Option<Instant>,
    invalid_in_a_row: u32,
    last_fail: Option<(String, String)>,
    last_ok: Option<(String, String, String)>,
    ok_repeat: u32,
    patch_fails: std::collections::HashMap<String, u32>,
    denied_calls: std::collections::HashMap<String, String>,
    running: bool,
    approvals: ApprovalBook,
    pending_tool: Option<(String, String, String)>,
    paused_rest: Vec<(String, String, String)>,
    mcp_servers: Vec<McpServer>,
    mcp_mode: McpMode,
    mcp_tools: Vec<ListedTool>,
    mcp_clients: std::collections::HashMap<String, McpClient>,
    _workspace_lock: orchestre_win::FileLock,
}

impl Engine {
    pub fn start(
        cfg: EngineConfig,
        provider: Box<dyn Provider>,
        clock: Box<dyn Clock>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(cfg.homes.sessions_dir()).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(cfg.homes.locks_dir()).map_err(|e| e.to_string())?;
        let mut config = config::load_user(&cfg.homes.config_file()).map_err(|e| e.to_string())?;
        if let Some(model) = &cfg.overrides.model {
            config.model = model.clone();
        }
        if let Some(effort) = &cfg.overrides.effort {
            config.effort = effort.clone();
        }
        if let Some(usd) = cfg.overrides.budget_usd {
            config.limits.session_usd = usd;
        }
        if let Some(v) = cfg.overrides.model_turns {
            config.limits.model_turns = v;
        }
        if let Some(v) = cfg.overrides.tool_calls {
            config.limits.tool_calls = v;
        }
        if let Some(v) = cfg.overrides.wall_minutes {
            config.limits.wall_minutes = v;
        }
        if let Some(v) = cfg.overrides.context_tokens {
            config.limits.context_tokens = v;
        }
        if let Some(web) = cfg.overrides.web {
            config.web = web;
        }
        if let Some(launch) = cfg.overrides.launch {
            config.launch = launch;
        }
        let _ = config::apply_repo(&mut config, &cfg.workspace, cfg.trusted && !cfg.eval);
        let price = config::price_for(&config.model, &cfg.homes.prices_file())
            .map_err(|e| e.to_string())?;
        retain_sessions(
            &cfg.homes.sessions_dir(),
            config.keep_days,
            clock.unix_millis(),
        )
        .map_err(|e| e.to_string())?;
        let lock_name = workspace_lock_name(&cfg.workspace);
        let workspace_lock =
            try_lock_exclusive(&cfg.homes.locks_dir().join(lock_name)).map_err(|_| {
                format!(
                    "another session is already running on {}",
                    cfg.workspace.display()
                )
            })?;
        let project =
            Project::open(&cfg.workspace, config.refuse.clone()).map_err(|e| e.message)?;
        let instructions = if cfg.trusted && !cfg.eval {
            read_instructions(&cfg.workspace, config.limits.instruction_bytes)
        } else {
            None
        };
        let mcp_servers = load_servers(&mcp_registry_path(&cfg.homes.roaming))?;
        // Schemas are not listed here. Listing would start the server before approval,
        // including in an untrusted folder and in eval. Names come from config only.
        let mcp_mode = McpMode::Dispatch;
        let mcp_tools = Vec::new();
        let catalog = catalog_text(&mcp_servers, mcp_mode);
        let extra = mcp_extra_tools(mcp_mode, &mcp_servers, &mcp_tools);
        let prefix = build_prefix_mcp(
            instructions.as_deref(),
            config.web,
            config.launch,
            &catalog,
            &extra,
        );
        let session_id = new_session_id(clock.as_ref());
        let mut log = SessionLog::create(&cfg.homes.sessions_dir(), &session_id)
            .map_err(|e| e.to_string())?;
        let prefix_blob = log
            .write_blob(&prefix.to_blob())
            .map_err(|e| e.to_string())?;
        log.append(
            clock.as_ref(),
            Event::SessionStarted(SessionStarted {
                session_id: session_id.clone(),
                workspace: cfg.workspace.to_string_lossy().into_owned(),
                trusted: cfg.trusted && !cfg.eval,
                eval: cfg.eval,
                app_version: env!("CARGO_PKG_VERSION").into(),
                provider: "anthropic".into(),
                model: config.model.clone(),
                effort: config.effort.clone(),
                max_tokens: config.max_tokens,
                api_version: API_VERSION.into(),
                price: price.clone(),
                limits: config.limits.clone(),
                prefix_blob,
                web: config.web,
                launch: config.launch,
            }),
            &cfg.secrets,
        )
        .map_err(|e| e.to_string())?;
        let mut engine = Self {
            model: config.model.clone(),
            effort: config.effort.clone(),
            max_tokens: config.max_tokens,
            homes: cfg.homes,
            config,
            log,
            project,
            prefix,
            provider,
            clock,
            cancel,
            secrets: cfg.secrets,
            eval: cfg.eval,
            trusted: cfg.trusted,
            price,
            turn: 0,
            spent: 0.0,
            model_turns: 0,
            tool_calls: 0,
            first_usage: true,
            cache_read_after_first: 0,
            input_after_first: 0,
            last_input_total: 0,
            wall_started: None,
            invalid_in_a_row: 0,
            last_fail: None,
            last_ok: None,
            ok_repeat: 0,
            patch_fails: Default::default(),
            denied_calls: Default::default(),
            running: false,
            approvals: ApprovalBook::default(),
            pending_tool: None,
            paused_rest: Vec::new(),
            mcp_servers,
            mcp_mode,
            mcp_tools,
            mcp_clients: std::collections::HashMap::new(),
            _workspace_lock: workspace_lock,
        };
        engine.record_git_status(&mut |_| {})?;
        Ok(engine)
    }

    pub fn resume(
        homes: Homes,
        session_id: &str,
        provider: Box<dyn Provider>,
        clock: Box<dyn Clock>,
        cancel: Arc<AtomicBool>,
        secrets: Vec<String>,
    ) -> Result<Self, String> {
        let mut log = SessionLog::open_for_resume(&homes.sessions_dir(), session_id)
            .map_err(|e| e.to_string())?;
        log.recover_interrupted(clock.as_ref(), &secrets)
            .map_err(|e| e.to_string())?;
        let started = log
            .events()
            .iter()
            .find_map(|e| match &e.event {
                Event::SessionStarted(s) => Some(s.clone()),
                _ => None,
            })
            .ok_or_else(|| "session has no start event".to_string())?;
        log.append(
            clock.as_ref(),
            Event::SessionResumed(SessionResumed {
                app_version: env!("CARGO_PKG_VERSION").into(),
            }),
            &secrets,
        )
        .map_err(|e| e.to_string())?;
        let prefix_bytes = log
            .read_blob(&started.prefix_blob)
            .map_err(|e| e.to_string())?;
        let prefix = Prefix::from_blob(&prefix_bytes).map_err(|e| e.to_string())?;
        let mcp_servers = load_servers(&mcp_registry_path(&homes.roaming)).unwrap_or_default();
        // Resume must not start a server to rebuild schemas. Prior mcp_load results are restored below.
        let mcp_mode = McpMode::Dispatch;
        let mcp_tools = tools_from_prefix(&prefix);
        let workspace = PathBuf::from(&started.workspace);
        let lock_name = workspace_lock_name(&workspace);
        let workspace_lock = try_lock_exclusive(&homes.locks_dir().join(lock_name))
            .map_err(|_| "another session is already running on this folder".to_string())?;
        let project = Project::open(&workspace, Vec::new()).map_err(|e| e.message)?;
        let config = Config {
            model: started.model.clone(),
            effort: started.effort.clone(),
            max_tokens: started.max_tokens,
            limits: started.limits.clone(),
            web: started.web,
            launch: started.launch,
            ..Config::default()
        };
        let approvals = ApprovalBook::from_events(log.events());
        let mut engine = Self {
            homes,
            config,
            log,
            project,
            prefix,
            provider,
            clock,
            cancel,
            secrets,
            eval: started.eval,
            trusted: started.trusted,
            model: started.model,
            effort: started.effort,
            max_tokens: started.max_tokens,
            price: started.price,
            turn: 0,
            spent: 0.0,
            model_turns: 0,
            tool_calls: 0,
            first_usage: true,
            cache_read_after_first: 0,
            input_after_first: 0,
            last_input_total: 0,
            wall_started: None,
            invalid_in_a_row: 0,
            last_fail: None,
            last_ok: None,
            ok_repeat: 0,
            patch_fails: Default::default(),
            denied_calls: Default::default(),
            running: false,
            approvals,
            pending_tool: None,
            paused_rest: Vec::new(),
            mcp_servers,
            mcp_mode,
            mcp_tools,
            mcp_clients: std::collections::HashMap::new(),
            _workspace_lock: workspace_lock,
        };
        engine.recompute();
        engine.restore_pending();
        engine.restore_mcp_tools();
        engine.record_git_status(&mut |_| {})?;
        Ok(engine)
    }

    /// True when an approval is waiting for an answer. The daemon stays up for that.
    pub fn approval_waiting(&self) -> bool {
        self.approvals.has_open()
    }

    /// True when a model tool is paused for an approval and the turn should continue after the answer.
    pub fn tool_paused(&self) -> bool {
        self.pending_tool.is_some()
    }

    pub fn session_id(&self) -> &str {
        &self.log.session_id
    }

    pub fn events(&self) -> &[Envelope] {
        self.log.events()
    }

    pub fn events_path_for_test(&self) -> std::path::PathBuf {
        self.log.dir.join("events.jsonl")
    }

    /// Record an approval request. Eval mode denies it and logs the denial.
    /// Outside eval, the request stays open until `answer_approval`.
    /// Asking does not start the command. The shell tool runs only after allow.
    pub fn ask_approval(
        &mut self,
        tool_use_id: &str,
        action: PermissionAction,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<AskOutcome, String> {
        let action = strip_action(&action);
        let hash = action_hash(&action);
        if self.approvals.denied(&hash) {
            // A refused action is not asked again. The log still records the refusal.
            let request = PermissionRequest {
                request_id: new_request_id(),
                turn: self.turn,
                tool_use_id: tool_use_id.to_string(),
                scopes: scopes_for(action.kind),
                hash: hash.clone(),
                action,
            };
            self.append(Event::PermissionRequest(request.clone()), emit)?;
            return self.finish_answer(&request, Decision::Deny, Scope::Once, "policy", emit);
        }
        if self.approvals.granted(&hash) {
            let request_id = new_request_id();
            let request = PermissionRequest {
                request_id: request_id.clone(),
                turn: self.turn,
                tool_use_id: tool_use_id.to_string(),
                scopes: scopes_for(action.kind),
                hash: hash.clone(),
                action,
            };
            self.append(Event::PermissionRequest(request.clone()), emit)?;
            let decision = PermissionDecision {
                request_id,
                decision: Decision::Allow,
                scope: Scope::Session,
                by: "session_grant".into(),
            };
            self.append(Event::PermissionDecision(decision.clone()), emit)?;
            self.approvals.remember_decision(&request, &decision);
            return Ok(AskOutcome::Allowed);
        }
        let request = PermissionRequest {
            request_id: new_request_id(),
            turn: self.turn,
            tool_use_id: tool_use_id.to_string(),
            scopes: scopes_for(action.kind),
            hash,
            action,
        };
        self.append(Event::PermissionRequest(request.clone()), emit)?;
        self.approvals.remember_open(request.clone());
        emit(ServerMessage::Live(LiveEvent::Status {
            status: Status::WaitingApproval {
                request_id: request.request_id.clone(),
            },
        }));
        if self.eval {
            return self.finish_answer(&request, Decision::Deny, Scope::Once, "eval", emit);
        }
        Ok(AskOutcome::Waiting {
            request_id: request.request_id,
        })
    }

    /// The first answer wins. A later answer returns `already_decided`.
    pub fn answer_approval(
        &mut self,
        request_id: &str,
        decision: Decision,
        scope: Scope,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<AskOutcome, AnswerError> {
        let request = self.approvals.answer(request_id, scope)?.clone();
        self.finish_answer(&request, decision, scope, "user", emit)
            .map_err(|_| AnswerError::Unknown)
    }

    fn finish_answer(
        &mut self,
        request: &PermissionRequest,
        decision: Decision,
        scope: Scope,
        by: &str,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<AskOutcome, String> {
        let recorded = PermissionDecision {
            request_id: request.request_id.clone(),
            decision,
            scope,
            by: by.to_string(),
        };
        self.append(Event::PermissionDecision(recorded.clone()), emit)?;
        self.approvals.remember_decision(request, &recorded);
        Ok(match decision {
            Decision::Allow => AskOutcome::Allowed,
            Decision::Deny => AskOutcome::Denied,
        })
    }

    /// Ask to run one git action. Eval mode denies it. A waiting request does
    /// not run git. A session grant runs it at once. This does not add a tool.
    pub fn request_git_action(
        &mut self,
        tool_use_id: &str,
        request: GitRequest,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<GitStep, String> {
        let url = match &request {
            GitRequest::Commit { .. } => None,
            GitRequest::Push { remote, .. }
            | GitRequest::Fetch { remote }
            | GitRequest::Pull { remote, .. } => {
                Some(git::remote_url(&self.project.root, remote, &self.cancel)?)
            }
        };
        let action = git::permission_action(&request, &self.project.root, url.as_deref())?;
        match self.ask_approval(tool_use_id, action, emit)? {
            AskOutcome::Denied => Ok(GitStep::Denied),
            AskOutcome::Waiting { request_id } => Ok(GitStep::Waiting { request_id }),
            AskOutcome::Allowed => {
                let request_id = self.last_git_request_id()?;
                let output = self.run_and_record_git(&request_id, &request, emit)?;
                Ok(GitStep::Ran(output))
            }
        }
    }

    /// Run a git action whose approval was allowed. A denial or an open request
    /// does not start git.
    pub fn finish_git_action(
        &mut self,
        request_id: &str,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<GitOutput, String> {
        let mut allowed = false;
        let mut action = None;
        for envelope in self.log.events() {
            match &envelope.event {
                Event::PermissionRequest(request) if request.request_id == request_id => {
                    action = Some(request.action.clone());
                }
                Event::PermissionDecision(decision) if decision.request_id == request_id => {
                    allowed = decision.decision == Decision::Allow;
                }
                _ => {}
            }
        }
        if !allowed {
            return Err("git action is not approved".into());
        }
        let action = action.ok_or_else(|| "git approval is missing".to_string())?;
        let request = git::request_from_action(&action)?;
        self.run_and_record_git(request_id, &request, emit)
    }

    fn last_git_request_id(&self) -> Result<String, String> {
        self.log
            .events()
            .iter()
            .rev()
            .find_map(|envelope| match &envelope.event {
                Event::PermissionRequest(request) => Some(request.request_id.clone()),
                _ => None,
            })
            .ok_or_else(|| "git approval is missing".to_string())
    }

    fn run_and_record_git(
        &mut self,
        request_id: &str,
        request: &GitRequest,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<GitOutput, String> {
        let output = git::run_request(&self.project.root, request, &self.cancel)?;
        let title = match request {
            GitRequest::Commit { .. } => "git commit".to_string(),
            GitRequest::Push { remote, branch } => format!("git push {remote} {branch}"),
            GitRequest::Fetch { remote } => format!("git fetch {remote}"),
            GitRequest::Pull { remote, branch } => format!("git pull {remote} {branch}"),
        };
        self.append(
            Event::GitFinished(GitFinished {
                request_id: request_id.to_string(),
                title,
                code: output.code,
                text: clip_git_text(&output),
            }),
            emit,
        )?;
        self.record_git_status(emit)?;
        Ok(output)
    }

    /// Record a summarized git status when the folder is a repository.
    /// The request stays a function of the log: this line is written first.
    pub fn record_git_status(&mut self, emit: &mut dyn FnMut(ServerMessage)) -> Result<(), String> {
        let Some(summary) = git::status_summary(&self.project.root, &self.cancel) else {
            return Ok(());
        };
        let last = self.log.events().iter().rev().find_map(|envelope| {
            if let Event::GitStatus(status) = &envelope.event {
                Some(status.summary.as_str())
            } else {
                None
            }
        });
        if last == Some(summary.as_str()) {
            return Ok(());
        }
        self.append(Event::GitStatus(GitStatus { summary }), emit)
    }

    pub fn send_message(
        &mut self,
        text: &str,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<ExitKind, String> {
        if self.running || self.pending_tool.is_some() {
            emit(ServerMessage::Live(LiveEvent::Error {
                code: orchestre_protocol::ErrorCode::Busy,
                message: "a turn is running".into(),
            }));
            return Err("busy".into());
        }
        self.running = true;
        self.cancel.store(false, Ordering::SeqCst);
        self.turn += 1;
        self.wall_started = Some(Instant::now());
        let notes = self.take_reject_notes();
        self.append(
            Event::UserMessage(UserMessage {
                turn: self.turn,
                text: text.to_string(),
                notes,
            }),
            emit,
        )?;
        let kind = self.run_turn(emit);
        self.running = false;
        kind
    }

    pub fn continue_turn(
        &mut self,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<ExitKind, String> {
        if self.running {
            return Err("busy".into());
        }
        self.running = true;
        self.cancel.store(false, Ordering::SeqCst);
        let kind = self.run_turn(emit);
        self.running = false;
        kind
    }

    pub fn reject_turn(
        &mut self,
        turn: u32,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        let (restored, left_alone, created) = self.restore_turn(turn)?;
        for path in created {
            let full = self
                .project
                .root
                .join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
            let _ = std::fs::remove_file(full);
        }
        self.append(
            Event::TurnRejected(TurnRejected {
                turn,
                restored,
                left_alone,
            }),
            emit,
        )?;
        self.record_git_status(emit)?;
        Ok(())
    }

    pub fn raise_budget(
        &mut self,
        limit: LimitKind,
        value: f64,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        if self.eval {
            return Err("eval mode cannot raise a budget".into());
        }
        let old = match limit {
            LimitKind::SessionUsd => {
                let old = self.config.limits.session_usd;
                self.config.limits.session_usd = value;
                old
            }
            LimitKind::ModelTurns => {
                let old = self.config.limits.model_turns as f64;
                self.config.limits.model_turns = value as u64;
                old
            }
            LimitKind::ToolCalls => {
                let old = self.config.limits.tool_calls as f64;
                self.config.limits.tool_calls = value as u64;
                old
            }
            LimitKind::WallMinutes => {
                let old = self.config.limits.wall_minutes as f64;
                self.config.limits.wall_minutes = value as u64;
                old
            }
            LimitKind::ContextTokens => {
                let old = self.config.limits.context_tokens as f64;
                self.config.limits.context_tokens = value as u64;
                old
            }
        };
        self.append(
            Event::BudgetRaised(BudgetRaised {
                limit,
                old,
                new: value,
            }),
            emit,
        )?;
        Ok(())
    }

    fn run_turn(&mut self, emit: &mut dyn FnMut(ServerMessage)) -> Result<ExitKind, String> {
        let mut max_tokens = self.max_tokens;
        let mut output_retried = false;
        if let Some(kind) = self.resume_paused_tool(emit)? {
            return Ok(kind);
        }
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                self.finish_cancel(emit)?;
                return Ok(ExitKind::Cancelled);
            }
            if let Some(kind) = self.check_limits(emit)? {
                return Ok(kind);
            }
            let request = build_request(
                &self.prefix,
                self.log.events(),
                &self.model,
                &self.effort,
                max_tokens,
            );
            let body = request_bytes(&request);
            let estimated = if self.last_input_total == 0 {
                prices::estimate_tokens(body.len())
            } else {
                self.last_input_total + prices::estimate_tokens(body.len())
            };
            if estimated > self.config.limits.context_tokens {
                self.end_turn(
                    TurnEndReason::ContextLimit,
                    Some("the estimated context is over the limit".into()),
                    emit,
                )?;
                return Ok(ExitKind::Limit);
            }
            let reserved = prices::reserve(&self.price, estimated, max_tokens);
            if self.spent + reserved > self.config.limits.session_usd {
                self.end_turn(
                    TurnEndReason::Budget,
                    Some(format!(
                        "the next call needs about ${reserved:.4} and ${:.4} of ${:.2} is already spent",
                        self.spent, self.config.limits.session_usd
                    )),
                    emit,
                )?;
                return Ok(ExitKind::Limit);
            }
            let mut outcome: Option<Result<(String, StreamOk), ()>> = None;
            for attempt in 1..=3 {
                if self.model_turns >= self.config.limits.model_turns {
                    self.end_turn(
                        TurnEndReason::Budget,
                        Some("the model-turn limit is reached".into()),
                        emit,
                    )?;
                    return Ok(ExitKind::Limit);
                }
                if attempt > 1 && self.spent + reserved > self.config.limits.session_usd {
                    self.end_turn(
                        TurnEndReason::Budget,
                        Some("a retry would exceed the dollar budget".into()),
                        emit,
                    )?;
                    return Ok(ExitKind::Limit);
                }
                let call_id = format!("call-{}-{}", self.turn, self.model_turns + 1);
                self.append(
                    Event::ModelRequest(ModelRequest {
                        call_id: call_id.clone(),
                        turn: self.turn,
                        attempt,
                        max_tokens,
                        body_hash: sha256_hex(&body),
                        estimated_input_tokens: estimated,
                        reserved_usd: reserved,
                        purpose: "turn".into(),
                    }),
                    emit,
                )?;
                self.model_turns += 1;
                emit(ServerMessage::Live(LiveEvent::Status {
                    status: Status::CallingModel,
                }));
                let mut on_delta = |block: u32, text: &str| {
                    emit(ServerMessage::Live(LiveEvent::TextDelta {
                        call_id: call_id.clone(),
                        block,
                        text: text.to_string(),
                    }));
                };
                match self.provider.complete(
                    &body,
                    &self.cancel,
                    self.clock.as_ref(),
                    &mut on_delta,
                ) {
                    Ok(ok) => {
                        outcome = Some(Ok((call_id, ok)));
                        break;
                    }
                    Err(fail) => {
                        let fail = *fail;
                        if fail.class == "cancelled" || self.cancel.load(Ordering::SeqCst) {
                            self.record_fail(&call_id, &fail, reserved, emit)?;
                            self.finish_cancel(emit)?;
                            return Ok(ExitKind::Cancelled);
                        }
                        self.record_fail(&call_id, &fail, reserved, emit)?;
                        match retry_decision(&fail) {
                            Retry::Stop => {
                                self.end_turn(
                                    TurnEndReason::ProviderError,
                                    fail.message.clone(),
                                    emit,
                                )?;
                                return Ok(ExitKind::Provider);
                            }
                            Retry::Retry if attempt < 3 => match wait_for(&fail, attempt) {
                                Wait::Pause => {
                                    self.end_turn(
                                        TurnEndReason::ProviderUnavailable,
                                        Some("the provider asked for a long wait".into()),
                                        emit,
                                    )?;
                                    return Ok(ExitKind::Provider);
                                }
                                Wait::Sleep(duration) => {
                                    emit(ServerMessage::Live(LiveEvent::Status {
                                        status: Status::WaitingRetry {
                                            seconds: duration.as_secs_f64(),
                                        },
                                    }));
                                    self.clock.sleep(duration);
                                }
                            },
                            Retry::Retry => {
                                self.end_turn(
                                    TurnEndReason::ProviderUnavailable,
                                    Some("the provider failed three times".into()),
                                    emit,
                                )?;
                                return Ok(ExitKind::Provider);
                            }
                        }
                    }
                }
            }
            let Some(Ok((call_id, ok))) = outcome else {
                self.end_turn(
                    TurnEndReason::ProviderUnavailable,
                    Some("the provider failed three times".into()),
                    emit,
                )?;
                return Ok(ExitKind::Provider);
            };
            match ok.stop_reason.as_str() {
                "max_tokens" => {
                    self.record_discard(&call_id, &ok, "max_tokens", emit)?;
                    if !output_retried {
                        output_retried = true;
                        max_tokens = max_tokens.saturating_mul(2);
                        continue;
                    }
                    self.end_turn(TurnEndReason::OutputLimit, None, emit)?;
                    return Ok(ExitKind::Limit);
                }
                "refusal" => {
                    self.record_discard(&call_id, &ok, "refusal", emit)?;
                    self.end_turn(TurnEndReason::Refused, None, emit)?;
                    return Ok(ExitKind::Provider);
                }
                "model_context_window_exceeded" => {
                    self.record_discard(&call_id, &ok, "model_context_window_exceeded", emit)?;
                    self.end_turn(TurnEndReason::ContextLimit, None, emit)?;
                    return Ok(ExitKind::Limit);
                }
                "schema_enforcement_failed" => {
                    self.record_discard(&call_id, &ok, "schema_enforcement_failed", emit)?;
                    continue;
                }
                "end_turn" | "tool_use" => {
                    self.record_response(&call_id, &ok, emit)?;
                    if ok.stop_reason == "end_turn" {
                        self.end_turn(TurnEndReason::Done, None, emit)?;
                        return Ok(ExitKind::Done);
                    }
                    if let Some(kind) = self.run_tools(&ok, emit)? {
                        return Ok(kind);
                    }
                }
                other => {
                    self.record_discard(&call_id, &ok, other, emit)?;
                    self.end_turn(
                        TurnEndReason::ProviderError,
                        Some(format!("unexpected stop reason {other}")),
                        emit,
                    )?;
                    return Ok(ExitKind::Provider);
                }
            }
        }
    }

    fn run_tools(
        &mut self,
        ok: &StreamOk,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<Option<ExitKind>, String> {
        let calls: Vec<(String, String, String)> = ok
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                } => Some((id.clone(), name.clone(), input_json.clone())),
                _ => None,
            })
            .collect();
        let sequential = calls.iter().any(|(_, name, _)| name == "apply_patch");
        let _ = sequential;
        for index in 0..calls.len() {
            let (id, name, input_json) = calls[index].clone();
            if self.cancel.load(Ordering::SeqCst) {
                self.append(
                    Event::ToolResult(ToolResult {
                        tool_use_id: id,
                        status: ToolStatus::Cancelled,
                        text: "cancelled".into(),
                        full_output_blob: None,
                        duration_ms: 0,
                    }),
                    emit,
                )?;
                continue;
            }
            if self.tool_calls >= self.config.limits.tool_calls {
                self.append(
                    Event::ToolResult(ToolResult {
                        tool_use_id: id,
                        status: ToolStatus::NotRun,
                        text: "not run: the tool-call limit is reached".into(),
                        full_output_blob: None,
                        duration_ms: 0,
                    }),
                    emit,
                )?;
                self.end_turn(
                    TurnEndReason::Budget,
                    Some("the tool-call limit is reached".into()),
                    emit,
                )?;
                return Ok(Some(ExitKind::Limit));
            }
            let parsed = if input_json.is_empty() {
                Ok(serde_json::json!({}))
            } else {
                serde_json::from_str::<serde_json::Value>(&input_json)
            };
            let (input, invalid) = match parsed {
                Ok(v) => (v, false),
                Err(_) => (serde_json::json!({}), true),
            };
            self.append(
                Event::ToolStarted(ToolStarted {
                    tool_use_id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    side_effects: name == "apply_patch" || name == "shell",
                }),
                emit,
            )?;
            self.tool_calls += 1;
            emit(ServerMessage::Live(LiveEvent::Status {
                status: Status::RunningTool { name: name.clone() },
            }));
            let started = Instant::now();
            let key = format!("{name}:{input}");
            let output = if let Some(prev) = self.denied_calls.get(&key) {
                crate::tools::ToolOutput {
                    text: format!("{prev}\nthis call was denied earlier and was not run again"),
                    status_ok: false,
                    denied: true,
                    file_change: None,
                    full_output_blob: None,
                }
            } else if invalid {
                crate::tools::ToolOutput {
                    text: format!(
                        "error: bad_path: the tool input is not valid JSON: {input_json}"
                    ),
                    status_ok: false,
                    denied: false,
                    file_change: None,
                    full_output_blob: None,
                }
            } else if is_gated_tool(&name) {
                if !self.prefix.has_tool(&name) {
                    crate::tools::ToolOutput {
                        text: format!("error: bad_path: unknown tool {name}"),
                        status_ok: false,
                        denied: false,
                        file_change: None,
                        full_output_blob: None,
                    }
                } else {
                    match self.gated_tool(&id, &name, &input, emit)? {
                        Gated::Done(output) => output,
                        Gated::Waiting => {
                            self.pending_tool =
                                Some((id.clone(), name.clone(), input_json.clone()));
                            self.paused_rest = calls[index + 1..].to_vec();
                            return Ok(Some(ExitKind::Waiting));
                        }
                    }
                }
            } else if matches!(name.as_str(), "doc_search" | "doc_lookup") {
                self.run_doc_tool(&name, &input)
            } else if !matches!(name.as_str(), "read" | "grep" | "glob" | "apply_patch") {
                crate::tools::ToolOutput {
                    text: format!("error: bad_path: unknown tool {name}"),
                    status_ok: false,
                    denied: false,
                    file_change: None,
                    full_output_blob: None,
                }
            } else {
                run_tool(&self.project, &self.log, &self.config.limits, &name, &input)
            };
            if let Some(change) = &output.file_change {
                let pre = match &change.pre_image {
                    Some(bytes) => Some(self.log.write_blob(bytes).map_err(|e| e.to_string())?),
                    None => None,
                };
                let hash_after = sha256_hex(&change.after);
                let diff = unified_diff(
                    &change.path,
                    change.pre_image.as_deref().unwrap_or(&[]),
                    &change.after,
                );
                let diff_blob = self
                    .log
                    .write_blob(diff.as_bytes())
                    .map_err(|e| e.to_string())?;
                self.append(
                    Event::FileChanged(FileChange {
                        turn: self.turn,
                        tool_use_id: id.clone(),
                        path: change.path.clone(),
                        pre_image: pre,
                        hash_after,
                        diff_blob,
                        diff: diff.clone(),
                        created_dirs: change.created_dirs.clone(),
                    }),
                    emit,
                )?;
                if let Err(err) = commit_patch(&self.project, change) {
                    self.append(
                        Event::ToolResult(ToolResult {
                            tool_use_id: id,
                            status: ToolStatus::Error,
                            text: err.message,
                            full_output_blob: None,
                            duration_ms: started.elapsed().as_millis() as u64,
                        }),
                        emit,
                    )?;
                    continue;
                }
                // A later failure of the same call is a new failure after the file changed.
                self.last_fail = None;
            }
            let status = if output.status_ok {
                ToolStatus::Ok
            } else if output.denied {
                ToolStatus::Denied
            } else {
                ToolStatus::Error
            };
            if output.denied {
                self.denied_calls
                    .entry(key.clone())
                    .or_insert_with(|| output.text.clone());
            }
            if output.status_ok {
                self.invalid_in_a_row = 0;
                if self
                    .last_ok
                    .as_ref()
                    .is_some_and(|(k, t, _)| k == &key && t == &output.text)
                {
                    self.ok_repeat += 1;
                } else {
                    self.ok_repeat = 1;
                }
                self.last_ok = Some((key, output.text.clone(), name.clone()));
                if name == "apply_patch"
                    && let Some(path) = input["path"].as_str()
                {
                    self.patch_fails.remove(path);
                    self.record_git_status(emit)?;
                }
            } else {
                self.last_ok = None;
                self.ok_repeat = 0;
                if invalid
                    || name != "read" && name != "grep" && name != "glob" && name != "apply_patch"
                {
                    self.invalid_in_a_row += 1;
                } else {
                    self.invalid_in_a_row = 0;
                }
                if self.last_fail.as_ref().is_some_and(|(k, _)| k == &key) {
                    self.end_after_tool(&id, status, &output.text, started, emit)?;
                    self.end_turn(
                        TurnEndReason::Loop,
                        Some("the same call failed twice".into()),
                        emit,
                    )?;
                    return Ok(Some(ExitKind::Limit));
                }
                self.last_fail = Some((key, output.text.clone()));
                if name == "apply_patch"
                    && let Some(path) = input["path"].as_str()
                {
                    let n = self.patch_fails.entry(path.to_string()).or_insert(0);
                    *n += 1;
                    if *n >= 2 {
                        self.end_after_tool(&id, status, &output.text, started, emit)?;
                        self.end_turn(
                            TurnEndReason::Loop,
                            Some("two failed patches on the same file".into()),
                            emit,
                        )?;
                        return Ok(Some(ExitKind::Limit));
                    }
                }
            }
            if self.ok_repeat >= 3 {
                self.end_after_tool(&id, status, &output.text, started, emit)?;
                self.end_turn(
                    TurnEndReason::Loop,
                    Some("the same call succeeded three times with the same result".into()),
                    emit,
                )?;
                return Ok(Some(ExitKind::Limit));
            }
            if self.invalid_in_a_row >= 3 {
                self.end_after_tool(&id, status, &output.text, started, emit)?;
                self.end_turn(
                    TurnEndReason::Loop,
                    Some("three invalid tool calls in a row".into()),
                    emit,
                )?;
                return Ok(Some(ExitKind::Limit));
            }
            self.append(
                Event::ToolResult(ToolResult {
                    tool_use_id: id,
                    status,
                    text: output.text,
                    full_output_blob: output.full_output_blob.clone(),
                    duration_ms: started.elapsed().as_millis() as u64,
                }),
                emit,
            )?;
            if self.cancel.load(Ordering::SeqCst) {
                self.finish_cancel(emit)?;
                return Ok(Some(ExitKind::Cancelled));
            }
        }
        if self.cancel.load(Ordering::SeqCst) {
            self.finish_cancel(emit)?;
            return Ok(Some(ExitKind::Cancelled));
        }
        Ok(None)
    }

    fn end_after_tool(
        &mut self,
        id: &str,
        status: ToolStatus,
        text: &str,
        started: Instant,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        self.append(
            Event::ToolResult(ToolResult {
                tool_use_id: id.to_string(),
                status,
                text: text.to_string(),
                full_output_blob: None,
                duration_ms: started.elapsed().as_millis() as u64,
            }),
            emit,
        )
    }

    fn record_response(
        &mut self,
        call_id: &str,
        ok: &StreamOk,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        let usd = prices::cost(&self.price, &ok.usage);
        self.spent += usd;
        self.note_usage(&ok.usage);
        self.append(
            Event::ModelResponse(ModelResponse {
                call_id: call_id.to_string(),
                message_id: ok.message_id.clone(),
                request_id: ok.request_id.clone(),
                content: ok.content.clone(),
                stop_reason: ok.stop_reason.clone(),
                usage: ok.usage.clone(),
                usd,
            }),
            emit,
        )?;
        emit(ServerMessage::Live(LiveEvent::UsageSnapshot(
            self.snapshot(),
        )));
        Ok(())
    }

    fn record_discard(
        &mut self,
        call_id: &str,
        ok: &StreamOk,
        class: &str,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        let usd = prices::cost(&self.price, &ok.usage);
        self.spent += usd;
        self.append(
            Event::ModelFailed(ModelFailed {
                call_id: call_id.to_string(),
                class: class.to_string(),
                http_status: Some(200),
                error_type: None,
                message: Some(class.to_string()),
                request_id: ok.request_id.clone(),
                retry_after_seconds: None,
                usage: Some(ok.usage.clone()),
                usd,
                estimated: false,
            }),
            emit,
        )
    }

    fn record_fail(
        &mut self,
        call_id: &str,
        fail: &CallFailure,
        reserved: f64,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        let usd = if fail.estimated { reserved } else { 0.0 };
        self.spent += usd;
        self.append(
            Event::ModelFailed(ModelFailed {
                call_id: call_id.to_string(),
                class: fail.class.clone(),
                http_status: fail.http_status,
                error_type: fail.error_type.clone(),
                message: fail.message.clone(),
                request_id: fail.request_id.clone(),
                retry_after_seconds: fail.retry_after_seconds,
                usage: fail.usage.clone(),
                usd,
                estimated: fail.estimated,
            }),
            emit,
        )
    }

    fn finish_cancel(&mut self, emit: &mut dyn FnMut(ServerMessage)) -> Result<(), String> {
        self.end_turn(TurnEndReason::Cancelled, None, emit)
    }

    fn end_turn(
        &mut self,
        reason: TurnEndReason,
        detail: Option<String>,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<(), String> {
        self.append(
            Event::TurnEnded(TurnEnded {
                turn: self.turn,
                reason,
                detail,
            }),
            emit,
        )?;
        emit(ServerMessage::Live(LiveEvent::Status {
            status: Status::Idle,
        }));
        Ok(())
    }

    fn append(&mut self, event: Event, emit: &mut dyn FnMut(ServerMessage)) -> Result<(), String> {
        let env = self
            .log
            .append(self.clock.as_ref(), event, &self.secrets)
            .map_err(|e| e.to_string())?;
        emit(ServerMessage::Durable(Box::new(env)));
        Ok(())
    }

    fn check_limits(
        &mut self,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<Option<ExitKind>, String> {
        if self.model_turns >= self.config.limits.model_turns {
            self.end_turn(
                TurnEndReason::Budget,
                Some("the model-turn limit is reached".into()),
                emit,
            )?;
            return Ok(Some(ExitKind::Limit));
        }
        if let Some(start) = self.wall_started
            && start.elapsed().as_secs() >= self.config.limits.wall_minutes * 60
        {
            self.end_turn(
                TurnEndReason::Budget,
                Some("the wall-time limit is reached".into()),
                emit,
            )?;
            return Ok(Some(ExitKind::Limit));
        }
        if self.spent >= self.config.limits.session_usd * 0.8 {
            emit(ServerMessage::Live(LiveEvent::BudgetWarning {
                limit: LimitKind::SessionUsd,
                used: self.spent,
                max: self.config.limits.session_usd,
            }));
        }
        Ok(None)
    }

    fn note_usage(&mut self, usage: &Usage) {
        self.last_input_total = usage.input_total();
        if self.first_usage {
            self.first_usage = false;
        } else {
            self.cache_read_after_first += usage.cache_read;
            self.input_after_first += usage.input_total();
        }
    }

    fn snapshot(&self) -> UsageSnapshot {
        UsageSnapshot {
            usd: self.spent,
            cache_read_share: if self.input_after_first == 0 {
                None
            } else {
                Some(self.cache_read_after_first as f64 / self.input_after_first as f64)
            },
            context_tokens: self.last_input_total,
            context_limit: self.config.limits.context_tokens,
            usd_limit: self.config.limits.session_usd,
            model_turns: self.model_turns,
            model_turns_limit: self.config.limits.model_turns,
            tool_calls: self.tool_calls,
            tool_calls_limit: self.config.limits.tool_calls,
            ..UsageSnapshot::default()
        }
    }

    fn restore_pending(&mut self) {
        let mut open: Option<(String, String, String)> = None;
        let mut decided = false;
        for env in self.log.events() {
            match &env.event {
                Event::ToolStarted(tool)
                    if matches!(
                        tool.name.as_str(),
                        "web_search"
                            | "web_fetch"
                            | "launch_app"
                            | "mcp_load"
                            | "mcp_dispatch"
                            | "shell"
                    ) || tool.name.starts_with("mcp__") =>
                {
                    open = Some((
                        tool.tool_use_id.clone(),
                        tool.name.clone(),
                        tool.input.to_string(),
                    ));
                    decided = false;
                }
                Event::ToolResult(result) => {
                    if open
                        .as_ref()
                        .is_some_and(|(id, _, _)| id == &result.tool_use_id)
                    {
                        open = None;
                    }
                }
                Event::PermissionDecision(_) => decided = true,
                _ => {}
            }
        }
        let _ = decided;
        self.pending_tool = open;
    }

    fn resume_paused_tool(
        &mut self,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<Option<ExitKind>, String> {
        let Some((id, name, input_json)) = self.pending_tool.clone() else {
            return Ok(None);
        };
        if self.approvals.has_open() {
            return Ok(Some(ExitKind::Waiting));
        }
        self.pending_tool = None;
        let input = serde_json::from_str(&input_json).unwrap_or(serde_json::json!({}));
        let allowed = self.tool_was_allowed(&id);
        let output = if allowed {
            self.run_gated(&name, &input)?
        } else {
            crate::tools::ToolOutput {
                text: "error: denied: this call was not approved".into(),
                status_ok: false,
                denied: true,
                file_change: None,
                full_output_blob: None,
            }
        };
        if output.denied {
            self.denied_calls
                .entry(format!("{name}:{input}"))
                .or_insert_with(|| output.text.clone());
        }
        if matches!(name.as_str(), "web_search" | "web_fetch") && output.status_ok {
            self.approvals.clear_grants();
        }
        self.append(
            Event::ToolResult(ToolResult {
                tool_use_id: id,
                status: if output.status_ok {
                    ToolStatus::Ok
                } else if output.denied {
                    ToolStatus::Denied
                } else {
                    ToolStatus::Error
                },
                text: output.text,
                full_output_blob: output.full_output_blob,
                duration_ms: 0,
            }),
            emit,
        )?;
        if self.cancel.load(Ordering::SeqCst) {
            self.finish_cancel(emit)?;
            return Ok(Some(ExitKind::Cancelled));
        }
        let rest = std::mem::take(&mut self.paused_rest);
        if rest.is_empty() {
            return Ok(None);
        }
        // Remaining calls from the same model response still need to run.
        let fake = StreamOk {
            message_id: String::new(),
            request_id: None,
            content: rest
                .into_iter()
                .map(|(id, name, input_json)| ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                })
                .collect(),
            stop_reason: "tool_use".into(),
            usage: Usage::default(),
        };
        self.run_tools(&fake, emit)
    }

    fn tool_was_allowed(&self, tool_use_id: &str) -> bool {
        let mut request_id = None;
        for env in self.log.events() {
            match &env.event {
                Event::PermissionRequest(request) if request.tool_use_id == tool_use_id => {
                    request_id = Some(request.request_id.clone());
                }
                Event::PermissionDecision(decision)
                    if request_id.as_deref() == Some(decision.request_id.as_str()) =>
                {
                    return decision.decision == Decision::Allow;
                }
                _ => {}
            }
        }
        false
    }

    fn gated_tool(
        &mut self,
        id: &str,
        name: &str,
        input: &serde_json::Value,
        emit: &mut dyn FnMut(ServerMessage),
    ) -> Result<Gated, String> {
        let action = match self.action_for(name, input) {
            Ok(action) => action,
            Err(text) => {
                let denied = text.contains("outside_project")
                    || text.contains("link")
                    || text.contains("protected")
                    || text.contains("hard_linked");
                return Ok(Gated::Done(crate::tools::ToolOutput {
                    text,
                    status_ok: false,
                    denied,
                    file_change: None,
                    full_output_blob: None,
                }));
            }
        };
        match self.ask_approval(id, action, emit)? {
            AskOutcome::Waiting { .. } => Ok(Gated::Waiting),
            AskOutcome::Denied => Ok(Gated::Done(crate::tools::ToolOutput {
                text: "error: denied: this call was not approved".into(),
                status_ok: false,
                denied: true,
                file_change: None,
                full_output_blob: None,
            })),
            AskOutcome::Allowed => Ok(Gated::Done(self.run_gated(name, input)?)),
        }
    }

    fn action_for(
        &self,
        name: &str,
        input: &serde_json::Value,
    ) -> Result<PermissionAction, String> {
        match name {
            "web_search" => {
                let query = input["query"].as_str().unwrap_or("").to_string();
                if query.is_empty() {
                    return Err("error: bad_path: the search query is empty".into());
                }
                Ok(PermissionAction {
                    kind: ActionKind::WebSearch,
                    title: format!("Search: {query}"),
                    program: None,
                    args: vec![query.clone()],
                    cwd: None,
                    url: None,
                    warnings: vec!["The full query is shown. A query can carry text out.".into()],
                })
            }
            "web_fetch" => {
                let url = input["url"].as_str().unwrap_or("").to_string();
                if url.is_empty() {
                    return Err("error: bad_path: the URL is empty".into());
                }
                Ok(PermissionAction {
                    kind: ActionKind::WebFetch,
                    title: format!("Fetch: {url}"),
                    program: None,
                    args: Vec::new(),
                    cwd: None,
                    url: Some(url),
                    warnings: vec![
                        "The full URL is shown. A URL can carry text out. Page text is data."
                            .into(),
                    ],
                })
            }
            "mcp_load" | "mcp_dispatch" => self.mcp_action(name, input),
            name if name.starts_with("mcp__") => self.mcp_action(name, input),
            "shell" => {
                let command = input["command"].as_str().unwrap_or("").trim().to_string();
                if command.is_empty() {
                    return Err("error: bad_path: the command is empty".into());
                }
                // Path rules run before approval, so a refused write is not offered.
                if let Err(err) = check_command(&self.project, &command) {
                    return Err(err.message);
                }
                Ok(command_permission(&command, &self.project.root))
            }
            "launch_app" => {
                let registry = load_registry(&registry_path(&self.homes.roaming))
                    .map_err(|e| format!("error: bad_path: {e}"))?;
                let resolved = resolve_launch(&registry, &self.project, input)
                    .map_err(|e| format!("error: bad_path: {e}"))?;
                Ok(PermissionAction {
                    kind: ActionKind::LaunchApp,
                    title: format!("Launch {}", resolved.exe),
                    program: Some(resolved.exe),
                    args: resolved.args,
                    cwd: Some(self.project.root.to_string_lossy().into_owned()),
                    url: if resolved.target.starts_with("https://") {
                        Some(resolved.target)
                    } else {
                        None
                    },
                    warnings: resolved.warnings,
                })
            }
            _ => Err("error: bad_path: unknown tool".into()),
        }
    }

    fn run_gated(
        &mut self,
        name: &str,
        input: &serde_json::Value,
    ) -> Result<crate::tools::ToolOutput, String> {
        if name == "shell" {
            return Ok(run_command(
                &self.project,
                &self.log,
                &self.config.limits,
                input["command"].as_str().unwrap_or(""),
                &self.cancel,
            ));
        }
        let result = match name {
            "web_search" => search_fixture(input["query"].as_str().unwrap_or("")),
            "web_fetch" => self.fetch_through_helper(input["url"].as_str().unwrap_or("")),
            "mcp_load" => self.run_mcp_load(input),
            "mcp_dispatch" => self.run_mcp_dispatch(input),
            name if name.starts_with("mcp__") => self.run_mcp_qualified(name, input),
            "launch_app" => {
                let registry = load_registry(&registry_path(&self.homes.roaming))?;
                let resolved = resolve_launch(&registry, &self.project, input)?;
                if resolved.outside_workspace {
                    return Ok(crate::tools::ToolOutput {
                        text: "error: denied: the path is outside the workspace".into(),
                        status_ok: false,
                        denied: true,
                        file_change: None,
                        full_output_blob: None,
                    });
                }
                start_app(&resolved.exe, &resolved.args).map(|pid| {
                    format!(
                        "Started {} with arguments {:?}. Process {pid}. The app is not sandboxed.",
                        resolved.exe, resolved.args
                    )
                })
            }
            _ => Err("unknown tool".into()),
        };
        Ok(match result {
            Ok(text) => crate::tools::ToolOutput {
                text,
                status_ok: true,
                denied: false,
                file_change: None,
                full_output_blob: None,
            },
            Err(text) => crate::tools::ToolOutput {
                text: format!("error: {text}"),
                status_ok: false,
                denied: false,
                file_change: None,
                full_output_blob: None,
            },
        })
    }

    fn fetch_through_helper(&mut self, url: &str) -> Result<String, String> {
        let page = if use_helper_process() {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let request = serde_json::json!({"op": "fetch", "url": url}).to_string();
            let line =
                orchestre_win::run_fetch_helper(&exe, &request).map_err(|e| e.to_string())?;
            let value: serde_json::Value =
                serde_json::from_str(&line).map_err(|e| e.to_string())?;
            if value["ok"] != true {
                return Err(value["error"]
                    .as_str()
                    .unwrap_or("fetch failed")
                    .to_string());
            }
            crate::web::FetchOk {
                title: value["title"].as_str().unwrap_or("").to_string(),
                url: value["url"].as_str().unwrap_or("").to_string(),
                extract: value["extract"].as_str().unwrap_or("").to_string(),
                body: value["body"].as_str().unwrap_or("").to_string(),
            }
        } else {
            // Library tests do not ship the helper binary. The product path is the helper.
            fetch_url(url, &LiveNet)?
        };
        let _ = self.log.write_blob(page.body.as_bytes());
        Ok(tool_text(&page))
    }

    fn run_doc_tool(&self, name: &str, input: &serde_json::Value) -> crate::tools::ToolOutput {
        let result = if name == "doc_search" {
            let query = input["query"].as_str().unwrap_or("");
            let krate = input["crate"].as_str();
            let limit = input["limit"].as_u64().unwrap_or(8) as usize;
            crate::docs::search(&self.project.root, &self.homes.local, query, krate, limit)
        } else {
            crate::docs::lookup(
                &self.project.root,
                &self.homes.local,
                input["id"].as_str().unwrap_or(""),
            )
        };
        match result {
            Ok(text) => crate::tools::ToolOutput {
                text,
                status_ok: true,
                denied: false,
                file_change: None,
                full_output_blob: None,
            },
            Err(text) => crate::tools::ToolOutput {
                text,
                status_ok: false,
                denied: false,
                file_change: None,
                full_output_blob: None,
            },
        }
    }

    fn mcp_action(
        &self,
        name: &str,
        input: &serde_json::Value,
    ) -> Result<PermissionAction, String> {
        let (server, tool, arguments) = self.resolve_mcp_call(name, input)?;
        if self
            .mcp_servers
            .iter()
            .any(|item| item.name == server && item.network)
        {
            return Err(
                "error: denied: a server that needs network stays undecided and was not started"
                    .into(),
            );
        }
        if name != "mcp_load" {
            let schema = self
                .mcp_tools
                .iter()
                .find(|item| item.server == server && item.name == tool)
                .map(|item| item.schema.clone())
                .ok_or_else(|| {
                    format!("error: bad_path: load {server}/{tool} before calling it")
                })?;
            validate_arguments(&schema, &arguments)?;
        }
        let real = if name == "mcp_load" {
            format!("{server} schema")
        } else {
            format!("{server}/{tool}")
        };
        Ok(PermissionAction {
            kind: ActionKind::Mcp,
            title: format!("MCP {real} {arguments}"),
            program: self
                .mcp_servers
                .iter()
                .find(|item| item.name == server)
                .map(|item| item.command.to_string_lossy().into_owned()),
            args: vec![real, arguments.to_string()],
            cwd: Some(self.project.root.to_string_lossy().into_owned()),
            url: None,
            warnings: vec![
                "The real MCP tool name is shown. A local server uses the existing spawn path. A server that needs network stays undecided.".into(),
            ],
        })
    }

    fn resolve_mcp_call(
        &self,
        name: &str,
        input: &serde_json::Value,
    ) -> Result<(String, String, serde_json::Value), String> {
        if name == "mcp_load" {
            let server = input["server"].as_str().unwrap_or("").to_string();
            if server.is_empty() {
                return Err("error: bad_path: mcp_load needs a server".into());
            }
            return Ok((server, String::new(), serde_json::json!({})));
        }
        if name == "mcp_dispatch" {
            let server = input["server"].as_str().unwrap_or("").to_string();
            let tool = input["tool"].as_str().unwrap_or("").to_string();
            let arguments = input
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));
            if server.is_empty() || tool.is_empty() {
                return Err("error: bad_path: mcp_dispatch needs server and tool".into());
            }
            return Ok((server, tool, arguments));
        }
        let rest = name.strip_prefix("mcp__").unwrap_or(name);
        let Some((server, tool)) = rest.split_once("__") else {
            return Err("error: bad_path: MCP tool name is not server and tool".into());
        };
        Ok((server.to_string(), tool.to_string(), input.clone()))
    }

    fn run_mcp_load(&mut self, input: &serde_json::Value) -> Result<String, String> {
        let server_name = input["server"].as_str().unwrap_or("");
        let server = self
            .mcp_servers
            .iter()
            .find(|item| item.name == server_name)
            .cloned()
            .ok_or_else(|| format!("error: bad_path: unknown MCP server {server_name}"))?;
        if server.network {
            return Err(
                "error: denied: a server that needs network stays undecided and was not started"
                    .into(),
            );
        }
        let mut client = McpClient::start(&server, &self.project.root)?;
        let tools = client.list_tools(&server.name)?;
        self.mcp_clients.insert(server.name.clone(), client);
        for tool in &tools {
            if !self
                .mcp_tools
                .iter()
                .any(|known| known.qualified == tool.qualified)
            {
                self.mcp_tools.push(tool.clone());
            }
        }
        serde_json::to_string(
            &tools
                .iter()
                .map(|tool| {
                    serde_json::json!({
                        "server": tool.server,
                        "tool": tool.name,
                        "description": tool.description,
                        "schema": tool.schema,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string())
    }

    fn run_mcp_dispatch(&mut self, input: &serde_json::Value) -> Result<String, String> {
        let server = input["server"].as_str().unwrap_or("");
        let tool = input["tool"].as_str().unwrap_or("");
        let arguments = input
            .get("arguments")
            .cloned()
            .unwrap_or(serde_json::json!({}));
        self.call_mcp(server, tool, &arguments)
    }

    fn run_mcp_qualified(
        &mut self,
        name: &str,
        input: &serde_json::Value,
    ) -> Result<String, String> {
        let (server, tool, arguments) = self.resolve_mcp_call(name, input)?;
        self.call_mcp(&server, &tool, &arguments)
    }

    fn call_mcp(
        &mut self,
        server: &str,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<String, String> {
        let schema = self
            .mcp_tools
            .iter()
            .find(|item| item.server == server && item.name == tool)
            .map(|item| item.schema.clone())
            .ok_or_else(|| format!("error: bad_path: unknown MCP tool {server}/{tool}"))?;
        validate_arguments(&schema, arguments)?;
        if !self.mcp_clients.contains_key(server) {
            let spec = self
                .mcp_servers
                .iter()
                .find(|item| item.name == server)
                .cloned()
                .ok_or_else(|| format!("error: bad_path: unknown MCP server {server}"))?;
            let client = McpClient::start(&spec, &self.project.root)?;
            self.mcp_clients.insert(server.to_string(), client);
        }
        let client = self
            .mcp_clients
            .get_mut(server)
            .ok_or_else(|| "error: mcp: server is not running".to_string())?;
        client.call(tool, arguments)
    }

    fn restore_mcp_tools(&mut self) {
        if self.mcp_mode != McpMode::Dispatch {
            return;
        }
        for env in self.log.events() {
            let Event::ToolResult(result) = &env.event else {
                continue;
            };
            let Ok(rows) = serde_json::from_str::<Vec<serde_json::Value>>(&result.text) else {
                continue;
            };
            for row in rows {
                let server = row["server"].as_str().unwrap_or("").to_string();
                let name = row["tool"].as_str().unwrap_or("").to_string();
                if server.is_empty() || name.is_empty() {
                    continue;
                }
                let qualified = crate::mcp::qualified_name(&server, &name);
                if self
                    .mcp_tools
                    .iter()
                    .any(|tool| tool.qualified == qualified)
                {
                    continue;
                }
                self.mcp_tools.push(ListedTool {
                    server,
                    name,
                    qualified,
                    description: row["description"].as_str().unwrap_or("").to_string(),
                    schema: row.get("schema").cloned().unwrap_or(serde_json::json!({})),
                });
            }
        }
    }

    fn recompute(&mut self) {
        let events = self.log.events().to_vec();
        let mut started = std::collections::HashMap::new();
        for env in events {
            match env.event {
                Event::UserMessage(msg) => self.turn = self.turn.max(msg.turn),
                Event::ModelRequest(_) => self.model_turns += 1,
                Event::ModelResponse(resp) => {
                    self.spent += resp.usd;
                    self.note_usage(&resp.usage);
                }
                Event::ModelFailed(fail) => self.spent += fail.usd,
                Event::ToolStarted(tool) => {
                    self.tool_calls += 1;
                    started.insert(tool.tool_use_id, format!("{}:{}", tool.name, tool.input));
                }
                Event::ToolResult(result) if result.status == ToolStatus::Denied => {
                    if let Some(key) = started.get(&result.tool_use_id) {
                        self.denied_calls.entry(key.clone()).or_insert(result.text);
                    }
                }
                Event::BudgetRaised(b) => match b.limit {
                    LimitKind::SessionUsd => self.config.limits.session_usd = b.new,
                    LimitKind::ModelTurns => self.config.limits.model_turns = b.new as u64,
                    LimitKind::ToolCalls => self.config.limits.tool_calls = b.new as u64,
                    LimitKind::WallMinutes => self.config.limits.wall_minutes = b.new as u64,
                    LimitKind::ContextTokens => self.config.limits.context_tokens = b.new as u64,
                },
                _ => {}
            }
        }
    }

    fn take_reject_notes(&self) -> Vec<String> {
        match self.log.events().iter().rev().find_map(|e| match &e.event {
            Event::TurnRejected(_) | Event::UserMessage(_) => Some(&e.event),
            _ => None,
        }) {
            Some(Event::TurnRejected(rej)) => vec![format!(
                "The last turn was rejected. Restored files: {}.",
                rej.restored.join(", ")
            )],
            _ => Vec::new(),
        }
    }

    fn restore_turn(&self, turn: u32) -> Result<Restore, String> {
        let mut restored = Vec::new();
        let mut left = Vec::new();
        let mut created = Vec::new();
        let changes: Vec<FileChange> = self
            .log
            .events()
            .iter()
            .filter_map(|e| match &e.event {
                Event::FileChanged(c) if c.turn == turn => Some(c.clone()),
                _ => None,
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        for change in changes.iter().rev() {
            if !seen.insert(change.path.clone()) {
                continue;
            }
            let full = self
                .project
                .root
                .join(change.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            let current = std::fs::read(&full).ok();
            let current_hash = current.as_ref().map(|b| sha256_hex(b));
            if current_hash.as_deref() != Some(change.hash_after.as_str()) {
                left.push(orchestre_protocol::KeptFile {
                    path: change.path.clone(),
                    reason: "the file changed after the agent wrote it".into(),
                    saved_copy: change.pre_image.clone(),
                });
                continue;
            }
            if let Some(pre) = &change.pre_image {
                let bytes = self.log.read_blob(pre).map_err(|e| e.to_string())?;
                std::fs::write(&full, bytes).map_err(|e| e.to_string())?;
                restored.push(change.path.clone());
            } else {
                created.push(change.path.clone());
                restored.push(change.path.clone());
            }
        }
        Ok((restored, left, created))
    }
}

fn workspace_lock_name(workspace: &Path) -> String {
    let canon = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    format!("{}.lock", sha256_hex(canon.to_string_lossy().as_bytes()))
}

fn read_instructions(workspace: &Path, cap: u64) -> Option<String> {
    // A trusted folder still must not load instruction text through a link.
    let text = crate::paths::read_project_text(workspace, "AGENTS.md").ok()?;
    if text.len() as u64 <= cap {
        Some(text)
    } else {
        let mut cut = cap as usize;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let slice = &text[..cut];
        let slice = slice.rsplit_once('\n').map(|(a, _)| a).unwrap_or(slice);
        Some(format!("{slice}\n[instructions cut at the size limit]"))
    }
}

fn is_gated_tool(name: &str) -> bool {
    matches!(
        name,
        "web_search" | "web_fetch" | "launch_app" | "mcp_load" | "mcp_dispatch" | "shell"
    ) || name.starts_with("mcp__")
}

fn mcp_extra_tools(
    mode: McpMode,
    servers: &[McpServer],
    tools: &[ListedTool],
) -> Vec<serde_json::Value> {
    if servers.is_empty() {
        return Vec::new();
    }
    match mode {
        McpMode::Deferred => deferred_tool_schemas(tools),
        McpMode::Dispatch => dispatch_tool_schemas(),
    }
}

fn tools_from_prefix(prefix: &Prefix) -> Vec<ListedTool> {
    let mut tools = Vec::new();
    for tool in &prefix.tools {
        let Some(name) = tool["name"].as_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix("mcp__") else {
            continue;
        };
        let Some((server, tool_name)) = rest.split_once("__") else {
            continue;
        };
        tools.push(ListedTool {
            server: server.to_string(),
            name: tool_name.to_string(),
            qualified: name.to_string(),
            description: tool["description"].as_str().unwrap_or("").to_string(),
            schema: tool
                .get("input_schema")
                .cloned()
                .unwrap_or(serde_json::json!({"type": "object"})),
        });
    }
    tools
}

fn clip_git_text(output: &GitOutput) -> String {
    let mut text = String::new();
    if !output.stdout.trim().is_empty() {
        text.push_str(output.stdout.trim_end());
    }
    if !output.stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(output.stderr.trim_end());
    }
    const LIMIT: usize = 4000;
    if text.len() > LIMIT {
        text.truncate(LIMIT);
        text.push_str("\n[git output cut]");
    }
    text
}

pub fn load_api_key(store: &dyn CredentialStore, target: &str) -> Result<String, String> {
    match store.get(target) {
        Ok(Some(key)) if !key.is_empty() => Ok(key),
        Ok(_) => Err("no API key is stored. Run `orchestre key set`.".into()),
        Err(err) => Err(format!("the API key could not be read: {err}")),
    }
}

pub fn default_engine_homes() -> Homes {
    default_homes()
}

pub fn default_key_store() -> Box<dyn CredentialStore> {
    default_store()
}
