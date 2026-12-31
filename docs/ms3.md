# MS3 command path, approvals, and spawn

SP1 has not passed. The user chose the command path on 31 December 2026: each model command needs approval, and writes stay inside the project. This is not the Windows sandbox. It does not claim that SP1 passed, that the network is off, or that the user profile has a read fence. No Windows account, firewall rule, or permission change is part of this path.

The model has a `shell` tool. The tool list is fixed at session start. Every command asks for approval. The approval title is the exact command text. The only scope is once. A later command with different text asks again. Eval mode denies every command. A denied command is not run. Deny does not start the process.

Before a command starts, every path it names is checked with the same rules as the file tools. Absolute paths, `..`, and links are refused. A write that leaves the project, including through a link, does not run. The command still runs as the current user. A path the check does not see is not confined by an operating-system fence.

The command runs on the existing spawn path. The child environment is cleared. On Windows the process is placed in a Job Object, and cancel ends the tree. The product shell is Windows PowerShell 5.1. The script is written to stdin. Model text is not passed as a `cmd.exe` argument. On Linux the test stand-in is `/bin/sh`. That stand-in is not a security boundary.

Command output is redacted the same way other tool output is redacted, then filtered and capped. The full log is stored in the session blob when the summary is shorter. Known cargo, rustc, and pytest output keeps the failing lines.

`git commit`, `push`, `fetch`, and `pull` stay orchestrator actions. Each one waits for approval. The model has no git tool. A command that invokes git is refused. These actions run as the current user.

A client answers with protocol `answer`, or in chat with `/allow` and `/deny`. A hello with minor 1 still connects. This change adds no protocol field.
