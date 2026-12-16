# factory

Agent terminal workspace (Linux and macOS): PTY agent sessions, agent details,
a communication map and a design workflow (author and reviewer jobs, then
implementation tasks in git worktrees).

```sh
./install.sh agents   # from the PDE checkout
factory            # the TUI, exactly as before; `factory --help` lists its options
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
factory show [--project DIR] [--json]     # revisions, findings, approvals, jobs, tasks
factory revision 2                        # text of a saved revision
factory roles                             # role templates
factory brief --brief "..." [--document docs/x.md] [--evidence "$(printf 'a.rs\nb.rs')"] --yes
factory import --document docs/x.md [--evidence "..."]
factory draft --yes                       # author writes the draft, streams progress
factory answer "first answer" "second" --yes
factory review --yes
factory retry ATTEMPT --yes
factory finding F1 --decision accept|reject|defer|undecided [--resolution resolved] [--include false] [--reason ...] [--comment ...]
factory revise --request "..." --yes
factory ship [--request "..."] --yes      # accepted findings -> "## Review notes" in the document, approve, plan tasks
factory stack --compose stack/compose.yml --versions "$(printf 'auth=main\nworker=v1.2')"
factory stack --up --yes                  # build touched services, pull the others, docker compose up -d
factory export-feedback --request "..."
factory write --yes                       # latest revision -> working document
factory accept-risks --yes
factory approve --yes
factory plan --yes                        # split the approved revision into tasks
factory task run|merge|discard N --yes
```

Steps that use provider allowance or change files need `--yes`, as the TUI asks
first. Streaming commands print job events as they arrive (JSON lines with `--json`).

## Team and templates

A workflow's jobs never use the model of the factory session. The **Team**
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

In the Jobs and Tasks views, `i` shows what a job sent to the model, including the
exact API requests (system prompt, tool list), recorded by a loopback proxy into
the job's `requests.jsonl` without headers. Claude is pointed at it with
`ANTHROPIC_BASE_URL`; Codex with `--config openai_base_url=…` and request
compression off, and its websocket attempt is refused so it uses plain HTTP.
Codex is not captured when its `config.toml` sets its own `openai_base_url` or
`model_provider`.

`o` on a finished author job (Jobs) or task (Tasks) continues its conversation
in the agent terminal, in the directory it ran in (the project or the task's
worktree). Reviewers keep no conversation: they start fresh and leave nothing
behind. The chat runs with the terminal's own permissions, not the job's.

## Fix inbox

sentui (`x` mark issues or log lines, `S` send) and gtui (`x` mark issues, `S`
send) queue fixes in Temporal. Each fix is a running `FixRequest` workflow on
the `pde-fixes` task queue; the request is in its memo. No worker runs it.

```sh
docker compose -f docker/temporal.compose.yml up -d   # dev server; UI at http://127.0.0.1:8233
```

The Start page of the Design workflow (`w`) lists the waiting fixes under
**Fix inbox**. `Enter` opens a fix of this project as a prefilled New brief;
saving the brief terminates the workflow with the reason `brief saved in …`.
`d` dismisses a fix, `Ctrl+r` reloads. A fix for another checkout says where to open
Factory. `PDE_TEMPORAL_HTTP` (default `http://127.0.0.1:7243`) and
`PDE_TEMPORAL_NAMESPACE` (default `default`) point all three tools elsewhere.


## Planning → implementation → QA

1. **Planning**: brief or import, `R` review, decide the findings.
2. **Ship to tasks** (`W`, or `factory ship`): the included accepted findings go into
   the document as `## Review notes (vN)`, that revision is approved and the planner
   splits it into tasks. The Test stack form opens next.
3. **Implementation**: run and merge the tasks (`5`).
4. **QA**: `T` (or `factory stack --up`) starts the project's compose file with an
   override kept in the workflow store. Services whose `docker_image` target the
   branch touched (`pants --changed-since=<merge base> --changed-dependents=transitive`)
   are built from the checkout (`pants package`, tag `factory-local`); services listed
   as `service=ref` are pulled at the branch slug or tag, or built from a temporary
   worktree at a commit; `service=repo:tag` pulls that exact image. A compose service maps to the target whose directory its
   `command` or Dockerfile names, else to the repository named like the service;
   services not in the compose file are added with just their image. The API tab of
   the PDE layout (`rtui . --changed`) shows the collections the branch touched;
   lazydocker in the observation tab shows the containers.
