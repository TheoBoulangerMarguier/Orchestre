# Orchestre orchestrator

A headless Rust agent orchestrator for Windows. It runs the model loop, keeps the prompt small and cache-friendly, enforces budgets, and runs model-written commands only in a Windows sandbox. The GUI client lives in the `OrchestrUI` repository.

Under construction. The command-line client can start a session, keep an append-only log, and read or patch files inside a project folder. This build does not run model-written commands.

```text
orchestre key set
orchestre run "read hello.txt" --workspace .
orchestre chat --workspace .
orchestre resume <session-id>
orchestre sessions list
orchestre serve --stdio
orchestre serve --ensure
```

Without a stored key the program stops and makes no network call. Tests use a fake provider (`--fake`) and never need a key.

A project folder may be a local Windows path, including the verbatim form `\\?\C:\...` that `canonicalize` returns. A UNC path such as `\\server\share` is refused.

See `docs/protocol-changes.md` for the client protocol, `docs/ms1-spikes.md` for the spike decisions, `docs/ms7.md` for web fetch and app launch, `docs/ms8.md` for MCP, the docs index, and the benchmarker, and `AGENTS.md` for the check commands. Web tools and app launch stay off unless they are enabled at session start.

```text
orchestre benchmarks
orchestre correlate
```
