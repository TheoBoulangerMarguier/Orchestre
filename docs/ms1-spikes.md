# MS1 spikes

Written decisions for SP1, SP2 and SP3. Windows behaviour is proven by the tests on `windows-latest`. The Linux stand-in is not a security boundary.

## SP2 — live cache and usage

**Fail / on hold.** A live ten-turn session needs an Anthropic key. No paid call was made. Tests use a fake provider and recorded streams.

Decision: MS2 proceeds with the fake provider. The 80% cache-read share stays on hold until a key exists.

## SP3 — shell, files, process tree

**Pass.** Windows CI on `windows-latest` passed the spike tests on run 52960826478 (head `e7cb72f`) and again on run 52961723571 (head `00aa6c2`). The choices:

- Product shell: Windows PowerShell 5.1, always present. The script is written to stdin. Model text is not passed as a `cmd.exe` argument.
- UTF-8: the shell sets `[Console]::OutputEncoding` to UTF-8 before it writes. Git bash already printed `café` in the earlier probe; `pwsh` is not required.
- Cancel: a Job Object with kill-on-close. Terminating the job ends the shell and a child it started.
- Patches: CRLF stays CRLF, a UTF-8 BOM stays, an ASCII edit in a Windows-1252 file leaves the other bytes alone, and a path with spaces works.
- Command classification stays local and does not enforce the sandbox. Strings such as `-EncodedCommand` are treated as unknown and need approval once MS3 exists.

## SP1 — sandbox accounts

**Not passed.** The full promise needs two local accounts, a firewall rule, and a read fence. Creating those on the user's PC needs a separate approval. On `windows-latest` the spike records whether the runner can create a throwaway local account. The same Windows CI run executed that probe. That is not the two-account sandbox.

Decision: SP1 has not passed. On 31 December 2026 the user chose the command path: each model command needs approval, and writes stay inside the project. That choice is not the two-account sandbox. It must not claim network-off or a profile read fence.

Bring to the user: SP1 has not passed. Options stay the ones in the open questions: add another control, try AppContainer, keep write confinement and ask before each command, or accept a named gap.
