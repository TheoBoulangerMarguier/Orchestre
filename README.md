# Orchestre orchestrator

A headless Rust agent orchestrator for Windows. It runs the model loop, keeps the prompt small and cache-friendly, and enforces budgets. The GUI client lives in the `OrchestrUI` repository.

The model can run a command after you approve it. The approval shows the exact command. Named paths are checked before the command starts. A path the check does not see is not confined. The command runs as the current user. This is not a Windows sandbox. The model has no git tool. SP1 has not passed. This README does not claim that the network is off, or that the user profile has a read fence.

This page is the Windows first-run path. Every command is in [`docs/commands.md`](docs/commands.md). Every feature is in [`docs/features.md`](docs/features.md). Starting the window is in [`docs/gui.md`](docs/gui.md). The rest of the written notes are listed in [`docs/index.md`](docs/index.md).

The examples below are PowerShell. After a plain `cargo build`, `orchestre` is not on `PATH`. Call the program by its path, as shown. If a folder name contains spaces, quote the path:

```powershell
Set-Location "C:\src\Orchestre"
& "C:\src\Orchestre\target\debug\orchestre.exe" key status
```

## What you need

- Windows. The product shell is Windows PowerShell 5.1. These steps use PowerShell.
- [Git for Windows](https://git-scm.com/download/win).
- [Rust](https://rustup.rs/). `rust-toolchain.toml` pins Rust 1.101.0. rustup installs that toolchain on the first `cargo` command in this repository.
- The Visual Studio C++ build tools, which the Windows Rust toolchain uses to link. Install them with the "Desktop development with C++" workload if `cargo build` cannot find a linker.
- The current `main` of this repository. Older checkouts did not contain the `orchestre-cli` package, and `cargo build -p orchestre-cli` failed until `main` was pulled.

Clone, or update an existing checkout, then enter the repository root (the folder that contains this `README.md` and `Cargo.toml`):

```powershell
git clone https://github.com/TheoBoulangerMarguier/Orchestre.git
Set-Location .\Orchestre
git pull origin main
```

If you already cloned it, open PowerShell in that folder and run `git pull origin main` before you build.

## Build

From the repository root:

```powershell
cargo build -p orchestre-cli
```

`cargo build` from the same folder also builds this program, because the workspace includes `orchestre-cli`. If Cargo says the package `orchestre-cli` does not exist, pull `main` and build again.

The first build downloads crates and can take several minutes. When it finishes, the program is:

```text
.\target\debug\orchestre.exe
```

A release build is `cargo build -p orchestre-cli --release`. That binary is `.\target\release\orchestre.exe`. The rest of this page uses the debug path.

Check that the program runs:

```powershell
.\target\debug\orchestre.exe --help
```

You should see the command list: `run`, `chat`, `resume`, `sessions`, `key`, `eval`, `serve`, `benchmarks`, and `correlate`.

To type `orchestre` without the path, add the debug folder to `PATH` for this PowerShell window only:

```powershell
$env:Path = "$(Get-Location)\target\debug;$env:Path"
orchestre --help
```

That change lasts until the window closes. A new window needs the full path again, unless you add the folder to your user `PATH` yourself.

## Store an API key

A real session calls the Anthropic API. The key is read from a hidden prompt. Do not paste the key into this chat, into a file, into a command-line argument, or into an environment variable.

```powershell
.\target\debug\orchestre.exe key set
```

The program prints `API key:` and waits. Typing is hidden. Press Enter. On success it prints `stored`.

```powershell
.\target\debug\orchestre.exe key status
```

With a stored key, status prints `a key is stored`. With none, it prints `no key is stored`.

The key is stored in Windows Credential Manager under the name `Orchestre/anthropic-api-key`. This README does not claim the key can never be exposed. Remove it with:

```powershell
.\target\debug\orchestre.exe key delete
```

That prints `deleted`.

`--fake` uses a scripted provider and never calls a paid API. You can try chat with `--fake` before you store a key. Without `--fake` and without a stored key, `run`, `chat`, and `resume` stop, tell you to run `orchestre key set`, and make no network call.

## First chat

Stay in the repository root, or `Set-Location` to the project folder you want the session to use. `--workspace .` means the current folder.

```powershell
.\target\debug\orchestre.exe chat --workspace . --fake
```

If this folder is not already trusted, the program asks:

```text
Trust this folder and load its instructions? [y/N]
```

Answer `y` to trust the folder and load `AGENTS.md` from it. Any other answer leaves the folder untrusted. Instructions are not loaded. The answer is remembered in `%APPDATA%\Orchestre\trusted-folders.json`.

The program then prints a session id, for example:

```text
session 20270102T153000Z-a1b2c3
```

Type a message and press Enter. With `--fake`, the reply is the fixed sentence `The fake provider is in use. No paid API was called.` That run does not edit files and does not call a model.

Type `/quit` and press Enter to end chat.

A real session is the same command without `--fake`. Store a key first:

```powershell
.\target\debug\orchestre.exe chat --workspace .
```

A real session can cost money. The default spend cap is 2.00 USD for the session. See [`docs/features.md`](docs/features.md) for the other limits.

One task, then exit:

```powershell
.\target\debug\orchestre.exe run "read hello.txt" --workspace . --fake
```

## Approvals in chat

When the model asks to run a command, chat prints a line such as:

```text
approval apr-0123456789abcdef git status
```

The title is the exact command. Answer on its own line:

```text
/allow apr-0123456789abcdef
```

or

```text
/deny apr-0123456789abcdef
```

Use the request id that chat printed. Deny does not start the process. A command may be allowed once. `/allow <id> session` is refused for a command. The same `/allow` and `/deny` lines answer git, web, launch, and MCP requests. Git and MCP may also take a session grant. Details: [`docs/commands.md`](docs/commands.md).

Git commit, push, fetch, and pull are typed by you, not by the model:

```text
/git commit Add the missing test
/git push origin main
/git fetch origin
/git pull origin main
```

`/git commit` commits what is already staged. Stage files yourself before you ask. Each git action waits for `/allow` or `/deny`.

## Sessions

Chat and run print the session id. List, print, or delete a log:

```powershell
.\target\debug\orchestre.exe sessions list
.\target\debug\orchestre.exe sessions show <session-id>
.\target\debug\orchestre.exe sessions delete <session-id>
```

Logs live under `%LOCALAPPDATA%\Orchestre\sessions\<session-id>\`. `sessions show` prints `events.jsonl`.

`orchestre resume <session-id>` reopens that log, recovers an interrupted turn, prints `resumed <session-id>`, and exits. It does not open the chat prompt again. To keep talking in a saved session, open it in the GUI.

## Launch serve and the GUI

The window is a separate program in the `OrchestrUI` repository. It talks to `orchestre serve`. It does not read `orchestre chat` or `orchestre run`.

Start serve before you open the window. If serve is not running, the window may start the labeled fake server instead of the real orchestrator. The session list then says `fake server`. That fake server never calls a model.

In the Orchestre repository, after the build above, leave this PowerShell window open:

```powershell
.\target\debug\orchestre.exe serve
```

On Windows, serve opens the named pipe `\\.\pipe\orchestre-<your user SID>` and waits. It prints `protocol pipe` and the pipe name on stderr. Leave that process running.

Clone and build the GUI in a second PowerShell window. Use the folder where you keep that repository:

```powershell
git clone https://github.com/TheoBoulangerMarguier/OrchestrUI.git
Set-Location .\OrchestrUI
git pull origin main
cargo build --bin orchestre-gui
```

Point the window at the orchestrator you built. Use the full path to `orchestre.exe`:

```powershell
$env:ORCHESTRE_BIN = "C:\src\Orchestre\target\debug\orchestre.exe"
cargo run --bin orchestre-gui
```

Replace `C:\src\Orchestre` with the folder that contains the Orchestre `README.md`. `$env:ORCHESTRE_BIN` must name the `.exe` file.

If you already started `orchestre serve`, the window connects to that pipe. The window never holds the API key. A real session uses the key you stored with `key set`.

`--fake` on serve, or `$env:ORCHESTRE_FAKE`, makes serve use the fake provider:

```powershell
.\target\debug\orchestre.exe serve --fake
```

More window steps, including the case where serve was not started first, are in [`docs/gui.md`](docs/gui.md).

## Where settings live

| What | Where |
| --- | --- |
| User config | `%APPDATA%\Orchestre\config.toml` |
| Trusted folders | `%APPDATA%\Orchestre\trusted-folders.json` |
| MCP servers | `%APPDATA%\Orchestre\mcp.toml` |
| App launch registry | `%APPDATA%\Orchestre\apps.toml` |
| GUI settings | `%APPDATA%\Orchestre\gui.toml` |
| Session logs | `%LOCALAPPDATA%\Orchestre\sessions\` |
| API key | Windows Credential Manager, name `Orchestre/anthropic-api-key` |

A project folder may be a local Windows path, including the verbatim form `\\?\C:\...` that `canonicalize` returns. A UNC path such as `\\server\share` is refused.

Web tools and app launch stay off unless you pass `--web` or `--launch`, or you enable them in the user config, at session start. The tool list does not change later in the session.

## Commands at a glance

Call each of these as `.\target\debug\orchestre.exe` plus the words below, unless you put that folder on `PATH`.

| Command | What it does |
| --- | --- |
| `run <task> --workspace .` | One task, then exit |
| `chat --workspace .` | Interactive session. `/quit` ends it |
| `resume <session-id>` | Reopen a log and exit. Does not start chat |
| `sessions list` | Print session ids |
| `sessions show <id>` | Print that session's `events.jsonl` |
| `sessions delete <id>` | Delete that session folder |
| `key set` | Hidden prompt, then store the key |
| `key status` | `a key is stored` or `no key is stored` |
| `key delete` | Remove the stored key |
| `serve` | Named-pipe endpoint for the GUI |
| `serve --ensure` | Start that endpoint in the background if needed |
| `serve --stdio` | Same protocol on stdin and stdout |
| `eval --fake` | Seed tasks with the fake provider |
| `benchmarks` | Print cached public tables |
| `correlate` | Read existing session logs. No model call |
| `--help` | Help for the program or one command |
| `--fake` | Scripted provider. No paid API |

In chat: `/quit`, `/cancel`, `/continue`, `/reject`, `/budget`, `/allow`, `/deny`, and `/git`. Full syntax is in [`docs/commands.md`](docs/commands.md).

`orchestre --help` still describes `serve` as protocol 1.0. The wire format on this build is 1.2. See [`docs/protocol-changes.md`](docs/protocol-changes.md).

## Checks

These are the repository checks, not first-run steps:

```text
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo audit
gitleaks git --redact --verbose --exit-code 1
```

Developer notes are in `AGENTS.md` and `CONTRIBUTING.md`. Security reports: `SECURITY.md`.
