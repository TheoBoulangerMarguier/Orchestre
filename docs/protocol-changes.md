# Protocol changes

Changes and additions relative to the accepted spec (`protocol-and-process.md`, 30 December 2026). The code in `crates/orchestre-protocol` is the exact wire format. The current version is 1.2.

## 1.0 (31 December 2026): first implementation

Frame shapes:

- Command: `{"type":"send_message","data":{"text":"..."}}`. Commands without fields have no `data` (`{"type":"cancel"}`).
- Durable event: `{"v":1,"seq":7,"ts":"...","type":"...","data":{}}`, identical to a session log line.
- Live event: `{"type":"...","data":{}}`, with no `seq`. A frame with `seq` is durable.

Additions to the spec:

- `start_session` has an optional `trust` field. With no stored answer for the folder and no `trust`, the reply is an `error` with code `trust_required`; send `start_session` again with `trust: true` or `false`.
- New commands `list_sessions` and `delete_session`, and live event `sessions`.
- New live event `session_attached {session_id, workspace, trusted, last_seq, running}`, sent after `start_session`, `resume_session` and `attach`, before replayed events.
- A connection is attached to at most one session; session commands act on it.
- New error codes `trust_required`, `version_mismatch`, `config`, `internal`.
- `status` is `{"state":"running_tool","name":"read"}`, with `seconds` for `waiting_retry` and `request_id` for `waiting_approval`.
- `session_started` also carries `session_id`, `provider`, and the full price entry and limits.
- `user_message` has optional `notes`: text the orchestrator added for the model (for example, files restored by a rejection).
- In `model_response`, a tool call is `{"type":"tool_use","id","name","input_json"}`; `input_json` is the raw streamed JSON string. `tool_started.input` is the parsed value.
- `file_changed` carries the unified diff inline as `diff` (cut when large), besides `diff_blob`, so a client can draw a patch preview without reading blobs. It also lists `created_dirs`.
- `turn_ended` has `turn` and an optional `detail` sentence.
- `permission_request` carries `action {kind, title, program?, args?, cwd?, url?, warnings?}`, `hash` and `scopes` (which scopes to offer). `permission_decision` carries `by`.
- New durable event `compacted` (used from MS5).
- `usage_snapshot` carries token totals, dollars, cache-read share, context tokens and each limit.

## Endpoint (31 December 2026)

`orchestre serve` speaks protocol 1.0.

- On Windows it creates `\\.\pipe\orchestre-<user SID>` with a DACL for that user only, waits for a client, and exchanges frames on that pipe. Closing that client does not cancel a running turn. The same process waits for the next client, which can `attach` and replay durable events after `after_seq`. A second process cannot take the pipe name.
- `orchestre serve --ensure` starts that process in the background when the pipe is not already up. The process waits up to 30 seconds for the first client, then exits after 5 seconds with no client, no running turn, and no waiting approval. It does not reject a sandboxed client in this slice.
- On Windows, if the pipe cannot be created, `orchestre serve` exits. It does not fall back to stdio.
- If the pipe cannot be created, or on a platform without named pipes, it uses stdin and stdout and says so on stderr.
- `orchestre serve --stdio` always uses stdin and stdout.
- The first frame must be `hello`. A different major version ends the process.
- `orchestre chat` and `orchestre run` stay line-oriented. They are not the GUI endpoint.

`--fake` or `ORCHESTRE_FAKE` uses the fake provider. Without a stored key, `start_session` returns `config` and makes no network call.

## 1.1 (31 December 2026): git actions and answers

- New command `git_action` with `op` (`commit`, `push`, `fetch`, `pull`) and optional `message`, `remote` and `branch`. The orchestrator asks for approval, then runs the action only after `answer` allows it, or at once when a session grant already covers the same hash.
- `answer` is handled. The first answer wins. A later answer returns `already_decided`. An allowed git request then runs.
- New durable events `git_status` (`summary`) and `git_finished` (`request_id`, `title`, `code`, `text`). Clients that do not know these types ignore them.
- The protocol minor is 1. A 1.0 client can still connect. It will not send `git_action`.

## 1.2 (31 December 2026): web and launch at session start

- `start_session` overrides may include `web` and `launch`. Absent means the user config. The default is off.
- `session_started` records `web` and `launch`. An old log omits them, and a reader treats that as off.
- A web or launch tool asks for approval. The request shows the full query, the URL, or the resolved executable and arguments. The only scope is `once`. After `answer`, the paused turn continues.
- The protocol minor is 2. A 1.1 client can still connect. It will not send the new override fields.

## Command path (31 December 2026)

No new command or event. A model `shell` call uses the existing `permission_request` and `answer`. The approval title is the exact command. A hello with minor 1 still connects.

## MS5 (31 December 2026)

No new command or event. `compacted` was already in 1.0. A session still does not write it, because the compaction lever stays off until it is measured.
