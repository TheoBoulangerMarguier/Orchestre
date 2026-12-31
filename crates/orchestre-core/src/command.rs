//! Model command tool. Each command waits for approval, then runs on the spawn path.
//!
//! The command runs as the current user. This is not the SP1 sandbox: it does
//! not switch accounts, block the network, or fence reads. Before the command
//! starts, every path it names is checked with the same rules as the file tools.
//! A write that leaves the project, including through a link, is refused.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use orchestre_protocol::{ActionKind, Limits, PermissionAction};
use orchestre_win::spawn::{SpawnError, SpawnRequest, run_child_for};
use orchestre_win::{OpenKind, open_nofollow, path_is_within};

use crate::output::store_command_output;
use crate::paths::{Project, ToolError, check_path_text};
use crate::session::SessionLog;
use crate::tools::ToolOutput;

/// One command may run up to ten minutes. Cancel still ends the process tree.
const COMMAND_LIMIT: Duration = Duration::from_secs(10 * 60);

pub fn permission_action(command: &str, cwd: &Path) -> PermissionAction {
    let (program, args) = shell_program();
    PermissionAction {
        kind: ActionKind::Shell,
        title: command.to_string(),
        program: Some(program),
        args,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        url: None,
        warnings: vec![
            "This command runs as the current user. It is not a Windows sandbox.".into(),
            "Writes named in the command are checked against the project folder before it starts."
                .into(),
        ],
    }
}

/// Refuse a command whose named paths fail the file-tool rules. Nothing is started.
pub fn check_command(project: &Project, command: &str) -> Result<(), ToolError> {
    let text = command.trim();
    if text.is_empty() {
        return Err(ToolError::error("bad_path", "the command is empty"));
    }
    if invokes_git(text) {
        return Err(ToolError::denied(
            "protected",
            "git stays an approved orchestrator action. The model has no git tool",
        ));
    }
    for path in named_paths(text) {
        check_named_path(project, &path)?;
    }
    Ok(())
}

pub fn run_command(
    project: &Project,
    log: &SessionLog,
    limits: &Limits,
    command: &str,
    cancel: &AtomicBool,
) -> ToolOutput {
    if let Err(err) = check_command(project, command) {
        return ToolOutput {
            text: err.message,
            status_ok: false,
            denied: err.denied,
            file_change: None,
            full_output_blob: None,
        };
    }
    let (program, args) = shell_program();
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let script = shell_script(command);
    let program_path = std::path::PathBuf::from(&program);
    let spawned = run_child_for(
        &SpawnRequest {
            program: &program_path,
            args: &arg_refs,
            cwd: &project.root,
            stdin: Some(script.as_bytes()),
            extra_env: &[],
        },
        cancel,
        COMMAND_LIMIT,
    );
    match spawned {
        Ok(output) => {
            let mut text = String::new();
            text.push_str(&String::from_utf8_lossy(&output.stdout));
            if !output.stderr.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&output.stderr));
            }
            let code = output
                .code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "none".into());
            if !text.ends_with('\n') && !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("exit {code}"));
            match store_command_output(log, &text, limits.tool_result_tokens as usize) {
                Ok(stored) => ToolOutput {
                    text: stored.text,
                    status_ok: output.code == Some(0),
                    denied: false,
                    file_change: None,
                    full_output_blob: stored.full_output_blob,
                },
                Err(_) => ToolOutput {
                    text: "error: io: the command output could not be stored".into(),
                    status_ok: false,
                    denied: false,
                    file_change: None,
                    full_output_blob: None,
                },
            }
        }
        Err(SpawnError::Cancelled) => ToolOutput {
            text: "cancelled".into(),
            status_ok: false,
            denied: false,
            file_change: None,
            full_output_blob: None,
        },
        Err(err) => ToolOutput {
            text: format!("error: io: {err}"),
            status_ok: false,
            denied: false,
            file_change: None,
            full_output_blob: None,
        },
    }
}

fn shell_program() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                "-".into(),
            ],
        )
    }
    #[cfg(not(windows))]
    {
        // Linux stand-in for tests. The product shell is Windows PowerShell.
        ("/bin/sh".into(), Vec::new())
    }
}

fn shell_script(command: &str) -> String {
    #[cfg(windows)]
    {
        format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n{command}\n")
    }
    #[cfg(not(windows))]
    {
        format!("{command}\n")
    }
}

fn invokes_git(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let at_boundary = i == 0 || !is_word(bytes[i - 1]);
        if at_boundary && lower[i..].starts_with("git") {
            let after = i + 3;
            let git_exe = lower[after..].starts_with(".exe");
            let end = if git_exe { after + 4 } else { after };
            let ends = end == bytes.len() || !is_word(bytes[end]);
            if ends {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.'
}

/// Paths named in the command: quoted strings, redirects, and tokens with a separator.
fn named_paths(command: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut chars = command.chars().peekable();
    let mut token = String::new();
    let mut quote: Option<char> = None;
    let mut redirect = false;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
                push_path(&mut paths, &token, true);
                token.clear();
            } else {
                token.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            flush_token(&mut paths, &mut token, redirect);
            redirect = false;
            quote = Some(ch);
            continue;
        }
        if ch == '>' {
            flush_token(&mut paths, &mut token, redirect);
            redirect = true;
            if chars.peek() == Some(&'>') {
                chars.next();
            }
            continue;
        }
        if ch.is_whitespace() || matches!(ch, '|' | '&' | ';' | '(' | ')' | '{' | '}') {
            flush_token(&mut paths, &mut token, redirect);
            redirect = false;
            continue;
        }
        token.push(ch);
    }
    flush_token(&mut paths, &mut token, redirect);
    paths
}

fn flush_token(paths: &mut Vec<String>, token: &mut String, redirect: bool) {
    if token.is_empty() {
        return;
    }
    let force = redirect || looks_like_path(token);
    push_path(paths, token, force);
    token.clear();
}

fn push_path(paths: &mut Vec<String>, raw: &str, force: bool) {
    let mut text = raw
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_string();
    if let Some(rest) = text.strip_prefix('>') {
        text = rest.trim().to_string();
    }
    if text.is_empty() || is_url(&text) || is_flag(&text) {
        return;
    }
    if force || looks_like_path(&text) {
        paths.push(text);
    }
}

fn looks_like_path(text: &str) -> bool {
    text.contains('/')
        || text.contains('\\')
        || text.contains("..")
        || text.starts_with('~')
        || (text.len() >= 2 && text.as_bytes()[1] == b':')
}

fn is_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_flag(text: &str) -> bool {
    text.starts_with('-') && !text.contains('/') && !text.contains('\\')
}

fn check_named_path(project: &Project, raw: &str) -> Result<(), ToolError> {
    // File tools refuse absolute and parent paths. The command check uses the same rule.
    check_path_text(raw)?;
    let joined = project
        .root
        .join(raw.replace('/', std::path::MAIN_SEPARATOR_STR));
    walk_existing(project, raw)?;
    if !joined.exists() {
        return Ok(());
    }
    let opened = open_nofollow(&joined, OpenKind::Read)
        .map_err(|_| ToolError::denied("link", "links inside the project are refused"))?;
    if !path_is_within(&opened.identity.final_path, &project.final_root)
        && opened.identity.final_path != project.final_root
    {
        return Err(ToolError::denied(
            "outside_project",
            "that path is outside the project",
        ));
    }
    if opened.identity.is_file && opened.identity.nlink != 1 {
        return Err(ToolError::denied(
            "hard_linked",
            "that file has another hard link",
        ));
    }
    Ok(())
}

fn walk_existing(project: &Project, rel: &str) -> Result<(), ToolError> {
    let mut current = project.root.clone();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        current.push(part);
        if !current.exists() {
            break;
        }
        if orchestre_win::is_reparse_point(&current).unwrap_or(false) {
            return Err(ToolError::denied(
                "link",
                "links inside the project are refused",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_command, named_paths};
    use crate::paths::Project;

    #[test]
    fn parent_and_drive_paths_are_named() {
        let paths = named_paths(r"Set-Content -Path ..\outside.txt -Value x");
        assert!(paths.iter().any(|path| path.contains("..")), "{paths:?}");
        let paths = named_paths(r"Set-Content -Path C:\Windows\out.txt -Value x");
        assert!(
            paths.iter().any(|path| path.contains("Windows")),
            "{paths:?}"
        );
    }

    #[test]
    fn relative_parent_write_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = Project::open(dir.path(), Vec::new()).unwrap();
        let err = check_command(&project, "Set-Content -Path ../outside.txt -Value x").unwrap_err();
        assert!(err.denied || err.code == "bad_path", "{}", err.message);
    }
}
