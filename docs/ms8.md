# MS8 MCP, docs index, and benchmarker

MCP servers start as names and one-line descriptions. The tool list is sorted and frozen at session start.

When the model supports deferred loading, local servers are listed at session start and their schemas are declared with `defer_loading`. A tool search tool stays loaded. Using a tool does not change the tool-list bytes. When the model does not support deferred loading, the schema is appended as a message and the call goes through `mcp_dispatch`, declared at session start. The dispatcher checks arguments. The approval title shows the real tool name.

A local MCP server starts on the existing spawn path, with a cleared environment. A server marked as needing network stays undecided and is not started. MCP config must not contain secrets. Eval mode denies MCP calls. The model still has no shell and no git tool.

`doc_search` and `doc_lookup` read the local index. Lookup returns the signature and doc comment unchanged. After a source change, lookup returns the new signature. SP8 picked the live workspace source; see `docs/sp8.md`.

`orchestre benchmarks` prints the cached public tables for context, compaction, and search. `orchestre correlate` reads existing session logs. It does not call a model. It reports a Spearman correlation only with at least 30 scored traces and 5 distinct context points, and only when the confidence interval excludes zero. It stays within its own session budget. The live baseline stays on hold. No paid API call is made.

The terminal pane in the MS8 exit row is GUI work. It is not built in Orchestre.

This build does not claim SP1 passed, that the network is off, or that the user profile has a read fence. MS5 levers stay off. Sandboxed-client rejection stays on hold.
