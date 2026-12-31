//! Local symbol map. The lever stays off, so the prompt does not include it.

use std::fs;
use std::path::Path;

use ignore::WalkBuilder;

const MAP_CAP: usize = 8_192;

/// Declaration lines from source files under `root`, capped.
/// The walk skips hidden directories. It does not start a process.
pub fn symbol_map(root: &Path) -> String {
    let mut lines = Vec::new();
    let walker = WalkBuilder::new(root).hidden(true).git_ignore(true).build();
    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        if !matches!(ext, "rs" | "py" | "js" | "ts" | "go") {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        for line in text.lines() {
            if is_decl(line) {
                lines.push(format!("{rel}: {}", line.trim()));
            }
        }
    }
    lines.sort();
    let mut out = String::from("Symbol map\n");
    for line in lines {
        if out.len() + line.len() + 1 > MAP_CAP {
            out.push_str("…\n");
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn is_decl(line: &str) -> bool {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("pub ")
        .or_else(|| trimmed.strip_prefix("pub(crate) "))
        .unwrap_or(trimmed);
    let rest = rest.strip_prefix("async ").unwrap_or(rest);
    rest.starts_with("fn ")
        || rest.starts_with("struct ")
        || rest.starts_with("enum ")
        || rest.starts_with("trait ")
        || rest.starts_with("impl ")
        || rest.starts_with("type ")
        || rest.starts_with("const ")
        || rest.starts_with("def ")
        || rest.starts_with("class ")
        || rest.starts_with("function ")
}
