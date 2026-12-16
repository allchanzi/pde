# PDE TUI Rust Architecture

## Goals

- Prefer **vertical slices** over technical layers for user-facing behavior.
- Prefer **declarative / functional style**: events map to effects, render functions map state to widgets, IO stays at boundaries.
- Keep legacy shell/python core callable until each slice is ported deliberately.

## Project shape

```text
src/
  main.rs                 # boot only
  cli.rs                  # CLI args only
  app.rs                  # top-level state machine and cross-slice effects
  tui.rs                  # terminal runtime, event loop, frame layout
  features/
    workspace.rs          # main PDE workspace: projects, workspaces, runners
  shared/
    process.rs            # external command boundary
    root.rs               # PDE root detection
    selection.rs          # reusable pure list-selection helpers
    ui/theme.rs           # shared UI theme loaded from PDE presets/allc/themes/current + presets/allc/themes/*.sh
```

## Vertical-slice rules

A feature owns the behavior for one user workflow. Each feature module should keep these together:

- state/model structs
- event-to-effect mapping
- render functions
- feature-local data loading/parsing when it is only used by that feature

Do **not** create broad `models/`, `views/`, or `controllers/` folders. If two features need the same code, move only the stable reusable piece to `shared/`. UI styling belongs in `shared/ui/` and should be passed into feature render functions rather than hard-coded in slices.

## Declarative / functional rules

- Keyboard handlers should return `Effect` instead of directly executing IO.
- Rendering should be a pure-ish projection: `state -> widgets`.
- Prefer iterator pipelines (`map`, `collect`, `transpose`) for transformations.
- Keep mutation localized to state transitions (`App::apply_local_effect`, feature state transitions, selection helpers).
- External process execution belongs in `shared::process`.

## Current workspace UX

The main screen is split into two vertical halves:

- Left/global half:
  - `Projects`: registered projects. `a` adds a project, `d` deletes selected project registration.
  - `Global runners`: all active tmux/zellij sessions. `Enter` attaches.
- Right/selected half:
  - `Workspaces`: ways to open the selected project — main workspace and git worktrees. `Enter` opens, `a` starts the new-worktree flow, `d` deletes selected worktree.
  - `Project runners`: active tmux/zellij sessions for the selected project/worktrees. `Enter` attaches.
- Each pane's keys live in one `tuikit::Binding` table that feeds both the footer
  (`hint_line`: whole hints drop by priority, `[Space] menu` and `[?] help` stay)
  and the `?` help (`help_lines`). The focused pane has a rounded frame, `▸` and
  a reversed cursor row; idle panes have a plain frame and a dim `›` row.
- Status messages use `tuikit::Message`: they expire after a few seconds,
  errors stay until `Esc`. Focus changes show no message, so hints stay visible.
- `d` (unregister project, delete worktree, kill session) and `u` (update PDE,
  rtui and pantsui) open a `tuikit::Confirm` dialog naming the target and the
  consequence. `y` confirms, `n`/`Esc` cancel; keys in the first 250 ms are ignored.
- In the branch picker (`b`), `Enter` shows what will open in a Confirm dialog
  before `pde open` runs. In the new-worktree review, `n`/`Esc` go back a step.
- `Tab` / `Shift+Tab` cycles focus forward / backward between panels. `Home` / `End` jumps to the first / last item; `PageUp` / `PageDown` pages through the list. `Ctrl+h/j/k/l` moves focus by direction. `j/k` or arrows scroll the focused panel.

## Adding a new feature

1. Add `src/features/<feature>.rs`.
2. Define `<Feature>State` and a `handle_key(...) -> Effect` or `Result<Effect>`.
3. Define `render(frame, area, state)` in the same module.
4. Add top-level coordination in `app.rs`/`tui.rs` only if the feature needs a new top-level view.
5. If it needs legacy integration, return `Effect::Exec(ExternalCommand::...)`.

## Custom project layouts

The create-project flow supports `minimal`, `full`, and `custom` code layouts.
`custom` asks for tabs and pane commands, then writes both multiplexer-specific layout files:

- `~/.config/zellij/layouts/<slug>.kdl`
- `~/.config/tmux/<slug>.sh`

Pane commands are entered as `|`-separated values. Blank panes open an interactive shell.
The legacy core already prefers these custom files when opening a project.

## Navigation and details

Forms accept text directly; Enter opens, advances or confirms. There are no
Normal/Insert modes or literal-next routing. Workspace a adds and e edits.
Workspace g/G selects first/last; Ctrl+d/u moves half the visible list and
Ctrl+f/b moves a full visible list, accounting for multi-line items.

App owns the details overlay state from shared/ui/details.rs. Workspace owns
its data; tui.rs renders its five tabs (project, workspaces, global sessions,
project sessions, status). v opens it; 1–5, h/l or Tab/Shift+Tab select tabs;
j/k, Ctrl+d/u, Ctrl+f/b and PgUp/PgDn scroll (tuikit `NavKeys`); gg/G jumps
to the top/bottom, clamped to actual content and viewport size. Esc/v/q
closes it. ? shows the overlay's help from the same `DETAILS_KEYS` table.
Colours come from `tuikit::Theme` roles (Catppuccin Mocha, 16 colours,
or bold/dim/reverse under `NO_COLOR`).
