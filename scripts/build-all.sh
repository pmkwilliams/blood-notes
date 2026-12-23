#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.blood/bin:$PATH"

case "$(uname -s)" in
  Darwin) LIB_EXT="dylib" ;;
  Linux)  LIB_EXT="so" ;;
  *)      echo "Unsupported OS: $(uname -s)" >&2; exit 1 ;;
esac

echo "==> Fetching Blood packages & checking workspace..."
(cd "$ROOT" && blood pkg fetch && blood check)

echo "==> Building Blood Core C ABI library (libblood_notes_core.$LIB_EXT)..."
(cd "$ROOT" && blood build bn_ffi --release --emit cdylib --emit-header blood/ffi/blood_notes.h -o "blood/ffi/libblood_notes_core.$LIB_EXT")

echo "==> Building local stdio MCP server (blood-notes-mcp)..."
(cd "$ROOT" && blood build bn_mcp.main --release -o blood/mcp/blood-notes-mcp)

echo "==> Building self-hosted Sync + Remote MCP server (blood-notes-server)..."
(cd "$ROOT" && blood build bn_server.main --release -o blood/server/blood-notes-server)

echo "==> Building Rune desktop app (blood-notes)..."
(cd "$ROOT/app" && cargo build --release)

cp "$ROOT/blood/ffi/libblood_notes_core.$LIB_EXT" "$ROOT/app/target/release/libblood_notes_core.$LIB_EXT"

echo ""
echo "Build complete:"
echo "  App:         $ROOT/app/target/release/blood-notes"
echo "  Core lib:    $ROOT/blood/ffi/libblood_notes_core.$LIB_EXT"
echo "  Local MCP:   $ROOT/blood/mcp/blood-notes-mcp"
echo "  Sync Server: $ROOT/blood/server/blood-notes-server"
