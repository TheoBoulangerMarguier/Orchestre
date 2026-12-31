# Orchestre orchestrator

A headless Rust agent orchestrator for Windows. It runs the model loop, keeps the prompt small and cache-friendly, and enforces budgets. The GUI client lives in the `OrchestrUI` repository.

The model can run a command after approval. The approval shows the exact command. Named paths are checked before the command starts. A path the check does not see is not confined. The command runs as the current user. This is not a Windows sandbox. The model has no git tool. SP1 has not passed. This README does not claim that the network is off, or that the user profile has a read fence.

Build on Windows:

```text
cargo build -p orchestre-cli
```

The program is `target\debug\orchestre.exe`. Then:

```text
orchestre key set
orchestre run "read hello.txt" --workspace . --fake
orchestre chat --workspace . --fake
orchestre resume <session-id>
orchestre sessions list
orchestre serve
orchestre serve --stdio
orchestre serve --ensure
```

`--fake` uses the fake provider and never calls a paid API. Without `--fake` and without a stored key, the program stops and makes no network call. `orchestre key set` reads the key from a hidden prompt.

A project folder may be a local Windows path, including the verbatim form `\\?\C:\...` that `canonicalize` returns. A UNC path such as `\\server\share` is refused.

See `docs/protocol-changes.md` for the client protocol, `docs/ms1-spikes.md` for the spike decisions, `docs/ms3.md` for the command path, `docs/ms7.md` for web fetch and app launch, `docs/ms8.md` for MCP, the docs index, and the benchmarker, and `AGENTS.md` for the check commands. Web tools and app launch stay off unless they are enabled at session start.

```text
orchestre benchmarks
orchestre correlate
```
