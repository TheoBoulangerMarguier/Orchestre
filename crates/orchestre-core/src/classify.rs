//! Local command classification. This decides when to ask. It does not enforce
//! a sandbox, and it does not start a process.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandClass {
    ReadOnly,
    WorkspaceWrite,
    Network,
    Destructive,
    Unknown,
}

/// Classify one command line. Unknown strings, including encoded PowerShell,
/// need approval once a shell exists. Nothing here runs the command.
pub fn classify_command(command: &str) -> CommandClass {
    let text = command.trim();
    if text.is_empty() {
        return CommandClass::Unknown;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("-encodedcommand") || lower.contains(" -enc ") {
        return CommandClass::Unknown;
    }
    if looks_network(&lower) {
        return CommandClass::Network;
    }
    if looks_destructive(&lower) {
        return CommandClass::Destructive;
    }
    if looks_write(&lower) {
        return CommandClass::WorkspaceWrite;
    }
    if looks_read(&lower) {
        return CommandClass::ReadOnly;
    }
    CommandClass::Unknown
}

fn looks_network(lower: &str) -> bool {
    const MARKERS: [&str; 6] = [
        "curl ",
        "wget ",
        "invoke-webrequest",
        "invoke-restmethod",
        "git fetch",
        "git pull",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

fn looks_destructive(lower: &str) -> bool {
    const MARKERS: [&str; 6] = [
        "git push",
        "git reset",
        "git clean",
        "remove-item",
        "rm -",
        "del ",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

fn looks_write(lower: &str) -> bool {
    lower.contains("set-content")
        || lower.contains("out-file")
        || lower.contains(" > ")
        || lower.starts_with("cargo build")
        || lower.starts_with("cargo test")
}

fn looks_read(lower: &str) -> bool {
    lower.starts_with("git status")
        || lower.starts_with("git diff")
        || lower.starts_with("git log")
        || lower.starts_with("get-content")
        || lower.starts_with("type ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_powershell_is_unknown() {
        assert_eq!(
            classify_command("powershell -EncodedCommand ZgBvAG8A"),
            CommandClass::Unknown
        );
    }

    #[test]
    fn status_is_read_only_and_push_is_destructive() {
        assert_eq!(classify_command("git status"), CommandClass::ReadOnly);
        assert_eq!(classify_command("git push"), CommandClass::Destructive);
        assert_eq!(
            classify_command("curl https://example.invalid"),
            CommandClass::Network
        );
    }
}
