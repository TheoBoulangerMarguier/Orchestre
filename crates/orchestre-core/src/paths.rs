use std::io::Read;
use std::path::{Component, Path, PathBuf};

use orchestre_win::{
    OpenKind, Opened, PathError, is_reserved_device, name_has_forbidden_chars,
    name_trailing_dot_or_space, open_nofollow, path_is_within,
};

use crate::names;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Search,
}

#[derive(Debug, Clone)]
pub struct ToolError {
    pub code: &'static str,
    pub denied: bool,
    pub message: String,
}

impl ToolError {
    pub fn denied(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            denied: true,
            message: format!("error: {code}: {}", message.into()),
        }
    }
    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            denied: false,
            message: format!("error: {code}: {}", message.into()),
        }
    }
}

pub struct Project {
    pub root: PathBuf,
    pub final_root: PathBuf,
    pub extra_refuse: Vec<String>,
}

impl Project {
    pub fn open(workspace: &Path, extra_refuse: Vec<String>) -> Result<Self, ToolError> {
        let root = std::fs::canonicalize(workspace).map_err(|_| {
            ToolError::error("bad_path", "the project folder could not be resolved")
        })?;
        refuse_project_folder(&root)?;
        let opened = open_nofollow(&root, OpenKind::Read).map_err(map_path_err)?;
        Ok(Self {
            root: workspace.to_path_buf(),
            final_root: opened.identity.final_path,
            extra_refuse,
        })
    }

    pub fn resolve(
        &self,
        rel: &str,
        access: Access,
        kind: OpenKind,
    ) -> Result<(Opened, String), ToolError> {
        check_path_text(rel)?;
        let joined = join_rel(&self.root, rel);
        walk_no_links(&self.root, rel)?;
        let opened = open_nofollow(&joined, kind).map_err(map_path_err)?;
        if !path_is_within(&opened.identity.final_path, &self.final_root)
            && opened.identity.final_path != self.final_root
        {
            return Err(ToolError::denied(
                "outside_project",
                "that path is outside the project",
            ));
        }
        let display = rel.replace('\\', "/");
        names::check_names(&display, access, &self.extra_refuse)?;
        if let Ok(rel_final) = opened.identity.final_path.strip_prefix(&self.final_root) {
            names::check_names(
                &rel_final.to_string_lossy().replace('\\', "/"),
                access,
                &self.extra_refuse,
            )?;
        }
        if opened.identity.is_file && opened.identity.nlink != 1 {
            return Err(ToolError::denied(
                "hard_linked",
                "that file has another hard link",
            ));
        }
        Ok((opened, display))
    }

    /// Open without following links and require the final path to stay inside.
    /// Name refusals are left to the caller.
    fn resolve_nofollow(&self, rel: &str) -> Result<Opened, ToolError> {
        check_path_text(rel)?;
        let joined = join_rel(&self.root, rel);
        walk_no_links(&self.root, rel)?;
        let opened = open_nofollow(&joined, OpenKind::Read).map_err(map_path_err)?;
        if !path_is_within(&opened.identity.final_path, &self.final_root)
            && opened.identity.final_path != self.final_root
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
        Ok(opened)
    }
}

/// Read one project file through the same open and name checks as the file tools.
pub fn read_project_text(workspace: &Path, rel: &str) -> Result<String, ToolError> {
    read_opened(workspace, rel, true)
}

/// Read Cargo.lock for version pinning. Links are still refused. The bytes are
/// not a model file read; lockfiles stay refused for the file tools.
pub fn read_lockfile_text(workspace: &Path) -> Result<String, ToolError> {
    read_opened(workspace, "Cargo.lock", false)
}

fn read_opened(workspace: &Path, rel: &str, check_names: bool) -> Result<String, ToolError> {
    let project = Project::open(workspace, Vec::new())?;
    let opened = if check_names {
        project.resolve(rel, Access::Read, OpenKind::Read)?.0
    } else {
        project.resolve_nofollow(rel)?
    };
    let mut opened = opened;
    if !opened.identity.is_file {
        return Err(ToolError::error("bad_path", "that path is not a file"));
    }
    let mut text = String::new();
    opened
        .file
        .read_to_string(&mut text)
        .map_err(|_| ToolError::error("bad_path", "that file could not be read"))?;
    Ok(text)
}

/// True when this path is a link, or when the check itself fails.
pub fn is_link_or_unreadable(path: &Path) -> bool {
    orchestre_win::is_reparse_point(path).unwrap_or(true)
}

pub fn check_path_text(path: &str) -> Result<(), ToolError> {
    if path.is_empty() {
        return Err(ToolError::error("bad_path", "the path is empty"));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(ToolError::error(
            "bad_path",
            "the path contains a control character",
        ));
    }
    let bytes = path.as_bytes();
    if path.starts_with("\\\\") || path.starts_with("//") {
        return Err(ToolError::denied(
            "outside_project",
            "network and device paths are not allowed",
        ));
    }
    if path.starts_with('\\') || path.starts_with('/') {
        return Err(ToolError::denied(
            "outside_project",
            "absolute paths are not allowed",
        ));
    }
    if bytes.len() >= 2 && bytes[1] == b':' {
        return Err(ToolError::denied(
            "outside_project",
            "drive paths are not allowed",
        ));
    }
    if path.contains(':') {
        return Err(ToolError::error("bad_path", "':' is not allowed in a path"));
    }
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(ToolError::error("bad_path", "'..' is not allowed"));
        }
        if name_has_forbidden_chars(part) {
            return Err(ToolError::error(
                "bad_path",
                "the path contains a forbidden character",
            ));
        }
        if name_trailing_dot_or_space(part) {
            return Err(ToolError::error(
                "bad_path",
                "a path component ends with a dot or space",
            ));
        }
        if is_reserved_device(part) {
            return Err(ToolError::error("bad_path", "that name is reserved"));
        }
    }
    Ok(())
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        path.push(part);
    }
    path
}

fn walk_no_links(root: &Path, rel: &str) -> Result<(), ToolError> {
    let mut current = root.to_path_buf();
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

fn refuse_project_folder(root: &Path) -> Result<(), ToolError> {
    // `canonicalize` on Windows returns a verbatim path (`\\?\C:\...`). That
    // prefix is local. Only UNC and `\\?\UNC\` are network project folders.
    let local = local_path(root);
    if is_network_path(root) {
        return Err(ToolError::denied(
            "outside_project",
            "a network path cannot be a project folder",
        ));
    }
    if is_drive_root(&local) {
        return Err(ToolError::error(
            "bad_path",
            "a drive root cannot be a project folder",
        ));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home = PathBuf::from(home);
        if let Ok(home) = std::fs::canonicalize(&home) {
            let home = local_path(&home);
            if local == home || is_parent_of(&local, &home) {
                return Err(ToolError::error(
                    "bad_path",
                    "the user profile cannot be a project folder",
                ));
            }
        }
    }
    for blocked in blocked_roots() {
        let blocked = local_path(&blocked);
        if path_is_within(&local, &blocked) {
            return Err(ToolError::error(
                "bad_path",
                "that folder cannot be a project folder",
            ));
        }
    }
    let homes = orchestre_win::default_homes();
    for own in [homes.roaming, homes.local] {
        let own = local_path(&own);
        if path_is_within(&local, &own) || (own.exists() && path_is_within(&own, &local)) {
            return Err(ToolError::error(
                "bad_path",
                "Orchestre's own folders cannot be a project folder",
            ));
        }
    }
    Ok(())
}

/// True for UNC paths and the verbatim UNC form. A local verbatim path is not
/// a network path: Windows `canonicalize` returns `\\?\C:\...`.
fn is_network_path(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    let upper = text.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix(r"\\?\") {
        return rest.starts_with(r"UNC\");
    }
    upper.starts_with(r"\\") && !upper.starts_with(r"\\.\")
}

/// Drop a local verbatim prefix so folder checks compare the same form.
/// `\\?\C:\Windows` becomes `C:\Windows`. UNC and volume-GUID paths stay.
fn local_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn is_parent_of(parent: &Path, child: &Path) -> bool {
    child.starts_with(parent) && child != parent
}

fn is_drive_root(path: &Path) -> bool {
    path.parent().is_none()
        || path
            .components()
            .filter(|c| !matches!(c, Component::Prefix(_) | Component::RootDir))
            .count()
            == 0
}

fn blocked_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        for key in ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Some(value) = std::env::var_os(key) {
                roots.push(PathBuf::from(value));
            }
        }
    }
    #[cfg(not(windows))]
    {
        roots.extend(["/usr", "/bin", "/sbin", "/etc", "/boot"].map(PathBuf::from));
    }
    roots
}

fn map_path_err(err: PathError) -> ToolError {
    match err {
        PathError::Link => ToolError::denied("link", "links inside the project are refused"),
        PathError::NotFound => ToolError::error("not_found", "that path does not exist"),
        PathError::Outside => {
            ToolError::denied("outside_project", "that path is outside the project")
        }
        PathError::Io(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            ToolError::error("read_only", "the file cannot be opened for writing")
        }
        PathError::Io(_) => ToolError::error("io", "the file could not be opened"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_verbatim_path_is_not_a_network_folder() {
        assert!(!is_network_path(Path::new(
            r"\\?\C:\Users\runner\Temp\proj"
        )));
        assert!(!is_network_path(Path::new(r"C:\Users\runner\Temp\proj")));
        assert!(is_network_path(Path::new(r"\\server\share\proj")));
        assert!(is_network_path(Path::new(r"\\?\UNC\server\share\proj")));
    }
}
