# MS8 MCP, docs index, and benchmarker

MCP servers start as names and one-line descriptions. The tool list is sorted and frozen at session start.

Session start reads names and one-line descriptions from config. It does not start a local server, run `initialize`, or call `tools/list`. That holds in an untrusted folder and in eval. After approval, `mcp_load` starts the server and the schema is appended as a message. The call goes through `mcp_dispatch`. The tool list does not change. The dispatcher checks arguments. A session grant is bound to those arguments. The approval title shows the real tool name.

A local MCP server starts on the existing spawn path, with a cleared environment. A server marked as needing network stays undecided and is not started. MCP config must not contain secrets. Eval mode denies MCP calls. The model has no git tool. A model command needs approval and is not a Windows sandbox.

`doc_search` and `doc_lookup` read the local index. Lookup returns the signature and doc comment unchanged. After a source change, lookup returns the new signature. SP8 picked the live workspace source; see `docs/sp8.md`.

`orchestre benchmarks` prints the cached public tables for context, compaction, and search. `orchestre correlate` reads existing session logs. It does not call a model. It reports a Spearman correlation only with at least 30 scored traces and 5 distinct context points, and only when the confidence interval excludes zero. It stays within its own session budget. The live baseline stays on hold. No paid API call is made.

The terminal pane in the MS8 exit row is GUI work. It is not built in Orchestre.

This build does not claim SP1 passed, that the network is off, or that the user profile has a read fence. MS5 levers stay off. Sandboxed-client rejection stays on hold.
