#!/usr/bin/env bash
set -euo pipefail

if [[ "${1:-}" == "--help" ]]; then
  echo "Usage: $0 [pde-checkout] [output-directory]"
  echo "pde-checkout is this repository; every integration is a crate of its workspace."
  echo "Builds a Linux release bundle and a matching source archive."
  exit 0
fi

PDE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SOURCE_DIR="$(cd "${1:-$PDE_DIR}" && pwd)"
OUTPUT_DIR="${2:-$PDE_DIR/target/dist}"
VERSION="$(awk -F '"' '/^version = / { print $2; exit }' "$SOURCE_DIR/Cargo.toml")"
BINARIES=(fleetui gtui rtui pantsui sentui ntui)
NVIM_VERSION="${NVIM_VERSION:-v0.12.6}"
LAZYDOCKER_VERSION="${LAZYDOCKER_VERSION:-v0.25.2}"
LAZYGIT_VERSION="${LAZYGIT_VERSION:-v0.66.3}"

[[ "$(uname -s)" == "Linux" ]] || { echo "This bundle currently supports Linux only." >&2; exit 1; }
case "$(uname -m)" in
  x86_64) RUST_ARCH=x86_64; NVIM_ARCH=x86_64; GO_ARCH=x86_64 ;;
  aarch64|arm64) RUST_ARCH=aarch64; NVIM_ARCH=arm64; GO_ARCH=arm64 ;;
  *) echo "Unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

[[ -f "$SOURCE_DIR/Cargo.toml" && -d "$SOURCE_DIR/crates" ]] || { echo "Not a PDE checkout: $SOURCE_DIR" >&2; exit 1; }
for tool in cargo gh tar sha256sum python3; do
  command -v "$tool" >/dev/null || { echo "Missing build tool: $tool" >&2; exit 1; }
done

mkdir -p "$OUTPUT_DIR"
OUTPUT_DIR="$(cd "$OUTPUT_DIR" && pwd)"
STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/pde-full-development.XXXXXX")"
trap 'rm -rf "$STAGING_DIR"' EXIT
NAME="pde-full-development-v$VERSION-$RUST_ARCH-unknown-linux-gnu"
SOURCE_NAME="pde-full-development-v$VERSION-sources"
SOURCES="$STAGING_DIR/$SOURCE_NAME"
BUNDLE="$STAGING_DIR/$NAME"
mkdir -p "$SOURCES" "$BUNDLE/bin" "$BUNDLE/lib" "$BUNDLE/licenses" "$STAGING_DIR/downloads"

# Copy source files, including current changes, without caches or local ignored files.
# The archive keeps a `pde/` folder so the release workflow finds the builder in it.
destination="$SOURCES/pde"
mkdir -p "$destination"
if [[ -e "$SOURCE_DIR/.git" ]]; then
  git -C "$SOURCE_DIR" ls-files --cached --others --exclude-standard -z > "$STAGING_DIR/files"
  while IFS= read -r -d '' source_file; do
    [[ -e "$SOURCE_DIR/$source_file" || -L "$SOURCE_DIR/$source_file" ]] || continue
    mkdir -p "$destination/$(dirname "$source_file")"
    cp -a "$SOURCE_DIR/$source_file" "$destination/$source_file"
  done < "$STAGING_DIR/files"
  revision="$(git -C "$SOURCE_DIR" rev-parse HEAD)"
  status=clean
  [[ -z "$(git -C "$SOURCE_DIR" status --porcelain)" ]] || status=modified
  printf 'pde %s %s\n' "$revision" "$status" >> "$SOURCES/BUILD-SOURCES.txt"
else
  # A source archive without Git: copy the known top-level entries.
  for entry in Cargo.toml Cargo.lock crates scripts bin presets docker .github install.sh README.md LICENSE; do
    [[ ! -e "$SOURCE_DIR/$entry" ]] || cp -a "$SOURCE_DIR/$entry" "$destination/"
  done
  printf 'pde local-source-snapshot\n' >> "$SOURCES/BUILD-SOURCES.txt"
fi
printf 'neovim %s\nlazydocker %s\nlazygit %s\n' "$NVIM_VERSION" "$LAZYDOCKER_VERSION" "$LAZYGIT_VERSION" >> "$SOURCES/BUILD-SOURCES.txt"
cargo --version >> "$SOURCES/BUILD-SOURCES.txt"
rustc --version >> "$SOURCES/BUILD-SOURCES.txt"
ldd --version | sed -n '1p' >> "$SOURCES/BUILD-SOURCES.txt"

BUILD_TARGET="${PDE_RELEASE_TARGET_DIR:-$PDE_DIR/target}"
mkdir -p "$BUILD_TARGET"
BUILD_TARGET="$(cd "$BUILD_TARGET" && pwd)"
source "$SOURCES/pde/scripts/rust-build-env.sh"
cargo build --release --locked --workspace --manifest-path "$SOURCES/pde/Cargo.toml" --target-dir "$BUILD_TARGET"

cp -a "$SOURCES/pde" "$BUNDLE/pde"
mkdir -p "$BUNDLE/pde/target/release"
install -m 0755 "$BUILD_TARGET/release/pde-tui" "$BUNDLE/pde/target/release/pde-tui"
install -m 0755 "$BUILD_TARGET/release/pde-server" "$BUNDLE/pde/target/release/pde-server"
for binary in "${BINARIES[@]}"; do
  install -m 0755 "$BUILD_TARGET/release/$binary" "$BUNDLE/bin/$binary"
done
for binary in "$BUNDLE/pde/bin/"*; do
  [[ -f "$binary" ]] || continue
  ln -s "../pde/bin/$(basename "$binary")" "$BUNDLE/bin/$(basename "$binary")"
done
ln -s ../pde/target/release/pde-tui "$BUNDLE/bin/pde-tui"

nvim_asset="nvim-linux-$NVIM_ARCH.tar.gz"
docker_asset="lazydocker_${LAZYDOCKER_VERSION#v}_Linux_$GO_ARCH.tar.gz"
gh release download "$NVIM_VERSION" --repo neovim/neovim --pattern "$nvim_asset" --dir "$STAGING_DIR/downloads"
gh release download "$LAZYDOCKER_VERSION" --repo jesseduffield/lazydocker --pattern "$docker_asset" --pattern checksums.txt --dir "$STAGING_DIR/downloads"
(
  cd "$STAGING_DIR/downloads"
  sha256sum --check --ignore-missing checksums.txt
)
tar -xzf "$STAGING_DIR/downloads/$nvim_asset" -C "$BUNDLE/lib"
mv "$BUNDLE/lib/nvim-linux-$NVIM_ARCH" "$BUNDLE/lib/nvim"
mkdir -p "$STAGING_DIR/lazydocker"
tar -xzf "$STAGING_DIR/downloads/$docker_asset" -C "$STAGING_DIR/lazydocker"
install -m 0755 "$STAGING_DIR/lazydocker/lazydocker" "$BUNDLE/bin/lazydocker"
cp "$STAGING_DIR/lazydocker/LICENSE" "$BUNDLE/licenses/lazydocker-LICENSE"

git_asset="lazygit_${LAZYGIT_VERSION#v}_linux_$GO_ARCH.tar.gz"
mkdir -p "$STAGING_DIR/downloads/lazygit" "$STAGING_DIR/lazygit"
gh release download "$LAZYGIT_VERSION" --repo jesseduffield/lazygit --pattern "$git_asset" --pattern checksums.txt --dir "$STAGING_DIR/downloads/lazygit"
(
  cd "$STAGING_DIR/downloads/lazygit"
  sha256sum --check --ignore-missing checksums.txt
)
tar -xzf "$STAGING_DIR/downloads/lazygit/$git_asset" -C "$STAGING_DIR/lazygit"
install -m 0755 "$STAGING_DIR/lazygit/lazygit" "$BUNDLE/bin/lazygit"
cp "$STAGING_DIR/lazygit/LICENSE" "$BUNDLE/licenses/lazygit-LICENSE"

cat > "$BUNDLE/bin/nvim" <<'NVIM'
#!/usr/bin/env bash
set -euo pipefail
bundle_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec "$bundle_dir/lib/nvim/bin/nvim" "$@"
NVIM
chmod +x "$BUNDLE/bin/nvim"
cp "$SOURCES/BUILD-SOURCES.txt" "$BUNDLE/BUILD-SOURCES.txt"
cat > "$BUNDLE/README.txt" <<EOF
PDE v$VERSION full-development ($RUST_ARCH Linux)

Includes PDE, fleetui, gtui, lazygit $LAZYGIT_VERSION, rtui, pantsui, sentui, ntui,
Neovim $NVIM_VERSION (with its runtime and licenses), and lazydocker $LAZYDOCKER_VERSION.
Sources and build provenance accompany this release in $SOURCE_NAME.tar.gz.

Extract the archive to a permanent location, then run:
  export PATH="\$PWD/bin:\$PATH"
  pde

In Create project or Edit project, select Layout, then press o and f.
Save and start a new session to open the ten full-development tabs.

Requires a Linux system compatible with the glibc listed in BUILD-SOURCES.txt,
and installed Bash, Python 3, Git, Zsh, and tmux or Zellij. Integrations use
your existing Docker daemon, gh/glab logins, Pants, and Bruno CLI as needed.
Shells, terminal emulators, Docker daemons, and credentials are not bundled.
EOF

"$BUNDLE/bin/pde-tui" --version
"$BUNDLE/bin/nvim" --headless -u NONE -i NONE '+lua assert(vim.fn.isdirectory(vim.env.VIMRUNTIME) == 1)' +qa
"$BUNDLE/bin/lazydocker" --version
"$BUNDLE/bin/lazygit" --version
tar --owner=0 --group=0 --numeric-owner -czf "$OUTPUT_DIR/$NAME.tar.gz" -C "$STAGING_DIR" "$NAME"
tar --owner=0 --group=0 --numeric-owner -czf "$OUTPUT_DIR/$SOURCE_NAME.tar.gz" -C "$STAGING_DIR" "$SOURCE_NAME"
python3 "$SOURCES/pde/scripts/check_release_privacy.py" \
  "$OUTPUT_DIR/$NAME.tar.gz" "$OUTPUT_DIR/$SOURCE_NAME.tar.gz"
(
  cd "$OUTPUT_DIR"
  sha256sum "$NAME.tar.gz" "$SOURCE_NAME.tar.gz" > "$NAME.sha256"
)
echo "Release assets: $OUTPUT_DIR/$NAME.tar.gz"
echo "Source archive: $OUTPUT_DIR/$SOURCE_NAME.tar.gz"
