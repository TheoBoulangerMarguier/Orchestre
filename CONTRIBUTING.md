# Contributing

`main` is the only long-lived branch. It stays releasable and its CI stays green.

## Workflow

- Nobody reviews or approves pull requests during the autonomous build. Commit small, focused changes and land them without waiting.
- Branch protection on `main` rejects direct pushes, so push a short-lived branch (`feature/`, `fix/`, `chore/` or `cursor/`), open a pull request, and merge it yourself once CI is green. Do not change or work around the protection.
- Run the checks in `AGENTS.md` before pushing. CI runs them again on Windows.
- Never force-push or rewrite history on `main`.
- If CI fails on `main`, fixing it comes before any other work.

## Protocol changes

The GUI (the `OrchestrUI` repository) pins the `orchestre-protocol` crate by git revision. Record every change to that crate or to the wire format in `docs/protocol-changes.md` in the same commit.

## Secrets

Never commit private keys, passwords, tokens, `.env` files, or other credentials. If a secret is committed by mistake, rotate it immediately and report it privately.

The repository is public. Do not commit personal data or personal file paths either.
