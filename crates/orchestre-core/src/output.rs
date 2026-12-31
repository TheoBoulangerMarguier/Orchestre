//! Cut command output before it enters the prompt.
//!
//! The full text stays on disk. Known test and build output keeps the failing
//! lines. Other output keeps a head, a tail, and lines that look like errors.
//! The cap uses 3 bytes per token, matching the other limits.

use crate::session::{LogError, SessionLog};

const BYTES_PER_TOKEN: usize = 3;

/// Text the model may see, and the blob of the full log when that text is shorter.
pub struct StoredOutput {
    pub text: String,
    pub full_output_blob: Option<String>,
}

pub fn filter_command_output(text: &str, max_tokens: usize) -> String {
    let cap = max_tokens.saturating_mul(BYTES_PER_TOKEN);
    if text.len() <= cap {
        return text.to_string();
    }
    let head_budget = cap / 3;
    let tail_budget = cap / 3;
    let error_budget = cap.saturating_sub(head_budget + tail_budget);
    let head = take_prefix(text, head_budget);
    let tail = take_suffix(text, tail_budget);
    let errors = error_lines(text, error_budget);
    let mut out = String::new();
    out.push_str(head);
    if !errors.is_empty() {
        out.push_str("\n...\n");
        out.push_str(&errors);
    }
    out.push_str("\n...\n");
    out.push_str(tail);
    out
}

/// Keep failing lines from cargo, rustc, and pytest. Other text uses the usual filter.
pub fn summarize_command_output(text: &str, max_tokens: usize) -> String {
    let kept = failure_lines(text);
    if kept.is_empty() {
        return filter_command_output(text, max_tokens);
    }
    filter_command_output(&kept, max_tokens)
}

/// Store the full log when the summary is shorter than the original text.
pub fn store_command_output(
    log: &SessionLog,
    text: &str,
    max_tokens: usize,
) -> Result<StoredOutput, LogError> {
    let summary = summarize_command_output(text, max_tokens);
    if summary == text {
        return Ok(StoredOutput {
            text: summary,
            full_output_blob: None,
        });
    }
    let hash = log.write_blob(text.as_bytes())?;
    Ok(StoredOutput {
        text: format!("{summary}\nfull output: {hash}"),
        full_output_blob: Some(hash),
    })
}

fn failure_lines(text: &str) -> String {
    if !looks_like_test_or_build(text) {
        return String::new();
    }
    let mut out = String::new();
    let mut in_failures = false;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line == "failures:" {
            in_failures = true;
            push_line(&mut out, line);
            continue;
        }
        if in_failures {
            if line.starts_with("test result:") {
                in_failures = false;
            } else if !line.is_empty() {
                push_line(&mut out, line);
                continue;
            }
        }
        if is_failure_line(line) {
            push_line(&mut out, line);
        }
    }
    out
}

fn looks_like_test_or_build(text: &str) -> bool {
    text.contains("test result:")
        || text.contains("error[")
        || text.contains("error:")
        || text.contains("FAILED")
        || text.contains("passed")
        || text.contains("Compiling ")
}

fn is_failure_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let lower = line.to_ascii_lowercase();
    trimmed.starts_with("error")
        || trimmed.starts_with("-->")
        || trimmed.starts_with("E ")
        || lower.contains("failed")
        || lower.contains("panicked")
        || lower.contains("assertion")
        || lower.contains("failures:")
}

fn push_line(out: &mut String, line: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(line);
}

fn take_prefix(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn take_suffix(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let mut start = text.len() - budget;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn error_lines(text: &str, budget: usize) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if !(lower.contains("error") || lower.contains("fail") || lower.contains("panic")) {
            continue;
        }
        if out.len() + line.len() + 1 > budget {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{filter_command_output, store_command_output, summarize_command_output};
    use crate::session::SessionLog;

    #[test]
    fn short_output_is_unchanged() {
        assert_eq!(filter_command_output("ok\n", 100), "ok\n");
    }

    #[test]
    fn long_output_keeps_an_error_line() {
        let mut text = "head\n".repeat(200);
        text.push_str("error: boom\n");
        text.push_str(&"tail\n".repeat(200));
        let filtered = filter_command_output(&text, 40);
        assert!(filtered.contains("error: boom"), "{filtered}");
        assert!(filtered.len() < text.len());
    }

    #[test]
    fn cargo_test_keeps_the_failed_test() {
        let mut text = String::from("running 2 tests\n");
        text.push_str("test ok_one ... ok\n");
        text.push_str("test broken ... FAILED\n");
        text.push_str("\nfailures:\n\n---- broken stdout ----\nthread 'broken' panicked at src/lib.rs:2:5:\nassertion failed: left == right\n\nfailures:\n    broken\n\n");
        text.push_str("test result: FAILED. 1 passed; 1 failed\n");
        text.push_str(&"noise\n".repeat(80));
        let summary = summarize_command_output(&text, 80);
        assert!(summary.contains("test broken ... FAILED"), "{summary}");
        assert!(summary.contains("assertion failed"), "{summary}");
        assert!(!summary.contains("test ok_one"), "{summary}");
        assert!(!summary.contains("noise"), "{summary}");
    }

    #[test]
    fn rustc_error_keeps_the_location() {
        let text = "\
   Compiling demo v0.1.0
error[E0425]: cannot find value `missing` in this scope
 --> src/main.rs:2:5
  |
2 |     missing
  |     ^^^^^^^
";
        let summary = summarize_command_output(text, 200);
        assert!(summary.contains("error[E0425]"), "{summary}");
        assert!(summary.contains("--> src/main.rs:2:5"), "{summary}");
        assert!(!summary.contains("Compiling"), "{summary}");
    }

    #[test]
    fn pytest_keeps_failed_and_e_lines() {
        let text = "\
============================= test session starts ==============================
collected 2 items
test_ok.py .                                                             [ 50%]
test_bad.py F                                                            [100%]
=================================== FAILURES ===================================
E       assert 1 == 2
FAILED test_bad.py::test_bad - assert 1 == 2
========================= 1 failed, 1 passed in 0.01s =========================
";
        let summary = summarize_command_output(text, 200);
        assert!(summary.contains("E       assert 1 == 2"), "{summary}");
        assert!(summary.contains("FAILED test_bad.py"), "{summary}");
        assert!(!summary.contains("test_ok.py"), "{summary}");
    }

    #[test]
    fn full_log_is_stored_when_summary_is_shorter() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = SessionLog::create(dir.path(), "s").unwrap();
        let _ = &mut log;
        let text = "\
running 1 test
test broken ... FAILED

failures:
    broken

test result: FAILED. 0 passed; 1 failed
";
        let stored = store_command_output(&log, text, 200).unwrap();
        let hash = stored.full_output_blob.expect("blob");
        assert_eq!(log.read_blob(&hash).unwrap(), text.as_bytes());
        assert!(stored.text.contains("test broken ... FAILED"));
        assert!(!stored.text.contains("running 1 test"));
    }
}
