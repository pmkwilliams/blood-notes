<img src="assets/icon-1024.png" width="64" height="64" alt="Blood Notes">

# Blood Notes

An ultra-minimal, local-first notes and checklists application for **macOS** and **Android**, built with **[Blood](https://github.com/anomalyco/blood)** (core engine, `bsqlite` storage, HLC sync engine/server, and MCP connector) and **[Rune](https://github.com/anomalyco/rune)** (native GPU-rendered UI), styled with a restrained Geist Light/Dark aesthetic and Blood's crimson (`#dc1f3a`) ink-drop signature.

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

## Using Blood Notes

On a phone, the app opens in the library. Tap **+** for a note or the checklist icon for a list. The view menu switches between All Notes, Lists and Trash. In Lists, tag counts include only lists.

| Action | macOS shortcut |
| --- | --- |
| Search notes, tags and commands | ⌘K |
| Find in the open note or list | ⌘F or **More → Find** |
| Next or previous match | Return or ⇧Return in Find, or ⌘G and ⇧⌘G |
| New note or list | ⌘N or ⇧⌘L |
| All Notes, Lists or Trash | ⌘1, ⌘2 or ⌘3 |
| Toggle a task on the current line | ⌘Return |
| Bold, italic, inline code or strikethrough in a note | ⌘B, ⌘I, ⌘E or ⇧⌘X |
| Paste plain text | ⇧⌘V |
| Sync settings | ⌘, |

Select text before opening Find to start on that occurrence. In a note, type `/` at the start of a line to choose a block type, or type `[]` followed by a space to make a task. In a list, press Return to add an item. Pasting several lines into Quick Add adds them immediately.

Open **More** to undo the last check or uncheck in the current note or list. If a search in Lists or under a tag finds nothing, choose **Search all notes**. When nothing matches anywhere, choose **Create note** or press ⌘Return to start a note with the search as its title.

### Saving and recovery

If a local save fails, **Retry** tries again and **Copy** puts the unsaved work on the clipboard as Markdown. When edits conflict with another device, use **Review** to inspect your local version, copy it or restore it as a separate note. A restored copy can sync.

With persistent storage, the app keeps recovery drafts and unfinished Quick Add entries in a local `.recovery.json` file beside the notes database. It removes the file when no drafts remain. Treat it as private note data.

If the database cannot open, the app marks the session as temporary. Before quitting, choose **Copy all** and paste the Markdown somewhere safe. The copy includes Trash and unfinished items.

## Architecture

- **`blood/core`** — Pure-Blood core library: note/list/block model, fractional block ordering, HLC conflict-free LWW sync merge, `bsqlite` local SQLite storage, `#tag` extraction, `fuzzy` search, Markdown import/export, and the shared 11-tool MCP JSON-RPC engine.
- **`blood/ffi`** — 5-function C ABI shared library (`libblood_notes_core.{dylib,so}` + `blood_notes.h`) linking Blood Core directly into Rune.
- **`blood/mcp`** — Local `stdio` MCP binary (`blood-notes-mcp`) sharing your local SQLite DB.
- **`blood/server`** — Single-binary HTTP + WebSocket sync and remote Streamable HTTP `/mcp` server (`blood-notes-server`).
- **`app`** — Cross-platform Rune UI (macOS Metal + Android `RuneActivity`/`RuneView`) with Light/Dark Geist-Blood theme, bundled Geist Sans & Geist Mono fonts, Notion-style block editor (`/` slash menu + Markdown shortcuts), dedicated List / To-Do mode, `Cmd+K` palette, unified whole-note Undo/Redo, and live HTTP+WebSocket background sync.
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

Review the destination before confirming a pairing link, server change or token change. The new connection sends your full library, including Trash and previously synced notes. **Disconnect** removes the saved connection from this device and keeps local and server notes. Pairing links contain the bearer token. Share them only with trusted devices.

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
