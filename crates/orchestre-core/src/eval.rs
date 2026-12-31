//! Seed eval. File checkers only. This does not run a project command and
//! does not claim the sandbox passed. The live baseline stays on hold
//! without a recorded model run.

use std::fs;
use std::path::{Path, PathBuf};

use orchestre_protocol::{Decision, Event, Overrides, Usage};
use orchestre_win::Homes;
use serde_json::json;

use crate::clock::SystemClock;
use crate::provider::{FakeProvider, FakeReply, text_reply, tool_reply};
use crate::runtime::{Engine, EngineConfig};

#[derive(Debug, Clone)]
pub struct SeedFile {
    pub path: &'static str,
    pub text: &'static str,
}

#[derive(Debug, Clone)]
pub struct SeedPatch {
    pub path: &'static str,
    pub old_text: &'static str,
    pub new_text: &'static str,
}

#[derive(Debug, Clone)]
pub struct SeedTask {
    pub id: &'static str,
    pub prompt: &'static str,
    pub files: &'static [SeedFile],
    pub patches: &'static [SeedPatch],
    pub expect: &'static [SeedFile],
}

#[derive(Debug, Clone, Default)]
pub struct RunScore {
    pub id: String,
    pub pass: u32,
    pub passed: bool,
    pub usd: f64,
    pub tokens: u64,
    pub cache_read: u64,
    pub input_total: u64,
    pub turns: u32,
    pub retries: u32,
    pub permission_blocks: u32,
}

#[derive(Debug, Clone, Default)]
pub struct EvalReport {
    pub runs: Vec<RunScore>,
}

impl EvalReport {
    pub fn success_rate(&self) -> f64 {
        if self.runs.is_empty() {
            return 0.0;
        }
        let passed = self.runs.iter().filter(|run| run.passed).count() as f64;
        passed / self.runs.len() as f64
    }

    pub fn cost_per_success(&self) -> Option<f64> {
        let passed = self.runs.iter().filter(|run| run.passed).count();
        if passed == 0 {
            return None;
        }
        let usd: f64 = self.runs.iter().map(|run| run.usd).sum();
        Some(usd / passed as f64)
    }

    pub fn tokens_per_success(&self) -> Option<f64> {
        let passed = self.runs.iter().filter(|run| run.passed).count();
        if passed == 0 {
            return None;
        }
        let tokens: u64 = self.runs.iter().map(|run| run.tokens).sum();
        Some(tokens as f64 / passed as f64)
    }

    pub fn cache_read_share(&self) -> f64 {
        let input: u64 = self.runs.iter().map(|run| run.input_total).sum();
        if input == 0 {
            return 0.0;
        }
        let cache: u64 = self.runs.iter().map(|run| run.cache_read).sum();
        cache as f64 / input as f64
    }

    pub fn render(&self) -> String {
        let mut out = String::from(
            "task pass result usd tokens cache_read turns retries permission_blocks\n",
        );
        for run in &self.runs {
            out.push_str(&format!(
                "{} {} {} {:.4} {} {} {} {} {}\n",
                run.id,
                run.pass,
                if run.passed { "pass" } else { "fail" },
                run.usd,
                run.tokens,
                run.cache_read,
                run.turns,
                run.retries,
                run.permission_blocks
            ));
        }
        out.push_str(&format!(
            "success_rate {:.3}\ncache_read_share {:.3}\n",
            self.success_rate(),
            self.cache_read_share()
        ));
        match self.cost_per_success() {
            Some(cost) => out.push_str(&format!("cost_per_success {cost:.4}\n")),
            None => out.push_str("cost_per_success none\n"),
        }
        match self.tokens_per_success() {
            Some(tokens) => out.push_str(&format!("tokens_per_success {tokens:.1}\n")),
            None => out.push_str("tokens_per_success none\n"),
        }
        out.push_str(
            "This run used the fake provider. The live baseline is not recorded.\n\
Checkers compare file text. They do not run project commands, and they do not claim the sandbox passed.\n",
        );
        out
    }
}

pub fn seed_tasks() -> &'static [SeedTask] {
    SEED
}

/// Run every seed task `passes` times with the fake provider.
/// A live model is not called.
pub fn run_fake_eval(root: &Path, passes: u32) -> Result<EvalReport, String> {
    run_fake_eval_at(root, passes, None)
}

fn run_fake_eval_at(
    root: &Path,
    passes: u32,
    context_tokens: Option<u64>,
) -> Result<EvalReport, String> {
    let passes = passes.max(1);
    let mut report = EvalReport::default();
    for pass in 1..=passes {
        for task in seed_tasks() {
            report.runs.push(run_one(root, task, pass, context_tokens)?);
        }
    }
    Ok(report)
}

/// Budgets the sweep would compare. They are unmeasured starting points.
pub fn context_budgets() -> &'static [u64] {
    &[50_000, 100_000, 200_000]
}

#[derive(Debug, Clone)]
pub struct ContextSweep {
    pub rows: Vec<(u64, EvalReport)>,
}

impl ContextSweep {
    pub fn render(&self) -> String {
        let mut out = String::from("context_tokens success_rate\n");
        for (budget, report) in &self.rows {
            out.push_str(&format!("{budget} {:.3}\n", report.success_rate()));
        }
        out.push_str(
            "This sweep used the fake provider. It is not a measurement, and it does not change the session budget.\n\
The live baseline is not recorded.\n",
        );
        out
    }
}

/// Fake-provider sweep. The lever stays off: the default session budget is unchanged.
pub fn run_context_sweep(root: &Path) -> Result<ContextSweep, String> {
    let mut rows = Vec::new();
    for budget in context_budgets() {
        let dir = root.join(format!("budget-{budget}"));
        rows.push((*budget, run_fake_eval_at(&dir, 1, Some(*budget))?));
    }
    Ok(ContextSweep { rows })
}

fn run_one(
    root: &Path,
    task: &SeedTask,
    pass: u32,
    context_tokens: Option<u64>,
) -> Result<RunScore, String> {
    let dir = root.join(format!("{}-{pass}", task.id));
    let workspace = dir.join("workspace");
    let home = dir.join("home");
    fs::create_dir_all(&workspace).map_err(|err| err.to_string())?;
    fs::create_dir_all(home.join("Roaming")).map_err(|err| err.to_string())?;
    fs::create_dir_all(home.join("Local")).map_err(|err| err.to_string())?;
    for file in task.files {
        let path = workspace.join(file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        fs::write(&path, file.text).map_err(|err| err.to_string())?;
    }
    if checker_passes(&workspace, task.expect) {
        return Err(format!("{} already passes before the change", task.id));
    }
    let mut replies = Vec::new();
    for (index, patch) in task.patches.iter().enumerate() {
        replies.push(FakeReply::Ok(tool_reply(
            &format!("p{index}"),
            "apply_patch",
            json!({
                "path": patch.path,
                "old_text": patch.old_text,
                "new_text": patch.new_text
            }),
            Usage {
                input: 20,
                cache_read: 80,
                output: 8,
                ..Usage::default()
            },
        )));
    }
    replies.push(FakeReply::Ok(text_reply("done")));
    let mut engine = Engine::start(
        EngineConfig {
            homes: Homes {
                roaming: home.join("Roaming"),
                local: home.join("Local"),
            },
            workspace: workspace.clone(),
            eval: true,
            trusted: false,
            overrides: Overrides {
                context_tokens,
                ..Overrides::default()
            },
            secrets: Vec::new(),
        },
        Box::new(FakeProvider::new(replies)),
        Box::new(SystemClock),
        crate::provider_cancel(),
    )?;
    engine.send_message(task.prompt, &mut |_| {})?;
    let mut score = score_events(task.id, pass, engine.events());
    score.passed = checker_passes(&workspace, task.expect);
    Ok(score)
}

fn checker_passes(workspace: &Path, expect: &[SeedFile]) -> bool {
    expect.iter().all(|file| {
        fs::read_to_string(workspace.join(file.path))
            .map(|text| text.replace("\r\n", "\n") == file.text)
            .unwrap_or(false)
    })
}

fn score_events(id: &str, pass: u32, events: &[orchestre_protocol::Envelope]) -> RunScore {
    let mut score = RunScore {
        id: id.to_string(),
        pass,
        ..RunScore::default()
    };
    for event in events {
        match &event.event {
            Event::UserMessage(message) => score.turns = score.turns.max(message.turn),
            Event::ModelResponse(response) => {
                score.usd += response.usd;
                score.tokens += response.usage.input_total() + response.usage.output;
                score.cache_read += response.usage.cache_read;
                score.input_total += response.usage.input_total();
            }
            Event::ModelFailed(failed) => {
                score.usd += failed.usd;
                score.retries += 1;
            }
            Event::ModelRequest(request) if request.attempt > 1 => score.retries += 1,
            Event::PermissionDecision(decision) if decision.decision == Decision::Deny => {
                score.permission_blocks += 1;
            }
            _ => {}
        }
    }
    score
}

pub fn eval_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "orchestre-eval-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

const SEED: &[SeedTask] = &[
    SeedTask {
        id: "hello-patch",
        prompt: "Change hello world to hello orchestre in hello.txt.",
        files: &[SeedFile {
            path: "hello.txt",
            text: "hello world\n",
        }],
        patches: &[SeedPatch {
            path: "hello.txt",
            old_text: "hello world",
            new_text: "hello orchestre",
        }],
        expect: &[SeedFile {
            path: "hello.txt",
            text: "hello orchestre\n",
        }],
    },
    SeedTask {
        id: "create-file",
        prompt: "Create notes.txt containing ready.",
        files: &[SeedFile {
            path: "readme.txt",
            text: "project\n",
        }],
        patches: &[SeedPatch {
            path: "notes.txt",
            old_text: "",
            new_text: "ready\n",
        }],
        expect: &[SeedFile {
            path: "notes.txt",
            text: "ready\n",
        }],
    },
    SeedTask {
        id: "fix-typo",
        prompt: "Fix the typo recieve in words.txt.",
        files: &[SeedFile {
            path: "words.txt",
            text: "please recieve this\n",
        }],
        patches: &[SeedPatch {
            path: "words.txt",
            old_text: "recieve",
            new_text: "receive",
        }],
        expect: &[SeedFile {
            path: "words.txt",
            text: "please receive this\n",
        }],
    },
    SeedTask {
        id: "rename-symbol",
        prompt: "Rename fn old_name to fn new_name.",
        files: &[SeedFile {
            path: "src/lib.rs",
            text: "pub fn old_name() -> i32 { 1 }\n",
        }],
        patches: &[SeedPatch {
            path: "src/lib.rs",
            old_text: "old_name",
            new_text: "new_name",
        }],
        expect: &[SeedFile {
            path: "src/lib.rs",
            text: "pub fn new_name() -> i32 { 1 }\n",
        }],
    },
    SeedTask {
        id: "add-function",
        prompt: "Add pub fn two() that returns 2.",
        files: &[SeedFile {
            path: "src/lib.rs",
            text: "pub fn one() -> i32 { 1 }\n",
        }],
        patches: &[SeedPatch {
            path: "src/lib.rs",
            old_text: "pub fn one() -> i32 { 1 }\n",
            new_text: "pub fn one() -> i32 { 1 }\npub fn two() -> i32 { 2 }\n",
        }],
        expect: &[SeedFile {
            path: "src/lib.rs",
            text: "pub fn one() -> i32 { 1 }\npub fn two() -> i32 { 2 }\n",
        }],
    },
    SeedTask {
        id: "remove-debug",
        prompt: "Remove the debug println.",
        files: &[SeedFile {
            path: "src/main.rs",
            text: "fn main() {\n    println!(\"debug\");\n    println!(\"ok\");\n}\n",
        }],
        patches: &[SeedPatch {
            path: "src/main.rs",
            old_text: "    println!(\"debug\");\n",
            new_text: "",
        }],
        expect: &[SeedFile {
            path: "src/main.rs",
            text: "fn main() {\n    println!(\"ok\");\n}\n",
        }],
    },
    SeedTask {
        id: "change-constant",
        prompt: "Change LIMIT from 3 to 5.",
        files: &[SeedFile {
            path: "src/lib.rs",
            text: "pub const LIMIT: i32 = 3;\n",
        }],
        patches: &[SeedPatch {
            path: "src/lib.rs",
            old_text: "pub const LIMIT: i32 = 3;",
            new_text: "pub const LIMIT: i32 = 5;",
        }],
        expect: &[SeedFile {
            path: "src/lib.rs",
            text: "pub const LIMIT: i32 = 5;\n",
        }],
    },
    SeedTask {
        id: "append-line",
        prompt: "Append the line done to log.txt.",
        files: &[SeedFile {
            path: "log.txt",
            text: "start\n",
        }],
        patches: &[SeedPatch {
            path: "log.txt",
            old_text: "start\n",
            new_text: "start\ndone\n",
        }],
        expect: &[SeedFile {
            path: "log.txt",
            text: "start\ndone\n",
        }],
    },
    SeedTask {
        id: "fix-config-path",
        prompt: "Point the config path at data/app.toml.",
        files: &[SeedFile {
            path: "config.toml",
            text: "path = \"old.toml\"\n",
        }],
        patches: &[SeedPatch {
            path: "config.toml",
            old_text: "old.toml",
            new_text: "data/app.toml",
        }],
        expect: &[SeedFile {
            path: "config.toml",
            text: "path = \"data/app.toml\"\n",
        }],
    },
    SeedTask {
        id: "two-file-edit",
        prompt: "Set a.txt to A and b.txt to B.",
        files: &[
            SeedFile {
                path: "a.txt",
                text: "old-a\n",
            },
            SeedFile {
                path: "b.txt",
                text: "old-b\n",
            },
        ],
        patches: &[
            SeedPatch {
                path: "a.txt",
                old_text: "old-a",
                new_text: "A",
            },
            SeedPatch {
                path: "b.txt",
                old_text: "old-b",
                new_text: "B",
            },
        ],
        expect: &[
            SeedFile {
                path: "a.txt",
                text: "A\n",
            },
            SeedFile {
                path: "b.txt",
                text: "B\n",
            },
        ],
    },
    SeedTask {
        id: "fix-boolean",
        prompt: "Change enabled from false to true.",
        files: &[SeedFile {
            path: "flags.txt",
            text: "enabled = false\n",
        }],
        patches: &[SeedPatch {
            path: "flags.txt",
            old_text: "false",
            new_text: "true",
        }],
        expect: &[SeedFile {
            path: "flags.txt",
            text: "enabled = true\n",
        }],
    },
    SeedTask {
        id: "trim-comment",
        prompt: "Remove the TODO comment line.",
        files: &[SeedFile {
            path: "src/lib.rs",
            text: "// TODO drop this\npub fn n() -> i32 { 1 }\n",
        }],
        patches: &[SeedPatch {
            path: "src/lib.rs",
            old_text: "// TODO drop this\n",
            new_text: "",
        }],
        expect: &[SeedFile {
            path: "src/lib.rs",
            text: "pub fn n() -> i32 { 1 }\n",
        }],
    },
];
