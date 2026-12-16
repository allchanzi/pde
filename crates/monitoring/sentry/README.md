# sentui

Terminal workspace for Sentry issue triage: find the issues of one project and
environment, read an event's stack trace, breadcrumbs, tags and context, jump to
the frame in your local checkout and resolve the issue — without leaving the terminal.

Interaction design: [docs/UX_DESIGN.md](docs/UX_DESIGN.md). It shares the keymap
of gtui, rtui, pantsui and PDE (`j/k`, `gg/G`, numbered panels, `Space` menu,
`/` search, `Esc` never quits).

## Run

```sh
cargo run --release -- .        # or: sentui [DIR]
```

| Setting | Source |
| --- | --- |
| Token | `SENTRY_AUTH_TOKEN`, else `[auth] token` in `~/.sentryclirc` (`sentry-cli login`) |
| Host | `SENTRY_URL`, else `[defaults] url`, else `https://sentry.io` |
| First project | Last project used in this git repository, else `SENTRY_ORG` + `SENTRY_PROJECT` |
| Config | `$XDG_CONFIG_HOME/sentui/config.json` |

The token needs `org:read`, `project:read`, `event:read` (also for logs); resolving needs `event:write`.
The token is never shown or logged.

```json
{
  "path_mappings": [["/app/", "/home/me/code/checkout-api"]],
  "editor_command": "hx {file}:{line}"
}
```

Frames are marked `LOCAL` when the file exists: first through `path_mappings`,
then by matching the frame path against the git root of `DIR`. Without
`editor_command`, `e` runs `$VISUAL`/`$EDITOR` and adds `+LINE` for vi, nano,
emacs, kak and micro.

## CLI

Every subcommand prints readable text; add `--json` for JSON (JSON lines for `open`).

```sh
sentui orgs
sentui projects ORG
sentui environments ORG PROJECT
sentui issues ORG PROJECT [--query 'is:unresolved'] [--environment E] [--period 24h] [--sort date] [--cursor C]
sentui logs ORG PROJECT [--query 'severity:error payment'] [--text a@b.example] [--environment E] [--period 24h] [--cursor C]
sentui open ORG ISSUE_ID          # streams the newest event, then the event list
sentui events ORG ISSUE_ID
sentui event ORG PROJECT EVENT_ID
sentui resolve ORG ISSUE_ID       # or: unresolve
```

Token, host and config are read as for the TUI. The token is never printed.

## Layout

| Crate | Contents |
| --- | --- |
| `crates/monitoring/sentry/core` | Sentry client, auth and config, event parsing, the operations above. No UI. |
| `app` | the `sentui` binary: `ui/tui` (as before), `ui/cli` |

Install from the PDE checkout: `./install.sh sentry`.

## Keys

| Key | Action |
| --- | --- |
| `j/k`, `gg/G`, `Ctrl+u/d` | Move |
| `Tab`, `h/l`, `1–3` | Panel; on an organization in `[1]`, `l` expands and `h` collapses it |
| `Enter` | Open org/project/issue, toggle frame, show library frames |
| `Esc`, `Ctrl+o` | Back, one step: dismiss an error, clear the search highlight, previous section, then `[3]` → `[2]` → `[1]`. The footer names what Esc does; it is absent where Esc does nothing |
| `/`, `n/N` | Search loaded rows; `/` starts empty, Enter on no match keeps the search open |
| `F` | Filters: Sentry query, environment, period, sort; in Logs the log search |
| `Enter` / `Ctrl+F` on a choice field | Dropdown: `j/k`, `gg/G`, `/` search, `n/N`, `Enter` pick, `Esc` close (as the PDE branch picker) |
| `F` → `Template`, `[Save as]`, `[Delete]` | Saved filters: pick one to fill the form, then `[Apply]`; kept per form (issues, log search) in the config |
| `F` in Logs → `Text` | Text anywhere in a log line: the message and every text attribute (e.g. an e-mail in `message.parameter.*`). Sentry allows ~40 OR conditions per query, so the attributes are searched in parallel groups and merged newest first |
| `Enter` on a log line | `[3]` loads all its attributes; rows with the searched text are highlighted, `n/N` jump |
| `[` / `]`, `Space v l` / `Space v i` | Switch the tabs of the focused panel: `[2]` between Issues and Logs, `[3]` of a log line between Log line, Span and Trace (in `[3]` of an issue they only hint); titles show the tabs, the active one underlined (as gtui's tabs) |
| `[` / `]` in `[3]`, `t` | In Logs, `[3]` has tabs `Log line | Span | Trace`, switched with `[`/`]` while `[3]` is focused (`t` opens Trace). Span and Trace load by themselves once the cursor in `[2]` rests (300 ms). Span: the request span of the line (the transaction's root, e.g. `http.server`), JSON first, so the request (`event.serialized_request`) is on top. Trace: the whole trace (all projects), spans as a tree, each log line under its span, `▶` on the line; a cut trace says `1000+ spans (first 1000)`. In `[3]`: Enter opens (a Trace row lists its attributes under it, again hides them), Esc steps back (opened row, Log line tab, `[2]`), `y` copies the row or value under the cursor (inside a JSON value the whole JSON), `r` reloads the tab |
| `s` | Resolve / unresolve; the status line then says `[s] undo` |
| `J/K` | Older / newer event |
| `e` | Open the `LOCAL` frame in the editor |
| `o`, `y` | Open in browser (on a log line: its trace), copy short ID / event ID / `path:line` / log message |
| `x`, `X`, `S`, `Space x s` | Mark an issue or log line (`●`), clear marks, send to factory's Fix inbox through Temporal. `S` sends only marked items; `Space x s` sends the marked items, else the one under the cursor. Both first show a confirm naming what is sent (`y` sends, `Esc` cancels). An issue carries its loaded event's stack trace; a log line all its attributes; an unmarked log line under the cursor also its request span and its trace tree (`▶` on the line), loaded before it is sent. See factory's README, "Fix inbox" |
| `Space` | Menu; `Space Space` searchable actions |
| `?`, `q` | Help (the keys of the focused panel, as in the footer, then the rest), close / quit; `q` asks first when marks would be lost |

## Status

Implemented: design milestone M0 (read-only browsing) plus resolve/unresolve.
Not yet: saved searches, archive, assign, comments, multi-select, releases,
Activity, PDE capability, and the release-vs-HEAD warning.

Verified: unit tests, clippy, and a tmux session against a mock Sentry API
(120×32, 80×24, 40×10, too small). Not verified against real sentry.io or a
self-hosted instance.

### Log line, Span and Trace in `[3]`

Attributes are an aligned `key  value` list, values colored by kind (numbers, booleans,
empty / `None`). JSON values get their own section as an indented tree: keys, strings,
numbers, booleans and `null` in their colors, short lists and objects on one line. The
request (`event.serialized_request`) is a `Request` section: `METHOD url` on top, then
`data`, `env` and `headers` (as aligned `Name: value` lines). Span opens with the span's
name and `op · duration · status`. Trace draws the tree with `├─` / `└─` guides: server
requests in blue, outgoing calls in cyan, queries in yellow, slow steps (≥ 300 ms) yellow
and very slow (≥ 1 s) red, log lines by severity.

### Trace and span

A **trace** is one request (or job) followed across every service it touches; all its
spans and log lines share its trace ID. A **span** is one timed step inside it: the
incoming HTTP request (`http.server`, which holds the request in
`event.serialized_request`), a DB query, an outgoing HTTP call (`http.client`, URL and
status only). A service that sends logs but no spans gives a trace with log lines only;
sentui then shows just those lines. Requests are sampled: one that kept only its logs has
no span, so the Span tab says so.
