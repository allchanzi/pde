# ntui

Terminal client for quick Notion work: capture an item into your Inbox, go
through a data source with filters, tick to-dos, find a page and read it —
without leaving the terminal. Long-form writing stays in Notion.

Interaction design: [docs/UX_DESIGN.md](docs/UX_DESIGN.md). It shares the keymap
of gtui, rtui, pantsui, PDE and sentui (`j/k`, `gg/G`, numbered panels, `Space`
menu, `/` search, `Esc` never quits).

## Run

```sh
cargo run --release              # browse
cargo run --release -- --capture # quick capture to the Inbox, then exit (tmux popup friendly)
```

| Setting | Source |
| --- | --- |
| Token | `NOTION_TOKEN`, else `$XDG_CONFIG_HOME/ntui/token` (must be `chmod 600`) |
| Inbox, pins, recent | `$XDG_CONFIG_HOME/ntui/state.json` |
| API version | `2025-09-03` (data sources), pinned |

Create an internal integration, then share pages with it (••• → Connections).
Notion only shows the integration what was shared; anything else reads
`NOT SHARED`. Set the Inbox with `Space ,` while a data source is open in `[2]`.

## CLI

Every subcommand prints human-readable text; add `--json` for JSON (`list`
prints one JSON line per page of results as they arrive).

```sh
ntui state                                   # Inbox, pinned, recent
ntui list search "quota"                     # also: workspace, data-sources, data-source <id>, children <page-id>
ntui resolve <database-id>                   # its data source
ntui show <page-id>                          # properties and blocks
ntui blocks <block-id>                       # children of a block (toggle)
ntui fields <data-source-id>                 # what `add` can set
ntui add --set Name="Write notes" --set Status=TODO --body "text"   # to the Inbox; --to <data-source-id>
ntui toggle-todo <block-id>
ntui toggle-checkbox <page-id> Done
ntui pin <id> [--data-source]
ntui set-inbox <data-source-id>
```

## HTTP API

`ntui serve` binds to `127.0.0.1:7341` (`--addr` to change). every request needs the PDE API token from `~/.local/state/pde/api-token` (`Authorization: Bearer …` or `?token=…`);
keep it on localhost. Responses never contain the Notion token.

| Method | Path | Body / query | Returns |
| --- | --- | --- | --- |
| GET | `/state` | | Inbox, pinned, recent |
| GET | `/items` | `kind`, `arg`, `cursor` (kinds as in `ntui list`) | `{schema, items, next}` |
| GET | `/items/stream` | `kind`, `arg` | SSE: one `page` event per page, then `done` or `error` |
| GET | `/databases/{id}/data_source` | | data source ref |
| GET | `/pages/{id}` | | Notion page object |
| GET | `/blocks/{id}` | | parsed block |
| GET | `/blocks/{id}/children` | `cursor` | `{blocks, next}` |
| GET | `/data_sources/{id}/capture` | | `{props, skipped, schema}` |
| POST | `/pages` | `{data_source_id?, values: {Name: ...}, body}` | created page (Inbox when no id) |
| POST | `/blocks/{id}/toggle` | `{checked, last_edited}` | `{checked, last_edited}`, 409 if changed remotely |
| POST | `/pages/{id}/toggle` | `{property, checked, last_edited}` | page, 409 if changed remotely |
| POST | `/pins` | `{id, data_source}` | `{pinned}` |
| POST | `/inbox` | `{id}` | state |

Requests with a non-localhost `Host` header get 403, and every POST must send `Content-Type: application/json` (otherwise 415), so other websites open in your browser can't call the API.

Notion errors map to 401, 404 (not shared), 409, 429 and 502 with `{"error": "..."}`.

## Layout

```
crates/notes/notion/core   Notion client, state.json, items/page/capture operations (no UI deps)
crates/notes/notion/api    axum router over core: JSON and SSE
app                the binary: no subcommand -> TUI (src/ui/tui), subcommands -> CLI (src/ui/cli), serve -> API
```

Install from the PDE checkout: `./install.sh notion`.

## Keys

| Key | Action |
| --- | --- |
| `j/k`, `gg/G`, `Ctrl+u/d` | Move |
| `Tab`, `h/l`, `1–3` | Panel |
| `Enter` | Open place, data source or page; in `[3]` open child page/database, expand toggle |
| `-` | Parent container in `[2]` |
| `Esc`, `Ctrl+o` | Back: search highlight, previous page, leave blocks mode |
| `/`, `n/N` | Search loaded rows; `Space s` searches the workspace |
| `F` | Filters and sort for the data source (two conditions, and/or) |
| `a` | New item in the data source in `[2]`; `Space n i` adds to the Inbox |
| `x` | Toggle a to-do block, or the only checkbox property of a row |
| `o`, `y` | Open in browser, copy URL |
| `Space p` | Pin / unpin |
| `Space` | Menu; `Space Space` searchable actions |
| `?`, `q` | Help, close / quit |

Writes check Notion's `last_edited_time` first; a newer remote edit shows
`Changed remotely` instead of overwriting it. Requests go through one queue
and pause for `Retry-After` after a rate limit.

## Status

Implemented: design milestone M0 (reading, search, filters, pins, recent) plus
quick capture, `--capture` and to-do/checkbox toggles from M1.
Not yet: saved filters, editing text blocks, adding blocks, comments,
move to trash/restore, Activity with undo, people properties in forms.

Verified: unit tests (including API tests against a local mock), clippy, and a tmux session against a mock Notion API
(120×32, 80×24, 40×10, too small, `--capture`). Not verified against the real
Notion API.
