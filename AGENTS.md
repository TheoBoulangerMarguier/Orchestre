# Orchestre orchestrator

Kickoff crate for the Orchestre orchestrator. It only proves that the Rust toolchain works. Product behavior is not implemented here.

## Commands

```text
cargo build
cargo test
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo audit
gitleaks git --redact --verbose --exit-code 1
```

Install missing tools when needed:

```text
rustup component add rustfmt clippy
cargo install cargo-audit --locked --version 0.23.0
```

CI downloads gitleaks 8.30.1 for the secret scan. Locally, install that same release if `gitleaks` is not already on `PATH`.

## Done

`cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all-targets --all-features`, `cargo audit`, and `gitleaks git --redact --verbose --exit-code 1` all pass.
