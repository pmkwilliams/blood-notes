# Blood Notes — Architecture & Design Contract

A minimal, local-first notes and checklists application built with **Blood** (core engine, `bsqlite` storage, sync engine/server, MCP connector) and **Rune** (native GPU-rendered macOS & Android UI), styled after `shadcn-geist` with Blood's crimson micro-accent.

---

## 1. Repository Layout

```text
blood-notes/
├── DESIGN.md                  # This contract (single source of truth)
├── workspace.blood            # Blood workspace: blood/core, blood/ffi, blood/mcp, blood/server
├── package.lock               # Locked Blood dependencies
├── blood/
│   ├── core/                  # Pure Blood core library (models, bsqlite, blocks, tags, search, md, sync)
│   ├── ffi/                   # Blood C ABI cdylib (bn_open, bn_close, bn_call, bn_drain_out, bn_version)
│   ├── mcp/                   # Local stdio MCP binary (blood-notes-mcp)
│   └── server/                # Self-hosted Sync + Remote Streamable HTTP /mcp server (blood-notes-server)
├── app/                       # Rune cross-platform UI (macOS + Android + Linux headless testing)
│   ├── Cargo.toml             # Pinned to anomalyco/rune rev 08f34d9e8789480cb0285aad6dedb102ddcc7a0d
│   ├── src/
│   └── android/
├── deploy/                    # Dockerfile + railway.toml for blood-notes-server
└── scripts/                   # Build & end-to-end test scripts
```

---

## 2. Data Model (`blood/core`)

Every entity uses stable string UUID/ULID IDs and Hybrid Logical Clock (HLC) timestamps (`<ms_padded_13>-<counter_4>-<device_id_8>`, lexicographically ordered) so concurrent offline edits converge deterministically with zero conflict files.

### 2.1 Note (`kind`: `"note"` | `"list"`)
- `id: str` — unique note ID
- `kind: str` — `"note"` (freeform document with optional inline checkboxes) or `"list"` (dedicated to-do list / checklist)
- `title: str` — note/list title
- `pinned: bool` — pinned to top of flat list
- `trashed: bool` — soft-deleted (restorable; MCP never hard-deletes)
- `created_at: i64` — unix epoch ms
- `updated_at: i64` — unix epoch ms
- `hlc: str` — last HLC timestamp for note metadata LWW
- `tags: Vec<str>` — derived automatically from `#tag` tokens in title + blocks (lowercased, deduplicated, stored in `note_tags` index table)

### 2.2 Block
Discrete blocks inside a Note or List:
- `id: str` — unique block ID
- `note_id: str` — parent note ID
- `position: str` — fractional index string (lexicographically sortable between any two adjacent positions, e.g. `"a0"`, `"a1"`, `"a0V"`)
- `block_type: str` — one of:
  - `"paragraph"`
  - `"h1"`, `"h2"`, `"h3"`
  - `"bullet"`
  - `"numbered"`
  - `"todo"`
  - `"quote"`
  - `"code"` (optional `lang` in `props_json`)
  - `"divider"`
  - *(reserved for V2: `"image"`)*
- `content: str` — block text with lightweight inline Markdown (`**bold**`, `*italic*`, `` `code` ``, `~~strike~~`, `[label](url)`, `#tag`)
- `checked: bool` — for `"todo"` blocks
- `indent: i64` — nesting level (`0..=3`, used for sub-items in lists/bullets)
- `deleted: bool` — tombstone flag for conflict-free sync
- `hlc: str` — last HLC timestamp for block LWW
- `updated_at: i64` — unix epoch ms

### 2.3 Sync Metadata & Operations (`sync_ops` / `sync_state`)
- `sync_state`: single-row local config (`device_id`, `server_url`, `auth_token`, `last_server_seq: i64`)
- `sync_ops`: append-only op log for incremental push/pull:
  - `seq: i64` (server-assigned monotonic sequence, `0` when local-pending)
  - `op_id: str` (idempotent op UUID)
  - `device_id: str`
  - `hlc: str`
  - `entity_type: str` (`"note"` | `"block"`)
  - `entity_id: str`
  - `payload_json: str` (full entity snapshot at that HLC)
- **Merge Rule (Deterministic LWW per entity):**
  - When applying a remote op for `(entity_type, entity_id)`, compare `op.hlc > local.hlc`.
  - If remote `hlc` is strictly greater, apply it; otherwise keep local.
  - Because every checklist item is its own `"todo"` block with its own `block_id`, toggling "Milk" on Android while adding "Eggs" on Mac merges cleanly with zero conflicts.

---

## 3. Command / JSON Protocol (C ABI + Internal Dispatch)

`blood/ffi` exposes a minimal, memory-safe 5-function C ABI (`libblood_notes_core.so` / `.dylib` / `.a`):

```c
int64_t bn_open(const uint8_t *db_path_ptr, size_t db_path_len);   // >0 handle, <=0 error
int32_t bn_close(int64_t handle);
int64_t bn_call(int64_t handle,
                const uint8_t *req_ptr, size_t req_len,
                uint8_t *out_ptr, size_t out_cap);
// Returns >= 0: exact bytes written to out_ptr.
// Returns < 0: -(needed_bytes) when out_cap was too small; response is buffered on handle
//              so caller resizes and calls bn_drain_out without re-executing mutations.
int64_t bn_drain_out(int64_t handle, uint8_t *out_ptr, size_t out_cap);
int32_t bn_version(void);
```

### Request / Response Envelope
- Request JSON: `{"op": "<op_name>", "params": { ... }}`
- Success JSON: `{"ok": true, "data": ...}`
- Error JSON: `{"ok": false, "error": "<message>"}`

### Supported `op`s
1. `list_notes` — params: `{ "tag"?: str, "kind"?: "note"|"list", "trashed"?: bool, "query"?: str }` → returns notes sorted by `pinned DESC, updated_at DESC`, with `todo_total`, `todo_done`, `preview`, `tags`.
2. `get_note` — params: `{ "id": str }` → returns note + ordered non-deleted blocks.
3. `create_note` — params: `{ "title": str, "kind"?: "note"|"list", "blocks"?: [...], "pinned"?: bool }` → returns full note.
4. `update_note_meta` — params: `{ "id": str, "title"?: str, "pinned"?: bool, "trashed"?: bool, "kind"?: str }` → returns updated note.
5. `upsert_block` — params: `{ "note_id": str, "id"?: str, "position"?: str, "block_type": str, "content": str, "checked"?: bool, "indent"?: i64 }` → returns block.
6. `delete_block` — params: `{ "id": str }` → tombstones block.
7. `reorder_block` — params: `{ "id": str, "after_id"?: str, "before_id"?: str }` → computes midpoint fractional index.
8. `toggle_todo` — params: `{ "id": str, "checked"?: bool }` → toggles (or sets) todo block.
9. `add_todo_items` — params: `{ "note_id": str, "items": [str] }` → appends todo blocks to note/list.
10. `clear_completed` — params: `{ "note_id": str }` → tombstones all checked `"todo"` blocks in note.
11. `uncheck_all` — params: `{ "note_id": str }` → sets `checked = false` on all `"todo"` blocks in note.
12. `replace_note_blocks` — params: `{ "note_id": str, "markdown": str }` → parses Markdown into blocks (useful for paste/import/MCP full edits).
13. `export_markdown` — params: `{ "id": str }` → returns `{ "markdown": str }`.
14. `list_tags` — params: `{}` → returns `[{ "tag": str, "count": i64 }]`.
15. `search_notes` — params: `{ "query": str, "limit"?: i64 }` → fuzzy + substring scored results across titles, tags, and block contents.
16. `purge_trash` — params: `{ "id"?: str }` → permanently deletes trashed note(s) (UI-only, never exposed to MCP).
17. `sync_get_config` / `sync_set_config` — read/write `{ "server_url": str, "auth_token": str, "device_id": str, "last_server_seq": i64 }`.
18. `sync_prepare_push` — returns `{ "since_seq": i64, "ops": [...] }` of pending local ops.
19. `sync_apply_pull` — params: `{ "server_seq": i64, "acked_op_ids": [str], "ops": [...] }` → merges remote ops via HLC LWW and marks acked ops synced.

---

## 4. Sync Server Protocol (`blood/server`)

Self-hosted single-binary Blood HTTP/WebSocket server (`PORT`, `BLOOD_NOTES_DB`, `BLOOD_NOTES_TOKEN`).
All endpoints except `/health` require `Authorization: Bearer <token>`.

- `GET /health` → `200 {"ok": true, "version": "0.1.0"}`
- `POST /api/sync` — Request: `{ "device_id": str, "since_seq": i64, "ops": [SyncOp] }`
  - Deduplicates by `op_id`, assigns monotonic `seq`, applies LWW to server's `bsqlite` materialized tables (`notes`, `blocks`, `note_tags`) so remote `/mcp` always sees live state, broadcasts a tiny `{"type": "sync_available", "seq": N}` notification to connected WebSocket clients, and returns `{ "server_seq": i64, "acked_op_ids": [str], "ops": [SyncOp] }` (all ops with `seq > since_seq` from other devices).
- `GET /ws` — WebSocket upgrade (auth via `Authorization: Bearer` header or `?token=` query param). Receives real-time `sync_available` wakeups so Mac & Android pull within milliseconds.
- `POST /mcp` — Streamable HTTP JSON-RPC 2.0 MCP endpoint operating directly on the server's `bsqlite` DB (emitting `sync_ops` with `device_id: "mcp-server"` + broadcasting WS wakeups so connected devices update live!).

---

## 5. MCP Connector (`blood/mcp` & `/mcp`)

JSON-RPC 2.0 MCP protocol (`2025-03-26` / `2024-11-05` compatible: `initialize`, `notifications/initialized`, `tools/list`, `tools/call`).

Tools exposed (identical across local `stdio` and remote HTTP `/mcp`):
- `list_notes` — filter by optional `tag`, `kind`, `trashed`
- `search_notes` — fuzzy search across notes & lists
- `get_note` — read note metadata, tags, blocks, and rendered Markdown
- `list_tags` — list all `#tags` with note counts
- `create_note` — create a note from title + optional Markdown body
- `create_list` — create a to-do list / checklist from title + initial items array
- `update_note` — update title, pinned state, or replace Markdown body
- `append_blocks` — append Markdown/blocks to an existing note
- `add_todo_items` — append one or more checkable items to a note/list
- `toggle_todo_item` — toggle/set a todo item by block ID or substring match within a note
- `trash_note` — soft-delete a note into Trash (never hard-deletes)

---

## 6. Design System (`shadcn-geist` + Blood Crimson)

### Palette Tokens

[The native theme](app/src/theme.rs) defines the colors for both appearances.

| Token | Light Mode | Dark Mode | Usage |
|---|---|---|---|
| `canvas` | `#faf8f3` | `#11100e` | Writing surface and phone background |
| `sidebar` | `#f3efe6` | `#090909` | Desktop note list |
| `surface` | `#eee9de` | `#191816` | Code blocks and hover fills |
| `surface_hover` | `#e5dfd2` | `#24221f` | Selected note and active palette row |
| `ink` | `#171614` | `#efede7` | Titles and body text |
| `ink_muted` | `#4a463f` | `#a8a195` | Previews and secondary controls |
| `ink_subtle` | `#524d45` | `#968f83` | Timestamps, hints and finished items |
| `border` | `#e2dcd0` | `#23211e` | Hairline dividers |
| `checkbox_border` | `#4a463fa8` | `#a8a19599` | Unchecked boxes |
| `primary_bg` | `#171614` | `#efede7` | Primary actions |
| `primary_fg` | `#faf8f3` | `#090909` | Text and icons on primary actions |
| `accent_red` | `#dc1f3a` | `#dc1f3a` | Ink drop, caret and active pin |
| `accent_red_soft` | `#dc1f3a18` | `#dc1f3a26` | Destructive hover tint |
| `accent_warm` | `#d1bc8c` | `#d1bc8c` | Quote rule |
| `accent_warm_ink` | `#695328` | `#d1bc8c` | Tags, links, list progress and completion check |
| `error_text` | `#c41832` | `#ff4258` | Errors and destructive actions |

### Typography, Geometry & Layout

- **Body text** uses Geist Sans at 16pt on 26pt lines on desktop and 18pt on 28pt lines on phones. Code uses Geist Mono. A new note starts with an editable heading. Its “Untitled” hint and caret match the size of the first word.
- **Spacing** follows a 4pt grid. Controls use 4pt, 6pt or 8pt corners, and the inset desktop page uses 18pt continuous corners concentric with Apple Notes' 26pt macOS Tahoe outer window corner across the 8pt frame inset.
- **On desktop**, a collapsible 276pt sidebar sits beside a centered writing column up to 680pt wide. The empty page pairs New Note and New List with their shortcuts. Once the library contains notes, it also offers Search (⌘K).
- **Below 720pt**, the library and editor occupy separate panes with 20pt side margins. A single menu switches views and filters by tag. Sync, theme and creation controls stay at the bottom. Touch targets are at least 44pt.
- **Note rows** pair the title with the edit time on the first line. The second shows a body preview, a search match or checklist progress. A matching heading leaves the preview visible so notes with the same title remain distinguishable.
- **Checklists** show tags below the title. The entry field aligns with the items and stays above the phone keyboard. Add appears when there is text to submit. Collapsing finished items hides their bulk actions. Checking the last item turns the section heading into “All done” with a small gold check.
