# fleetui

Agent terminal workspace (Linux and macOS): PTY agent sessions, agent details,
a communication map and a design workflow (author and reviewer jobs, then
implementation tasks in git worktrees).

```sh
./install.sh agents   # from the PDE checkout
fleetui            # the TUI, exactly as before; `fleetui --help` lists its options
```

## Layout

```
crates/agents/core/   domain types and operations, no UI (clients, contracts, features, workflow)
crates/agents/api/    `router(State) -> axum::Router`: JSON + Server-Sent Events over core
crates/agents/app/     the only binary
  src/main.rs          no subcommand -> TUI; subcommands -> CLI; `serve` -> API
  src/ui/tui/          ratatui/crossterm app, presentation and the features' views
  src/ui/cli/          clap subcommands
```

## CLI

The CLI and the API reach the design workflow stored on disk. Live agent
sessions run inside a TUI process and are not reachable from them. A project's
workflow is open in one process at a time; jobs belong to the process that
started them, and Ctrl+C stops them.

```sh
fleetui show [--project DIR] [--json]     # revisions, findings, approvals, jobs, tasks
fleetui revision 2                        # text of a saved revision
fleetui roles                             # role templates
fleetui brief --brief "..." [--document docs/x.md] [--evidence "$(printf 'a.rs\nb.rs')"] --yes
fleetui import --document docs/x.md [--evidence "..."]
fleetui draft --yes                       # author writes the draft, streams progress
fleetui answer "first answer" "second" --yes
fleetui review --yes
fleetui retry ATTEMPT --yes
fleetui finding F1 --decision accept|reject|defer|undecided [--resolution resolved] [--include false] [--reason ...] [--comment ...]
fleetui revise --request "..." --yes
fleetui export-feedback --request "..."
fleetui write --yes                       # latest revision -> working document
fleetui accept-risks --yes
fleetui approve --yes
fleetui plan --yes                        # split the approved revision into tasks
fleetui task run|merge|discard N --yes
```

Steps that use provider allowance or change files need `--yes`, as the TUI asks
first. Streaming commands print job events as they arrive (JSON lines with `--json`).

## HTTP API

```sh
fleetui serve [--project DIR] [--addr 127.0.0.1:7881]
```

It binds to localhost, rejects foreign `Host` headers, requires
`Content-Type: application/json` on POST, and needs the API token on every
request: `Authorization: Bearer <token>`, or `?token=<token>` for a browser's
WebSocket. The token is created on first use in
`$XDG_STATE_HOME/pde/api-token` (default `~/.local/state/pde/api-token`, mode 0600), shared by every PDE API and `pde serve`.
The workflow routes need the project to themselves: while a TUI has it open,
`serve` answers the session routes only.

### Live sessions

Agent sessions run in their own supervisor process and outlive the TUI that
started them (quit with `d` to keep them running; Home lists them, Enter
attaches). Any number of clients can attach to one session.

| Method | Path | |
|---|---|---|
| GET | `/sessions` | `[{id, provider, cwd, state, running, started, updated, conversation}]`, newest first |
| GET | `/sessions/{id}/attach` | WebSocket to a running session |

On the WebSocket, the server sends:

- binary frames: terminal output, raw bytes for a terminal emulator such as xterm.js;
- text frames, JSON: `{"Welcome":{protocol,version,pid}}`, then
  `{"Snapshot":{rows,cols,screen}}` (bytes that redraw the current screen; write
  them to the emulator first), the recent `{"Observed":[...]}` hook events, and later
  `{"Size":[rows,cols]}`, `{"Clients":n}`, `{"Observed":[...]}`, `{"Error":"..."}`
  and `{"End":{code,signal,stopped,error}}`.

The client sends keys and pastes as binary frames, and `{"Resize":[rows,cols]}`
or `"Stop"` as text. The client that typed or resized last decides the terminal
size; the others draw at the size `Size` reports. Closing the WebSocket only
detaches; `"Stop"` ends the session.

### Design workflow

| Method | Path | |
|---|---|---|
| GET | `/workflow` | workflow, load error, active jobs |
| GET | `/workflow/revisions/{n}` | revision text |
| GET | `/roles` | role templates |
| GET | `/workflow/events` | SSE: job events until no job runs |
| POST | `/workflow/brief` | `{brief, document, evidence, confirm}` |
| POST | `/workflow/import` | `{document, evidence}` (evidence: one path per line) |
| POST | `/workflow/draft` | SSE, `{confirm}` |
| POST | `/workflow/answers` | SSE, `{answers, confirm}` |
| POST | `/workflow/review` | SSE, `{confirm}` |
| POST | `/workflow/retry` | SSE, `{attempt, confirm}` |
| POST | `/workflow/stop` | stop the author job or review, `{}` |
| POST | `/workflow/findings/{id}` | `{decision, resolution, include, reason, comment}` |
| POST | `/workflow/revise` | SSE, `{request, confirm}` |
| POST | `/workflow/feedback/export` | `{request}` |
| POST | `/workflow/write` | `{confirm}` |
| POST | `/workflow/accept-risks` | `{confirm}` |
| POST | `/workflow/approve` | `{confirm}` |
| POST | `/workflow/plan` | SSE, `{confirm}` |
| POST | `/workflow/tasks/{n}/run\|merge\|discard` | SSE, `{confirm}` |
| POST | `/workflow/tasks/{n}/stop` | `{}` |

SSE event names are `started`, `progress`, `finished`, `task_finished`, then a
final `done` (with the saved workflow) or `error`.
