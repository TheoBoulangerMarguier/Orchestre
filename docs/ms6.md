# MS6 daemon

`orchestre serve` on Windows keeps the named pipe after a client closes. A running turn is not cancelled. The next client sends `hello`, then `attach` with `after_seq`, and receives the durable events it missed.

A second `orchestre serve` cannot create the same pipe. `orchestre serve --stdio` still ends when that stream ends, and it still cancels the turn.

This slice does not start the process on demand, does not exit when idle, and does not reject a sandboxed client. Those checks wait on SP1. The GUI is a separate client and is not part of this change.

`ORCHESTRE_FAKE_HANG` is a test hook. With the fake provider, the first model call waits until cancel so a test can close the client while the turn is open.

The named-pipe tests take a lock around the user pipe. Cargo runs tests in parallel, and a second `orchestre serve` cannot create that pipe while the first still holds it.
