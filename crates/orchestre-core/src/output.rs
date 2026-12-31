//! Cut command output before it enters the prompt.
//!
//! The full text stays on disk. The model sees a head, a tail, and lines that
//! look like errors. The cap uses 3 bytes per token, matching the other limits.

const BYTES_PER_TOKEN: usize = 3;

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
    use super::filter_command_output;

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
}
