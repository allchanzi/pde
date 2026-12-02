# Personal Development Environment

A terminal-first PDE app with a Rust TUI, CLI wrappers, and optional install presets. On Linux, the installer bootstraps missing system build tools, Python, Zsh, Rust, and a default multiplexer. Opinionated dotfiles live in the tracked `allc` preset.

---

## Contents

- [Highlights](#highlights)
- [Quick Start](#quick-start)
- [Overview](#overview)
- [Directory structure](#directory-structure)
- [Requirements](#requirements)
- [Installation](#installation)
- [Development containers](#development-containers)
- [Editing Configs](#editing-configs)
- [Theme system](#theme-system)
- [Multiplexer](#multiplexer)
- [Project registry — projects](#project-registry--projects)
- [Neovim](#neovim)
- [Shell](#shell)
- [Terminals](#terminals)
- [Application Reference](#application-reference)
- [Tooling Reference](#tooling-reference)
- [Scripts reference](#scripts-reference)

---

## Highlights

- Linux bootstrap for system prerequisites, Rust, Python, and tmux when needed
- Minimal default install for the PDE TUI/CLI and one multiplexer
- Optional `allc` preset for opinionated dotfiles, terminals, themes, shortcuts, and Neovim setup
- Choice of `tmux` or `zellij`, with per-user preferences stored outside git
- Registry-driven project picker (`projects`) with git worktree/session support
- Rust TUI (`pde`) with project/workspace/session management and native create flow
- Optional AI panes and machine-local overrides without forking the tracked config

---

## Quick Start

```bash
git clone https://github.com/allchanzi/pde.git ~/pde
cd ~/pde
./install.sh              # Linux: bootstrap + app + default preset
# optional: ./install.sh --preset allc
exec "$SHELL" -l
pde
```

After that, register projects in the shared registry and open them from the TUI or CLI:

```bash
projects register my-project ~/projects/my-project
projects register my-project ~/projects/my-project --rtui --pantsui
projects register other-project ~/projects/other-project --multiplexer zellij
projects
```

---

## Overview

The repo is split into the PDE app and install presets. On Linux, the root installer first installs missing distribution packages and Rust. It then builds the Rust TUI, installs the companion `rtui` and `pantsui` tools, links CLI wrappers, creates `~/.config/pde`, and runs the selected preset. The default preset writes minimal config and uses the tmux installed by the bootstrap when no multiplexer was already present. The `presets/allc` preset is the tracked opinionated setup with dotfiles, terminal configs, themes, shortcuts, Homebrew packages, and Neovim setup.

The create-project form offers installed `tmux`/`zellij` backends and saves the choice per project. Older projects use the global multiplexer preference. Tool presets are filtered by installed commands; missing `rtui`/`pantsui` capabilities are disabled.

In both Create project and Edit project, select Layout and press `o`, then `f` to apply `full-development`. This replaces the draft layout with ten tabs in order: terminal, Neovim (`nvim .`), `fleetui`, `gtui`, `lazygit`, `rtui .`, `lazydocker`, `sentui`, `ntui`, and `pantsui`. The preset appears when all nine tools are installed. Press `o`, then `w` for `full-dev-workflow`, which uses the same tabs with the workflow, editor, agent, and API tabs connected. Save the project and start a new session to use the layout with tmux or Zellij.

Full-development releases include PDE, `fleetui`, `gtui`, `lazygit`, `rtui`, `pantsui`, `sentui`, `ntui`, the official Neovim distribution (including its runtime), and `lazydocker` in one Linux archive. Extract it to a permanent location and add its `bin` directory to `PATH`. Bash, Python 3, Git, Zsh, and tmux or Zellij must already be installed; the tools use your existing Docker daemon and service logins.

Each release also includes a source archive of this repository; every integration is a crate of its Cargo workspace. To rebuild it, extract that archive and run `bash pde/scripts/build-full-development-release.sh "$PWD/pde" "$PWD/dist"` from its root. The builder requires Rust, Git, GitHub CLI, tar, and sha256sum; it builds the whole workspace with `--release --locked` and packages pinned Neovim, lazygit, and lazydocker releases. All binaries share the PDE version from the workspace `Cargo.toml`. Publishing the release triggers Linux x86_64 and ARM64 builds from that same source archive.

Machine-local choices live in `~/.config/pde/prefs` and optional local override files under `~/.config/tmux/` or `~/.config/zellij/layouts/`.

---

## Directory structure

```
pde/
├── Cargo.toml          One Cargo workspace for every crate below
├── crates/             Every integration has core (no UI), api (HTTP: JSON + SSE) and app
│   │                   (binary: TUI without arguments, CLI subcommands, `serve`)
│   ├── workspace/      Projects, layouts, sessions, worktrees     → `pde-tui`
│   ├── agents/         Agent terminal workspace, design workflow  → `fleetui`
│   ├── forge/          GitHub and GitLab through gh and glab      → `gtui`
│   ├── build/pants/    Pants build system                         → `pantsui`
│   ├── http/bruno/     HTTP client for Bruno collections          → `rtui`
│   ├── monitoring/sentry/  Sentry issue triage                    → `sentui`
│   ├── notes/notion/   Notion capture and reading                 → `ntui`
│   └── tui-kit/        Shared Ratatui pieces: panels, rustline, tuikit, whichkey
├── bin/                Thin CLI wrappers and remaining shell/Python helpers
│   ├── pde             Main entrypoint
│   ├── projects        Project registry CLI wrapper
│   └── pde-worktree    Worktree CLI wrapper
├── presets/
│   ├── default/        Minimal preset: verify tmux/zellij + empty PDE config
│   └── allc/           Opinionated tracked preset
│       ├── dotfiles/   App configs for terminals, nvim, tmux, zellij, zsh, ...
│       ├── themes/     Theme definitions
│       ├── Brewfile
│       └── Brewfile.macOS
└── install.sh          App installer + selected preset runner
```

### `pde-tui` CLI and HTTP API

`pde-tui` with no command opens the TUI (`--root` / `$PDE_ROOT` still apply). Subcommands
run the same operations without the UI; add `--json` for JSON (JSON lines while streaming):

```bash
pde-tui projects                      # registered projects
pde-tui show <slug>                   # project, workspaces and sessions
pde-tui sessions                      # active tmux/zellij sessions
pde-tui branches <slug>               # branches of the project's repository
pde-tui presets                       # layout presets: terminal, full-development, full-dev-workflow
pde-tui create --name Demo [--path P] [--base-branch main] [--multiplexer tmux] \
               [--capability rtui] [--preset full-development]
pde-tui open <slug> [-b <branch>] [--new <new-branch>]   # takes over the terminal
pde-tui attach <session>
pde-tui delete-project <slug>
pde-tui delete-worktree <slug> <branch>
pde-tui kill-session <session>
pde-tui update
pde-tui serve [--addr 127.0.0.1:7878]
```

`serve` binds to `127.0.0.1` by default; keep it on localhost. Every request needs the PDE API token
(`Authorization: Bearer <token>`, or `?token=<token>` for a browser WebSocket), created on first use in
`~/.local/state/pde/api-token` (mode 0600) and shared by every integration's `serve`.

Requests with a non-localhost `Host` header get 403, and every POST must send `Content-Type: application/json` (otherwise 415), so other websites open in your browser can't call the API.
Reads are JSON `GET`s: `/projects`, `/projects/{slug}`, `/projects/{slug}/branches`,
`/presets`, `/sessions`. Actions are `POST`s that answer with Server-Sent Events
(`step` and `output` events, then a final `done` or `error`): `/projects` (body:
`{"name", "path"?, "base_branch"?, "multiplexer"?, "capabilities"?, "preset"?}`),
`/projects/{slug}/delete`, `/projects/{slug}/worktrees` (`{"branch", "new_branch"?}`),
`/projects/{slug}/worktrees/delete` (`{"branch"}`), `/sessions/kill` (`{"session"}`) and
`/update`. Opening a worktree over HTTP prepares it, but the multiplexer attach needs a
terminal, so that stream ends with an `error`.

### `pde serve`: every API on one port

```bash
pde serve [DIR] [--addr 127.0.0.1:7870]
```

One server for a web front end: each installed integration's API under its own prefix, for the
project in `DIR` (default: the current directory), behind the same token. `GET /integrations` lists the
prefixes that started, for example `["workspace","forge","agents","bruno","sentry"]`; the routes
below a prefix are the ones that integration's own `serve` documents (`/forge/hosts`,
`/agents/sessions/{id}/attach`, …). An integration that cannot start (no credentials, no
`pants.toml`) is left out with a warning on stderr.

`GET /openapi.json` describes every route that started (OpenAPI 3.1, operation ids such as
`forge_list`, usable by client generators) and `/docs?token=<token>` opens it in Swagger UI, which
sends the token as a header on every call. Swagger UI loads from a pinned CDN URL, so the browser
needs internet. Responses are described as plain JSON objects for now; SSE and WebSocket routes
are documented but cannot be tried from Swagger UI.

### Web UI

`pde serve` also serves a web UI at `/` that looks and works like the TUIs: dark bordered panes,
the TUIs' keys (numbers or Tab pick a pane, `j`/`k`/`Enter`/`Esc`, `/` and `n`/`N` to find) and
the same Space menu as each TUI. `g` then a letter switches integrations and `?` lists the keys of
the current one. It asks once for the token and keeps it in the browser.

It opens on the registered projects: Enter on one starts the integrations in that project's
directory (`/projects/<slug>/<integration>/...` on the API), so only what the project has shows up:
pants in a Pants repo, not in a Cargo one. The bar names the project; click it or `g P` to pick
another.

A project's bar has the tabs its zellij session would have (`projects tabs <slug>` reads its layout),
without zellij: a tab running fleetui, gtui, rtui, pantsui, sentui or ntui shows that integration's
web UI; any other tab (the shell, `nvim .`, `lazygit`, `lazydocker`) runs its command in a terminal
on the page, in the project's directory. A terminal tab keeps running while you switch tabs;
`Ctrl+]` leaves it (then `g` switches tabs, Enter goes back in). Integrations no tab runs come
after the layout's tabs. It covers:

- **workspace**: projects, workspaces, project and global sessions; Enter/`o` opens a project
  as its tabs, and a worktree or session in a live terminal on the page (`projects open`, `tmux`/`zellij attach` run
  in a PTY; `Ctrl+]` goes back and the session keeps running), `a` adds a project or worktree,
  `b` opens a branch as a worktree, `d` deletes or kills, `u` updates, `v` shows details.
- **forge**: the six views (`1`–`6`), list and detail with sections, actions with their forms and
  live log (`a`, Space Space), filters (`f`, Space F), search (`/`), pages (`n`/`p`), another
  repository (`R`) and `o` to open in the browser.
- **agents**: recorded sessions and a live terminal on a running one (Enter attaches, `Ctrl+]`
  leaves the terminal, `d` detaches and the agent keeps running, `S` stops it), and the design
  workflow (Space w): findings (`a`/`d`/`u`/`r`/`c`/`x`/`e`/`f`), tasks (`p`/`r`/`s`/`m`/`d`),
  `W`/`R`/`A`/`I`, and the other steps under Space Space.
- **pants**: goals, targets with views (`v`), live runs (`t`, `A`, affected `a`/`T`), refresh `R`.
- **bruno**: environments, collections and requests, send (`s`) with prompts for missing variables
  and a confirmation for danger environments, curl (`c`), secrets (`S`), variables (`v`), copy (`y`/`Y`).
- **sentry**: projects, issues with filters (`F`), the open issue's event and its sections (Space d),
  resolve (`s`), events (`J`/`K`), open (`o`) and yank (`y`).
- **notion**: inbox, pinned, recent, workspace and data sources, items, pages with expandable blocks,
  to-dos (`x`), new items (`a`, Space n), pins (Space p) and the inbox (Space ,).

Editing a project's layout, bruno's request fields and mappings, and notion filters stay in the
TUIs. The terminal (xterm.js) loads from a pinned CDN URL, so the browser needs internet.

### `pde mcp`: the same operations as MCP tools

Every operation above is also an MCP tool named by its operation id (`forge_list`,
`workspace_open_worktree`, …); a call goes through the same routes as HTTP. Reads are marked
read-only and writes destructive, so clients ask before them; actions that need `"confirm": true`
over HTTP need it here too. The WebSocket attach and the `GET` event streams are not tools; an
action's event stream comes back whole when it ends.

```bash
claude mcp add pde -- pde mcp ~/my-project     # stdio, for a client on this machine
```

A running `pde serve` also answers MCP at `POST /mcp` (Streamable HTTP, JSON replies) with the same
token, for clients on another machine through an SSH tunnel.

---

## Requirements

Bootstrap requirements:

- macOS or Linux
- `git` to clone the repository
- network access to Rustup and the companion Git repositories
- `sudo` or a root shell when Linux system packages are missing

Supported Linux package managers are `apt-get`, `dnf`, `pacman`, `zypper`, and `apk` for the default preset. The `allc` preset requires a glibc distribution and does not support Alpine/musl because Homebrew and the downloaded companion release assets target GNU Linux.

On Linux, `./install.sh` installs missing C/C++ build tools, `pkg-config`, `procps`, `curl`, `file`, `unzip`, Python 3, Zsh, and tmux when needed. It installs the minimal stable Rust toolchain through Rustup when Cargo is absent. Use `--no-bootstrap` or `PDE_BOOTSTRAP=0` to manage these prerequisites yourself.

On macOS, or when automatic bootstrap is disabled, install Rust through the official `rustup` installer if Cargo is missing:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
cargo --version
```

The optional `allc` preset additionally expects/installs a larger Homebrew-based toolchain, terminal configs, Neovim config, themes, fonts, shell integrations, GitLab CLI, and cloud/Kubernetes CLIs (`op`, `glab`, `kubectl`, `gcloud`, and `k9s`).

---

## Installation

Minimal PDE app + default preset:

```bash
git clone https://github.com/allchanzi/pde.git ~/pde
cd ~/pde
./install.sh
exec "$SHELL" -l
pde
```

On a fresh Ubuntu/Debian installation, only Git is needed before cloning:

```bash
sudo apt update && sudo apt install -y git
git clone https://github.com/allchanzi/pde.git ~/pde
cd ~/pde
./install.sh --preset allc
exec zsh -l
pde
```

Opinionated `allc` preset:

```bash
./install.sh --preset allc                  # preserve current theme state
./install.sh --preset allc --force-theme    # re-apply presets/allc/themes/current
./install.sh --preset allc --no-theme       # explicit theme skip
./install.sh --no-bootstrap                 # validate/use prerequisites already installed
./install.sh --no-companions                # skip rtui and pantsui
```

Or run a preset directly after installing the app:

```bash
./presets/default/install.sh
./presets/allc/install.sh
```

`install.sh` does the following:

1. On Linux, installs missing distribution prerequisites and tmux when required
2. Installs Rust with Rustup when Cargo is missing
3. Builds `pde-tui` and the chosen integrations from this workspace with Cargo
   (`./install.sh forge agents`, `./install.sh all`; without any, `bruno` and `pants`)
4. Links their binaries into `~/bin`
5. Symlinks app wrappers into `~/bin`
6. Runs `presets/<name>/install.sh`

`presets/default` creates empty PDE config and verifies `tmux`/`zellij`.
`presets/allc` installs/links the tracked dotfiles and preferred tools. By default it preserves theme state; pass `--force-theme` or set `PDE_ALLC_THEME_MODE=force` when you want installation to re-apply the tracked current theme.

The `allc` preset installs the 1Password CLI, GitLab CLI, Kubernetes CLI, Google Cloud CLI, and K9s through Homebrew. Authentication and state remain machine-local: use `op signin`, `glab auth login`, `gcloud auth login`, and your local `~/.kube/config`; the installer never writes credentials into the repository.

The installer intentionally does not copy machine-local project paths, preferences, credentials, SSH/GPG keys, or AI-provider logins. Those remain outside Git under `~/.config/pde` and the respective tools' state directories. Linux GUI terminal packages and desktop fonts also remain distribution/desktop choices; the `allc` preset links their configs when the applications are installed.

Runtime/log/state data is intentionally kept outside the repo:

- Neovim log: `$PDE_STATE_HOME/nvim/nvim.log` (default `~/.local/state/pde/nvim/nvim.log`)
- Lazygit runtime state: official Lazygit config/runtime dir (`~/Library/Application Support/lazygit` on macOS, `~/.config/lazygit` on Linux)
- k9s runtime state/logs/clusters: official k9s config/runtime dir (`~/Library/Application Support/k9s` on macOS, `~/.config/k9s` on Linux)

Restart your terminal when done if you installed `allc`.

## Development containers

The `docker/` directory contains local development environments and is intentionally
kept lightweight in Git. Each image includes the PDE terminal setup, Neovim, tmux, Zsh, Git,
Lazygit, Lazydocker, eza, btop, gum, w3m, Docker CLI, common CLI utilities, and the
tools required for its selected stack. The `python-pants-dev` image also installs
`rtui` and `pantsui` from GitHub releases. The complete image additionally includes Mutt.

### What is where

```text
docker/
├── Dockerfile.complete              Everything in one image
├── Dockerfile.rust                  Rust development
├── Dockerfile.pants-python          Pants and Python development
├── Dockerfile.python-pants-dev      Remote Python/Pants development
├── Dockerfile.flutter               Flutter Linux/web development
├── Dockerfile.remote                Remote/headless PDE runtime
├── Dockerfile.*.dockerignore        Build-context exclusions per image
└── pde/
    ├── install.sh                   Installs PDE links and container config
    ├── install-common-tools.sh      Installs shared terminal tools
    ├── entrypoint.sh                Restores config when the container starts
    └── zshrc                        Container-specific Zsh configuration
```

| Image | Included stack | Typical use |
| --- | --- | --- |
| `complete` | Rust, Pants, Python, Basedpyright, Flutter, Dart, Mutt, Linux/web dependencies, Docker CLI | Work across multiple project types |
| `rust` | Rustup, Cargo, Rust compiler, rust-analyzer, rustfmt, Clippy | Rust applications, libraries and the PDE TUI |
| `pants-python` | Python, virtual environments, Pants, Basedpyright, Docker CLI | Python Pants monorepos and Docker-backed tests |
| `python-pants-dev` | PDE TUI + launcher logic, Python, Pants, Basedpyright, Docker CLI, Neovim, `rtui`, `pantsui` and terminal tooling | Remote Python/Pants development on a headless server or devbox |
| `flutter` | Flutter SDK, Dart SDK, Linux desktop and web dependencies | Flutter analysis, tests and Linux/web development |
| `remote` | PDE TUI + launcher logic, Neovim, tmux, Zsh, Git, Lazygit/Lazydocker, Python and common CLI tools | Headless remote server or devbox where you want PDE itself without extra language tooling |

### Paths inside a container

| Path | Contents |
| --- | --- |
| `/workspace` | Mounted project and default working directory |
| `/opt/pde` | Copy of this PDE repository used by the container |
| `/opt/pde/docker/pde` | Container entrypoint, installer and Zsh config |
| `/home/allc` | Default user home |
| `/home/allc/bin` | PDE commands such as `pde`, `projects` and `pde-worktree` |
| `/home/allc/.config/nvim` | Neovim configuration linked from `/opt/pde/presets/allc` |
| `/home/allc/.config/pde` | PDE preferences and project registry |
| `/usr/local/cargo` | Cargo binaries and cache in Rust-enabled images |
| `/usr/local/rustup` | Rust toolchains in Rust-enabled images |
| `/opt/flutter` | Flutter SDK in Flutter-enabled images |
| `/usr/local/bin/pants` | Pants launcher in Pants-enabled images |

The `complete` and `pants-python` images set `ENABLE_PANTS=1` and
`PANTS_CONCURRENT=true`. All images disable automatic Mason installation because
their language tooling is installed directly in the image.

### Build

Build the desired variant:

```bash
docker build -f docker/Dockerfile.complete -t pde:complete .
docker build -f docker/Dockerfile.rust -t pde:rust .
docker build -f docker/Dockerfile.pants-python -t pde:pants-python .
docker build -f docker/Dockerfile.python-pants-dev -t pde:python-pants-dev .
docker build -f docker/Dockerfile.flutter -t pde:flutter .
docker build -f docker/Dockerfile.remote -t pde:remote .
```

The build context must remain the repository root (`.`), even though the Dockerfiles
are under `docker/`, because the images copy PDE source and configuration files.

To match ownership of files in the mounted project, override the default `allc`
user's UID/GID:

```bash
docker build -f docker/Dockerfile.complete \
  --build-arg USER_ID="$(id -u)" \
  --build-arg GROUP_ID="$(id -g)" \
  --build-arg PDE_VERSION=local \
  -t pde:complete .
```

GitHub Actions can also build and publish ready-made images to GitHub Container
Registry (GHCR). This repository is configured to publish:

- `ghcr.io/allchanzi/pde-remote:latest`
- `ghcr.io/allchanzi/pde-python-pants-dev:latest`
- matching version tags such as:
  - `ghcr.io/allchanzi/pde-remote:v0.2.0`
  - `ghcr.io/allchanzi/pde-python-pants-dev:v0.2.0`

The workflow runs on:

- push to `main` → refreshes `latest`
- push of a tag like `v0.2.0` → publishes the same version tag
- manual `workflow_dispatch`

Pull examples:

```bash
docker pull ghcr.io/allchanzi/pde-remote:latest
docker pull ghcr.io/allchanzi/pde-python-pants-dev:latest
```

If the images should be downloadable without GitHub authentication, set the GHCR
packages to **public** in GitHub package settings after the first publish.

### Remote server install from a prebuilt image

For a remote machine that should start directly from an already-built image, the
simplest setup is:

```bash
docker pull ghcr.io/allchanzi/pde-python-pants-dev:latest

docker run --rm -it \
  --name pde \
  -v "$PWD:/workspace" \
  -v pde-home:/home/allc \
  -v /var/run/docker.sock:/var/run/docker.sock \
  ghcr.io/allchanzi/pde-python-pants-dev:latest
```

Use `pde-remote` instead if you want the lighter headless image without Pants:

```bash
docker pull ghcr.io/allchanzi/pde-remote:latest

docker run --rm -it \
  --name pde \
  -v "$PWD:/workspace" \
  -v pde-home:/home/allc \
  ghcr.io/allchanzi/pde-remote:latest
```

Recommended remote usage notes:

- mount your project to `/workspace`
- keep `pde-home` mounted if you want Neovim, tmux and shell state to persist
- mount `/var/run/docker.sock` when you want Pants or tools inside the container to
  talk to the host Docker daemon
- if the server user is not UID/GID `1000:1000`, build your own image with
  `--build-arg USER_ID=... --build-arg GROUP_ID=...` to avoid file ownership
  mismatches on bind mounts

Typical first commands inside the container:

```bash
pde --version
pde
nvim .
rtui .
projects list
```

### Run

Mount the current project at `/workspace`:

```bash
docker run --rm -it \
  -v "$PWD:/workspace" \
  pde:complete
```

Use another image by changing its tag:

```bash
docker run --rm -it -v "$PWD:/workspace" pde:rust
docker run --rm -it -v "$PWD:/workspace" pde:pants-python
docker run --rm -it -v "$PWD:/workspace" pde:python-pants-dev
docker run --rm -it -v "$PWD:/workspace" pde:flutter
docker run --rm -it -v "$PWD:/workspace" pde:remote
```

Mount a named volume if shell, editor and tool caches should survive container
recreation:

```bash
docker run --rm -it \
  -v "$PWD:/workspace" \
  -v pde-home:/home/allc \
  pde:complete
```

For Docker-backed Pants tests, mount the host Docker socket:

```bash
docker run --rm -it \
  -v "$PWD:/workspace" \
  -v /var/run/docker.sock:/var/run/docker.sock \
  pde:pants-python
```

### Commands available by variant

```bash
# Common PDE and terminal commands
pde
projects
nvim .
tmux
lazygit
lazydocker
eza
btop
gum
w3m https://example.com

# Complete only
mutt

# Rust and complete
cargo --version
rustc --version
cargo test
cargo clippy

# Pants/Python and complete
python3 --version
pants --version
pants test ::
pants check ::

# Flutter and complete
flutter --version
dart --version
flutter doctor
flutter analyze
flutter test

# Python/Pants dev only
pde --version
pde
pde create
python3 --version
python3 -m venv .venv
basedpyright --version
pantsui --version
rtui --version
pants --version
pants test ::
pants check ::

# Remote only
pde --version
pde
pde create
python3 --version
```

Flutter images support Linux desktop and web workflows. Android SDK, Android emulator,
Xcode and iOS tooling are intentionally omitted. iOS builds require macOS, while
Android development needs a separately configured Android SDK or another image.

The `python-pants-dev` image sets `PDE_DOCKER_PROFILE=python-pants-dev`, defaults to tmux,
enables Pants, installs Basedpyright, and starts with `AI_PROFILE=none`.

The `remote` image sets `PDE_DOCKER_PROFILE=remote`, defaults to tmux, keeps Pants off,
and starts with `AI_PROFILE=none` so it works cleanly on a headless remote machine.

### What gets installed in `python-pants-dev`

The `python-pants-dev` image installs:

- PDE runtime:
  - `pde-tui`
  - PDE shell wrappers from `bin/`
  - PDE config links from `docker/pde/install.sh`
- Terminal/editor tools:
  - `zsh`
  - `tmux`
  - `nvim` (official stable Neovim release)
  - `fzf`
  - `ripgrep`
  - `fd`
  - `tree`
  - `btop`
  - `w3m`
- Git/dev shell tools:
  - `git`
  - `curl`
  - `jq`
  - `unzip`
  - `tar`
  - `gzip`
  - `xz-utils`
  - `file`
  - `openssh-client`
- Docker/CLI helpers:
  - Docker CLI
  - `lazygit`
  - `lazydocker`
  - `gum`
  - `eza`
- Extra TUI tools:
  - `rtui`
  - `pantsui`
- Python/Pants tools:
  - `python3`
  - `python3-dev`
  - `python3-pip`
  - `python3-venv`
  - `pants`
  - `basedpyright`

It also writes default PDE prefs for this profile:

```bash
MULTIPLEXER='tmux'
ENABLE_PANTS='1'
AI_PROFILE='none'
AI_COMMAND_1=''
AI_COMMAND_2=''
```

### First Run

From a fresh clone to your first launcher command:

```bash
git clone https://github.com/allchanzi/pde.git ~/pde
cd ~/pde
./install.sh              # app + default preset
# optional: ./install.sh --preset allc
pde
```

Use `pde` for the Rust TUI project picker/create flow, or use `projects register` for CLI registration. Existing personal wrapper scripts in `bin/` can still be linked by `install.sh` when explicitly tracked.

---

## Editing Configs

The default preset only links PDE app wrappers. Dotfile symlinks are part of the `allc` preset. If you install `allc`, edit files under `presets/allc/dotfiles`, not the generated paths under `~/.config`.

- `./install.sh` links app wrappers such as `pde`, `projects`, and `pde-worktree`
- `./install.sh --preset allc` also links terminal, shell, tmux/zellij, Neovim, theme, Lazygit, and k9s configs
- user-specific choices such as terminal, multiplexer, AI commands, and optional features live outside the repo in `~/.config/pde/prefs`

Typical `allc` edit flow:

```bash
cd ~/pde
nvim presets/allc/dotfiles/ghostty/config
```

Useful apply/reload commands:

```bash
tmux source-file ~/.tmux.conf   # reload tmux config
exec zsh -l                     # restart current shell
nvim --headless "+Lazy! sync" +qa   # sync/update nvim plugins after plugin changes
```

For the terminal emulators and TUIs below, restart the app if you are unsure whether a specific setting hot-reloads.

---

## Theme system

Themes are bash variable files in `presets/allc/themes/`. The `current` symlink points to whichever theme is active.
The `bin/theme` entrypoint now delegates to files in `bin/theme.d/` so the generator stays split by concern.


### Install-time theme behavior

The `allc` preset links theme-managed configs but does not force re-apply the current theme by default. This avoids unexpected changes to an existing Powerlevel10k/terminal theme during reinstall.

```bash
./install.sh --preset allc                  # preserve theme state
./install.sh --preset allc --force-theme    # force apply presets/allc/themes/current
./install.sh --preset allc --no-theme       # explicit skip

PDE_ALLC_THEME_MODE=force ./install.sh --preset allc
```

Use `theme apply <name>` whenever you want to intentionally rewrite generated theme files.

### Picking a theme

```bash
theme              # interactive fzf picker
theme list         # print all available themes
theme current      # show the active theme name
theme apply catppuccin-mocha   # apply directly by name
theme apply nord
theme apply dracula
theme apply solarized-dark
theme apply tokyonight-night
theme apply synthwave-84
theme update       # download latest official catppuccin configs from GitHub
```

`theme update` fetches the official upstream configs from the [catppuccin](https://github.com/catppuccin) GitHub organisation and caches them under `~/.cache/catppuccin/`. Applying any catppuccin theme afterward will use those cached files.

### What gets updated when you apply a theme

| Tool | What changes |
|------|-------------|
| Alacritty | `~/.config/alacritty/theme.conf` |
| Kitty | `~/.config/kitty/theme.conf` |
| Ghostty | `~/.config/ghostty/theme` |
| tmux | `~/.tmux.theme.conf` (reloaded live if running) |
| Zellij | `theme` line in `~/.config/zellij/config.kdl` |
| Lazygit | `~/.config/lazygit/theme.yml` (or macOS equivalent) |
| K9s | `~/Library/Application Support/k9s/skins/dotfiles.yaml` on macOS, `~/.config/k9s/skins/dotfiles.yaml` on Linux |
| Neovim | `~/.config/nvim/lua/config/theme.lua` (colorscheme + background) |
| zsh-syntax-highlighting | `~/.config/shell/catppuccin-syntax.zsh` |
| fzf | `~/.config/shell/catppuccin-fzf.zsh` |

### Adding a custom theme

Copy an existing theme file and edit the colour variables:

```bash
cp presets/allc/themes/catppuccin-mocha.sh presets/allc/themes/my-theme.sh
# edit presets/allc/themes/my-theme.sh
theme apply my-theme
```

Required variables: `THEME_NAME`, `NVIM_COLORSCHEME`, `NVIM_BACKGROUND`, `BASE`, `TEXT`, `SUBTLE`, `SURFACE0`–`SURFACE2`, `SUBTEXT0`–`SUBTEXT1`, `OVERLAY1`, `ROSEWATER`, `LAVENDER`, `BLUE`, `PINK`, `GREEN`, `YELLOW`, `CYAN`, `RED`, `WHITE`.

---

## Multiplexer

The environment supports both **tmux** and **Zellij**. Your per-user preferences are stored in `~/.config/pde/prefs`:

```
MULTIPLEXER=zellij   # or tmux
TERMINAL=kitty       # or ghostty / alacritty
AI_PROFILE=codex+claude   # or codex / claude / ollama / custom / none
AI_COMMAND_1=codex
AI_COMMAND_2=claude
ENABLE_PANTS=1
```

`setup` covers the common presets. If you want something more specific, edit `AI_COMMAND_1` and `AI_COMMAND_2` directly or use a local tmux/Zellij layout override.

Switch at any time:

```bash
setup          # re-run the wizard
setup --reset  # remove per-user prefs and local layout overrides
# or edit ~/.config/pde/prefs directly
```

The main `pde` launcher and registry-driven project sessions read this preference at runtime and launch the correct multiplexer automatically.

### tmux

Config: `tmux/.tmux.conf` + `tmux/theme.conf`

Key bindings use the `Ctrl-a` prefix. The theme file is included from `.tmux.conf` so it is updated independently of the main config.

| Shortcut | Action |
|----------|--------|
| `Ctrl-a g` | Show existing worktrees for current folder |
| `Ctrl-a G` | Show all branches for current folder |
| `Ctrl-a n` | Create new branch worktree from default base |
| `Ctrl-a Tab` | Open session switcher |
| `Ctrl-a h` | Open floating full PDE shortcuts help |
| `Ctrl-a M` | Open floating process analysis popup |
| `Ctrl-a P` | Create system snapshot and copy it to clipboard |

### Zellij

Config: `zellij/config.kdl`  
Layouts: `zellij/layouts/*.kdl`

| Shortcut | Action |
|----------|--------|
| `Ctrl-a` | Enter Tmux mode (prefix for all commands below) |
| `Ctrl-a \|` | Split pane vertically |
| `Ctrl-a -` | Split pane horizontally |
| `Ctrl-a c` | New tab |
| `Ctrl-a x` | Close current tab |
| `Ctrl-a q` | Close current pane |
| `Ctrl-a g` | Show existing worktrees for current folder |
| `Ctrl-a G` | Show all branches for current folder |
| `Ctrl-a n` | Create new branch worktree from default base |
| `Ctrl-a Tab` | Open the floating session manager |
| `Ctrl-a d` | Detach session |
| `Ctrl-a X` | Quit the whole Zellij session |
| `Ctrl-a Q` | Quit the whole Zellij session |
| `Ctrl-a a/w/D` | Resize pane (left/up/right) |
| `Ctrl-a r`, then `s` | Resize pane down |
| `Ctrl-a p / t / r / m / [` | Enter pane / tab / resize / move / scroll mode |
| `Ctrl-a s` | Enter session mode; `w` opens the session manager |
| `Ctrl-a h` | Open floating full PDE shortcuts help |
| `Ctrl-a z / f / n` | Fullscreen / toggle pane frames / floating panes |
| `Ctrl-a M` | Open floating process analysis pane |
| `Ctrl-a , / .` | Rename tab / rename pane |
| `Ctrl-a ?` | Open the floating session manager |
| `Alt-1` … `Alt-7` | Jump to tab by number |
| `Alt-Left / Alt-Right` | Previous / next tab |
| `Alt-W/A/S/D` | Navigate panes |

Zellij panes in these layouts are configured in a tmux-like style:

- `editor`, `ai`, `git`, `docker`, and `monitor` panes return to a login shell after the foreground command exits
- when `nvim`, `codex`, `claude`, `lazygit`, `btop`, etc. exit, the pane falls back to a login shell instead of staying as a dead command pane
- close a pane you no longer want with `Ctrl-a q`
- for machine-local overrides, `pde` prefers `~/.config/zellij/layouts/pde.local.kdl` if it exists
- `setup` writes `~/.config/zellij/layouts/pde.local.kdl` from the selected AI profile in `~/.config/pde/prefs`
- `Ctrl-a` now behaves more like a top-level command palette: the status bar shows tmux-mode options in a taller two-line footer. `Ctrl-a Tab` or `Ctrl-a ?` opens the floating session manager directly. `Ctrl-a s` enters Session mode, where `w` opens the manager.

To switch back to native Zellij command panes:

- edit [zellij/layouts/pde.kdl](zellij/layouts/pde.kdl)
- replace `pane command="zsh" { args "-lc" "...; exec \"$SHELL\" -l"` with direct command panes such as `pane command="claude"` or `pane command="nvim" { args "." }`

---

## Project registry — projects

`projects` is the registry-driven project manager for this setup. It stores per-user project metadata outside git and opens a developer-oriented workspace with editor, git, optional AI, and branch/worktree support.

Project metadata is stored in:

- `~/.config/pde/projects.json`

When creating a new project, the suggested path defaults to `$HOME/projects/<slug>`. Override the base directory by exporting `PDE_PROJECTS_DIR` in your environment, e.g. `export PDE_PROJECTS_DIR="$HOME/Documents/code"`.

In the PDE TUI, use `j/k`, `gg/G`, `Ctrl+d/u` (half page), and `Ctrl+f/b`
(full page) to navigate. `Tab`/`Shift+Tab`, `h/l`, `1-4` or `Ctrl+h/j/k/l`
changes panel focus; `Alt` stays with tmux and Zellij. `/` searches the focused
list with smartcase and `n/N` repeat it. `a` adds, `e` edits, `d` deletes after a
confirmation, and Enter or `o` opens a project or attaches a session. `q` quits,
`Esc` never does, and `Ctrl+c` cancels what is open or pending.
Form fields accept text directly. `?` opens contextual help, which scrolls with
`j/k` when it does not fit.

Branch and layout-preset pickers also support `/`: type a query, press Enter to
find a match, and use `n/N` for the next/previous match with wraparound. Search
uses smartcase. Esc cancels search input first; a second Esc closes the picker.
After finding a match, Enter selects the branch or applies the preset.

Project selection redraws immediately. Workspace and session details load on a
background worker, which skips queued projects when navigating quickly. Recent
details are cached for five seconds; older entries stay visible while refreshing.
Press `r` to discard cached details and reload sessions and worktrees. Returning
from an external command or saving a project also invalidates the cache.

`v` shows details: `1–5` or `h/l` selects a card, `j/k` scrolls, `gg/G` jumps
to the top/bottom, and `v`, `q` or Esc closes it.

Main commands:

```bash
projects                                   # picker + open selected project
projects list                              # includes active tmux/zellij sessions per project
projects open my-project
projects open my-project -b feature/branch
projects register my-project ~/git/my-project
projects register my-project ~/git/my-project --rtui --pantsui
projects delete my-project
projects info my-project
```

Registry entries can include optional capabilities and custom commands. Use `projects run <name> <capability>` when you want a named command attached to a project.

The `rtui` capability adds a dedicated `rtui` window to the session that launches `rtui .` in the project directory. For backward compatibility, the older `requests` capability also opens the same `rtui` window, and a `requests` custom command is still honored as an override. Override the command per project with an `rtui`, `requests`, or `pantsui` entry in the project's custom commands.

Examples:

```bash
projects register my-project ~/git/my-project --rtui --pantsui
projects register my-project ~/git/my-project \
  --capability rtui \
  --capability pantsui \
  --command rtui='rtui .' \
  --command pantsui='pantsui'

pde create my-project ~/git/my-project --rtui --pantsui
```

If you want a standalone alias in `~/bin`, `projects register` can create a wrapper launcher that delegates back to the registry entry. Existing hand-crafted launchers can still coexist with the registry.

To remove a project from the registry, use `projects delete <name>`. This keeps the project files on disk and, by default, also removes a generated wrapper launcher. Use `--keep-launcher` if you want to keep that alias.

`pde create` is a convenience wrapper around registry creation. It registers the project and creates the target directory if needed, but it no longer scaffolds starter files into that directory.

---

## Neovim

Plugin manager: [lazy.nvim](https://github.com/folke/lazy.nvim)  
Config entry: `nvim/lua/config/`  
Plugin specs: `nvim/lua/plugins/`

### Key plugins

| Plugin | Purpose |
|--------|---------|
| telescope.nvim | Fuzzy finder for files, grep, buffers, diagnostics |
| nvim-tree | File explorer sidebar |
| lualine.nvim | Statusline with powerline separators |
| bufferline.nvim | Buffer tabs at the top |
| gitsigns.nvim | Inline git blame, hunk navigation and staging |
| conform.nvim | Formatting |
| nvim-lspconfig | LSP client |
| catppuccin/nvim | Colour scheme |
| trouble.nvim | Diagnostics panel |
| which-key.nvim | Keybinding hints |

### Keymaps

Open the in-editor cheatsheet at any time:

```
<Space>h    Open cheatsheet popup
```

#### Find

| Key | Action |
|-----|--------|
| `SPC f f` | Find files |
| `SPC f g` | Grep across project |
| `SPC f p` | Grep with search text and path/glob in one popup |
| `SPC f r` | Recent files |
| `SPC f s` | Search word under cursor |
| `SPC f c` | Search in current buffer |
| `SPC f b` | List open buffers |
| `SPC f h` | Help tags |
| `SPC f d` | Diagnostics |

`SPC f p` opens a small popup with two fields:

```text
Search: <what to find>
Path:   <directory, file, or glob>
```

Examples for the `Path` field:

```text
nvim/lua/plugins       # exact directory
nvim/lua/plugins/*.lua # glob
**/*test*.py           # glob anywhere in the repo
```

#### Buffers

| Key | Action |
|-----|--------|
| `] b` / `[ b` | Next / prev buffer |
| `SPC b d` | Close buffer |
| `SPC b q` | Close all buffers |
| `SPC b Q` | Force close all buffers |
| `SPC b >` / `SPC b <` | Move buffer right / left |
| `SPC b p` | Pin / unpin buffer |

#### File tree

| Key | Action |
|-----|--------|
| `SPC e` | Toggle file tree |
| `SPC o` | Focus file tree |
| `Tab` | Toggle focus between tree and previous window |
| `I` | Toggle showing gitignored files |

#### Git (gitsigns)

| Key | Action |
|-----|--------|
| `] c` / `[ c` | Next / prev hunk |
| `SPC g h s` | Stage hunk |
| `SPC g h r` | Reset hunk |
| `SPC g h p` | Preview hunk |
| `SPC g h b` | Blame popup for line |
| `SPC g h B` | Toggle inline blame |

#### LSP

| Key | Action |
|-----|--------|
| `g d` | Go to definition |
| `g r` | Go to references |
| `K` | Hover documentation |
| `SPC c a` | Code action |
| `SPC c f` | Format file |

#### Diagnostics

| Key | Action |
|-----|--------|
| `SPC x x` | Toggle diagnostics panel |
| `] d` / `[ d` | Next / prev diagnostic |

#### File tree

| Key | Action |
|-----|--------|
| `SPC e` | Toggle explorer |
| `SPC o` | Focus explorer |
| `a` / `d` / `r` | Add / delete / rename |
| `c` / `x` / `p` | Copy / cut / paste |

#### Splits & windows

| Key | Action |
|-----|--------|
| `SPC s v` | Vertical split |
| `SPC s h` | Horizontal split |
| `Ctrl-h/j/k/l` | Navigate between windows |

---

## Shell

ZSH config is split into focused files under `zsh/shell/`:

| File | Contents |
|------|----------|
| `env.zsh` | PATH, pyenv (lazy), history settings, plugin sourcing |
| `aliases.zsh` | Shell aliases |
| `functions.zsh` | Shell functions |
| `vi-mode.zsh` | Vi keybindings for the command line |
| `theme.zsh` | Theme-related shell helpers |
| `local.zsh` | Machine-local overrides — gitignored, sourced last, optional |

**Machine-local overrides:** anything work-, company-, or machine-specific (aliases, env vars, paths that only make sense on one machine) belongs in `zsh/shell/local.zsh`. It is gitignored so the tracked preset stays generic, and `.zshrc` sources it **last** so it can override anything above it. The file is optional — if it does not exist, nothing happens.

**Vi mode** is enabled for the command line (`bindkey -v`). `Esc` switches to command mode, `i`/`a` return to insert, and the cursor changes shape with the mode. Common keys (`Ctrl-A`/`Ctrl-E`/`Ctrl-R`/`Ctrl-W`, Backspace) still work in insert mode, and `v` in command mode opens the current line in Neovim. Vi keys are also active in tmux copy mode (`v` select, `y` yank), plus Neovim, Lazygit, k9s, btop, and Zellij.

**Pyenv** is lazy-initialised — the full `pyenv init` only runs the first time you invoke `pyenv` or `python`, keeping shell startup fast.

**fzf**, **zsh-autosuggestions**, and **zsh-syntax-highlighting** are loaded from Homebrew if installed.

`aliases.zsh` also prefers `eza` for `ls`-style listings when it is installed; otherwise it falls back to a colour-enabled native `ls`. Useful defaults: `ll` for detailed view, `la` to show dotfiles, `lt` for a quick tree/recent listing.

Extra shell shortcut:

| Shortcut | Action |
|----------|--------|
| `Alt-h` | Open `fzf` over shell history, pick a command, run it |

---

## Terminals

### Kitty (`kitty/`)

`kitty.conf` includes `theme.conf` which is written by `bin/theme`. The catppuccin theme is loaded from the official upstream source when you run `theme update`.

### Ghostty (`ghostty/`)

`config` uses `config-file = theme` — the `theme` file is written by `bin/theme`.

### Alacritty (`alacritty/`)

`alacritty.toml` imports `theme.conf`. The catppuccin TOML is fetched from the official upstream source.

---

## Application Reference

| App | Repo config | Live path | Official docs | Applying changes |
|-----|-------------|-----------|---------------|------------------|
| Neovim | `nvim/` | `~/.config/nvim/` | https://neovim.io/doc/ | Restart Neovim for config changes; run `nvim --headless "+Lazy! sync" +qa` after plugin spec changes |
| tmux | `tmux/.tmux.conf`, `tmux/theme.conf` | `~/.tmux.conf`, `~/.tmux.theme.conf` | https://github.com/tmux/tmux/wiki | `tmux source-file ~/.tmux.conf` |
| Zellij | `zellij/config.kdl`, `zellij/layouts/*.kdl` | `~/.config/zellij/` | https://zellij.dev/documentation/ | Detach/reattach or start a new session after config/layout edits; theme changes are not applied live to existing sessions |
| Ghostty | `ghostty/config`, `ghostty/theme` | `~/.config/ghostty/` | https://ghostty.org/docs/config | Some settings reload, some do not; restart Ghostty for full safety |
| Kitty | `kitty/kitty.conf`, `kitty/theme.conf` | `~/.config/kitty/` | https://sw.kovidgoyal.net/kitty/conf/ | Restart Kitty for guaranteed reload |
| Alacritty | `alacritty/alacritty.toml`, `alacritty/theme.toml` | `~/.config/alacritty/` | https://alacritty.org/config-alacritty.html | `live_config_reload = true`, so many changes apply automatically |
| Lazygit | `lazygit/config.yml`, `lazygit/config.shared.yml` | `~/.config/lazygit/` or macOS app support path | https://github.com/jesseduffield/lazygit/blob/master/docs/Config.md | Restart Lazygit |
| K9s | `k9s/config.yaml`, `k9s/skins/dotfiles.yaml` | `~/.config/k9s/` or macOS app support path | https://k9scli.io/ | Restart K9s if the skin is already loaded |
| btop | `btop/btop.conf` | `~/.config/btop/btop.conf` | https://github.com/aristocratos/btop#configurability | Restart btop |
| zsh | `zsh/.zshrc`, `zsh/shell/*.zsh` | `~/.zshrc`, `~/.config/shell/` | https://zsh.sourceforge.io/Doc/ | `source ~/.zshrc` or `exec zsh -l` |
| Preferences | per-user choices managed by setup | `~/.config/pde/prefs` | n/a | Re-run `setup` or edit the file directly |

Notes:

- `theme apply <name>` rewrites the theme-managed files for Ghostty, Kitty, Alacritty, tmux, Zellij, Lazygit, K9s, Neovim, fzf, and zsh syntax highlighting
- custom project layouts write Zellij layout files under `~/.config/zellij/layouts/`
- some terminal settings are platform-specific; when in doubt, prefer the official docs page linked above for the exact option semantics
- optional AI tool installation is handled by [install-optionals](bin/install-optionals) based on the current AI profile

---

## Tooling Reference

| Tool | Where it shows up here | Official docs | Notes |
|------|-------------------------|---------------|-------|
| fzf | shell history picker, theme picker, setup wizard | https://junegunn.github.io/fzf/ | Shell integration is loaded from `~/.fzf.zsh`; search syntax is documented at https://junegunn.github.io/fzf/search-syntax/ |
| ripgrep (`rg`) | code search, Telescope grep backend, shell usage | https://github.com/BurntSushi/ripgrep and https://github.com/BurntSushi/ripgrep/blob/master/GUIDE.md | By default it respects `.gitignore`; use `-uu` / `-uuu` to relax filtering |
| Codex | AI panes in tmux/Zellij | https://platform.openai.com/docs/codex | Local shell/tooling docs: https://platform.openai.com/docs/guides/code-generation |
| Claude Code | AI panes in tmux/Zellij | https://docs.anthropic.com/en/docs/claude-code/overview | Installed via `npm install -g @anthropic-ai/claude-code` in this setup |
| Pants | helper code in `nvim/lua/config/pants*.lua` | https://www.pantsbuild.org/ | Project-specific, but this repo has integrations and shortcuts for it |
| btop | monitor pane | https://github.com/aristocratos/btop#configurability | Most settings can also be changed from the in-app menu |
| w3m | terminal web browsing from allc and container shells | https://w3m.sourceforge.net/ | Use `w3m https://example.com` for quick text-mode page checks |
| Mutt | terminal email client in allc and the complete container image | http://www.mutt.org/ | Configure accounts locally; do not commit mail credentials |

---

## Scripts reference

| Script | Purpose | Migration priority |
|---|---|---|
| `bin/pde` | Thin wrapper to `bin/core/pde/pde`; main user entrypoint. | Keep wrapper |
| `bin/core/pde/pde` | Main PDE shell entrypoint; starts Rust TUI and delegates CLI commands. | High |
| `bin/projects` | Thin wrapper to `bin/core/pde/projects`. | Keep wrapper |
| `bin/core/pde/projects` | Core project registry, list/register/delete/open/inspect, tmux/zellij launch. | Highest |
| `bin/pde-worktree` | Thin wrapper to `bin/core/pde/pde-worktree`. | Keep wrapper |
| `bin/core/pde/pde-worktree` | Worktree picker/manager for code projects. | High |
| `bin/pde-prefs` | Loads and migrates PDE preference files. | Medium |
| `bin/setup` | Interactive setup for preferences, AI tools, theme, multiplexer. | Medium |
| `bin/install-optionals` | Installs optional tooling selected in setup. | Low/medium |
| `bin/pde-update` | Update/install helper for the PDE repo. | Low |
| `bin/pde-version` | Prints git tag/commit version. | Low |
| `bin/theme` | Theme picker/applicator/updater. | Medium |
| `bin/network-ports` | Live/listen-port process overview. | Low |
| `bin/process-analyze` | Local process/RAM/CPU and ports analysis report. | Low |
| `bin/ai-system-snapshot` | System/process/network/Docker snapshot for AI debugging. | Low |
| `bin/pde-shortcuts-help` | Text help for tmux/zellij/PDE shortcuts. | Low |
| `bin/run-and-return-to-shell` | Runs a command and returns to login shell. | Low |
| `bin/tmux-open-in-nvim` | Opens a selected tmux path in an existing Neovim pane. | Low |

Legacy `pde-create`, `pde-dashboard`, and `pde-project-browser` were removed; project creation now lives in the Rust TUI and registry CLI.

All scripts live in `bin/` and are symlinked to `~/bin/` by `install.sh`.

### `pde`

Main entry-point for this dotfiles repo. With no arguments it opens the Rust TUI.

```
pde                                Open the Rust TUI
pde create                         Open the TUI create flow
pde create <name> <path>          Register a project via the registry CLI
pde open [project]                 Open a registered project
pde list                           List registered projects
pde info [project]                 Show project info
pde theme [theme-command]          Run `theme` through the main entry-point
pde install                        Run the setup wizard
pde update                         Update repo + re-run install
pde update --check                 Show branch/upstream update status
pde --version                      Show PDE version
pde -h                             Help
```

### `setup`

Interactive wizard run by `setup` or `pde install`. Steps through:

1. Package installation (`install.sh`)
2. Multiplexer choice (tmux / zellij) — saved to `~/.config/pde/prefs`
3. Terminal choice (kitty / ghostty / alacritty) — saved to `~/.config/pde/prefs`
4. AI choice (`codex+claude`, `codex`, `claude`, `ollama`, `custom`, `none`) — saved to `~/.config/pde/prefs`
5. Extra feature choice (currently `pants`) — saved to `~/.config/pde/prefs`
6. Theme picker (`bin/theme`)
7. Optional AI tool installation (`bin/install-optionals`)

Reset mode:

- `setup --reset`
- `pde install --reset`
- removes `~/.config/pde/prefs`, the legacy `~/.config/config/prefs` and `~/.config/shell/prefs`, `~/.config/zellij/layouts/pde.local.kdl`, and `~/.config/tmux/pde.local.sh`
- leaves project-specific local overrides such as `~/.config/zellij/layouts/<name>.local.kdl` untouched

### `theme`

```
theme                    Interactive picker (fzf)
theme list               List all available themes
theme current            Print active theme name
theme apply <name>       Apply a theme by name
theme update             Download latest catppuccin configs from GitHub
```

### `pde-update`

Update helper for this PDE repo. Supports:

- `pde update` — fetch + fast-forward pull + re-run `install.sh`
- `pde update --check` — show branch/upstream status without changing anything
- `pde update --install-only` — skip git pull and only re-run `install.sh`

From the PDE TUI workspace, press `u` to suspend the interface and run the same
`pde update` flow. The installer fetches and rebuilds the current `rtui` `main`
and `pantsui` `main` branches even when neither binary was previously installed.

### `projects`

Registry-driven project picker and launcher. Supports:

- interactive project picker
- optional launcher wrapper generation
- project deletion via `projects delete <name>`
- optional capability commands via `projects run <name> <capability>`
- git worktree flows via `projects open <name> -b <branch>`
- active session listing in `projects list` and `projects info`
- Rust TUI project picker/create flow via `pde`

### `pde-prefs`

Shared shell helper used by the launcher scripts and setup wizard to read and write per-user preferences from `~/.config/pde/prefs`.

### `install-optionals`

Installs optional AI tools based on the current AI profile in `~/.config/pde/prefs`. Supported automatic installs currently cover:

- `codex` via `@openai/codex`
- `claude` via `@anthropic-ai/claude-code`
- `ollama` via Homebrew formula `ollama`

The Ollama preset stores `AI_COMMAND_1="ollama run <model>"` (default model: `llama3.2`). Make sure the Ollama service/app is running and the model is pulled/available. Custom AI commands are not auto-installed; point them at an already installed binary or install that tool separately.


### `tmux-open-in-nvim`

Opens the file path under the tmux cursor in the nearest nvim instance in the current session.

### `ai-system-snapshot`

Generates a markdown snapshot of the current system state (packages, configs, tool versions) suitable for pasting into an AI context window.

### `process-analyze`

Builds a local heuristic report from `ps` and `lsof`, then highlights:

- top CPU processes
- top RAM processes
- category summaries
- likely optimization candidates
- listening ports

You can run it directly with:

```bash
pde process-analyze
```

### `pde-shortcuts-help`

Prints the full PDE shortcuts cheatsheet for tmux or Zellij:

```bash
pde shortcuts-help all
pde shortcuts-help tmux
pde shortcuts-help zellij
```

### Editing project registrations

Press `e` in the Projects or Workspaces panel to edit the selected project's
name, directory, base branch, multiplexer and capabilities. Confirm saving with
`y`, or return to editing with `n`. The project slug, launcher, commands and
existing layout are preserved; active sessions keep their current configuration.
The directory must already exist. CLI example:

```bash
projects edit my-project --name "My project" --multiplexer zellij
```

Worktree creation from the Workspaces panel (`a`) stays inside the TUI: select
an existing source branch, enter a new branch name, then confirm with `y`/`n`.
The branch picker (`b`) also uses a native popup. Both support arrow keys and
`j`/`k`; `Esc` cancels or returns to the previous step. Invalid or already used
branch names are reported inside the popup. Git refs are read locally, without
fetching remotes. The terminal switches only when opening the resulting session.
After a successful return from the session, the popup closes and the workspace
list refreshes. A failed command keeps the popup and its input available to retry.
