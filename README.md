<img src="assets/icon.svg" width="64" height="64" alt="Blood Notes">

# Blood Notes

An ultra-minimal, local-first notes and shopping-list application for **macOS** and **Android**, built with **[Blood](https://github.com/anomalyco/blood)** (core engine, `bsqlite` storage, HLC sync engine/server, and MCP connector) and **[Rune](https://github.com/anomalyco/rune)** (native GPU-rendered UI), styled with a restrained Geist Light/Dark aesthetic and Blood's crimson (`#dc1f3a`) ink-drop signature.

See [DESIGN.md](DESIGN.md) for the full product, sync, MCP, and design-token specification.

---

## Downloads

Pre-built native binaries for **macOS (Apple Silicon)** and **Android (ARM64)** are published on **[GitHub Releases](https://github.com/pmkwilliams/blood-notes/releases/latest)**:

- **macOS (Apple Silicon):** Download `Blood-Notes-macos-arm64.dmg`, open it, and drag **Blood Notes.app** to **Applications**.
  - Because the public release is ad-hoc signed (not Apple-notarized), clear the quarantine attribute once before opening:
    ```sh
    xattr -cr "/Applications/Blood Notes.app"
    ```
- **Android (ARM64, Android 9+):** Download `Blood-Notes-android-arm64.apk` directly on your Android device and tap to install (allow *Install unknown apps* if prompted).
- **MCP & Sync Server CLI:** Download `blood-notes-macos-arm64-cli.tar.gz` (macOS) or `blood-notes-linux-x86_64-server.tar.gz` (Linux x86_64).

---

## Architecture

- **`blood/core`** — Pure-Blood core library: note/list/block model, fractional block ordering, HLC conflict-free LWW sync merge, `bsqlite` local SQLite storage, `#tag` extraction, `fuzzy` search, Markdown import/export, and the shared 11-tool MCP JSON-RPC engine.
- **`blood/ffi`** — 5-function C ABI shared library (`libblood_notes_core.{dylib,so}` + `blood_notes.h`) linking Blood Core directly into Rune.
- **`blood/mcp`** — Local `stdio` MCP binary (`blood-notes-mcp`) sharing your local SQLite DB.
- **`blood/server`** — Single-binary HTTP + WebSocket sync and remote Streamable HTTP `/mcp` server (`blood-notes-server`).
- **`app`** — Cross-platform Rune UI (macOS Metal + Android `RuneActivity`/`RuneView`) with Light/Dark Geist-Blood theme, bundled Geist Sans & Geist Mono fonts, Notion-style block editor (`/` slash menu + Markdown shortcuts), dedicated Shopping / To-Do List mode, `Cmd+K` palette, unified whole-note Undo/Redo, and live HTTP+WebSocket background sync.
- **`deploy`** — Docker & Railway deployment configuration and MCP setup guide.

---

## Building from Source

Prerequisites:
- [Blood `v0.0.19`](https://github.com/anomalyco/blood/releases/tag/v0.0.19) (`~/.blood/bin/blood`)
- Rust (`rustup` — `app/rust-toolchain.toml` pins `1.99.1`)
- macOS: Xcode Command Line Tools 16.3+

```sh
# Build Blood Core cdylib, stdio MCP, sync server, and Rune desktop app
./scripts/build-all.sh

# Package macOS Blood Notes.app + DMG into dist/
./scripts/build-macos-app.sh

# Launch the desktop app (connects automatically to libblood_notes_core)
./app/target/release/blood-notes

# Or launch in seeded demo mode
cd app && cargo run -- --demo
```

### Android APK Build

Requires Android SDK (API 35 + Build-Tools 35+), Android NDK (API 28+), and `rune-cli`:

```sh
cargo install --locked --git https://github.com/anomalyco/rune --rev 080b6271e3f0d3e15b2d7c0a718265217a6a8084 rune-cli
./scripts/build-android.sh
```

Pair your Android app once by opening a `bloodnotes://pair?url=<server>&token=<token>` link or pasting it into **Sync Settings** (`⌘,`).

---

## Running Tests

```sh
# All Blood unit + FFI + MCP + Server tests
blood test && blood check

# All Rune UI + real Blood FFI + live E2E Sync/WebSocket/MCP tests
cd app && cargo test
```

---

## Sync Server & MCP Setup

Start the sync + remote MCP server locally:

```sh
BLOOD_NOTES_TOKEN="replace-with-strong-secret" \
BLOOD_NOTES_DB="./blood-notes-server.db" \
./blood/server/blood-notes-server
```

Local `stdio` MCP config (Claude Desktop, T3 Code, Cursor, Claude Code):

```json
{
  "mcpServers": {
    "blood-notes": {
      "command": "/abs/path/to/blood-notes-mcp"
    }
  }
}
```

See [deploy/README.md](deploy/README.md) for Docker/Railway deployment and remote `/mcp` setup.
