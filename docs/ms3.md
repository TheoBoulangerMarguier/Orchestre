# MS3 sandboxed execution

SP1 has not passed. This milestone may build the spawn path, output filters and approvals. It must not claim that the network is off, and it must not claim a read fence on the user profile.

No model-driven shell ships until SP1 passes or the user chooses a weaker promise. The session tool list is unchanged.

The spawn path starts every child with a cleared environment and a short allowlist. Cancel ends the Job Object tree on Windows. That is process cleanup, not the two-account sandbox.

Approvals are recorded in the session log. Each request is bound to a hash of the stripped action. The first answer wins. Eval mode denies every request and writes `by: eval`. A later request with the same hash is denied again and is not asked. Each decision is appended to the prompt as a policy note. The tool list is not rewritten. Command classification is local and does not run a command. The model still has no shell tool.

Known cargo, rustc and pytest output is reduced to the failing lines. The full log is written to the session blob store. A call that was denied is not run again. A repeated failure with no file change in between still stops the turn.

`git commit`, `push`, `fetch` and `pull` are orchestrator actions. Each one waits for approval. The approval for push, fetch and pull shows the remote URL and the branch. Hooks and fsmonitor are disabled. A repository `credential.helper`, `core.sshCommand`, `core.gitProxy` or filter program is overridden for that run. Pull is fast-forward only. The model still has no git tool and no shell. These actions run as the current user. They do not claim the network is off, and they do not claim a read fence on the user profile.

A client asks for one of those actions with protocol `git_action`, or in chat with `/git`. The first `answer` wins. `orchestre chat` uses `/allow` and `/deny`. A summarized `git status` is written to the session log at start, after a patch, after a rejected turn, and after a git action. The prompt includes that summary. File names are omitted. Git status uses the same hook and fsmonitor overrides. It does not give the model a shell.
