# 🐍 pantsui

A terminal UI for exploring and interacting with **[Pants](https://www.pantsbuild.org/)**-managed Python repositories — inspired by [lazygit](https://github.com/jesseduffield/lazygit) and [lazydocker](https://github.com/jesseduffield/lazydocker).

> ⚠️ **Status: early / work in progress.** A stateful TUI with process integration and a clean, layered architecture.

## What it does

Run it inside a Pants repository to:

- Detect the Pants repo automatically (or fail gracefully if it isn't one)
- Browse a list of test targets
- Discover available Pants **goals** and run them from the UI
- View target metadata and dependencies in a context-sensitive detail panel
- See execution history and test status

## Installation

Part of the [PDE](../../../README.md) monorepo. From the PDE checkout:

```bash
./install.sh pants          # builds and links `pantsui` into ~/bin
cargo run -p pants --release  # or run it straight from the workspace
```

## Usage

```bash
pantsui              # TUI in the current directory
pantsui path/to/repo # TUI in another repository
```

Run from inside a Pants repository where `pants` is already available on your `PATH`.

### CLI

Every subcommand takes the repository root as the optional first argument, and `--json`
for machine output (a run then prints one JSON event per line).

```bash
pantsui goals                    # goals from `pants help-all`, with their kind
pantsui version
pantsui targets [--refresh]      # all targets with cached test status
pantsui affected src/lib::       # tests affected by a target or folder
pantsui deps src/lib/a.py:lib    # what it depends on outside its folder
pantsui sub-projects
pantsui test tests/api:tests     # streams output; exit code follows pants
pantsui goal lint src::          # mutating goals (fmt, tailor, …) need --yes
```

### HTTP API

```bash
pantsui serve                    # http://127.0.0.1:8484, --addr to change
```

Every request needs the PDE API token from `~/.local/state/pde/api-token` (`Authorization: Bearer …` or `?token=…`); it binds to localhost by default. It only runs goals Pants reports
and target addresses (never anything starting with `-`), nothing else.

| Method | Path | Returns |
|---|---|---|
| GET | `/goals` | goals with their flags |
| GET | `/version` | Pants version |
| GET | `/targets` | targets with cached test status |
| POST | `/targets/refresh` | targets, after dropping the cache |
| GET | `/targets/affected?spec=` | affected test targets |
| GET | `/targets/dependencies?spec=` | dependency addresses |
| GET | `/sub-projects` | folders with target and test counts |
| POST | `/targets/test` `{"spec"}` | SSE run of `pants test` |
| POST | `/goals/run` `{"goal","specs","confirm"}` | SSE run of a goal; mutating goals need `"confirm": true`, interactive ones are refused |

Requests with a non-localhost `Host` header get 403, and every POST must send `Content-Type: application/json` (otherwise 415), so other websites open in your browser can't call the API.

Runs stream SSE events `stdout` / `stderr` (`{"line"}`), then `done` (`{"success","exit_code"}`),
or `error` (`{"message"}`) when pants could not run.

### Keys

| Key | Action |
|---|---|
| `tab` / `shift-tab`, `1`-`5`, `ctrl-h/j/k/l` | Move between panels |
| `j` / `k`, `gg` / `G`, `ctrl-u/d`, `ctrl-b/f` | Move or scroll inside the focused panel |
| `h` / `l` | In the tree, collapse or go to parent / expand; in Version, previous / next section; elsewhere, the panel beside it |
| `1`, then `l` | Dependencies of the selection in the tree; it follows the selection while open, and `R` reloads |
| `1`, then `h` | Sub-projects: the folders holding the targets, with target and test counts |
| `r` (also `t`) | Run tests under the selection |
| `o`, `enter` in Runs | Full output of a target's last run or the selected run |
| `/` | Filter targets with smartcase; `enter` applies, `esc` restores |
| `a`, `T` | Find affected tests, run them |
| `A`, `R`, `v` | Run all visible tests, refresh targets, cycle views |
| `enter` in Goals | Run the selected goal; mutating goals ask first |
| `space`, `?` | Action menu, help for the focused panel |
| `ctrl-c` | Cancel what is open or pending; it does not quit |
| `q` | Quit; asks while runs are active |

Set `TUI_FOOTER_PLAIN=1` for fonts without Powerline glyphs.

## Goals as actions

Pants exposes ~30 goals. pantsui classifies each into one of four kinds that drive how the UI runs it:

| Kind | Examples | Behavior |
|---|---|---|
| **Data** | `list`, `peek`, `dependencies`, `roots` | populates panels (not a user action) |
| **Action** | `test`, `lint`, `check`, `package` | runs and streams output |
| **Mutating** | `fmt`, `fix`, `tailor`, `publish` | confirms first, then runs |
| **Interactive** | `run`, `repl` | hands the terminal to the child process |

## Concepts

Two principles guide how pantsui is built:

- **Declarative first.** Code describes *what* the UI and behavior should be, not *how* to mutate it step by step. State is the source of truth; the UI is rendered as a function of that state, and goals are described as data (their kind drives behavior) rather than hand-wired control flow. Prefer expressing intent declaratively over imperative mutation.
- **Vertical slice architecture.** The codebase is organized by feature, not by technical layer. Each slice owns the full vertical of its concern — model, Pants interaction, and UI panel — instead of being split across horizontal `models/`, `services/`, `views/` folders. This keeps features self-contained and easy to reason about in isolation.

## Architecture

**Vertical slice architecture** — code is organized by feature, not by technical layer. Each slice keeps its model and Pants interaction in `pants-core` and its panel under `ui/tui/`, at the same `features/<slice>/` path. A thin shared `shared/pants/` kernel handles the one cross-cutting concern: running the `pants` CLI and parsing its JSON. A thin shell (`state.rs` + `ui.rs`) holds the overall state and composes the feature panels into the layout.

A Cargo workspace: core logic has no UI, and three thin front ends sit on top of it.

```
crates/
  pants-core/   Pants domain: no terminal, CLI or HTTP dependencies
    shared/pants/   command runner (with line streaming), JSON parsing, target cache, models, errors
    features/       goal kinds, run events/history items, target model + parsing, sub-projects
  pants-api/    `router(PantsClient) -> axum::Router`: JSON reads, SSE runs
  pantsui/        the only binary
    main.rs         no command -> TUI; commands -> CLI; `serve` -> API
    ui/tui/         app, event loop, panels, keys, themes, terminal handling
    ui/cli/         clap subcommands
```

Each slice renders its own panel (and its internal layout when active); the shell `ui.rs` arranges those panels into the overall layout and routes focus.

## Tech stack

`ratatui` · `crossterm` · `clap` · `axum` / `tokio` (API only) · `serde` / `serde_json`

## Development

```bash
cargo build
cargo test
cargo run
```

Releases are cut by pushing a version tag; a GitHub Actions workflow builds the binaries
for all targets, packages the `pantsui` binary as `pantsui-<target>.tar.gz`, and attaches the
artifacts to the GitHub Release:

```bash
# bump the version in the root Cargo.toml first
git tag v0.1.0
git push origin v0.1.0
```
