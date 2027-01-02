# Documentation

Start with the repository [`README.md`](../README.md) for a Windows first run: build, key, chat, serve, and the GUI.

| Document | What it covers |
| --- | --- |
| [`commands.md`](commands.md) | Every user-facing shell command, every chat command, flags, and the replies the program prints |
| [`features.md`](features.md) | Sessions, files, commands, approvals, git, web, launch, MCP, docs index, budgets, config, and the limits of this build |
| [`gui.md`](gui.md) | How this repository expects the separate GUI to start, and what the window does with `orchestre serve` |
| [`protocol-changes.md`](protocol-changes.md) | Client protocol and the `orchestre serve` endpoint |
| [`ms1-spikes.md`](ms1-spikes.md) | SP1, SP2, and SP3 decisions |
| [`ms3.md`](ms3.md) | Command path, approvals, and spawn |
| [`ms4.md`](ms4.md) | Cost baseline and `orchestre eval` |
| [`ms5.md`](ms5.md) | Cost levers. They stay off |
| [`ms6.md`](ms6.md) | Named-pipe daemon |
| [`ms7.md`](ms7.md) | Web fetch, fixture search, and app launch |
| [`ms8.md`](ms8.md) | MCP, docs index, and the benchmarker |
| [`sp8.md`](sp8.md) | Why the docs index reads live workspace source |

`AGENTS.md` and `CONTRIBUTING.md` are for changing this repository. `SECURITY.md` is the vulnerability report path.

The GUI program itself is documented in the `OrchestrUI` repository (`README.md` and `docs/install.md`). This folder records how that window uses `orchestre serve`.
