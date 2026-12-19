#!/bin/sh
# Install easy launchers for CleanMyAgent into a directory on your PATH.
# Usage: scripts/install-cli.sh [BIN_DIR]   (default: $HOME/.local/bin)
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BIN_DIR=${1:-${CLEANMYAGENT_BIN_DIR:-$HOME/.local/bin}}
mkdir -p "$BIN_DIR"

if [ ! -x "$ROOT/dist/cma" ] && [ ! -x "$ROOT/target/release/cma" ] && [ ! -x "$ROOT/target/debug/cma" ]; then
  echo "Warning: no built cma binary found yet; run $ROOT/scripts/build.sh" >&2
fi

cat > "$BIN_DIR/cma" <<EOF
#!/bin/sh
# CleanMyAgent launcher installed by $ROOT/scripts/install-cli.sh
set -eu
ROOT="$ROOT"
if [ -n "\${CLEANMYAGENT_BIN:-}" ] && [ -x "\$CLEANMYAGENT_BIN" ]; then
  BIN="\$CLEANMYAGENT_BIN"
elif [ -x "\$ROOT/dist/cma" ]; then
  BIN="\$ROOT/dist/cma"
elif [ -x "\$ROOT/target/release/cma" ]; then
  BIN="\$ROOT/target/release/cma"
elif [ -x "\$ROOT/target/debug/cma" ]; then
  BIN="\$ROOT/target/debug/cma"
else
  echo "CleanMyAgent is not built yet. Run \$ROOT/scripts/build.sh first." >&2
  exit 1
fi
exec "\$BIN" "\$@"
EOF
chmod 755 "$BIN_DIR/cma"
chmod 755 "$ROOT/open-tasks" 2>/dev/null || true
ln -sf "$ROOT/open-tasks" "$BIN_DIR/cma-open"

echo "Installed:"
echo "  $BIN_DIR/cma       -> cma open | cma preview | cma doctor | ..."
echo "  $BIN_DIR/cma-open  -> launches 'cma open' directly"
