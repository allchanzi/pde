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
crates/agents/app/     the only binary
  src/main.rs          no subcommand -> TUI; subcommands -> CLI
  src/ui/tui/          ratatui/crossterm app, presentation and the features' views
  src/ui/cli/          clap subcommands
```

## CLI

The CLI reaches the design workflow stored on disk. Live agent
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

## Team and templates

A workflow's jobs never use the model of the FleetUI session. The **Team**
view (`6`) of an open workflow picks who runs them, and saves that into the
workflow:

- **Coordinator** (elephant): writes, revises and plans the workflow.
- **Goldfish** jobs: the implementer and each reviewer; every run starts fresh.
  `Space` switches a reviewer on or off, `h`/`l` picks its template.

Templates and extra reviewer jobs come from `~/.config/fleetui/templates.json`
(every project) and the project's `.fleetui/roles.json` (wins on the same
name; it may also set the default team with `author`, `planner`,
`implementer` and `reviewers`):

```json
{
  "templates": {
    "opus": { "provider": "claude", "model": "opus" },
    "luna": { "provider": "codex", "model": "luna", "effort": "high" },
    "sonnet": { "provider": "claude", "model": "sonnet" }
  },
  "author": { "template": "opus" },
  "jobs": [
    { "name": "Test scenarios", "template": "sonnet", "instructions": "List the test scenarios ..." },
    { "name": "Edge cases", "template": "opus", "instructions": "Find edge cases ..." }
  ],
  "reviewers": [{ "name": "Architecture", "template": "luna" }]
}
```

In the Jobs and Tasks views, `i` shows what a job sent to the model.

