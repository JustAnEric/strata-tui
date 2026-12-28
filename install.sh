#!/usr/bin/env sh
set -eu

REPO="Rutytoi220/strata-tui"
BIN_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

OS="$(uname -s)"
ARCH="$(uname -m)"

if [ "$OS" != "Linux" ] || [ "$ARCH" != "x86_64" ]; then
  echo "No prebuilt binary for $OS $ARCH. Install with:"
  echo "  cargo install --git https://github.com/$REPO"
  exit 1
fi

URL="https://github.com/$REPO/releases/latest/download/strata-tui-linux-x86_64.tar.gz"
echo "Downloading $URL ..."
curl -fsSL "$URL" -o "$TMP_DIR/strata-tui.tar.gz"
tar -xzf "$TMP_DIR/strata-tui.tar.gz" -C "$TMP_DIR"

mkdir -p "$BIN_DIR"
install -m 755 "$TMP_DIR/strata-tui" "$BIN_DIR/strata-tui"
echo "Installed to $BIN_DIR/strata-tui"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Add $BIN_DIR to your PATH to run 'strata-tui' from anywhere." ;;
esac
