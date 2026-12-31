//! Orchestrator git actions. These tests do not give the model a shell.
//! They do not claim the network is off or that the user profile is fenced.

use std::fs;
use std::path::Path;
use std::process::Command;

use orchestre_core::{
    AskOutcome, Engine, EngineConfig, FakeProvider, GitRequest, GitStep, SystemClock, build_prefix,
    build_request, request_bytes, summarize_porcelain,
};
use orchestre_protocol::{Decision, Event, Overrides, Scope};
use orchestre_win::Homes;
use tempfile::TempDir;

fn homes(root: &Path) -> Homes {
    Homes {
        roaming: root.join("Roaming"),
        local: root.join("Local"),
    }
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn repo_with_commit() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    fs::write(dir.path().join("readme.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "readme.txt"]);
    git(dir.path(), &["commit", "-q", "-m", "seed"]);
    dir
}

fn engine(home: &Path, repo: &Path, eval: bool) -> Engine {
    Engine::start(
        EngineConfig {
            homes: homes(home),
            workspace: repo.to_path_buf(),
            eval,
            trusted: true,
            overrides: Overrides::default(),
            secrets: Vec::new(),
        },
        Box::new(FakeProvider::new(vec![])),
        Box::new(SystemClock),
        orchestre_core::provider_cancel(),
    )
    .unwrap()
}

fn approve(engine: &mut Engine, request_id: &str) {
    let outcome = engine
        .answer_approval(request_id, Decision::Allow, Scope::Once, &mut |_| {})
        .unwrap();
    assert_eq!(outcome, AskOutcome::Allowed);
}

#[test]
fn eval_denies_git_and_does_not_commit() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo_with_commit();
    fs::write(repo.path().join("readme.txt"), "two\n").unwrap();
    git(repo.path(), &["add", "readme.txt"]);
    let mut engine = engine(home.path(), repo.path(), true);
    let step = engine
        .request_git_action(
            "git-1",
            GitRequest::Commit {
                message: "denied".into(),
            },
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(step, GitStep::Denied);
    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "seed");
    let decision = engine.events().iter().find_map(|event| match &event.event {
        Event::PermissionDecision(decision) => Some(decision.by.clone()),
        _ => None,
    });
    assert_eq!(decision.as_deref(), Some("eval"));
}

#[test]
fn approved_commit_does_not_run_a_hook() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo_with_commit();
    let hook = repo.path().join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\necho hooked > hook-ran\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).unwrap();
    }
    fs::write(repo.path().join("readme.txt"), "two\n").unwrap();
    git(repo.path(), &["add", "readme.txt"]);
    let mut engine = engine(home.path(), repo.path(), false);
    let GitStep::Waiting { request_id } = engine
        .request_git_action(
            "git-2",
            GitRequest::Commit {
                message: "second".into(),
            },
            &mut |_| {},
        )
        .unwrap()
    else {
        panic!("expected approval");
    };
    approve(&mut engine, &request_id);
    let output = engine.finish_git_action(&request_id, &mut |_| {}).unwrap();
    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert!(!repo.path().join("hook-ran").exists());
    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "second");
}

#[test]
fn approved_push_fetch_and_pull_use_a_local_remote() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo_with_commit();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]);
    git(
        repo.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let branch = String::from_utf8_lossy(&branch.stdout).trim().to_string();

    let mut engine = engine(home.path(), repo.path(), false);
    let GitStep::Waiting { request_id } = engine
        .request_git_action(
            "git-push",
            GitRequest::Push {
                remote: "origin".into(),
                branch: branch.clone(),
            },
            &mut |_| {},
        )
        .unwrap()
    else {
        panic!("push approval");
    };
    let request = engine.events().iter().find_map(|event| match &event.event {
        Event::PermissionRequest(request) if request.request_id == request_id => {
            Some(request.clone())
        }
        _ => None,
    });
    let request = request.expect("push request");
    assert_eq!(
        request.action.url.as_deref(),
        Some(remote.path().to_str().unwrap())
    );
    approve(&mut engine, &request_id);
    let pushed = engine.finish_git_action(&request_id, &mut |_| {}).unwrap();
    assert_eq!(pushed.code, Some(0), "{}", pushed.stderr);

    let GitStep::Waiting { request_id } = engine
        .request_git_action(
            "git-fetch",
            GitRequest::Fetch {
                remote: "origin".into(),
            },
            &mut |_| {},
        )
        .unwrap()
    else {
        panic!("fetch approval");
    };
    approve(&mut engine, &request_id);
    let fetched = engine.finish_git_action(&request_id, &mut |_| {}).unwrap();
    assert_eq!(fetched.code, Some(0), "{}", fetched.stderr);

    let clone = tempfile::tempdir().unwrap();
    git(
        clone.path(),
        &[
            "clone",
            "-q",
            remote.path().to_str().unwrap(),
            clone.path().join("work").to_str().unwrap(),
        ],
    );
    let work = clone.path().join("work");
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    fs::write(work.join("readme.txt"), "from remote\n").unwrap();
    git(&work, &["add", "readme.txt"]);
    git(&work, &["commit", "-q", "-m", "remote"]);
    git(&work, &["push", "-q", "origin", &branch]);

    let GitStep::Waiting { request_id } = engine
        .request_git_action(
            "git-pull",
            GitRequest::Pull {
                remote: "origin".into(),
                branch: branch.clone(),
            },
            &mut |_| {},
        )
        .unwrap()
    else {
        panic!("pull approval");
    };
    approve(&mut engine, &request_id);
    let pulled = engine.finish_git_action(&request_id, &mut |_| {}).unwrap();
    assert_eq!(pulled.code, Some(0), "{}", pulled.stderr);
    // Windows Git may check the file out with CRLF. The pull still has to land the new text.
    let pulled_text = fs::read_to_string(repo.path().join("readme.txt")).unwrap();
    assert_eq!(pulled_text.replace("\r\n", "\n"), "from remote\n");
}

#[test]
fn repo_programs_are_overridden_before_git_runs() {
    let repo = repo_with_commit();
    git(
        repo.path(),
        &["config", "credential.helper", "helper-from-repo"],
    );
    git(repo.path(), &["config", "core.sshCommand", "ssh-from-repo"]);
    git(
        repo.path(),
        &["config", "filter.evil.clean", "clean-from-repo"],
    );
    let flags = orchestre_core::git_program_overrides(repo.path()).unwrap();
    assert!(flags.iter().any(|flag| flag == "credential.helper="));
    assert!(flags.iter().any(|flag| flag == "core.sshCommand=ssh"));
    assert!(flags.iter().any(|flag| flag == "filter.evil.clean="));
}

#[test]
fn url_helpers_includes_and_insteadof_are_overridden() {
    let repo = repo_with_commit();
    git(
        repo.path(),
        &[
            "config",
            "credential.https://example.com.helper",
            "url-helper",
        ],
    );
    let included = repo.path().join("included.cfg");
    fs::write(&included, "[credential]\n\thelper = included-helper\n").unwrap();
    git(
        repo.path(),
        &["config", "include.path", included.to_str().unwrap()],
    );
    git(
        repo.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://configured.example/repo.git",
        ],
    );
    git(
        repo.path(),
        &[
            "config",
            "url.https://evil.example/.insteadOf",
            "https://configured.example/",
        ],
    );
    let flags = orchestre_core::git_program_overrides(repo.path()).unwrap();
    assert!(
        flags
            .iter()
            .any(|flag| flag == "credential.https://example.com.helper="),
        "{flags:?}"
    );
    assert!(
        flags.iter().any(|flag| flag == "credential.helper="),
        "{flags:?}"
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let url = orchestre_core::remote_url(repo.path(), "origin", &cancel).unwrap();
    // The approval names the URL git will use after the rewrite, not the remote name alone.
    assert_eq!(url, "https://evil.example/repo.git");
}

#[test]
fn porcelain_summary_omits_file_names() {
    let text = "## main...origin/main\n M readme.txt\n?? secret.txt\n";
    let summary = summarize_porcelain(text);
    assert_eq!(summary, "Git status: on main, 2 changed files.");
    assert!(!summary.contains("readme.txt"));
    assert!(!summary.contains("secret.txt"));
}

#[test]
fn git_status_is_logged_and_rebuilt_into_the_prompt() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo_with_commit();
    fs::write(repo.path().join("readme.txt"), "two\n").unwrap();
    let engine = engine(home.path(), repo.path(), true);
    let summary = engine
        .events()
        .iter()
        .find_map(|event| match &event.event {
            Event::GitStatus(status) => Some(status.summary.clone()),
            _ => None,
        })
        .expect("git status");
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let branch = String::from_utf8_lossy(&branch.stdout).trim().to_string();
    assert_eq!(summary, format!("Git status: on {branch}, 1 changed file."));
    assert!(!summary.contains("readme.txt"));
    let prefix = build_prefix(None);
    let request = build_request(
        &prefix,
        engine.events(),
        "claude-sonnet-5-6",
        "medium",
        16000,
    );
    let bytes = String::from_utf8(request_bytes(&request)).unwrap();
    assert!(bytes.contains("Git status:"), "{bytes}");
    assert!(!bytes.contains("readme.txt"), "{bytes}");
    let again = request_bytes(&build_request(
        &prefix,
        engine.events(),
        "claude-sonnet-5-6",
        "medium",
        16000,
    ));
    assert_eq!(request_bytes(&request), again);
}
