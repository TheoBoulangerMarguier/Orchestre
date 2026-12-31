# Orchestre orchestrator

A headless Rust agent orchestrator for Windows that aims for the lowest cost per successful task. The GUI is a separate client in the `OrchestrUI` repository.

## Layout

| Crate | Holds |
| --- | --- |
| `crates/orchestre-protocol` | Message types only. Pinned by the GUI; record changes in `docs/protocol-changes.md` |
| `crates/orchestre-core` | Loop, session log, prompt, budgets, providers, tools, checkpoints |
| `crates/orchestre-win` | Windows-only code (unsafe lives here) |
| `crates/orchestre-cli` | The `orchestre` binary |

The target is Windows. The core also builds and tests on Linux with a stand-in for the Windows path checks; that stand-in is not a security boundary. Windows behaviour is proven by CI on `windows-latest`.

## Rules

- A request is a pure function of the session log. Never edit the tool list or system prompt during a session.
- Every line of the session log is flushed before it is acted on or shown.
- No model-written code runs outside the one sandboxed spawn path.
- Tests never call a live model and never need an API key.
- Comments explain why, not what.

## Commands

```text
cargo build
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo audit
gitleaks git --redact --verbose --exit-code 1
```

To type-check the Windows code from Linux:

```text
rustup target add x86_64-pc-windows-gnu
cargo clippy --target x86_64-pc-windows-gnu --all-targets -- -D warnings
```

Install missing tools when needed:

```text
rustup component add rustfmt clippy
cargo install cargo-audit --locked --version 0.23.0
```

CI downloads gitleaks 8.30.1 for the secret scan. Locally, install that same release if `gitleaks` is not already on `PATH`.

## Done

Format, clippy with warnings denied, tests, audit and the secret scan all pass, and CI on `main` is green.

## Workflow

No review or approval step. `main` rejects direct pushes, so land through a pull request and merge it once CI is green; see `CONTRIBUTING.md`.
