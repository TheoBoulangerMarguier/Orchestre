# MS6 daemon

`orchestre serve` on Windows keeps the named pipe after a client closes. A running turn is not cancelled. The next client sends `hello`, then `attach` with `after_seq`, and receives the durable events it missed.

A second `orchestre serve` cannot create the same pipe. `orchestre serve --stdio` still ends when that stream ends, and it still cancels the turn.

`orchestre serve --ensure` starts the named-pipe process in the background when that pipe is not already up, waits until the pipe can be opened, and prints the pipe name. If the process is already running, `--ensure` exits 0 and prints the same name. The background process is not started with Windows. `orchestre run` and `orchestre chat` still run the loop in the current process.

The named-pipe process exits when no client is attached, no turn is running, and no approval is waiting. It waits up to 30 seconds for the first client, because `--ensure` returns before that client connects. After a client has left, it stays for 5 seconds so a reconnect can land. A hanging turn or a waiting approval keeps the process up after the client closes. Closing a client does not cancel the turn.

This slice does not reject a sandboxed client. That check stays on hold. The GUI is a separate client and is not part of this change.

`ORCHESTRE_FAKE_HANG` is a test hook. With the fake provider, the first model call waits until cancel so a test can close the client while the turn is open.

The named-pipe tests take a lock around the user pipe. Cargo runs tests in parallel, and a second `orchestre serve` cannot create that pipe while the first still holds it.
