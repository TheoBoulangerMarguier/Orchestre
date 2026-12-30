# Contributing

This repository uses GitHub Flow.

## Branches

- `main` is the only long-lived branch. It should stay releasable.
- Do day-to-day work on a short-lived branch created from `main`.
- Use a prefix that matches the change:
  - `feature/` for new work
  - `fix/` for bug fixes
  - `chore/` for maintenance, docs, and repository setup
  - `cursor/` for agent-created branches

## Pull requests

- Land every change through a pull request into `main`.
- Do not push directly to `main`.
- Do not force-push `main`.
- Do not merge your own pull request unless the repository owner asks for that merge.
- Keep each pull request focused on one change.

## Secrets

Never commit private keys, passwords, tokens, `.env` files, or other credentials. If a secret is committed by mistake, rotate it immediately and report it privately.
