#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release --bin cma

mkdir -p dist
# Install with a rename instead of overwriting in place; on macOS, overwriting an
# executable in place can leave the old inode with a stale code signature (SIGKILL).
cp target/release/cma dist/.cma.new
chmod 755 dist/.cma.new
mv -f dist/.cma.new dist/cma

(
  cd sidecar
  if [ -f bun.lock ]; then bun install --frozen-lockfile; else bun install; fi
)
bun build --compile --outfile dist/.cma-claude-sessions.new sidecar/claude_sessions.ts
chmod 755 dist/.cma-claude-sessions.new
mv -f dist/.cma-claude-sessions.new dist/cma-claude-sessions

cp dist/cma-claude-sessions target/release/.cma-claude-sessions.new
chmod 755 target/release/.cma-claude-sessions.new
mv -f target/release/.cma-claude-sessions.new target/release/cma-claude-sessions
chmod 755 dist/cma target/release/cma

echo "Built:"
echo "  dist/cma"
echo "  dist/cma-claude-sessions (official Anthropic Agent SDK helper)"
