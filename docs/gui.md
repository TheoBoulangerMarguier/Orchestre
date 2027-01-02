# GUI

The window is not built in this repository. It lives in `OrchestrUI`. The window speaks the protocol in `crates/orchestre-protocol`. It connects to `orchestre serve`. It does not scrape `orchestre chat` or `orchestre run`.

This page is the launch path a Windows user needs from this repository. Window install scripts and toolkit notes stay in `OrchestrUI` (`README.md`, `docs/install.md`).

## Start serve first

Build the orchestrator as in the README. In PowerShell, from the Orchestre repository root:

```powershell
.\target\debug\orchestre.exe serve
```

Leave that process running. On Windows it creates `\\.\pipe\orchestre-<user SID>` with a DACL for that user only. Stderr includes `protocol pipe` and the pipe name.

If the pipe cannot be created, `orchestre serve` exits. It does not fall back to stdio on Windows. Use `orchestre serve --stdio` only when a client needs stdin and stdout.

`orchestre serve --ensure` starts the named-pipe process in the background when the pipe is not already up, waits until the pipe can be opened, and prints the pipe name. The background process is not started with Windows.

`--fake` on serve, or the environment variable `ORCHESTRE_FAKE`, uses the fake provider. Without a stored key, a real serve process answers `start_session` with a `config` error and makes no network call.

## Point the window at orchestre.exe

After a plain `cargo build`, `orchestre` is not on `PATH`. The window looks for the binary in this order:

1. The file named by `ORCHESTRE_BIN`, if that path is a file.
2. `orchestre.exe` next to `orchestre-gui.exe`.
3. `orchestre.exe` on `PATH`.

Set the variable in the PowerShell window that starts the GUI. Use the full path to the `.exe`:

```powershell
$env:ORCHESTRE_BIN = "C:\src\Orchestre\target\debug\orchestre.exe"
```

Replace the example path with the `orchestre.exe` you built.

From the `OrchestrUI` repository:

```powershell
cargo build --bin orchestre-gui
cargo run --bin orchestre-gui
```

## If serve is not running

With the default connect setting `auto`, the window tries the named pipe. If the pipe is not there, it tries to start `orchestre serve` using the binary above. If it cannot start serve, it starts a local fake server and labels the session list `fake server at ...`. That fake server never calls a model.

The reliable first run is: start `orchestre serve` yourself, set `ORCHESTRE_BIN`, then open the window. If the session list shows the fake server, close the window, start serve, and open the window again.

The window can pass `--fake` to a serve process it starts only when `ORCHESTRE_FAKE` is set. A serve process you started yourself keeps the `--fake` flag you gave it.

## What the window does

These actions are the window talking to `orchestre serve`. Names match the current `OrchestrUI` window.

- New session, trust or do not trust the folder, and resume a session from the list.
- Send a message. The transcript shows the reply.
- Allow once or Deny when an approval arrives. The dialog shows the action title. For a command, the title is the exact command. Deny is the default button. Enter denies.
- Cancel a turn (Escape), reject a turn, and raise a budget.
- Show a patch preview.
- Command palette (Ctrl+K), settings (Ctrl+,), and the terminal pane (Ctrl+`).
- The terminal pane is your own shell, with normal Windows permissions. It is not model command output. OSC 52 clipboard access stays denied.

The current window answers approvals with Allow once or Deny. It does not offer a session-wide allow button. Session grants, where the orchestrator allows them, are available from chat with `/allow <request_id> session`.

The current window does not send git actions. Use chat for `/git commit`, `/git push`, `/git fetch`, and `/git pull`, or another protocol client.

`orchestre-gui --demo` opens a trusted session and sends one message. Use it with `orchestre serve --fake`, or with the fake server.

GUI settings live in `%APPDATA%\Orchestre\gui.toml`. They never hold an API key. The window does not read or write the key. Store the key with `orchestre key set`.

## Protocol

The first frame on the pipe is `hello`. The current protocol is 1.2. A client whose hello minor is older can still connect. `orchestre chat` and `orchestre run` stay line-oriented. They are not the GUI endpoint.

Closing the window does not cancel a turn that is already running on the named-pipe serve process. The next client can attach and replay events it missed. Details: [`ms6.md`](ms6.md) and [`protocol-changes.md`](protocol-changes.md).
