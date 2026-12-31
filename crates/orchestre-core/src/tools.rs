use std::io::{Read, Seek, SeekFrom, Write};
use std::time::Instant;

use ignore::WalkBuilder;
use orchestre_protocol::Limits;
use regex::RegexBuilder;
use serde_json::Value;

use crate::decode::{Encoding, decode, encode, first_newline};
use crate::hash::sha256_hex;
use crate::names::is_binary;
use crate::paths::{Access, Project, ToolError};
use crate::session::SessionLog;
use orchestre_win::OpenKind;

pub struct ToolOutput {
    pub text: String,
    pub status_ok: bool,
    pub denied: bool,
    pub file_change: Option<PendingChange>,
    /// Full command log when the text sent to the model is shorter.
    pub full_output_blob: Option<String>,
}

pub struct PendingChange {
    pub path: String,
    pub pre_image: Option<Vec<u8>>,
    pub after: Vec<u8>,
    pub created_dirs: Vec<String>,
}

pub fn run_tool(
    project: &Project,
    log: &SessionLog,
    limits: &Limits,
    name: &str,
    input: &Value,
) -> ToolOutput {
    let result = match name {
        "read" => read_tool(project, limits, input),
        "grep" => grep_tool(project, input),
        "glob" => glob_tool(project, input),
        "apply_patch" => patch_tool(project, log, input),
        other => Err(ToolError::error(
            "bad_path",
            format!("unknown tool {other}"),
        )),
    };
    match result {
        Ok(out) => out,
        Err(err) => ToolOutput {
            text: err.message,
            status_ok: false,
            denied: err.denied,
            file_change: None,
            full_output_blob: None,
        },
    }
}

fn read_tool(project: &Project, limits: &Limits, input: &Value) -> Result<ToolOutput, ToolError> {
    let path = input["path"]
        .as_str()
        .ok_or_else(|| ToolError::error("bad_path", "read needs a path"))?;
    let (mut opened, display) = project.resolve(path, Access::Read, OpenKind::Read)?;
    if !opened.identity.is_file {
        return Err(ToolError::error("not_a_file", "read needs a file"));
    }
    let mut bytes = Vec::new();
    opened
        .file
        .read_to_end(&mut bytes)
        .map_err(|_| ToolError::error("io", "the file could not be read"))?;
    if is_binary(&bytes) {
        return Err(ToolError::error("binary", "binary files are refused"));
    }
    let decoded = decode(&bytes).map_err(|_| ToolError::error("encoding", "invalid UTF-16"))?;
    let lines: Vec<&str> = decoded.text.split('\n').collect();
    let total = if decoded.text.ends_with('\n') {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };
    let start = input["start_line"].as_u64().unwrap_or(1).max(1) as usize;
    let count = input["line_count"].as_u64().map(|n| n as usize);
    let mut out = String::new();
    if decoded.invalid_utf8 {
        out.push_str(&format!(
            "{display} (not valid UTF-8; bad bytes shown as replacement characters)\n"
        ));
    }
    let mut used = 0usize;
    let mut last = start.saturating_sub(1);
    let cap = limits.read_file_bytes as usize;
    for (idx, line) in lines.iter().enumerate() {
        let n = idx + 1;
        if n < start {
            continue;
        }
        if let Some(count) = count
            && n >= start + count
        {
            break;
        }
        let shown = cut_line(line, 2000);
        let row = format!("{n}|{shown}\n");
        if used + row.len() > cap && n > start {
            break;
        }
        out.push_str(&row);
        used += row.len();
        last = n;
        if used >= cap {
            break;
        }
    }
    let header = format!("{display} (lines {start}-{last} of {total})\n");
    let mut text = header;
    text.push_str(&out);
    if last < total {
        text.push_str(&format!("continue with start_line {}\n", last + 1));
    }
    Ok(ok(text))
}

fn cut_line(line: &str, max: usize) -> String {
    if line.len() <= max {
        line.to_string()
    } else {
        format!("{}…", &line[..floor_char(line, max)])
    }
}

fn floor_char(s: &str, max: usize) -> usize {
    let mut i = max.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn grep_tool(project: &Project, input: &Value) -> Result<ToolOutput, ToolError> {
    let pattern = input["pattern"]
        .as_str()
        .ok_or_else(|| ToolError::error("bad_pattern", "grep needs a pattern"))?;
    let ignore_case = input["ignore_case"].as_bool().unwrap_or(false);
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|_| ToolError::error("bad_pattern", "the regular expression is not valid"))?;
    let offset = input["offset"].as_u64().unwrap_or(0) as usize;
    let glob = input["glob"].as_str();
    let start = Instant::now();
    let mut matches = Vec::new();
    let mut refused = 0usize;
    let files = walk(project, input["path"].as_str(), glob)?;
    for rel in files {
        if start.elapsed().as_secs() >= 30 {
            break;
        }
        match project.resolve(&rel, Access::Read, OpenKind::Read) {
            Ok((mut opened, display)) => {
                if !opened.identity.is_file {
                    continue;
                }
                let mut bytes = Vec::new();
                if opened.file.read_to_end(&mut bytes).is_err() {
                    continue;
                }
                if bytes.len() > 5 * 1024 * 1024 || is_binary(&bytes) {
                    continue;
                }
                let Ok(decoded) = decode(&bytes) else {
                    continue;
                };
                for (i, line) in decoded.text.lines().enumerate() {
                    if regex.is_match(line) {
                        let cut = if line.len() > 200 {
                            format!("{}…", &line[..floor_char(line, 200)])
                        } else {
                            line.to_string()
                        };
                        matches.push(format!("{display}:{}: {cut}", i + 1));
                    }
                }
            }
            Err(err) if err.denied => refused += 1,
            Err(_) => {}
        }
    }
    matches.sort();
    let total = matches.len();
    let page: Vec<_> = matches.into_iter().skip(offset).take(100).collect();
    let more = total.saturating_sub(offset + page.len());
    let mut text = page.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!("{more} more matches"));
    if refused > 0 {
        text.push_str(&format!("; {refused} refused files skipped"));
    }
    if start.elapsed().as_secs() >= 30 {
        text.push_str("; search stopped after 30 seconds and is partial");
    }
    Ok(ok(text))
}

fn glob_tool(project: &Project, input: &Value) -> Result<ToolOutput, ToolError> {
    let pattern = input["pattern"]
        .as_str()
        .ok_or_else(|| ToolError::error("bad_pattern", "glob needs a pattern"))?;
    let offset = input["offset"].as_u64().unwrap_or(0) as usize;
    let matcher = globset::Glob::new(pattern)
        .map_err(|_| ToolError::error("bad_pattern", "the glob is not valid"))?
        .compile_matcher();
    let mut paths = Vec::new();
    for rel in walk(project, input["path"].as_str(), None)? {
        if matcher.is_match(&rel) || matcher.is_match(rel.rsplit('/').next().unwrap_or(&rel)) {
            paths.push(rel);
        }
    }
    paths.sort();
    let total = paths.len();
    let page: Vec<_> = paths.into_iter().skip(offset).take(200).collect();
    let more = total.saturating_sub(offset + page.len());
    let mut text = page.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!("{more} more paths"));
    Ok(ok(text))
}

fn walk(
    project: &Project,
    path: Option<&str>,
    glob: Option<&str>,
) -> Result<Vec<String>, ToolError> {
    let start = if let Some(path) = path {
        crate::paths::check_path_text(path)?;
        project
            .root
            .join(path.replace('/', std::path::MAIN_SEPARATOR_STR))
    } else {
        project.root.clone()
    };
    let mut builder = WalkBuilder::new(&start);
    builder
        .hidden(false)
        .follow_links(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(false)
        .ignore(true)
        .parents(false)
        .filter_entry(|e| e.file_name() != ".git");
    let glob_matcher = glob
        .map(|g| {
            globset::Glob::new(g)
                .map(|g| g.compile_matcher())
                .map_err(|_| ToolError::error("bad_pattern", "the glob is not valid"))
        })
        .transpose()?;
    let mut files = Vec::new();
    for entry in builder.build().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if orchestre_win::is_reparse_point(path).unwrap_or(false) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(&project.root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if let Some(matcher) = &glob_matcher
            && !matcher.is_match(&rel)
        {
            continue;
        }
        files.push(rel);
    }
    files.sort();
    Ok(files)
}

fn patch_tool(
    project: &Project,
    _log: &SessionLog,
    input: &Value,
) -> Result<ToolOutput, ToolError> {
    let path = input["path"]
        .as_str()
        .ok_or_else(|| ToolError::error("bad_path", "apply_patch needs a path"))?;
    let old_text = input["old_text"]
        .as_str()
        .ok_or_else(|| ToolError::error("no_match", "apply_patch needs old_text"))?;
    let new_text = input["new_text"]
        .as_str()
        .ok_or_else(|| ToolError::error("no_match", "apply_patch needs new_text"))?;
    if old_text.is_empty() {
        return create_file(project, path, new_text);
    }
    if old_text == new_text {
        return Err(ToolError::error(
            "no_change",
            "old_text and new_text are the same",
        ));
    }
    let (mut opened, display) = project.resolve(path, Access::Write, OpenKind::ReadWrite)?;
    if !opened.identity.is_file {
        return Err(ToolError::error("not_a_file", "apply_patch needs a file"));
    }
    if opened.identity.readonly {
        return Err(ToolError::error("read_only", "the file is read-only"));
    }
    let mut bytes = Vec::new();
    opened
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|_| ToolError::error("io", "seek failed"))?;
    opened
        .file
        .read_to_end(&mut bytes)
        .map_err(|_| ToolError::error("io", "the file could not be read"))?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(ToolError::error(
            "too_large",
            "the file is larger than 2 MiB",
        ));
    }
    if is_binary(&bytes) {
        return Err(ToolError::error("binary", "binary files are refused"));
    }
    let after = apply_bytes(&bytes, old_text, new_text)?;
    opened
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|_| ToolError::error("io", "seek failed"))?;
    Ok(ToolOutput {
        text: format!("patched {display}"),
        status_ok: true,
        full_output_blob: None,
        denied: false,
        file_change: Some(PendingChange {
            path: display,
            pre_image: Some(bytes),
            after,
            created_dirs: Vec::new(),
        }),
    })
}

/// Write after `file_changed` is on disk. Called by the loop.
pub fn commit_patch(project: &Project, change: &PendingChange) -> Result<(), ToolError> {
    if change.pre_image.is_none() {
        let full = project
            .root
            .join(change.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let mut opened = orchestre_win::open_nofollow(&full, OpenKind::CreateNew)
            .map_err(|_| ToolError::error("io", "the new file could not be created"))?;
        if !orchestre_win::path_is_within(&opened.identity.final_path, &project.final_root) {
            drop(opened);
            let _ = std::fs::remove_file(&full);
            return Err(ToolError::denied(
                "outside_project",
                "the new file resolved outside the project",
            ));
        }
        opened
            .file
            .write_all(&change.after)
            .map_err(|_| ToolError::error("io", "the new file could not be written"))?;
        opened
            .file
            .sync_data()
            .map_err(|_| ToolError::error("io", "the new file could not be flushed"))?;
        return Ok(());
    }
    let (mut opened, _) = project.resolve(&change.path, Access::Write, OpenKind::ReadWrite)?;
    opened
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|_| ToolError::error("io", "seek failed"))?;
    opened
        .file
        .write_all(&change.after)
        .map_err(|_| ToolError::error("io", "write failed"))?;
    opened
        .file
        .set_len(change.after.len() as u64)
        .map_err(|_| ToolError::error("io", "truncate failed"))?;
    opened
        .file
        .sync_data()
        .map_err(|_| ToolError::error("io", "flush failed"))?;
    Ok(())
}

fn create_file(project: &Project, path: &str, new_text: &str) -> Result<ToolOutput, ToolError> {
    crate::paths::check_path_text(path)?;
    crate::names::check_names(
        &path.replace('\\', "/"),
        Access::Write,
        &project.extra_refuse,
    )?;
    let full = project
        .root
        .join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
    if full.exists() {
        return Err(ToolError::error(
            "already_exists",
            "that file already exists; edit it instead",
        ));
    }
    let mut created_dirs = Vec::new();
    if let Some(parent) = full.parent() {
        let mut current = project.root.clone();
        if let Ok(rel) = parent.strip_prefix(&project.root) {
            for part in rel.components() {
                current.push(part);
                if !current.exists() {
                    std::fs::create_dir(&current)
                        .map_err(|_| ToolError::error("io", "a folder could not be created"))?;
                    if let Ok(rel) = current.strip_prefix(&project.root) {
                        created_dirs.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                } else if orchestre_win::is_reparse_point(&current).unwrap_or(false) {
                    return Err(ToolError::denied(
                        "link",
                        "links inside the project are refused",
                    ));
                }
            }
        }
    }
    // The empty file is created only after `file_changed` is logged; see `commit_patch`.
    let display = path.replace('\\', "/");
    Ok(ToolOutput {
        text: format!("created {display}"),
        status_ok: true,
        denied: false,
        full_output_blob: None,
        file_change: Some(PendingChange {
            path: display,
            pre_image: None,
            after: new_text.as_bytes().to_vec(),
            created_dirs,
        }),
    })
}

fn apply_bytes(bytes: &[u8], old_text: &str, new_text: &str) -> Result<Vec<u8>, ToolError> {
    let decoded = decode(bytes).map_err(|_| ToolError::error("encoding", "invalid UTF-16"))?;
    if decoded.encoding == Encoding::Bytes {
        return apply_byte_match(bytes, old_text, new_text);
    }
    let hay = decoded.text.replace("\r\n", "\n");
    let needle = old_text.replace("\r\n", "\n");
    let positions = find_all(&hay, &needle);
    if positions.is_empty() {
        return Err(ToolError::error("no_match", no_match_hint(&hay, &needle)));
    }
    if positions.len() > 1 {
        let lines: Vec<String> = positions
            .iter()
            .take(5)
            .map(|p| line_of(&hay, *p).to_string())
            .collect();
        return Err(ToolError::error(
            "ambiguous",
            format!(
                "the text matches more than once, at lines {}",
                lines.join(", ")
            ),
        ));
    }
    let start = positions[0];
    let end = start + needle.len();
    let mut next = String::new();
    next.push_str(&hay[..start]);
    next.push_str(&new_text.replace("\r\n", "\n"));
    next.push_str(&hay[end..]);
    // Compare with CRLF read as LF, then write new breaks in the matched style, else the file's.
    let newline = if bytes.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else if old_text.contains('\n') || new_text.contains('\n') {
        "\n"
    } else {
        first_newline(bytes)
    };
    Ok(encode(&next, decoded.encoding, newline))
}

/// Match a non-UTF-8 file byte for byte. ASCII edits splice the original
/// bytes, so a Windows-1252 byte is not rewritten as a replacement character.
fn apply_byte_match(bytes: &[u8], old_text: &str, new_text: &str) -> Result<Vec<u8>, ToolError> {
    if !new_text.is_ascii() || !old_text.is_ascii() {
        return Err(ToolError::error(
            "encoding",
            "non-ASCII text is refused for this file",
        ));
    }
    let (hay, map) = lf_bytes(bytes);
    let needle = old_text.replace("\r\n", "\n").into_bytes();
    let positions = find_all_bytes(&hay, &needle);
    if positions.is_empty() {
        return Err(ToolError::error("no_match", "old_text was not found"));
    }
    if positions.len() > 1 {
        return Err(ToolError::error(
            "ambiguous",
            "the text matches more than once",
        ));
    }
    let start = map[positions[0]];
    let end = if positions[0] + needle.len() < map.len() {
        map[positions[0] + needle.len()]
    } else {
        bytes.len()
    };
    let newline = if bytes[start..end].windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        first_newline(bytes)
    };
    let replacement = if newline == "\r\n" {
        new_text.replace('\n', "\r\n").into_bytes()
    } else {
        new_text.replace("\r\n", "\n").into_bytes()
    };
    let mut out = Vec::with_capacity(bytes.len() - (end - start) + replacement.len());
    out.extend_from_slice(&bytes[..start]);
    out.extend_from_slice(&replacement);
    out.extend_from_slice(&bytes[end..]);
    Ok(out)
}

/// Normalized bytes plus, for each normalized index, the original byte index.
fn lf_bytes(bytes: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let mut hay = Vec::with_capacity(bytes.len());
    let mut map = Vec::with_capacity(bytes.len() + 1);
    let mut i = 0;
    while i < bytes.len() {
        map.push(i);
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            hay.push(b'\n');
            i += 2;
        } else {
            hay.push(bytes[i]);
            i += 1;
        }
    }
    map.push(bytes.len());
    (hay, map)
}

fn find_all_bytes(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start + needle.len() <= hay.len() {
        if &hay[start..start + needle.len()] == needle {
            out.push(start);
            start += 1;
        } else {
            start += 1;
        }
    }
    out
}

fn find_all(hay: &str, needle: &str) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(pos) = hay[start..].find(needle) {
        let abs = start + pos;
        out.push(abs);
        start = abs + 1;
    }
    out
}

fn line_of(text: &str, pos: usize) -> usize {
    text[..pos].bytes().filter(|&b| b == b'\n').count() + 1
}

fn no_match_hint(hay: &str, needle: &str) -> String {
    if needle.lines().any(|l| {
        l.split_once('|')
            .is_some_and(|(n, _)| n.chars().all(|c| c.is_ascii_digit()))
    }) {
        return "old_text was not found; it looks like it still has N| line prefixes".into();
    }
    let squeezed_h: String = hay.chars().filter(|c| !c.is_whitespace()).collect();
    let squeezed_n: String = needle.chars().filter(|c| !c.is_whitespace()).collect();
    if !squeezed_n.is_empty() && squeezed_h.contains(&squeezed_n) {
        return "old_text was not found; only whitespace differs".into();
    }
    if let Some(first) = needle.lines().next()
        && let Some((i, _)) = hay.lines().enumerate().find(|(_, l)| *l == first)
    {
        return format!(
            "old_text was not found; the first line matches at line {}",
            i + 1
        );
    }
    "old_text was not found".into()
}

fn ok(text: String) -> ToolOutput {
    ToolOutput {
        text,
        status_ok: true,
        denied: false,
        file_change: None,
        full_output_blob: None,
    }
}

pub fn unified_diff(path: &str, before: &[u8], after: &[u8]) -> String {
    format!(
        "--- a/{path}\n+++ b/{path}\n@@ hashes {} -> {} @@\n",
        sha256_hex(before),
        sha256_hex(after)
    )
}
