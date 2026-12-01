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

The token needs `org:read`, `project:read`, `event:read`; resolving needs `event:write`.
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
sentui open ORG ISSUE_ID          # streams the newest event, then the event list
sentui events ORG ISSUE_ID
sentui event ORG PROJECT EVENT_ID
sentui resolve ORG ISSUE_ID       # or: unresolve
```

Token, host and config are read as for the TUI. The token is never printed.

## HTTP API

```sh
sentui serve                      # http://127.0.0.1:8787; --addr to change
```

Every request needs the PDE API token from `~/.local/state/pde/api-token` (`Authorization: Bearer …` or `?token=…`); it binds to localhost by default. Responses never contain the token.
Errors are `{"error": "..."}` with the matching status (401, 403, 404, 429, 502).

| Method | Path | Returns |
| --- | --- | --- |
| GET | `/orgs` | organizations |
| GET | `/orgs/{org}/projects` | projects |
| GET | `/orgs/{org}/projects/{project}/environments` | environments |
| GET | `/orgs/{org}/projects/{project}/issues?query=&environment=&period=&sort=&cursor=` | `{issues, next}` |
| GET | `/orgs/{org}/projects/{project}/events/{id}` | parsed event |
| GET | `/orgs/{org}/issues/{id}/events` | `[[event id, date], …]` newest first |
| GET | `/orgs/{org}/issues/{id}/open` | SSE: `event`, `event_ids`, then `done` or `error` |
| POST | `/orgs/{org}/issues/{id}/status` | body `{"status": "resolved"\|"unresolved"}` |

Requests with a non-localhost `Host` header get 403, and every POST must send `Content-Type: application/json` (otherwise 415), so other websites open in your browser can't call the API.

## Layout

| Crate | Contents |
| --- | --- |
| `crates/monitoring/sentry/core` | Sentry client, auth and config, event parsing, the operations above. No UI. |
| `crates/monitoring/sentry/api` | `router(AppState) -> axum::Router` over core |
| `app` | the `sentui` binary: `ui/tui` (as before), `ui/cli`, `serve` |

Install from the PDE checkout: `./install.sh sentry`.

## Keys

| Key | Action |
| --- | --- |
| `j/k`, `gg/G`, `Ctrl+u/d` | Move |
| `Tab`, `h/l`, `1–3` | Panel |
| `Enter` | Open org/project/issue, toggle frame, show library frames |
| `Esc`, `Ctrl+o` | Back: search highlight, previous section, close detail |
| `/`, `n/N` | Search loaded rows |
| `F` | Filters: Sentry query, environment, period, sort |
| `s` | Resolve / unresolve (press again to undo) |
| `J/K` | Older / newer event |
| `e` | Open the `LOCAL` frame in the editor |
| `o`, `y` | Open in browser, copy short ID / event ID / `path:line` |
| `Space` | Menu; `Space Space` searchable actions |
| `?`, `q` | Help, close / quit |

## Status

Implemented: design milestone M0 (read-only browsing) plus resolve/unresolve.
Not yet: saved searches, archive, assign, comments, multi-select, releases,
Activity, PDE capability, and the release-vs-HEAD warning.

Verified: unit tests, clippy, and a tmux session against a mock Sentry API
(120×32, 80×24, 40×10, too small). Not verified against real sentry.io or a
self-hosted instance.
