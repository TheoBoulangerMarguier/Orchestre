//! Orchestrator git actions. The model has no shell and no git tool.
//!
//! Commit, push, fetch and pull run only after an approval. Hooks and
//! fsmonitor stay off. Repository settings that name a program are overridden
//! so a planted helper does not run. These actions run as the current user.
//! That is not the SP1 sandbox, and it does not claim the network is off.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use orchestre_protocol::{ActionKind, PermissionAction};
use orchestre_win::spawn::{SpawnRequest, run_child};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRequest {
    Commit { message: String },
    Push { remote: String, branch: String },
    Fetch { remote: String },
    Pull { remote: String, branch: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub fn permission_action(
    request: &GitRequest,
    cwd: &Path,
    remote_url: Option<&str>,
) -> Result<PermissionAction, String> {
    validate(request)?;
    let (title, args, url) = match request {
        GitRequest::Commit { message } => (
            "git commit".to_string(),
            vec!["commit".into(), message.clone()],
            None,
        ),
        GitRequest::Push { remote, branch } => (
            format!("git push {remote} {branch}"),
            vec!["push".into(), remote.clone(), branch.clone()],
            remote_url.map(str::to_string),
        ),
        GitRequest::Fetch { remote } => (
            format!("git fetch {remote}"),
            vec!["fetch".into(), remote.clone()],
            remote_url.map(str::to_string),
        ),
        GitRequest::Pull { remote, branch } => (
            format!("git pull {remote} {branch}"),
            vec!["pull".into(), remote.clone(), branch.clone()],
            remote_url.map(str::to_string),
        ),
    };
    Ok(PermissionAction {
        kind: ActionKind::Git,
        title,
        program: Some("git".into()),
        args,
        cwd: Some(cwd.display().to_string()),
        url,
        warnings: vec!["hooks and fsmonitor are disabled".into()],
    })
}

pub fn request_from_action(action: &PermissionAction) -> Result<GitRequest, String> {
    if action.kind != ActionKind::Git {
        return Err("approval is not a git action".into());
    }
    match action.args.as_slice() {
        [op, message] if op == "commit" => Ok(GitRequest::Commit {
            message: message.clone(),
        }),
        [op, remote, branch] if op == "push" => Ok(GitRequest::Push {
            remote: remote.clone(),
            branch: branch.clone(),
        }),
        [op, remote] if op == "fetch" => Ok(GitRequest::Fetch {
            remote: remote.clone(),
        }),
        [op, remote, branch] if op == "pull" => Ok(GitRequest::Pull {
            remote: remote.clone(),
            branch: branch.clone(),
        }),
        _ => Err("git approval does not name a commit, push, fetch or pull".into()),
    }
}

pub fn remote_url(repo: &Path, remote: &str, cancel: &AtomicBool) -> Result<String, String> {
    check_name(remote, "remote")?;
    let output = run_git(repo, &["remote", "get-url", remote], cancel)?;
    if output.code != Some(0) {
        return Err(format!("cannot read remote {remote}: {}", output.stderr));
    }
    let url = output.stdout.trim().to_string();
    if url.is_empty() {
        return Err(format!("remote {remote} has no URL"));
    }
    Ok(url)
}

/// Summarized status for the prompt. `None` when the folder is not a git repo.
/// Hooks and fsmonitor stay off, same as the other orchestrator git runs.
pub fn status_summary(repo: &Path, cancel: &AtomicBool) -> Option<String> {
    let output = run_git(repo, &["status", "--porcelain=v1", "-b"], cancel).ok()?;
    if output.code != Some(0) {
        return None;
    }
    Some(summarize_porcelain(&output.stdout))
}

/// Branch and changed-file count only. Paths stay out of the prompt.
pub fn summarize_porcelain(text: &str) -> String {
    let mut lines = text.lines();
    let head = lines.next().unwrap_or("").trim_end_matches('\r');
    let branch = head
        .strip_prefix("## ")
        .unwrap_or(head)
        .split("...")
        .next()
        .unwrap_or(head)
        .trim();
    let branch = if branch.is_empty() { "unknown" } else { branch };
    let changed = lines
        .filter(|line| !line.trim_end_matches('\r').is_empty())
        .count();
    if changed == 0 {
        format!("Git status: on {branch}, clean.")
    } else if changed == 1 {
        format!("Git status: on {branch}, 1 changed file.")
    } else {
        format!("Git status: on {branch}, {changed} changed files.")
    }
}

pub fn run_request(
    repo: &Path,
    request: &GitRequest,
    cancel: &AtomicBool,
) -> Result<GitOutput, String> {
    validate(request)?;
    let args: Vec<String> = match request {
        GitRequest::Commit { message } => {
            vec!["commit".into(), "-m".into(), message.clone()]
        }
        GitRequest::Push { remote, branch } => {
            // Use the URL the approval showed, not the remote name, so a rewrite
            // cannot send the push somewhere the approval did not name.
            let url = remote_url(repo, remote, cancel)?;
            vec!["push".into(), url, branch.clone()]
        }
        GitRequest::Fetch { remote } => {
            let url = remote_url(repo, remote, cancel)?;
            vec!["fetch".into(), url]
        }
        // Fast-forward only, so a pull cannot open a merge the approval did not name.
        GitRequest::Pull { remote, branch } => {
            let url = remote_url(repo, remote, cancel)?;
            vec!["pull".into(), "--ff-only".into(), url, branch.clone()]
        }
    };
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(repo, &refs, cancel)
}

fn validate(request: &GitRequest) -> Result<(), String> {
    match request {
        GitRequest::Commit { message } => {
            if message.trim().is_empty() {
                return Err("commit message is empty".into());
            }
            Ok(())
        }
        GitRequest::Push { remote, branch } | GitRequest::Pull { remote, branch } => {
            check_name(remote, "remote")?;
            check_name(branch, "branch")
        }
        GitRequest::Fetch { remote } => check_name(remote, "remote"),
    }
}

fn check_name(value: &str, what: &str) -> Result<(), String> {
    if value.is_empty() || value.starts_with('-') || value.chars().any(|ch| ch.is_control()) {
        return Err(format!("{what} name is not allowed"));
    }
    if value.contains("..") || value.contains('\\') {
        return Err(format!("{what} name is not allowed"));
    }
    Ok(())
}

fn run_git(repo: &Path, args: &[&str], cancel: &AtomicBool) -> Result<GitOutput, String> {
    let git = find_git()?;
    let hooks = empty_hooks_dir()?;
    let hooks_flag = format!("core.hooksPath={}", hooks.display());
    let mut owned = vec![
        "-c".to_string(),
        hooks_flag,
        "-c".to_string(),
        "core.fsmonitor=false".into(),
        "-c".to_string(),
        "commit.gpgsign=false".into(),
    ];
    owned.extend(program_overrides(repo, &git, &hooks, cancel)?);
    owned.extend(args.iter().map(|arg| (*arg).to_string()));
    let arg_refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    let extra = git_env(&git);
    let extra_refs: Vec<(&str, &str)> = extra
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let output = run_child(
        &SpawnRequest {
            program: &git,
            args: &arg_refs,
            cwd: repo,
            stdin: None,
            extra_env: &extra_refs,
        },
        cancel,
    )
    .map_err(|err| err.to_string())?;
    Ok(GitOutput {
        code: output.code,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Overrides applied to one orchestrator git run. Used by tests.
pub fn local_program_overrides(repo: &Path) -> Result<Vec<String>, String> {
    let git = find_git()?;
    let hooks = empty_hooks_dir()?;
    let cancel = AtomicBool::new(false);
    let flags = program_overrides(repo, &git, &hooks, &cancel)?;
    Ok(flags.into_iter().filter(|flag| flag != "-c").collect())
}

fn program_overrides(
    repo: &Path,
    git: &Path,
    hooks: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<String>, String> {
    let hooks_flag = format!("core.hooksPath={}", hooks.display());
    let listed = run_child(
        &SpawnRequest {
            program: git,
            args: &[
                "-c",
                &hooks_flag,
                "-c",
                "core.fsmonitor=false",
                "config",
                "--local",
                "--includes",
                "--list",
            ],
            cwd: repo,
            stdin: None,
            extra_env: &[],
        },
        cancel,
    )
    .map_err(|err| err.to_string())?;
    if listed.code != Some(0) {
        return Err(String::from_utf8_lossy(&listed.stderr).into_owned());
    }
    let text = String::from_utf8_lossy(&listed.stdout);
    let mut flags = Vec::new();
    for line in text.lines() {
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        if key == "credential.helper"
            || (key.starts_with("credential.") && key.ends_with(".helper"))
        {
            flags.push("-c".into());
            flags.push(format!("{key}="));
        } else if key == "core.sshcommand" {
            flags.push("-c".into());
            flags.push("core.sshCommand=ssh".into());
        } else if key == "core.gitproxy" {
            flags.push("-c".into());
            flags.push("core.gitProxy=".into());
        } else if let Some(filter) = key.strip_prefix("filter.")
            && (filter.ends_with(".clean")
                || filter.ends_with(".smudge")
                || filter.ends_with(".process"))
        {
            flags.push("-c".into());
            flags.push(format!("{key}="));
        }
    }
    Ok(flags)
}

fn git_env(git: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for key in [
        "HOME",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "SSH_AUTH_SOCK",
    ] {
        if let Ok(value) = std::env::var(key)
            && !value.is_empty()
        {
            env.push((key.to_string(), value));
        }
    }
    env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    if let Some(dir) = git.parent() {
        let mut path = dir.display().to_string();
        if cfg!(windows) {
            path.push_str(r";C:\Windows\System32;C:\Windows");
            if let Some(root) = dir.parent() {
                path.push(';');
                path.push_str(&root.join("mingw64").join("bin").display().to_string());
                path.push(';');
                path.push_str(
                    &root
                        .join("mingw64")
                        .join("libexec")
                        .join("git-core")
                        .display()
                        .to_string(),
                );
            }
        } else {
            path.push_str(":/usr/bin:/bin");
        }
        env.push(("PATH".into(), path));
    }
    env
}

fn find_git() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let fallback = if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\Git\cmd\git.exe")
    } else {
        PathBuf::from("/usr/bin/git")
    };
    if fallback.is_file() {
        Ok(fallback)
    } else {
        Err("git is not installed".into())
    }
}

fn empty_hooks_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("orchestre-empty-hooks");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    Ok(dir)
}
