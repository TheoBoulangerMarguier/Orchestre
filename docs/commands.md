# Commands

Every command on this page is taken from the `orchestre` CLI and from chat. Flags that the program does not accept are not listed. Hidden helpers used by tests (`web-helper`, `mcp-fixture`, `launch-env-probe`) are not user commands.

On Windows, after `cargo build -p orchestre-cli`, run the program as `.\target\debug\orchestre.exe`. The word `orchestre` below means that path, unless you put `target\debug` on `PATH`. Help for any command:

```powershell
.\target\debug\orchestre.exe --help
.\target\debug\orchestre.exe chat --help
.\target\debug\orchestre.exe help serve
```

There is no `--version` flag.

`--workspace` omitted means the current folder. A project folder must be a local path. `\\server\share` is refused. `\\?\C:\...` is accepted.

## Shared flags

| Flag | Where | Meaning |
| --- | --- | --- |
| `--fake` | `run`, `chat`, `resume`, `eval`, `serve` | Scripted provider. Never calls a paid API. The environment variable `ORCHESTRE_FAKE` has the same effect for `run`, `chat`, `resume`, and `serve` |
| `--workspace <path>` | `run`, `chat` | Project folder. Default: current folder |
| `--web` | `run`, `chat` | Turn web tools on for this new session. Default is off, unless the user config enables them |
| `--launch` | `run`, `chat` | Turn app launch on for this new session. Same default rule as `--web` |

Without `--fake` and without a stored key, a command that needs a provider prints that no API key is stored and tells you to run `orchestre key set`. A store read error is printed instead. The process exits 2 and makes no network call.

With `--fake`, each model reply is the sentence `The fake provider is in use. No paid API was called.`

## `orchestre run`

```text
orchestre run [OPTIONS] <TASK>
```

Starts a session, sends `<TASK>` as the only user message, prints the outcome, and exits.

| Option | Meaning |
| --- | --- |
| `--workspace <WORKSPACE>` | Project folder |
| `--budget-usd <BUDGET_USD>` | Session spend cap for this run, in dollars. Overrides the config value for this session |
| `--eval` | Eval mode. The trust prompt is skipped. The folder is treated as untrusted. `AGENTS.md` is not loaded. Approvals are denied. A budget cannot be raised |
| `--fake` | Fake provider |
| `--web` | Enable web tools for this session |
| `--launch` | Enable app launch for this session |

If stdin is a terminal and `--eval` is not set, `run` asks `Trust this folder and load its instructions? [y/N]` when the folder is not already trusted. If stdin is not a terminal, the folder stays untrusted and there is no prompt.

Stderr prints `session` and the new session id.

Exit codes: `0` done or waiting, `1` other failure, `2` usage or missing key or bad config, `3` a budget limit, `4` provider failure, `5` cancelled.

## `orchestre chat`

```text
orchestre chat [OPTIONS]
```

| Option | Meaning |
| --- | --- |
| `--workspace <WORKSPACE>` | Project folder |
| `--fake` | Fake provider |
| `--web` | Enable web tools for this session |
| `--launch` | Enable app launch for this session |

Chat always asks the trust question when stdin is a terminal and the folder is not already trusted. It then prints `session` and the id on stderr, and reads lines from stdin. Empty lines are ignored. Any line that is not a chat command below is sent as a user message.

The model text is written to stdout. A finished turn prints a blank line. An approval prints `approval <request_id> <title>` on stderr. A git action that is waiting prints `approval <request_id>: /allow <request_id> or /deny <request_id>`.

Chat ends when you type `/quit` or when stdin closes. The process then exits 0.

One folder can have only one open session at a time. A second `chat` or `run` on the same folder fails with `another session is already running`.

### Chat commands

Type these as a whole line.

| Line | What it does |
| --- | --- |
| `/quit` | End chat. The session log stays on disk |
| `/cancel` | Set the cancel flag and report the turn as cancelled. The chat loop reads this only between turns. While a turn is running, chat is blocked in that turn, so this line is not read until the turn returns. Ctrl+C is not wired in this build |
| `/continue` | Continue a paused turn, for example after an approval or a raised budget |
| `/reject` | Reject the latest user turn. Files that turn created are removed. Files it changed are restored when the pre-image is still the recorded one. Other files are left alone and named in the log |
| `/budget <limit> <value>` | Set one limit for the rest of this session. See below |
| `/allow <request_id>` | Allow that request once |
| `/allow <request_id> session` | Allow that request and remember a session grant, when the action offers that scope |
| `/deny <request_id>` | Deny that request. A denied command is not run |
| `/git commit <message>` | Ask to commit the staged changes with that message |
| `/git push <remote> <branch>` | Ask to push that branch to that remote |
| `/git fetch <remote>` | Ask to fetch that remote |
| `/git pull <remote> <branch>` | Ask to fast-forward pull that branch from that remote |

Any other `/git` line prints:

```text
usage: /git commit <message> | /git push <remote> <branch> | /git fetch <remote> | /git pull <remote> <branch>
```

A bad `/allow` or `/deny` line prints:

```text
usage: /allow <request_id> [session] | /deny <request_id>
```

`/budget` needs exactly two arguments after the word. Otherwise chat prints `usage: /budget session_usd 3.0`. The limit name must be one of:

| Limit | Meaning |
| --- | --- |
| `session_usd` | Spend cap in dollars |
| `model_turns` | Model calls in the session |
| `tool_calls` | Tool calls in the session |
| `wall_minutes` | Wall-clock minutes |
| `context_tokens` | Context size |

An unknown name prints `unknown limit`. Eval mode refuses a raise. The new value is stored on the session. The command does not refuse a value lower than the current one.

A shell command, a web search, a web fetch, and an app launch offer only the once scope. `/allow <id> session` for those requests is refused. Git and MCP offer once and session. An MCP session grant covers only the same arguments.

After you allow a paused tool, chat continues the turn. After you deny a paused tool, chat continues and the denial is the tool result. A denied git action prints `git action denied` or `denied` and does not run git.

`/git commit` runs `git commit -m <message>`. It does not run `git add`. Stage the files yourself before you ask. Push, fetch, and pull use the remote URL that the approval showed. Pull is `--ff-only`. Hooks and fsmonitor stay off for these actions. The model cannot run git: a model command that invokes `git` or `git.exe` is refused.

## `orchestre resume`

```text
orchestre resume [OPTIONS] <SESSION_ID>
```

`--fake` selects the fake provider. The provider is opened so a missing key still stops the command. Resume then opens the session log, recovers an interrupted model call or tool, writes a resume event, prints `resumed <session-id>`, and exits 0.

It does not read further chat lines. It does not send a new user message. To continue the conversation, resume the session from the GUI, which talks to `orchestre serve`.

An unknown id, or a session that is already open, prints an error and exits 1.

## `orchestre sessions`

```text
orchestre sessions list
orchestre sessions show <ID>
orchestre sessions delete <ID>
```

`list` prints one session id per line, sorted, from `%LOCALAPPDATA%\Orchestre\sessions`. A folder counts only when it contains `events.jsonl` and the name is a legal session id.

`show` prints the contents of that session's `events.jsonl`. A missing file prints the I/O error and exits 1.

`delete` removes the session folder. A session that is open cannot be deleted. The command exits 1 on failure and prints nothing on success.

None of these three commands needs an API key.

## `orchestre key`

```text
orchestre key set
orchestre key status
orchestre key delete
```

`set` prints `API key:` on stderr and reads one line with echo turned off when stdin is a console. It does not take the key as an argument. Do not put the key on the command line, in a file, or in chat.

| Result | Printed text | Exit |
| --- | --- | --- |
| Stored | `stored` | 0 |
| Empty line | `no key entered` | 2 |
| Store failed | `the key could not be stored` | 1 |
| Read failed | (no extra line) | 2 |

`status` prints `a key is stored` or `no key is stored` and exits 0. A read error exits 1 and prints nothing.

`delete` removes the stored key, prints `deleted`, and exits 0. Deleting when no key is stored still prints `deleted`.

On Windows the store is Credential Manager, target name `Orchestre/anthropic-api-key`. If `ORCHESTRE_HOME` is set, the Windows CLI uses a file store under that folder instead. That override is for tests. Do not set it for a normal run.

## `orchestre serve`

```text
orchestre serve [OPTIONS]
```

| Option | Meaning |
| --- | --- |
| `--stdio` | Speak protocol frames on stdin and stdout |
| `--ensure` | If the named pipe is not up, start `orchestre serve` in the background, wait until the pipe opens, and return |
| `--fake` | Fake provider |

Help text still says protocol 1.0. This build speaks protocol 1.2. An older minor can still connect.

On Windows, `orchestre serve` with no flag creates the named pipe and serves one client at a time. If the pipe cannot be created, the process exits 1. It does not switch to stdio. After a client leaves, a running turn keeps going. The process exits when no client is attached, no turn is running, and no approval is waiting. It waits up to 30 seconds for the first client, then 5 seconds after a client leaves.

`orchestre serve --stdio` always uses stdin and stdout. When that stream ends, a running turn is cancelled.

`orchestre serve --ensure` prints `protocol pipe` and the name when the pipe is ready. If it starts a daemon, it also prints `daemon pid` and the id. If this platform has no named pipe, it prints `named pipe not ready` and exits 1. If the daemon does not start within 5 seconds, it prints `named pipe not ready (the daemon did not start)` and exits 1.

`ORCHESTRE_SERVE_LOG`, when set, appends serve stderr to that file. The detached daemon has no console, so a failed start is otherwise silent.

`--ensure` together with `--stdio` still runs the ensure path. `--stdio` is ignored when `--ensure` is set.

## `orchestre eval`

```text
orchestre eval [OPTIONS]
```

| Option | Meaning |
| --- | --- |
| `--fake` | Required for this build, unless `ORCHESTRE_FAKE` is set |
| `--passes <PASSES>` | How many times to run each seed task. Default 2 |
| `--context-sweep` | Print a fake table at 50k, 100k, and 200k context tokens. Does not change the session budget |

Without `--fake` and without `ORCHESTRE_FAKE`, eval prints `the live baseline is on hold until a recorded model run is allowed. Re-run with --fake.` and exits 2.

The seed set has 12 tasks. Checkers compare file text. They do not run project commands. The KPI table includes success, dollars, tokens, cache-read share, turns, retries, and permission blocks. A failed run makes the process exit 1. Eval uses a temporary folder and deletes it afterwards.

## `orchestre benchmarks`

```text
orchestre benchmarks
```

Prints the cached public tables shipped in the binary. They are advisory copies from research notes. They are not an Orchestre measurement. No model is called. No key is needed.

## `orchestre correlate`

```text
orchestre correlate [OPTIONS]
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--sessions <SESSIONS>` | `%LOCALAPPDATA%\Orchestre\sessions` | Folder of session logs |
| `--budget-usd <BUDGET_USD>` | `0` | Correlation budget in dollars. A negative value is refused |
| `--max-sessions <MAX_SESSIONS>` | `200` | Stop after this many session folders |

Reads existing logs. Does not call a model. Reports a Spearman correlation only with at least 30 scored traces and 5 distinct context points, and only when the confidence interval excludes zero. Otherwise it prints the counts and withholds the correlation.

## Trust prompt

```text
Trust this folder and load its instructions? [y/N]
```

`y`, `Y`, or `yes` trusts the folder. The canonical path is appended to `%APPDATA%\Orchestre\trusted-folders.json`. A trusted folder may load `AGENTS.md`, cut at the instruction size limit (default 8192 bytes). A link is not followed for that read. An untrusted folder does not load that file. The repo file `.orchestre.toml` is applied only in a trusted folder, and only to tighten limits or add refuse patterns.

## What chat prints for a first fake run

```text
Trust this folder and load its instructions? [y/N]
session 20270102T153000Z-a1b2c3
The fake provider is in use. No paid API was called.
```

The session id is an example. Yours will differ. `/quit` returns you to the PowerShell prompt.
