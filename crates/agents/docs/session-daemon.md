# Agent sessions outside the TUI: design

Status: implemented (decision 5 changed: quitting asks). The README's "Live sessions" section documents the WebSocket protocol. Scope: live agent sessions (PTY) in `agents` (fleetui).
The design workflow jobs and tasks are a separate step and are not covered here.

## Goal

- Closing the TUI must not stop the agents.
- A new TUI, a second TUI or a web client can attach to a running session, see its current screen and type into it.
- Only an explicit Stop ends a session.

## What exists today

- `Session::start` (`core/src/features/agent_session/mod.rs`) spawns `fleetui --internal-supervisor` with piped stdio.
- The supervisor (`supervisor.rs`) owns the PTY and the agent's whole process tree.
  It speaks newline-delimited JSON: `Control` in (`Start`, `Input`, `Resize`, `Stop`), `Event` out (`Started`, `Output`, `End`, `Error`).
- When its stdin closes (the TUI quits or crashes), the supervisor kills the agent tree. That is the only reason agents die with the TUI.
- The TUI keeps the one `vt100` parser per session (`app/.../terminal_workspace/terminal.rs`). The parser also answers the agent's terminal queries
  (cursor position, device attributes, kitty keyboard) by writing replies back into the PTY.
- The TUI holds each session's journal `flock`; Home infers "running" from a lock it cannot take.
- The TUI reads the per-session observation socket (`/tmp/fleetui-observe-<id>/events.sock`, a datagram socket with one reader).

## Design: the supervisor becomes the session daemon

There is no central daemon. Each session stays one supervisor process, which is already the right unit:
it outlives its clients, and one crash takes down only one session. The change is in how clients reach it.

### Process and socket

- `Session::start` spawns the supervisor detached: new session (`setsid`), stdio on `/dev/null`, stderr to `<state>/sessions/<id>.log`.
- The supervisor listens on `<state>/sessions/<id>.sock`, where `<state>` is the existing journal directory.
  The directory is `0700` and the socket `0600`. Each connection is checked with `SO_PEERCRED` / `getpeereid`:
  the peer must have the same uid as the supervisor.
- The supervisor takes the journal `flock` itself and holds it until it exits.
  Home's existing rule (a lock it cannot take means running) keeps working with no TUI open.
- A client disconnecting is a detach, never a stop. The agent tree is killed only on `Stop`, when the agent exits, or on a supervisor error.

### Protocol

The same newline-delimited JSON over the socket. Every connection starts with a handshake.

Client → supervisor:

| Message | Meaning |
|---|---|
| `Hello { protocol, client }` | first message; `client` is a label such as `tui` or `web` |
| `Start(Launch)` | only on the connection that created the session (unchanged) |
| `Input(bytes)` | keys and pastes; written to the PTY atomically, one message at a time |
| `Resize(rows, cols)` | this client's pane size |
| `Detach` | polite disconnect; closing the socket means the same |
| `Stop` | end the session (unchanged) |

Supervisor → client:

| Message | Meaning |
|---|---|
| `Welcome { protocol, version, session, pid }` | handshake answer; `version` is the fleetui version that runs the supervisor |
| `Snapshot { rows, cols, screen }` | sent once after `Welcome`: the current screen as bytes that redraw it (`vt100` `contents_formatted` plus input modes and cursor) |
| `Output(bytes)` | the PTY output after the snapshot, in order |
| `Size(rows, cols)` | the PTY size changed |
| `Observation(snapshot)` | the latest observation snapshot, on attach and on every change |
| `Clients(n)` | how many clients are attached, on every change |
| `End { … }` / `Error(text)` | unchanged |

### One parser, in the supervisor

- The `vt100` parser and the query replies move from the TUI to the supervisor (core).
  Queries are then answered exactly once, also while no client is attached.
- Each client still keeps its own parser for drawing and scrolling. It is fed by `Snapshot` and then `Output`, and it never answers queries.
- `architecture.rs` today lists `vt100` as a front-end crate. It moves to the allowed list for core, because it is used only as a parser.

### Several clients at once

- **Input:** every attached client may type, as in tmux. The supervisor writes each `Input` message as a whole, so a paste is never interleaved with other keys.
- **Size:** the client that most recently sent `Input` or `Resize` decides the size (tmux's `window-size latest`).
  The others draw the same screen at that size: cropped or padded.
- **Scroll:** per client, in the client's own parser. The supervisor never scrolls.

### Observation

The supervisor binds the observation socket, so only one reader exists however many clients attach.
It keeps the latest snapshot and sends it as `Observation`. This needs `Serialize` on the observation snapshot (`contracts/evidence.rs`).
Attention alerts stay in the client: each client decides whether to alert, based on whether it shows that session.

### Versions

After an upgrade, sessions started by the old binary keep running old code.
`Hello` / `Welcome` carry a protocol number. If the protocol differs, the client shows the session as
"started by fleetui <version>" and offers only Stop. Nothing is killed automatically.

### What happens where

| Situation | Today | After |
|---|---|---|
| Quit the TUI | asks, then all agents stop | asks: keep the agents running (detach) or stop them |
| TUI crashes | agents stop | agents keep running |
| Open fleetui again | running sessions are gone; resume starts a new process | Home lists the running sessions; Enter attaches and shows the current screen |
| Two TUIs | the second cannot see the first's sessions | both attach; typing in either one reaches the agent |
| Stop | stops | stops (unchanged) |
| Reboot | journal says Interrupted; resume by conversation id | unchanged |

## Not in this step

- Scrollback on attach. The snapshot covers the visible screen; history before attach is not sent.
  `shortcut: no scrollback on attach, add a bounded replay buffer if it's missed in practice.`
- An input lease (one writer at a time) and an idle timeout for forgotten sessions.
- Design workflow jobs and tasks: they need the store lock owned by one process, which is a separate change.

## Implementation steps

Each step keeps the TUI working and has its own tests.

1. **Socket and detach.** The supervisor listens on its socket, holds the journal lock, and treats a disconnect as detach.
   `Session` connects over the socket instead of pipes. Tests: the agent survives the client disconnecting, a second client attaches, Stop still kills the whole tree.
   Until step 3 can reattach, quitting the TUI sends Stop to every session, as today.
2. **Parser in the supervisor.** Move `Replies` and the parser to core and add `Snapshot`.
   Tests: the attach snapshot redraws the same screen; a query is answered once with two clients attached.
3. **Home and attach in the TUI.** Home lists running sessions from journals and sockets, Enter attaches, and the quit question offers "keep running" or "stop".
   Tests: the existing `agent_terminal.rs` suite, plus quit-then-reattach.
4. **Observation in the supervisor.** Move the socket reader and add `Observation`. Tests: the observation reaches a client that attached later.
5. **Several clients.** Add `Clients`, the latest-client size and atomic input. Tests: two clients typing, size follows the last active client.

## Decisions to approve

1. One supervisor per session, no central daemon.
2. Everyone attached may type (tmux style), not a single writer.
3. The size follows the last active client.
4. No scrollback on attach in the first version.
5. Quitting the TUI with running agents asks whether to keep them running (detach) or stop them.
