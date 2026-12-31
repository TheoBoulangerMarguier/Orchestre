//! Local documentation index for the live workspace.
//!
//! SP8 picked this source because rustdoc JSON is not usable on the stable
//! toolchain, rust-analyzer is not installed, and docs.rs cannot return a
//! signature that changed in the workspace before a publish. The index reads
//! current sources and rustdoc comments. It does not scrape HTML and it does
//! not fetch docs.rs.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hash::sha256_hex;
use crate::paths::{is_link_or_unreadable, read_lockfile_text, read_project_text};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocItem {
    pub id: String,
    pub krate: String,
    pub version: String,
    pub signature: String,
    pub summary: String,
    pub docs: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexFile {
    key: String,
    items: Vec<DocItem>,
}

pub fn index_path(local: &Path, workspace: &Path) -> PathBuf {
    let key = sha256_hex(workspace.to_string_lossy().as_bytes());
    local.join("docs-index").join(format!("{key}.json"))
}

pub fn rebuild(workspace: &Path, local: &Path) -> Result<Vec<DocItem>, String> {
    let key = index_key(workspace)?;
    let path = index_path(local, workspace);
    if let Ok(text) = fs::read_to_string(&path)
        && let Ok(file) = serde_json::from_str::<IndexFile>(&text)
        && file.key == key
    {
        return Ok(file.items);
    }
    let items = collect(workspace)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec(&IndexFile {
        key,
        items: items.clone(),
    })
    .map_err(|e| e.to_string())?;
    fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(items)
}

pub fn search(
    workspace: &Path,
    local: &Path,
    query: &str,
    krate: Option<&str>,
    limit: usize,
) -> Result<String, String> {
    let items = rebuild(workspace, local)?;
    let needle = query.to_ascii_lowercase();
    let mut hits = Vec::new();
    for item in items {
        if let Some(name) = krate
            && item.krate != name
        {
            continue;
        }
        let hay = format!("{} {} {}", item.id, item.signature, item.summary).to_ascii_lowercase();
        if needle.is_empty() || hay.contains(&needle) {
            hits.push(item);
        }
        if hits.len() >= limit.max(1) {
            break;
        }
    }
    serde_json::to_string(
        &hits
            .iter()
            .map(|item| {
                serde_json::json!({
                    "id": item.id,
                    "crate": item.krate,
                    "version": item.version,
                    "sig": item.signature,
                    "summary": item.summary,
                })
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|e| e.to_string())
}

pub fn lookup(workspace: &Path, local: &Path, id: &str) -> Result<String, String> {
    let items = rebuild(workspace, local)?;
    let Some(item) = items.into_iter().find(|item| item.id == id) else {
        return Err(format!("error: bad_path: no doc item {id}"));
    };
    serde_json::to_string(&serde_json::json!({
        "id": item.id,
        "crate": item.krate,
        "version": item.version,
        "sig": item.signature,
        "docs": item.docs,
    }))
    .map_err(|e| e.to_string())
}

/// A dependency lookup must use the version in Cargo.lock, not latest.
pub fn pinned_version(workspace: &Path, krate: &str, requested: &str) -> Result<String, String> {
    let locked = locked_version(workspace, krate)?;
    if requested == "latest" || requested != locked {
        return Err(format!(
            "error: bad_path: {krate} is pinned to {locked}, not {requested}"
        ));
    }
    Ok(locked)
}

fn locked_version(workspace: &Path, krate: &str) -> Result<String, String> {
    let text = read_lockfile_text(workspace).map_err(|e| e.message)?;
    let mut current = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("name = ") {
            current = name.trim_matches('"').to_string();
        } else if let Some(version) = line.strip_prefix("version = ")
            && current == krate
        {
            return Ok(version.trim_matches('"').to_string());
        }
    }
    Err(format!("error: bad_path: {krate} is not in Cargo.lock"))
}

fn index_key(workspace: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    parts.push(toolchain_id());
    if let Ok(lock) = read_lockfile_text(workspace) {
        parts.push(sha256_hex(lock.as_bytes()));
    }
    let mut files = rust_files(workspace)?;
    files.sort();
    for file in files {
        let rel = file
            .strip_prefix(workspace)
            .map_err(|_| "a docs path left the workspace".to_string())?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        let text = read_project_text(workspace, &rel).map_err(|e| e.message)?;
        parts.push(format!(
            "{}:{}",
            file.display(),
            sha256_hex(text.as_bytes())
        ));
    }
    Ok(sha256_hex(parts.join("\n").as_bytes()))
}

fn toolchain_id() -> String {
    std::env::var("RUSTC_VERSION").unwrap_or_else(|_| "stable".into())
}

fn collect(workspace: &Path) -> Result<Vec<DocItem>, String> {
    let (krate, version) = package_id(workspace);
    let mut items = Vec::new();
    for file in rust_files(workspace)? {
        let rel = file
            .strip_prefix(workspace)
            .map_err(|_| "a docs path left the workspace".to_string())?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        let text = read_project_text(workspace, &rel).map_err(|e| e.message)?;
        items.extend(parse_items(&text, &krate, &version));
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

fn package_id(workspace: &Path) -> (String, String) {
    let text = read_project_text(workspace, "Cargo.toml").unwrap_or_default();
    let mut name = "workspace".to_string();
    let mut version = "0.0.0".to_string();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("name = ") {
            name = value.trim_matches('"').to_string();
        } else if let Some(value) = line.strip_prefix("version = ") {
            version = value.trim_matches('"').to_string();
        }
    }
    (name, version)
}

fn rust_files(workspace: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    collect_rs(workspace, &mut files)?;
    Ok(files)
}

fn collect_rs(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "target" || name == ".git" {
            continue;
        }
        // `is_dir` and `read_to_string` follow links. Skip a link instead of reading through it.
        if is_link_or_unreadable(&path) {
            continue;
        }
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            collect_rs(&path, files)?;
        } else if meta.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            files.push(path);
        }
    }
    Ok(())
}

fn parse_items(text: &str, krate: &str, version: &str) -> Vec<DocItem> {
    let mut items = Vec::new();
    let mut docs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(doc) = trimmed.strip_prefix("///") {
            docs.push(doc.trim().to_string());
            continue;
        }
        if let Some(sig) = public_signature(trimmed) {
            let name = item_name(&sig).unwrap_or_else(|| "item".into());
            let summary = docs.first().cloned().unwrap_or_default();
            let docs_text = docs.join("\n");
            items.push(DocItem {
                id: format!("{krate}::{name}"),
                krate: krate.to_string(),
                version: version.to_string(),
                signature: sig,
                summary,
                docs: docs_text,
            });
            docs.clear();
        } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
            docs.clear();
        }
    }
    items
}

fn public_signature(line: &str) -> Option<String> {
    let starts = [
        "pub fn ",
        "pub struct ",
        "pub enum ",
        "pub trait ",
        "pub type ",
        "pub const ",
    ];
    if !starts.iter().any(|prefix| line.starts_with(prefix)) {
        return None;
    }
    let sig = line
        .split('{')
        .next()
        .unwrap_or(line)
        .trim()
        .trim_end_matches(';')
        .trim()
        .to_string();
    Some(sig)
}

fn item_name(sig: &str) -> Option<String> {
    let rest = sig.strip_prefix("pub ")?;
    let rest = rest.split_whitespace().nth(1)?;
    let name = rest
        .split(['(', '<', ':', ';'])
        .next()
        .unwrap_or(rest)
        .trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}
