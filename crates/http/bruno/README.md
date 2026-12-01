# rtui

A terminal client for [Bruno](https://www.usebruno.com/) collections. Browse your
`.bru` collections, switch environments, send HTTP/GraphQL requests, and inspect
responses — all from the terminal.

## Features

- **Bruno-native** — discovers collections by walking for `bruno.json`, and reads
  requests, environments, collection-level auth/headers/vars straight from your `.bru`
  files. No import step.
- **Environments & variables** — switch environments on the fly; `{{var}}` placeholders
  are expanded from collection vars, the selected environment, and session overrides.
- **Secret mapping** — map variables per environment to 1Password or env files from
  `~/.config/rtui/config.yaml`, without changing the collection; values are resolved
  only in an isolated helper process at send time.
- **Secrets** — Bruno-compatible `.env` support: values in a collection's `.env` file
  are referenced as `{{process.env.NAME}}` and are treated as secrets (masked, never
  written to disk). Any variable still missing at send time is prompted for. Press `S`
  to open the collection secret editor and update `.env` values from the TUI.
- **Requests** — bearer auth, custom headers, path/query params, and `json` / `text` /
  `xml` / `graphql` bodies.
- **Bruno CLI execution** — saved `.bru` requests can be executed by the official
  `bru` runtime, including Bruno variable precedence, scripts, assertions, cookies,
  authentication, proxy, certificates, and JSON reporter output. Auto mode falls back
  to the built-in runner for unsaved edits, prompt variables, and OpenAPI previews.
- **Variable inspector** — shows every referenced variable, its resolved value and
  source (`session`, `environment`, `collection`, `.env`, prompt, or unresolved);
  secret values stay masked.
- **External secrets** — Bruno v4 secret-manager credentials can be supplied with
  `--secrets-env-file` for Vault, AWS Secrets Manager, Azure Key Vault, or GCP Secret
  Manager.
- **curl export** — turn the prepared request into a `curl` command and copy it.
- **Worktree-aware discovery** — linked git worktrees are skipped, and collection paths
  are shown relative to the scan root so same-named collections stay distinguishable.

## Installation

Part of the [PDE](../../../README.md) monorepo. From the PDE checkout:

```bash
./install.sh bruno          # builds and links `rtui` into ~/bin
cargo run -p bruno --release  # or run it straight from the workspace
```

### Bruno CLI runtime (recommended)

Install the official CLI to get full Bruno execution semantics:

```bash
npm install -g @usebruno/cli
bru --version
```

`rtui` uses `--runner auto` by default. If `bru` is available, saved `.bru` requests
run through Bruno CLI; otherwise the application remains usable with its native HTTP
runner. Require one backend explicitly with `--runner bruno` or `--runner native`.

## Usage

Run it against a directory that contains Bruno collections:

```bash
rtui [ROOT]
```

`ROOT` is the directory scanned for collections (any folder containing `bruno.json`).
It defaults to the current directory, so inside a project you can simply run:

```bash
rtui .
```

Useful execution options:

```bash
# Require Bruno and use its safe JavaScript sandbox (default).
rtui . --runner bruno --bru-sandbox safe

# Use a non-standard CLI executable.
rtui . --bru-path ./node_modules/.bin/bru

# Workspace variables and Bruno v4 external secret managers.
rtui . \
  --global-env Production \
  --workspace-path ../workspace \
  --secrets-env-file ~/.config/bruno/production-secrets.env

# Trusted collections that require filesystem or external npm package access.
rtui . --bru-sandbox developer
```

Developer sandbox mode executes collection code with broader access. Only enable it
for collections you trust.

### CLI

Without a command `rtui` opens the TUI. Commands work on the same collections, with
the same runner flags, and print text by default or JSON with `--json` (JSON lines
for `send`). Requests are addressed by their path inside the collection (or by name
for OpenAPI requests); `rtui requests <collection>` lists them.

```bash
rtui collections                              # collections under the current directory
rtui ../api collections                       # ... under another ROOT
rtui requests shop
rtui show shop users/get.bru                  # sensitive headers masked
rtui environments shop                        # secret values masked
rtui secrets shop -e Production               # names, references, status; never values
rtui variables shop users/get.bru -e Local
rtui curl shop users/get.bru -e Local --var id=7
rtui send shop users/get.bru -e Local --var id=7         # prints progress and the response
rtui send shop users/get.bru -e Production --yes --json  # --yes confirms `danger` environments
```

`--var NAME=VALUE` gives a session value, like answering the TUI's missing-variable
prompt. `send` masks sensitive response headers and known secret values; mapped
secrets are resolved by the isolated helper exactly as in the TUI. Response mappings
are not applied by the CLI or the API. A ROOT directory whose name equals a command
(`collections`, `send`, …) must be given as `./collections`.

### HTTP API

```bash
rtui serve                      # http://127.0.0.1:7879
rtui serve --addr 127.0.0.1:9000
```

Every request needs the PDE API token from `~/.local/state/pde/api-token` (`Authorization: Bearer …` or `?token=…`).
It binds to `127.0.0.1` by default; keep it there.
It rejects foreign `Host` headers, and every `POST` must send
`Content-Type: application/json`.

| Method | Path | Returns |
|---|---|---|
| GET | `/collections` | collections |
| GET | `/collections/{collection}/requests` | request list |
| GET | `/collections/{collection}/request?request=ID` | one request, sensitive headers masked |
| GET | `/collections/{collection}/environments` | environments, secret values masked |
| GET | `/collections/{collection}/secrets?env=E` | secret names, references and status |
| GET | `/collections/{collection}/variables?request=ID&env=E` | request variables, secrets masked |
| GET | `/collections/{collection}/curl?request=ID&env=E` | curl command, secrets masked |
| POST | `/collections/{collection}/send` | SSE stream |

`send` takes `{"request": ID, "env": E, "vars": {...}, "confirm": bool}` (`confirm`
is required for `danger` environments) and streams `started`, then `response` and
`done`, or `error`. Plan errors (unknown request, missing variables) are a `400` with
`{"error": "..."}`. No endpoint returns secret values.

```bash
curl -N -X POST http://127.0.0.1:7879/collections/shop/send \
  -H 'Content-Type: application/json' \
  -d '{"request": "users/get.bru", "env": "Local", "vars": {"id": "7"}}'
```

### Keybindings

| Key | Action |
|---|---|
| `tab` / `shift-tab`, `1`-`4` | Next / previous pane, jump to a pane |
| `h` / `l`, `←` / `→` | Pane beside this one; in Collections, back / open |
| `ctrl-h/j/k/l` | Pane in that direction |
| `j` / `k`, `↑` / `↓` | Move or scroll inside the focused pane |
| `gg` / `G`, `home` / `end` | First / last |
| `ctrl-u/d`, `ctrl-b/f`, `pgup` / `pgdn` | Half page, full page |
| `/`, `n` / `N`, `space f` | Search with smartcase in Collections and Response, next / previous match; in Response matches are highlighted, the status line shows `[3/12]`, and `n`/`N` continue from what is on screen |
| `esc` | Clear the search highlight (response pane) |
| `enter` | Open collection / load request / activate environment |
| `r` | Reload the secret mapping from the config (Environments pane, secrets popup) |
| `esc` / `backspace` | Back to the collection list |
| `i` or `e` | Edit the focused request field |
| `m` / `M` | Request / collection response mappings (`ctrl-t/p/y` in the form) |
| `S` | Secrets of the active environment (`.env` editor, or the mapping read-only) |
| `e` | Secret mapping editor for the selected environment (Environments pane) |
| `esc` | Stop editing / close popup |
| `s` | Send the request |
| `c` | Open the `curl` popup (`y` copies) |
| `H` | Toggle response headers (response pane) |
| `y` / `Y` | Pick and copy a JSON value / copy the whole body or error (response pane) |
| `U` | Pick a JSON value and save it as a secret; `enter` saves, `esc` saves nothing |
| `?` | Help for the focused pane |
| `ctrl-c` | Cancel what is open or pending; it does not quit |
| `q` | Close the popup, otherwise quit (asks during a request) |

Set `TUI_FOOTER_PLAIN=1` for fonts without Powerline glyphs.

## Architecture

A Cargo workspace with one binary:

- `crates/http/bruno/core` — collections, environments, variables, secret mapping, curl
  and sending (Bruno CLI, native, isolated helper). No UI code.
- `crates/http/bruno/api` — `rtui_api::router(workspace)`: JSON + SSE over the core.
- `app` — the `rtui` binary: `src/ui/tui` (TUI: key -> effect -> state
  transition, features as vertical slices) and `src/ui/cli` (clap commands, `serve`).

See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the project shape and slice rules.

## Secrets with `.env`

Keep secrets out of your `.bru` files using a collection-root `.env` (Bruno-compatible).
Add it to `.gitignore`:

```dotenv
# <collection>/.env
API_KEY=s3cr3t
TOKEN="multi\nline value"
```

Reference the values in any request, header, or body:

```
Authorization: Bearer {{process.env.API_KEY}}
```

These values are loaded from the `.env` next to the collection's `bruno.json`, treated
as secrets, and never copied into request or environment files. If a referenced value
is absent at send time, you'll be prompted for it (the entry stays masked).

The secrets editor writes `.env` with mode `0600` on Unix and warns when the effective
Git ignore rules do not exclude it. Curl export and response headers mask
known credentials by default. Secret values are never placed in Bruno CLI argv; rtui
uses the child process environment or a mode-`0600` temporary Bruno environment that
is deleted immediately after the run.

Bruno desktop-managed `vars:secret` values are deliberately not stored in collection
files and therefore are not directly available to the standalone CLI. Values entered
for such variables in rtui remain session-only. For durable CLI workflows prefer a
gitignored collection `.env` or a Bruno v4 external secret manager.

## Secret mapping (1Password, env files)

Map a collection's variables to secrets without touching the collection. Everything
lives in `~/.config/rtui/config.yaml` (or `$XDG_CONFIG_HOME/rtui/config.yaml`):

```yaml
sources:                                    # named places secrets come from
  op-prod:   {onepassword: {vault: Prod}}
  op-shared: {onepassword: {vault: Shared, account: my.1password.com}}
  local:     {env_file: secrets/my-api-local.env}   # relative to this config dir
  common:    {env_file: ~/secrets/common.env}

collections:
  ~/work/api_requests_collections/MyApi:
    environments:
      Production:                           # the environment's .bru file name
        danger: true                        # red status line, [y]es / [n]o before sends
        include: [common]                   # every key of the file, by name
        vars:                               # per variable; wins over include
          apiSecret:   op://Prod/My API/secret
          adminSecret: op://Prod/My API admin/credential
          clientId:    env://local/CLIENT_ID
          tenant:      {value: example}     # plain, not secret
      Local:
        include: [local]
```

You rarely edit this by hand: press `e` in the Environments pane (or `Space e x`) to
open the **mapping editor** for the selected environment:

| Key | Action |
|---|---|
| `j` / `k`, `gg` / `G` | Move through the variables (unmapped ones first) |
| `Enter` | Map the variable: pick a source, then a key (env file, type to filter), an `op://` reference (prefilled with the vault) or a plain value |
| `d` | Remove the variable's mapping (falls back to `include` or the `.bru` value) |
| `u` | Undo the last change |
| `/` | Filter variables by name; `Esc` clears |
| `Tab` | Show all / only unmapped variables |
| `[` / `]` | Previous / next environment |
| `q` / `Esc` | Close (or go back one step in a picker) |

The list holds every variable the collection's requests use plus those the environment
defines; `runtime` marks names set by response mappings. Each change is written to
`config.yaml` immediately (the previous file is kept as `config.yaml.bak`, and an edit
that would make the config invalid is refused). Comments in a hand-written config are
not preserved. The source picker can also add an env file source or a 1Password vault.

Precedence: session value > `vars` > `include` > the environment's `.bru` value.
Request and environment files stay unchanged; `{{apiSecret}}` simply resolves
from the mapping.

**rtui itself never holds mapped secret values.** The TUI keeps references only and
leaves `{{placeholders}}` in place. When a request needs mapped values, rtui runs a
short-lived helper (`rtui __run`), wrapped in `op run` for 1Password references, that
resolves the values, sends the request (natively or through Bruno CLI), masks those
values in the response and returns it. The first send asks 1Password for
authorization; `op` keeps it for a while. Requests that use no mapped names are sent
as before.

- `S` shows the active mapping read-only (references, never values); `Enter` sets a
  session value, `r` reloads the config after you edit it (also `r` in Environments).
- `c` copies curl with mapped secrets as `"${RTUI_name}"`; run it inside
  `rtui env <collection-dir> <environment>` (opens `$SHELL`, or `-- command…`), which
  exports every mapped value as `RTUI_<name>` for that command only.
- Capturing (`U`) or editing a mapped name keeps the value for the session; rtui never
  writes to the mapping, 1Password or the source files.
- 1Password needs the desktop app's CLI integration or an `op signin` session.

Limits: the helper process does see the values (something must put them into the
request); this keeps them out of the long-running TUI, its rendering, logs and crash
output, not away from other software running as your user. Values typed into prompts
are seen by the TUI. Very short values (under 4 characters) are not masked.

Without a mapping, Bruno's own collection `.env` keeps working as described above.

## Runner behavior and limitations

- Bruno CLI is used only for saved classic `.bru` requests located inside a collection.
- Editing URL, headers, or body switches that send to the native runner in auto mode;
  forcing `--runner bruno` reports the unsaved edit instead of ignoring it.
- Bruno prompt variables (`{{?Message}}`) need interactive input, which CLI collection
  runs do not support, so auto mode uses rtui's native masked prompt.
- Bruno runtime variables live for one CLI process. Run a folder/collection in Bruno
  when a workflow depends on full request chaining; rtui mirrors simple `bru.setVar`
  and `bru.setEnvVar` response mappings into its session between individual sends.
- Global variables and external-secret values are resolved inside Bruno CLI at send
  time; their raw values are intentionally not imported into rtui's variable inspector.

## Development

```bash
cargo build --workspace      # debug build
cargo test --workspace       # run the test suite
cargo run -- .   # run against the current directory
```

The request and response slices are intentionally split into smaller state/render modules
so feature behavior stays local and consistent with the `pde_tui` structure.

Releases are cut by pushing a version tag; a GitHub Actions workflow builds the binaries
for all targets, packages the `rtui` binary as `rtui-<target>.tar.gz`, and attaches the
artifacts to the GitHub Release:

```bash
# bump the version in crates/http/bruno/app/Cargo.toml first
git tag v0.1.2
git push origin v0.1.2
```
