# Features

This page describes what the current build does. It follows the code. It does not claim SP1 passed, that the network is off, that the user profile has a read fence, or that a model command runs in a Windows sandbox.

Named paths in a command are checked before the command starts. A path the check does not see is not confined. The command runs as the current user.

## Sessions

`orchestre run` and `orchestre chat` start a new session. The id looks like `20270102T153000Z-a1b2c3`: a UTC timestamp and six hex digits. The log is append-only. Each line is flushed before it is acted on or shown.

The session folder is `%LOCALAPPDATA%\Orchestre\sessions\<session-id>\`. It holds `events.jsonl`, a `blobs` folder, and a lock file. One workspace folder can have one running session. A second start on that folder fails.

On session start, logs older than `keep_days` (default 30) are removed, unless that session is open.

`orchestre resume` reopens a log and recovers an interrupted turn. The CLI resume command then exits. The GUI can resume a session and keep talking, through `orchestre serve`.

The request sent to the model is built from the session log and from a tool list frozen at session start. The tool list and the system prompt are not edited later in the session.

## Trust and project instructions

A new folder asks whether you trust it. Trust is stored as the canonical path. A trusted folder loads `AGENTS.md` into the frozen instructions, up to `instruction_bytes`. The read does not follow a link out of the project. An untrusted folder does not load that file.

Eval mode never loads instructions and never treats the folder as trusted.

## File tools

These tools are always in the list. They stay inside the project folder. Absolute paths, `..`, and links that leave the project are refused. Binary files are refused. A read is capped (default 65536 bytes). A patch file larger than 2 MiB is refused.

| Tool | What the model can do |
| --- | --- |
| `read` | Read a text file as numbered lines. Optional `start_line` and `line_count` |
| `grep` | Search file contents with a regular expression. Optional path, glob, ignore case, and offset |
| `glob` | List paths that match a glob. Results are paged |
| `apply_patch` | Replace one exact match, or create a file when `old_text` is empty |

`apply_patch` does not ask for approval. The path rules still apply. A write that leaves the project does not happen. Search skips `.git` and follows ignore files. Links are not followed.

File tools do not run a shell.

## Model commands

The model has a `shell` tool. Every command waits for approval. The approval title is the exact command text. The only scope is once. A later command with different text asks again. Eval mode denies every command. Deny does not start the process.

Before the command starts, each path the check can see is tested with the same rules as the file tools. Quoted strings, redirects, and tokens with a path separator are among the names it collects. Absolute paths, `..`, and a write that leaves the project are refused. A path the check does not see is not confined by an operating-system fence.

The command runs as the current user. On Windows the program is Windows PowerShell 5.1 (`powershell.exe -NoProfile -NonInteractive`). The script is written to stdin. The child environment is cleared, then a short allowlist is set. On Windows the process is placed in a Job Object. Cancel ends that tree. One command may run up to ten minutes.

A command that invokes `git` or `git.exe` is refused. Git stays an orchestrator action.

Command output is redacted, filtered, and capped. If the summary is shorter than the full log, the full log is stored in the session. Known cargo, rustc, and pytest output keeps the failing lines.

This path does not switch Windows accounts, does not turn the network off, and does not fence reads of the user profile.

## Approvals

Chat answers with `/allow` and `/deny`. The GUI answers with Allow once or Deny. A protocol client answers with `answer`. The first answer wins. A later answer is refused.

| Action | Scopes offered |
| --- | --- |
| Shell command | Once |
| Web search, web fetch, app launch | Once |
| Git commit, push, fetch, pull | Once, or session |
| MCP load or dispatch | Once, or session. A session grant is bound to those arguments |

After web content enters the session, session grants are cleared.

The approval text for a command includes the warning that the command runs as the current user and is not a Windows sandbox.

## Git actions

The model has no git tool. You ask for an action. Orchestre asks for approval, then runs git as the current user.

| Action | What runs after approval |
| --- | --- |
| Commit | `git commit -m <message>` of the current index. Nothing is staged for you |
| Push | `git push` to the URL read from that remote, and the named branch |
| Fetch | `git fetch` from that remote URL |
| Pull | `git pull --ff-only` from that remote URL and branch |

Remote and branch names cannot be empty, start with `-`, contain `..` or `\`, or contain control characters. Hooks and fsmonitor are disabled. `commit.gpgsign` is forced off. Local config that names a helper program is overridden for that run.

Chat commands: [`commands.md`](commands.md). The current GUI does not send git actions. See [`gui.md`](gui.md).

These actions use the network when the remote needs it. This page does not claim the network is off. GitHub credentials stay in the user's git setup. They are not copied into a sandbox account. SP1 has not passed, so there is no sandbox account.

## Web tools

Off unless enabled at session start with `--web`, with the protocol override `web`, or with `[web] enabled = true` in the user config. The tool list is not changed later.

When they are on, the model has `web_search` and `web_fetch`. Every call asks for approval. The prompt shows the full query or the full URL. There is no session grant. Eval mode denies them.

Fetch is `http` or `https` GET only. It sends no cookies and no auth. The name is resolved. Loopback, private, link-local, and special addresses are refused. The connection uses the checked IP. Every redirect is checked again. The model sees a title, the URL, and a short extract. The page is stored in the session. Page text is data.

On Windows the fetch helper runs in an AppContainer with only the `internetClient` capability. If that start fails, the fetch fails. The helper is not started unconfined. That helper confinement is not the SP1 sandbox, and it is not a claim that the rest of the product has the network off.

Search uses a fixture backend. No live search backend is called. A backend that needs a key or money stays unused.

## App launch

Off unless enabled at session start with `--launch`, the protocol override `launch`, or `[launch] enabled = true` in the user config.

The user writes `%APPDATA%\Orchestre\apps.toml`. Each app has an id, an absolute executable path, a fixed argument template, and `accept` of `path` or `https`. The model supplies only the app id and a workspace path or an `https` URL. Every launch asks for approval. The prompt shows the resolved executable and arguments. There is no session grant.

The launched app is not sandboxed. It runs with normal Windows permissions, including network and files. Approval is consent, not containment. A browser that is already running may open a URL in the logged-in profile unless the registered template starts a separate profile.

Example shape, with a path you replace yourself:

```toml
[[app]]
id = "viewer"
exe = 'C:\Windows\System32\notepad.exe'
template = ["{target}"]
accept = "path"
```

## MCP

Servers are listed in `%APPDATA%\Orchestre\mcp.toml`. Session start reads names and one-line descriptions. It does not start a local server, run `initialize`, or call `tools/list`.

After approval, `mcp_load` starts the server. The schema is appended as a message. The call goes through `mcp_dispatch`. The tool list does not change. A local server starts with a cleared environment. A server marked as needing network is not started. The config file must not contain `api_key`, `token`, `password`, or `secret`. Eval mode denies MCP calls.

Example shape:

```toml
[[server]]
name = "fixture"
description = "Echoes text"
command = 'C:\path\to\server.exe'
args = []
```

Use an absolute `command` path. Do not put a key in this file.

## Documentation index

`doc_search` and `doc_lookup` read a local index of the live workspace sources and their rustdoc comments. Lookup returns the signature and doc comment unchanged. After a source change, lookup returns the new signature. The index does not scrape HTML and does not fetch docs.rs. A dependency version other than the lockfile version is refused. The indexer does not run `build.rs` or proc macros. Detail: [`sp8.md`](sp8.md).

## Provider, models, and cost

Without `--fake`, the provider is Anthropic at `https://api.anthropic.com`. The default model is `claude-sonnet-5-6`. Other built-in names: `claude-opus-5-6`, `claude-fable-5-2`, `claude-haiku-5-5`. An unknown model stops startup.

Default effort is `medium`. Default `max_tokens` is 16000.

Default limits:

| Limit | Default |
| --- | --- |
| `session_usd` | 2.00 |
| `model_turns` | 40 |
| `tool_calls` | 100 |
| `wall_minutes` | 30 |
| `context_tokens` | 100000 |
| `tool_result_tokens` | 8000 |
| `read_file_bytes` | 65536 |
| `instruction_bytes` | 8192 |

Prices used for the dollar cap are the built-in table dated 2026-12-30. `%APPDATA%\Orchestre\prices.toml` is read if present. This build does not apply rates from that file.

`orchestre run --budget-usd` sets the session dollar cap for that run. Chat can change a limit with `/budget`.

## User config

`%APPDATA%\Orchestre\config.toml` is optional. Unknown keys are refused. `version`, if present, must be 1.

```toml
version = 1

[provider]
model = "claude-sonnet-5-6"
effort = "medium"
max_tokens = 16000

[limits]
session_usd = 2.00
model_turns = 40
tool_calls = 100
wall_minutes = 30
context_tokens = 100000
tool_result_tokens = 8000
read_file_bytes = 65536
instruction_bytes = 8192

[files]
refuse = []

[logs]
keep_days = 30

[web]
enabled = false

[launch]
enabled = false
```

`[files] refuse` adds path patterns the file tools refuse.

A trusted project may contain `.orchestre.toml`. That file may only set `limits` and `files`. A limit may only be lowered. Any other key makes the whole repo file ignored. The user config is unchanged in that case.

## Cost levers

Compaction, the context-budget sweep as a session setting, the symbol map, the effort cascade, and the local adapter exist in the code and stay off. Setting one to true in the user config stops startup. The repo file cannot turn a lever on. `orchestre eval --fake --context-sweep` prints a fake table. It does not change the session budget. No lever is claimed to save money. The live baseline is on hold.

## Eval and benchmarks

`orchestre eval --fake` runs the 12 seed tasks with the fake provider. `orchestre eval` without `--fake` exits and says the live baseline is on hold. `orchestre benchmarks` prints cached public tables. `orchestre correlate` reads existing session logs and does not call a model. See [`commands.md`](commands.md), [`ms4.md`](ms4.md), and [`ms8.md`](ms8.md).

## Serve and the GUI

`orchestre serve` is the client endpoint. On Windows it is a named pipe for the current user. The GUI lives in `OrchestrUI` and is documented for launch in [`gui.md`](gui.md). Closing a pipe client does not cancel a running turn. A second `orchestre serve` cannot take the same pipe name.

Sandboxed-client rejection is not implemented. This build does not refuse a client because of a sandbox check.

## API key

`orchestre key set` reads a hidden prompt and stores the Anthropic key. On Windows the store is Credential Manager. The key is not a config field and not a command-line argument. Session logs redact stored secrets. This page does not claim the key can never be exposed. `key delete` removes it. The GUI never reads or writes the key.

## What this build does not do

- It does not run model commands in the SP1 two-account sandbox. SP1 has not passed.
- It does not turn the network off.
- It does not put a read fence on the user profile.
- It does not give the model a git tool.
- It does not call a live web search backend.
- It does not make the live eval baseline. Paid eval is on hold.
- It does not start `orchestre serve` automatically with Windows.
- Linux can build and test the core with a stand-in for the Windows path checks. That stand-in is not a security boundary. The product target is Windows.
