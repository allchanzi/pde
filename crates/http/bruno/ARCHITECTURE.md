# RTUI Rust Architecture

## Goals

- Prefer **vertical slices** over technical layers for user-facing behavior.
- Prefer **event -> effect -> state transition** flow in the app shell.
- Keep rendering as a mostly pure projection of state to Ratatui widgets.

## Project shape

```text
Cargo.toml                # workspace
crates/
  bruno-core/src/          # domain only: no ratatui/crossterm/tuikit/clap/axum
    bruno/                # Bruno discovery, parsing, interpolation, request prep
    bruno_cli.rs          # official bru process adapter + tolerant JSON report parsing
    collections.rs        # user config, request listing/lookup, request redaction
    curl.rs               # curl rendering with secrets masked
    environments.rs       # mapping bindings, environment summary, secret status
    http.rs               # HTTP execution boundary + SendHandle worker thread
    isolated.rs           # helper process that resolves mapped secrets (`__run`, `rtui env`)
    runner.rs             # Runner / BrunoSandbox
    secret_map.rs         # per-environment secret mapping from ~/.config/rtui/config.yaml
    security.rs           # sensitive-header and known-secret redaction
    send.rs               # backend choice, send Job, streamed Event
    variables.rs          # placeholders, request variables, secret values
    workspace.rs          # root + runner for CLI/API: select collection/env, plan sends
  bruno-api/src/           # axum router: JSON reads, SSE send, localhost guard
  rtui/src/               # the only binary
    main.rs               # boot: no command -> TUI, command -> CLI, `serve` -> API
    ui/cli/               # clap args + commands
    ui/tui/
      mod.rs              # terminal runtime, event loop, frame layout
      app.rs              # top-level state machine and effect application
      leader.rs           # which-key + status line
      features/           # collections, environments, prompt, request, response,
                          # secrets, secret_mapping, mappings, variables, value_picker
      shared/             # selection helpers, UI theme, clipboard
```

## App-shell rules

- `App::handle_key(...) -> Result<Effect>` maps keys to semantic effects first.
- `App::apply_effect(...)` is the mutation boundary for top-level state.
- `ui/tui/mod.rs` owns the event loop and only reacts to returned top-level effects.
- Overlays (help, prompt, curl) are handled before normal pane input.

## Slice rules

Each feature owns:

- state structs
- render functions
- slice-local navigation/edit logic

Domain logic (anything the CLI or API also needs) lives in `bruno-core`; slices keep
only view state and rendering. Move code to `ui/tui/shared/` only when it is stable
and reused across slices.

## Current UX shape

- Left side:
  - `Environments`
  - `Collections` / entered request tree
- Right side:
  - `Request`
  - `Response`
- Footer shows status first and baseline shortcuts second.
- `?` opens a centered help popup.
- `c` opens a centered curl popup.

## Execution backends

- `auto` prefers the official Bruno CLI for unchanged saved `.bru` requests.
- `bruno` requires the CLI and refuses requests it cannot represent safely.
- `native` always uses the built-in reqwest sender.
- CLI work runs off the event-loop thread and communicates through the same
  `SendHandle` channel as the native sender.
- Session overrides are written to a private temporary `.bru` environment instead of
  appearing in process arguments. JSON reporter envelopes are parsed tolerantly at the
  boundary and converted immediately to the internal response model.

## Secret isolation

Mapped secrets never enter the TUI process. `VarContext` keeps their `{{placeholders}}`;
at send time `rtui_core::isolated::Plan` (references only) is written to a private
temporary file and `rtui __run <plan>` executes it, wrapped in `op run` per 1Password
account. The helper resolves values, runs the native or Bruno backend, masks the
values in the response and prints it as JSON for the event loop's `SendHandle`.
