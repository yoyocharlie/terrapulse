#!/bin/sh
set -eu

REPO="yoyocharlie/terrapulse"
BIN="terrapulse"
RUN_AFTER=0

for arg in "$@"; do
  case "$arg" in
    --run) RUN_AFTER=1 ;;
  esac
done

say() { printf '\033[1;36m◈\033[0m %s\n' "$1"; }
err() { printf '\033[1;31m✗\033[0m %s\n' "$1" >&2; exit 1; }

# Pick a writable install directory already on PATH when possible
pick_install_dir() {
  if [ -n "${TERRAPULSE_INSTALL_DIR:-}" ]; then
    echo "$TERRAPULSE_INSTALL_DIR"
    return
  fi
  for d in "/opt/homebrew/bin" "/usr/local/bin" "$HOME/.local/bin" "$HOME/.cargo/bin"; do
    case ":${PATH}:" in
      *":${d}:"*)
        if [ -d "$d" ] && [ -w "$d" ]; then
          echo "$d"
          return
        fi
        ;;
    esac
  done
  echo "$HOME/.local/bin"
}

OS="$(uname -s)"
ARCH="$(uname -m)"
TARGET=""

case "${OS}-${ARCH}" in
  Darwin-arm64|Darwin-aarch64) TARGET="aarch64-apple-darwin" ;;
  Darwin-x86_64)               TARGET="x86_64-apple-darwin" ;;
  Linux-x86_64|Linux-amd64)    TARGET="x86_64-unknown-linux-gnu" ;;
  Linux-aarch64|Linux-arm64)   TARGET="aarch64-unknown-linux-gnu" ;;
  *)                           TARGET="" ;;
esac

INSTALL_DIR="$(pick_install_dir)"
mkdir -p "$INSTALL_DIR"
INSTALLED_PATH="${INSTALL_DIR}/${BIN}"

installed=0
if [ -n "$TARGET" ] && command -v curl >/dev/null 2>&1 && command -v tar >/dev/null 2>&1; then
  URL="https://github.com/${REPO}/releases/latest/download/${BIN}-${TARGET}.tar.gz"
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  say "Downloading ${BIN} (${TARGET})..."
  if curl -fsSL "$URL" -o "${TMP_DIR}/${BIN}.tar.gz" 2>/dev/null; then
    tar -xzf "${TMP_DIR}/${BIN}.tar.gz" -C "$TMP_DIR"
    if [ -f "${TMP_DIR}/${BIN}" ]; then
      mv "${TMP_DIR}/${BIN}" "$INSTALLED_PATH"
      chmod +x "$INSTALLED_PATH"
      installed=1
    fi
  fi
fi

if [ "$installed" -eq 0 ]; then
  if command -v cargo >/dev/null 2>&1; then
    say "Prebuilt release not available for this target; building from source via cargo..."
    cargo install --git "https://github.com/${REPO}" --locked --force
    INSTALLED_PATH="$(command -v "$BIN" || echo "$HOME/.cargo/bin/$BIN")"
    installed=1
  else
    err "Could not download a prebuilt binary for ${OS}/${ARCH}, and 'cargo' is not installed. Install Rust from https://rustup.rs and re-run."
  fi
fi

say "Installed ${BIN} to ${INSTALLED_PATH}"

case ":${PATH}:" in
  *":$(dirname "$INSTALLED_PATH"):"*)
    ;;
  *)
    printf '\n  Add to your shell profile to run `%s` from anywhere:\n' "$BIN"
    printf '    export PATH="%s:$PATH"\n\n' "$(dirname "$INSTALLED_PATH")"
    ;;
esac

if [ "$RUN_AFTER" -eq 1 ]; then
  if [ -r /dev/tty ]; then
    exec "$INSTALLED_PATH" </dev/tty
  else
    exec "$INSTALLED_PATH"
  fi
else
  say "Run '${BIN}' to launch the 3D planetary observatory!"
fi
