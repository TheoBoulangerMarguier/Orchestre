//! Allowlisted app launch.
//!
//! The user writes the registry. The model supplies an app id and either a
//! workspace path or an https URL. The launched process is not sandboxed.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::Value;

use crate::paths::Project;

#[derive(Debug, Clone, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub exe: String,
    pub template: Vec<String>,
    /// `path` or `https`.
    pub accept: String,
    /// Shown in the approval. `separate` means the template starts its own profile.
    #[serde(default)]
    pub profile: String,
}

#[derive(Debug, Deserialize)]
struct RegistryFile {
    #[serde(default)]
    app: Vec<AppEntry>,
}

#[derive(Debug, Clone)]
pub struct ResolvedLaunch {
    pub exe: String,
    pub args: Vec<String>,
    pub target: String,
    pub outside_workspace: bool,
    pub warnings: Vec<String>,
}

pub fn load_registry(path: &Path) -> Result<Vec<AppEntry>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let file: RegistryFile = toml::from_str(&text).map_err(|e| e.to_string())?;
    for app in &file.app {
        if !Path::new(&app.exe).is_absolute() {
            return Err(format!("app {} needs an absolute executable path", app.id));
        }
        if app.accept != "path" && app.accept != "https" {
            return Err(format!("app {} accept must be path or https", app.id));
        }
    }
    Ok(file.app)
}

pub fn resolve_launch(
    registry: &[AppEntry],
    project: &Project,
    input: &Value,
) -> Result<ResolvedLaunch, String> {
    let obj = input
        .as_object()
        .ok_or_else(|| "launch input must be an object".to_string())?;
    if obj.keys().any(|key| key != "app" && key != "target") {
        return Err("the model may supply only the app id and the target".into());
    }
    let id = obj
        .get("app")
        .and_then(Value::as_str)
        .ok_or_else(|| "app is required".to_string())?;
    let target = obj
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| "target is required".to_string())?;
    let app = registry
        .iter()
        .find(|app| app.id == id)
        .ok_or_else(|| format!("app {id} is not in the registry"))?;
    let (resolved, outside) = match app.accept.as_str() {
        "https" => {
            if !target.starts_with("https://") || target.contains('@') || target.contains(' ') {
                return Err("this app accepts only an https URL".into());
            }
            (target.to_string(), false)
        }
        "path" => resolve_path(project, target)?,
        _ => return Err("this app cannot be launched".into()),
    };
    refuse_active_target(&resolved)?;
    let mut args = Vec::new();
    let mut used = false;
    for piece in &app.template {
        if piece.contains("{target}") {
            used = true;
            args.push(piece.replace("{target}", &resolved));
        } else if piece.contains('{') {
            return Err("the template may only substitute {target}".into());
        } else {
            args.push(piece.clone());
        }
    }
    if !used {
        return Err("the template does not place the target".into());
    }
    let mut warnings = vec![
        "This app is not sandboxed. It runs with your normal Windows permissions, including network and files. Approval is consent, not containment.".into(),
        format!("File or URL: {resolved}"),
    ];
    if app.profile == "separate" {
        warnings.push("The template starts a separate profile.".into());
    } else if app.accept == "https" {
        warnings.push(
            "A browser that is already running may open this URL in the logged-in profile.".into(),
        );
    }
    if outside {
        warnings.push("The path is outside the workspace.".into());
    }
    Ok(ResolvedLaunch {
        exe: app.exe.clone(),
        args,
        target: resolved,
        outside_workspace: outside,
        warnings,
    })
}

fn resolve_path(project: &Project, target: &str) -> Result<(String, bool), String> {
    if target.contains("..") {
        return Err("the path is outside the workspace".into());
    }
    let path = Path::new(target);
    if path.is_absolute() {
        let outside = !path.starts_with(&project.root) && !path.starts_with(&project.final_root);
        if outside {
            // An outside path is named so the later refusal can say so. It is not opened.
            return Ok((path.to_string_lossy().into_owned(), true));
        }
        let rel = path
            .strip_prefix(&project.root)
            .or_else(|_| path.strip_prefix(&project.final_root))
            .map_err(|_| "the path is outside the workspace".to_string())?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        return confined_target(project, &rel);
    }
    confined_target(project, target)
}

fn confined_target(project: &Project, rel: &str) -> Result<(String, bool), String> {
    let (opened, _) = project
        .resolve(
            rel,
            crate::paths::Access::Read,
            orchestre_win::OpenKind::Read,
        )
        .map_err(|err| err.message)?;
    Ok((
        opened.identity.final_path.to_string_lossy().into_owned(),
        false,
    ))
}

fn refuse_active_target(target: &str) -> Result<(), String> {
    let lower = target.to_ascii_lowercase();
    for ext in [
        ".bat", ".cmd", ".ps1", ".vbs", ".js", ".msi", ".scr", ".com",
    ] {
        if lower.ends_with(ext) {
            return Err("scripts and installers are not launch targets".into());
        }
    }
    Ok(())
}

/// Start the resolved executable. This is not the sandboxed spawn path.
pub fn start_app(exe: &str, args: &[String]) -> Result<u32, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    // The launched app is not sandboxed. It still does not inherit the parent environment.
    cmd.env_clear();
    for (key, value) in launch_env() {
        cmd.env(key, value);
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

pub fn registry_path(roaming: &Path) -> PathBuf {
    roaming.join("apps.toml")
}

/// Environment passed to a launched app. Parent variables are not copied.
pub fn launch_env() -> Vec<(String, String)> {
    let mut env = Vec::new();
    #[cfg(windows)]
    {
        env.push(("SystemRoot".into(), r"C:\Windows".into()));
        env.push(("windir".into(), r"C:\Windows".into()));
        env.push(("PATH".into(), r"C:\Windows\System32;C:\Windows".into()));
    }
    #[cfg(not(windows))]
    {
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.txt"), "hi").unwrap();
        let project = Project::open(dir.path(), Vec::new()).unwrap();
        (dir, project)
    }

    fn app() -> AppEntry {
        AppEntry {
            id: "viewer".into(),
            exe: if cfg!(windows) {
                r"C:\Windows\System32\where.exe".into()
            } else {
                "/bin/echo".into()
            },
            template: vec!["--disable-autoexec".into(), "{target}".into()],
            accept: "path".into(),
            profile: String::new(),
        }
    }

    #[test]
    fn unlisted_app_and_model_flag_are_refused() {
        let (_dir, project) = project();
        let err = resolve_launch(
            &[app()],
            &project,
            &json!({"app": "other", "target": "note.txt"}),
        )
        .unwrap_err();
        assert!(err.contains("not in the registry"), "{err}");
        let err = resolve_launch(
            &[app()],
            &project,
            &json!({"app": "viewer", "target": "note.txt", "args": ["--python"]}),
        )
        .unwrap_err();
        assert!(err.contains("only the app id"), "{err}");
    }

    #[test]
    fn resolved_arguments_keep_the_template() {
        let (_dir, project) = project();
        let resolved = resolve_launch(
            &[app()],
            &project,
            &json!({"app": "viewer", "target": "note.txt"}),
        )
        .unwrap();
        assert_eq!(resolved.args[0], "--disable-autoexec");
        assert!(resolved.args[1].ends_with("note.txt"));
        assert!(
            resolved
                .warnings
                .iter()
                .any(|w| w.contains("not sandboxed"))
        );
    }
}
