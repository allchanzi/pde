#!/usr/bin/env bash
set -euo pipefail

CONFIG_DIR="$(cd "$(dirname "$0")" && pwd)"
PRESET="${PDE_PRESET:-default}"
BIN_DIR="${PDE_BIN_DIR:-$HOME/bin}"
export PATH="$BIN_DIR:$PATH"
BOOTSTRAP="${PDE_BOOTSTRAP:-1}"
INSTALL_COMPANIONS="${PDE_INSTALL_COMPANIONS:-1}"
PRESET_ARGS=()
INTEGRATIONS=()
# The binaries keep their old names until the single `pde` binary exists.
binary_of() {
  case "$1" in
    forge) echo gtui ;;
    agents) echo fleetui ;;
    pants) echo pantsui ;;
    bruno) echo rtui ;;
    sentry) echo sentui ;;
    notion) echo ntui ;;
    *) return 1 ;;
  esac
}

usage() {
  cat <<USAGE
Usage:
  ./install.sh [--preset default|allc] [--force-theme|--no-theme]
               [--no-bootstrap] [--no-companions] [INTEGRATION... | all]

Integrations: forge (gtui), agents (fleetui), pants (pantsui), bruno (rtui),
sentry (sentui), notion (ntui). Without any, bruno and pants are installed.

Theme flags are only used by --preset allc.

Installs the PDE app/wrappers and runs the selected preset.
On Linux, bootstrap installs missing system prerequisites and Rust automatically.
Default preset ensures tmux is installed when neither tmux nor zellij is present.

Environment:
  PDE_BOOTSTRAP=0            Do not install system prerequisites or Rust
  PDE_INSTALL_COMPANIONS=0   Do not install any integration
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --preset)
      PRESET="${2:-}"
      [[ -n "$PRESET" ]] || { usage; exit 1; }
      shift 2
      ;;
    --force-theme|--no-theme)
      PRESET_ARGS+=("$1")
      shift
      ;;
    --no-bootstrap)
      BOOTSTRAP=0
      shift
      ;;
    --no-companions)
      INSTALL_COMPANIONS=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    all)
      INTEGRATIONS=(forge agents pants bruno sentry notion)
      shift
      ;;
    *)
      if ! binary_of "$1" >/dev/null; then
        echo "❌ Unknown integration: $1" >&2
        usage >&2
        exit 1
      fi
      INTEGRATIONS+=("$1")
      shift
      ;;
  esac
done

case "$BOOTSTRAP" in
  0|1) ;;
  *)
    echo "❌ PDE_BOOTSTRAP must be 0 or 1" >&2
    exit 1
    ;;
esac

case "$INSTALL_COMPANIONS" in
  0|1) ;;
  *)
    echo "❌ PDE_INSTALL_COMPANIONS must be 0 or 1" >&2
    exit 1
    ;;
esac

if [[ "$PRESET" != "allc" && "${#PRESET_ARGS[@]}" -gt 0 ]]; then
  echo "❌ Theme flags are only supported with --preset allc" >&2
  usage >&2
  exit 1
fi

PRESET_INSTALL="$CONFIG_DIR/presets/$PRESET/install.sh"
if [[ ! -x "$PRESET_INSTALL" ]]; then
  echo "❌ Unknown or non-executable preset: $PRESET" >&2
  echo "Available presets:" >&2
  find "$CONFIG_DIR/presets" -maxdepth 1 -mindepth 1 -type d -exec basename {} \; | sort >&2
  exit 1
fi

run_as_root() {
  if [[ "$(id -u)" -eq 0 ]]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    sudo "$@"
  else
    echo "❌ Installing Linux prerequisites requires root or sudo." >&2
    echo "   Install the packages listed below manually, then re-run with --no-bootstrap." >&2
    return 1
  fi
}

linux_bootstrap_needed() {
  local command
  local required=(curl file git make python3 unzip zsh)

  if [[ "$PRESET" == "default" ]] \
    && ! command -v tmux >/dev/null 2>&1 \
    && ! command -v zellij >/dev/null 2>&1; then
    return 0
  fi

  for command in "${required[@]}"; do
    command -v "$command" >/dev/null 2>&1 || return 0
  done

  command -v cc >/dev/null 2>&1 || return 0
  return 1
}

version_at_least() {
  local have="$1" need="$2" index have_part need_part
  local -a have_parts need_parts
  IFS=. read -r -a have_parts <<< "$have"
  IFS=. read -r -a need_parts <<< "$need"
  for index in 0 1 2; do
    have_part="${have_parts[$index]:-0}"
    need_part="${need_parts[$index]:-0}"
    [[ "$have_part" =~ ^[0-9]+$ && "$need_part" =~ ^[0-9]+$ ]] || return 1
    (( 10#$have_part > 10#$need_part )) && return 0
    (( 10#$have_part < 10#$need_part )) && return 1
  done
  return 0
}

install_fzf_latest() {
  local current_version="" latest_version asset arch tmpdir
  if command -v fzf >/dev/null 2>&1; then
    current_version="$(fzf --version 2>/dev/null | awk 'NR == 1 { print $1 }')"
  fi

  tmpdir="$(mktemp -d)"
  if ! curl -fsSL -H 'Accept: application/vnd.github+json' \
      https://api.github.com/repos/junegunn/fzf/releases/latest -o "$tmpdir/release.json"; then
    rm -rf "$tmpdir"
    echo "❌ Could not check the latest stable fzf release." >&2
    return 1
  fi
  latest_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["tag_name"].lstrip("v"))' "$tmpdir/release.json")"
  if [[ ! "$latest_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    rm -rf "$tmpdir"
    echo "❌ GitHub returned an invalid fzf release version: $latest_version" >&2
    return 1
  fi
  if [[ -n "$current_version" ]] && version_at_least "$current_version" "$latest_version"; then
    rm -rf "$tmpdir"
    return 0
  fi

  case "$(uname -m)" in
    x86_64|amd64) arch=amd64 ;;
    aarch64|arm64) arch=arm64 ;;
    *)
      rm -rf "$tmpdir"
      echo "❌ Cannot install the latest fzf automatically on architecture: $(uname -m)" >&2
      return 1
      ;;
  esac

  asset="fzf-${latest_version}-linux_${arch}.tar.gz"
  echo "📦 Installing fzf $latest_version into $BIN_DIR..."
  if ! curl -fsSL "https://github.com/junegunn/fzf/releases/download/v${latest_version}/$asset" -o "$tmpdir/$asset" \
    || ! tar -xzf "$tmpdir/$asset" -C "$tmpdir" fzf; then
    rm -rf "$tmpdir"
    echo "❌ Failed to download or unpack fzf $latest_version." >&2
    return 1
  fi
  mkdir -p "$BIN_DIR"
  install -m 0755 "$tmpdir/fzf" "$BIN_DIR/fzf"
  rm -rf "$tmpdir"
}

bootstrap_linux() {
  if [[ "$PRESET" == "allc" && -f /etc/alpine-release ]]; then
    echo "❌ The allc preset requires a glibc Linux distribution; Alpine/musl is not supported." >&2
    echo "   Use --preset default on Alpine, or use a Debian/Ubuntu/Fedora/Arch/openSUSE host." >&2
    exit 1
  fi

  if ! linux_bootstrap_needed; then
    echo "✅ Linux system prerequisites already available"
    install_fzf_latest
    return 0
  fi

  local install_mux=0
  if [[ "$PRESET" == "default" ]] \
    && ! command -v tmux >/dev/null 2>&1 \
    && ! command -v zellij >/dev/null 2>&1; then
    install_mux=1
  fi

  echo "📦 Installing Linux system prerequisites..."

  if command -v apt-get >/dev/null 2>&1; then
    local apt_packages=(
      build-essential ca-certificates curl file git pkg-config procps python3 unzip zsh
    )
    [[ "$install_mux" -eq 1 ]] && apt_packages+=(tmux)
    run_as_root apt-get update
    run_as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y "${apt_packages[@]}"
  elif command -v dnf >/dev/null 2>&1; then
    local dnf_packages=(
      ca-certificates curl file gcc gcc-c++ git make pkgconf-pkg-config
      procps-ng python3 unzip zsh
    )
    [[ "$install_mux" -eq 1 ]] && dnf_packages+=(tmux)
    run_as_root dnf install -y "${dnf_packages[@]}"
  elif command -v pacman >/dev/null 2>&1; then
    local pacman_packages=(
      base-devel ca-certificates curl file git procps-ng python unzip zsh
    )
    [[ "$install_mux" -eq 1 ]] && pacman_packages+=(tmux)
    run_as_root pacman -Sy --needed --noconfirm "${pacman_packages[@]}"
  elif command -v zypper >/dev/null 2>&1; then
    local zypper_packages=(
      ca-certificates curl file gcc gcc-c++ git make pkg-config procps python3 unzip zsh
    )
    [[ "$install_mux" -eq 1 ]] && zypper_packages+=(tmux)
    run_as_root zypper --non-interactive install "${zypper_packages[@]}"
  elif command -v apk >/dev/null 2>&1; then
    local apk_packages=(
      build-base ca-certificates curl file git pkgconf procps python3 unzip zsh
    )
    [[ "$install_mux" -eq 1 ]] && apk_packages+=(tmux)
    run_as_root apk add --no-cache "${apk_packages[@]}"
  else
    cat >&2 <<'MSG'
❌ Unsupported Linux package manager.
Install these prerequisites manually:
  C/C++ build tools, pkg-config, procps, curl, file, git, Python 3, unzip, Zsh
Also install tmux or Zellij when using the default preset.
Then re-run: ./install.sh --no-bootstrap
MSG
    exit 1
  fi

  install_fzf_latest
}

ensure_rust() {
  if command -v cargo >/dev/null 2>&1; then
    return 0
  fi

  if [[ "$BOOTSTRAP" -eq 0 ]]; then
    return 1
  fi

  if ! command -v curl >/dev/null 2>&1; then
    echo "❌ curl is required to install Rust with rustup." >&2
    return 1
  fi

  echo "🦀 Rust/Cargo not found. Installing the minimal stable toolchain with rustup..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal

  if [[ -f "$HOME/.cargo/env" ]]; then
    # shellcheck source=/dev/null
    source "$HOME/.cargo/env"
  fi

  command -v cargo >/dev/null 2>&1
}

persist_rustup_for_zsh() {
  local zprofile="$HOME/.zprofile"
  local rustup_line='[[ -f "$HOME/.cargo/env" ]] && source "$HOME/.cargo/env"'

  [[ -f "$HOME/.cargo/env" ]] || return 0
  if [[ ! -f "$zprofile" ]] || ! grep -Fq "$rustup_line" "$zprofile"; then
    echo "📝 Adding Rustup environment to $zprofile"
    printf '%s\n' "$rustup_line" >> "$zprofile"
  fi
}

persist_bin_path() {
  local profile
  local path_line

  if [[ "$BIN_DIR" == "$HOME/bin" ]]; then
    path_line='export PATH="$HOME/bin:$PATH"'
  else
    printf -v path_line 'export PATH=%q:"$PATH"' "$BIN_DIR"
  fi

  for profile in "$HOME/.profile" "$HOME/.zprofile"; do
    if [[ ! -f "$profile" ]] || ! grep -Fq "$path_line" "$profile"; then
      echo "📝 Adding PDE commands to $profile"
      printf '%s\n' "$path_line" >> "$profile"
    fi
  done
}

if [[ "$(uname -s)" == "Linux" && "$BOOTSTRAP" -eq 1 ]]; then
  bootstrap_linux
fi

if ! command -v git >/dev/null 2>&1; then
  echo "❌ git is required. Install it, then re-run ./install.sh." >&2
  exit 1
fi

mkdir -p "$BIN_DIR" "$HOME/.config/pde"
persist_bin_path

backup_if_needed() {
  local target="$1"
  if [[ -e "$target" && ! -L "$target" ]]; then
    local backup="${target}.backup.$(date +%Y%m%d%H%M%S)"
    echo "📦 Backing up $target -> $backup"
    mv "$target" "$backup"
  fi
}

backup_if_needed "$BIN_DIR/pde"
backup_if_needed "$BIN_DIR/pde-tui"
backup_if_needed "$BIN_DIR/projects"
backup_if_needed "$BIN_DIR/pde-worktree"

ln -sf "$CONFIG_DIR/bin/pde" "$BIN_DIR/pde"
ln -sf "$CONFIG_DIR/bin/projects" "$BIN_DIR/projects"
ln -sf "$CONFIG_DIR/bin/pde-worktree" "$BIN_DIR/pde-worktree"

if ensure_rust; then
  persist_rustup_for_zsh
  source "$CONFIG_DIR/scripts/rust-build-env.sh"
  if [[ "$INSTALL_COMPANIONS" -eq 0 ]]; then
    INTEGRATIONS=()
  elif [[ "${#INTEGRATIONS[@]}" -eq 0 ]]; then
    INTEGRATIONS=(bruno pants)
  fi
  packages=(-p workspace)
  for integration in ${INTEGRATIONS[@]+"${INTEGRATIONS[@]}"}; do
    packages+=(-p "$integration")
  done
  echo "🦀 Building PDE TUI and integrations: ${INTEGRATIONS[*]:-none}..."
  cargo build --release --manifest-path "$CONFIG_DIR/Cargo.toml" "${packages[@]}"
  # `pde serve` hosts the API of each installed integration.
  features="${INTEGRATIONS[*]+${INTEGRATIONS[*]}}"
  cargo build --release --manifest-path "$CONFIG_DIR/Cargo.toml" -p pde-server \
    --no-default-features --features "${features// /,}"
  ln -sf "$CONFIG_DIR/target/release/pde-tui" "$BIN_DIR/pde-tui"
  for integration in ${INTEGRATIONS[@]+"${INTEGRATIONS[@]}"}; do
    binary="$(binary_of "$integration")"
    ln -sf "$CONFIG_DIR/target/release/$binary" "$BIN_DIR/$binary"
    echo "✅ Installed $integration as $BIN_DIR/$binary"
  done
else
  echo "❌ cargo not found and automatic rustup installation was unavailable or disabled." >&2
  echo "Recommended official installer:" >&2
  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  echo '  source "$HOME/.cargo/env"' >&2
  echo "Then verify:" >&2
  echo "  cargo --version" >&2
  exit 1
fi

chmod +x "$BIN_DIR/pde" "$BIN_DIR/projects" "$BIN_DIR/pde-worktree" "$BIN_DIR/pde-tui"

PATH="$BIN_DIR:$PATH" "$PRESET_INSTALL" ${PRESET_ARGS[@]+"${PRESET_ARGS[@]}"}

VERIFY_PATH="$BIN_DIR:/opt/homebrew/bin:/usr/local/bin:/home/linuxbrew/.linuxbrew/bin:$HOME/.linuxbrew/bin:$PATH"
if ! PATH="$VERIFY_PATH" command -v python3 >/dev/null 2>&1; then
  echo "❌ python3 is required by the projects and worktree commands." >&2
  exit 1
fi

echo ""
echo "✅ PDE installed with preset: $PRESET"
echo "Installed commands in: $BIN_DIR"

case ":$PATH:" in
  *":$BIN_DIR:"*)
    echo "Next: pde"
    ;;
  *)
    echo "Next: restart your login shell, then run pde"
    echo '  exec "$SHELL" -l'
    echo "Or run PDE directly now:"
    echo "  $BIN_DIR/pde"
    ;;
esac
