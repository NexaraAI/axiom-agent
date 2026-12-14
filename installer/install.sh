#!/bin/sh
set -eu

PREFIX="${AXIOM_INSTALL_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

if [ ! -f "$SCRIPT_DIR/axiom" ]; then
  echo "axiom: binary not found next to install.sh (expected $SCRIPT_DIR/axiom)" >&2
  exit 1
fi

mkdir -p "$BIN_DIR"
cp "$SCRIPT_DIR/axiom" "$BIN_DIR/axiom"
chmod +x "$BIN_DIR/axiom"

echo "Installed axiom to $BIN_DIR/axiom"
case ":$PATH:" in
  *":$BIN_DIR:"*)
    echo "Run: axiom"
    ;;
  *)
    echo "Add $BIN_DIR to your PATH, then run: axiom"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac
