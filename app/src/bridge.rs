//! Core bridge implementing the DESIGN.md Section 3 JSON command protocol.
//!
//! Provides a thread-safe `CoreClient` trait (`Send + Sync`) with two backends:
//! - `BloodFfiCore`: dynamically loads `libblood_notes_core.so` / `.dylib` via `libloading`,
//!   managing per-thread `blood_thread_enter`/`blood_thread_leave` guards and trap diagnostics.
//! - `InMemoryCore`: full local implementation of all 20 ops with identical JSON shapes for
//!   instant headless tests and deterministic demo snapshots.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// Wire & Domain Types (matching blood/core/models.blood & dispatch.blood)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteSummary {
    pub id: String,
    pub kind: String, // "note" | "list"
    pub title: String,
    pub pinned: bool,
    pub trashed: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub todo_total: i64,
    #[serde(default)]
    pub todo_done: i64,
    #[serde(default)]
    pub preview: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlockItem {
    pub id: String,
    pub note_id: String,
    pub position: String,
    pub block_type: String,
    pub content: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub indent: i64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub hlc: String,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub props_json: String,
}

/// Flat note object returned by `get_note`, `create_note`, and `replace_note_blocks`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub pinned: bool,
    pub trashed: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub hlc: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub todo_total: i64,
    #[serde(default)]
    pub todo_done: i64,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub blocks: Vec<BlockItem>,
}

impl NoteDetail {
    /// Applies updated metadata from `update_note_meta` without discarding loaded blocks.
    pub fn apply_summary(&mut self, s: NoteSummary) {
        self.kind = s.kind;
        self.title = s.title;
        self.pinned = s.pinned;
        self.trashed = s.trashed;
        self.created_at = s.created_at;
        self.updated_at = s.updated_at;
        self.hlc = s.hlc;
        self.tags = s.tags;
        self.todo_total = s.todo_total;
        self.todo_done = s.todo_done;
        self.preview = s.preview;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagCount {
    pub tag: String,
    pub count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    #[serde(flatten)]
    pub note: NoteSummary,
    #[serde(default)]
    pub score: i64,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub block_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClearedResult {
    pub cleared: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UncheckedResult {
    pub unchecked: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PurgedResult {
    pub purged: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SyncConfig {
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub auth_token: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub last_server_seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncOp {
    #[serde(default)]
    pub seq: i64,
    pub op_id: String,
    pub device_id: String,
    pub hlc: String,
    pub entity_type: String,
    pub entity_id: String,
    pub payload_json: String,
}

/// Output of `sync_prepare_push`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncPushPayload {
    pub since_seq: i64,
    #[serde(default)]
    pub ops: Vec<SyncOp>,
}

/// Body of `POST /api/sync`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncRequest {
    pub device_id: String,
    #[serde(default)]
    pub since_seq: i64,
    #[serde(default)]
    pub ops: Vec<SyncOp>,
}

/// Reply to `POST /api/sync` and `params` of `sync_apply_pull`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PullPayload {
    pub server_seq: i64,
    #[serde(default)]
    pub acked_op_ids: Vec<String>,
    #[serde(default)]
    pub ops: Vec<SyncOp>,
}

/// Output of `sync_apply_pull` (`PullResult` in `blood/core/models.blood`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncPullResponse {
    #[serde(default)]
    pub applied: i64,
    #[serde(default)]
    pub acked: i64,
    pub last_server_seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ListNotesParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewBlockInput {
    pub block_type: String,
    pub content: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub indent: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub props_json: String,
}

impl NewBlockInput {
    pub fn paragraph(content: impl Into<String>) -> Self {
        Self::typed("paragraph", content)
    }

    pub fn typed(block_type: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            block_type: block_type.into(),
            content: content.into(),
            checked: false,
            indent: 0,
            props_json: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpsertBlockParams {
    pub note_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    pub block_type: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub props_json: Option<String>,
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum ExpectedText<'a> {
    /// Debounced local edit: succeeds if the note is not trashed and either the HLC still matches
    /// `base_hlc` OR the live text still equals `base_text` (and for blocks, the block is not a
    /// divider and still has `base_block_type`), so non-text remote changes like pin, check-off,
    /// indent, or reorder merge cleanly instead of discarding local typing or writing into a divider.
    PendingBaseline {
        was_list: bool,
        base_hlc: &'a str,
        base_text: &'a str,
        base_block_type: &'a str,
    },
    /// Flushed local edit: live row must not be trashed/deleted and its text must still equal this.
    FlushedText { text: &'a str, was_list: bool },
}

impl ExpectedText<'_> {
    fn can_edit(self, note: &NoteDetail) -> bool {
        let (Self::PendingBaseline { was_list, .. } | Self::FlushedText { was_list, .. }) = self;
        !note.trashed && (note.kind == "list") == was_list
    }
}

#[derive(Clone, Debug)]
pub enum CasOutcome<T> {
    Applied(T),
    /// Live core diverged (trashed, deleted, or modified on another device).
    Stale,
}

/// Precondition verified against live `get_note` state under the single core mutex before any
/// write in an [`AtomicBlockPlan`].
#[derive(Clone, Debug)]
pub enum BlockGuard {
    /// Editing a list must not quietly add rows to a remotely converted note.
    List,
    /// Full document row, ignoring only its clock. A rollback can advance the clock
    /// while restoring the exact original content and metadata.
    Unchanged(BlockItem),
    /// Block must currently exist among live (non-deleted) blocks.
    Exists(String),
    /// Block must NOT currently exist among live blocks (prevents overwriting a remotely restored block).
    Absent(String),
    /// Block must exist and still have the same HLC (falls back to existence if either HLC is empty).
    MatchesHlc { id: String, hlc: String },
    /// Block must exist, NOT be a divider, and either still have `hlc` OR still have the original
    /// pre-typing `(block_type, content)` so non-text remote updates merge cleanly.
    MatchesBaseline {
        id: String,
        hlc: String,
        block_type: String,
        content: String,
    },
    /// Block must exist with matching `block_type` and `content`.
    MatchesText {
        id: String,
        block_type: String,
        content: String,
    },
    /// Block must exist with matching `block_type`, `content`, `checked`, and `indent`.
    MatchesState {
        id: String,
        block_type: String,
        content: String,
        checked: bool,
        indent: i64,
    },
    /// Block must exist with matching `block_type`, `checked`, and `indent` (content may have changed).
    MatchesFormat {
        id: String,
        block_type: String,
        checked: bool,
        indent: i64,
    },
    /// Block must exist with matching `block_type`, `content`, `checked`, `indent`, and `position`.
    MatchesExact {
        id: String,
        block_type: String,
        content: String,
        checked: bool,
        indent: i64,
        position: String,
    },
}

/// Optional live-metadata merge directives applied inside an [`AtomicBlockPlan`] transaction
/// after guards pass (e.g. preserving live position/checked/indent when a non-text remote change
/// landed during debounce, or positioning newly inserted blocks after the live target).
#[derive(Clone, Debug, Default)]
pub struct BaselineMerge {
    pub target_id: String,
    pub preserve_position: bool,
    pub preserve_checked: bool,
    pub preserve_indent: bool,
    pub indent_delta: Option<i64>,
    pub insert_after_target: bool,
    /// Upsert index (in `plan.upserts`) whose `checked` inherits live `target.checked` inside the tx.
    pub inherit_checked_at: Option<usize>,
    /// Copy live `target.indent` onto newly inserted (`id: None`) item/matching blocks.
    pub inherit_indent_on_insert: bool,
}

/// Multi-block read-validate-write plan executed atomically under the core mutex & SQLite tx.
#[derive(Clone, Debug)]
pub struct AtomicBlockPlan {
    pub note_id: String,
    pub guards: Vec<BlockGuard>,
    pub upserts: Vec<UpsertBlockParams>,
    pub deletes: Vec<String>,
    pub baseline_merge: Option<BaselineMerge>,
}

/// Committed result of an [`AtomicBlockPlan`] (all upserted blocks as actually written in the tx,
/// plus the pre-mutation live target block when `baseline_merge` was requested).
#[derive(Clone, Debug)]
pub struct AtomicPlanResult {
    pub upserted: Vec<BlockItem>,
    pub prev_target: Option<BlockItem>,
}

/// Builds an [`UpsertBlockParams`] carrying every field of `block`.
pub fn block_to_upsert_params(block: &BlockItem) -> UpsertBlockParams {
    UpsertBlockParams {
        note_id: block.note_id.clone(),
        id: Some(block.id.clone()),
        position: Some(block.position.clone()),
        block_type: block.block_type.clone(),
        content: block.content.clone(),
        checked: Some(block.checked),
        indent: Some(block.indent),
        props_json: Some(block.props_json.clone()),
    }
}

// ============================================================================
// CoreClient Trait (Send + Sync for UI + Background SyncWorker Sharing)
// ============================================================================

fn call_typed_with<T: for<'de> Deserialize<'de>>(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    op: &str,
    params: Value,
) -> Result<T, String> {
    let req = json!({ "op": op, "params": params }).to_string();
    let raw = call_raw(&req)?;
    let env: Envelope = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid core JSON response for {op}: {e} (raw: {raw})"))?;
    if !env.ok {
        return Err(env.error.unwrap_or_else(|| format!("{op} failed")));
    }
    serde_json::from_value(env.data)
        .map_err(|e| format!("failed to decode response data for {op}: {e}"))
}

fn call_typed<T: for<'de> Deserialize<'de>>(
    client: &(impl CoreClient + ?Sized),
    op: &str,
    params: Value,
) -> Result<T, String> {
    call_typed_with(|req| client.call_raw(req), op, params)
}

fn run_cas_update_title(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    new_title: &str,
    expected: ExpectedText<'_>,
) -> Result<CasOutcome<NoteSummary>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if !expected.can_edit(&live) {
        return Ok(CasOutcome::Stale);
    }
    let stale = match expected {
        ExpectedText::PendingBaseline {
            base_hlc,
            base_text,
            ..
        } => {
            !base_hlc.is_empty()
                && !live.hlc.is_empty()
                && live.hlc != base_hlc
                && live.title != base_text
        }
        ExpectedText::FlushedText { text: from, .. } => live.title != from,
    };
    if stale {
        return Ok(CasOutcome::Stale);
    }
    let summary: NoteSummary = call_typed_with(
        &mut call_raw,
        "update_note_meta",
        json!({ "id": note_id, "title": new_title }),
    )?;
    Ok(CasOutcome::Applied(summary))
}

fn run_cas_upsert_block(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    block_id: &str,
    new_content: &str,
    expected: ExpectedText<'_>,
) -> Result<CasOutcome<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if !expected.can_edit(&live) {
        return Ok(CasOutcome::Stale);
    }
    let Some(live_blk) = live.blocks.into_iter().find(|b| b.id == block_id) else {
        return Ok(CasOutcome::Stale);
    };
    if live_blk.block_type == "divider" {
        return Ok(CasOutcome::Stale);
    }
    let stale = match expected {
        ExpectedText::PendingBaseline {
            base_hlc,
            base_text,
            base_block_type,
            ..
        } => {
            !base_hlc.is_empty()
                && !live_blk.hlc.is_empty()
                && live_blk.hlc != base_hlc
                && (live_blk.content != base_text
                    || (!base_block_type.is_empty() && live_blk.block_type != base_block_type))
        }
        ExpectedText::FlushedText { text: from, .. } => live_blk.content != from,
    };
    if stale {
        return Ok(CasOutcome::Stale);
    }
    let params = UpsertBlockParams {
        note_id: live_blk.note_id,
        id: Some(live_blk.id),
        position: Some(live_blk.position),
        block_type: live_blk.block_type,
        content: new_content.to_string(),
        checked: Some(live_blk.checked),
        indent: Some(live_blk.indent),
        props_json: Some(live_blk.props_json),
    };
    let saved: BlockItem = call_typed_with(
        &mut call_raw,
        "upsert_block",
        serde_json::to_value(&params).unwrap_or_else(|_| json!({})),
    )?;
    Ok(CasOutcome::Applied(saved))
}

fn run_delete_block_if_empty_paragraph(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    block_id: &str,
) -> Result<Option<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(None);
    }
    let Some(blk) = live.blocks.into_iter().find(|b| b.id == block_id) else {
        return Ok(None);
    };
    if blk.block_type != "paragraph" || !blk.content.is_empty() || blk.checked || blk.indent != 0 {
        return Ok(None);
    }
    let _: BlockItem =
        call_typed_with(&mut call_raw, "delete_block", json!({ "id": block_id }))?;
    Ok(Some(blk))
}

fn run_restore_block_if_absent(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    params: &UpsertBlockParams,
) -> Result<Option<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(
        &mut call_raw,
        "get_note",
        json!({ "id": params.note_id }),
    )?;
    if live.trashed {
        return Ok(None);
    }
    if let Some(id) = &params.id
        && live.blocks.iter().any(|b| b.id == *id)
    {
        return Ok(None);
    }
    let saved: BlockItem = call_typed_with(
        &mut call_raw,
        "upsert_block",
        serde_json::to_value(params).unwrap_or_else(|_| json!({})),
    )?;
    Ok(Some(saved))
}

fn run_restore_absent_blocks(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    items: &[UpsertBlockParams],
) -> Result<Vec<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(Vec::new());
    }
    let mut restored: Vec<BlockItem> = Vec::new();
    for params in items {
        if let Some(id) = &params.id
            && live.blocks.iter().any(|b| b.id == *id)
        {
            continue;
        }
        let saved: BlockItem = match call_typed_with(
            &mut call_raw,
            "upsert_block",
            serde_json::to_value(params).unwrap_or_else(|_| json!({})),
        ) {
            Ok(b) => b,
            Err(err) => {
                for prev in &restored {
                    let _: Result<BlockItem, _> = call_typed_with(
                        &mut call_raw,
                        "delete_block",
                        json!({ "id": prev.id }),
                    );
                }
                return Err(err);
            }
        };
        restored.push(saved);
    }
    Ok(restored)
}

fn run_delete_matching_blocks(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    expected: &[BlockItem],
) -> Result<Vec<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(Vec::new());
    }
    let to_delete: Vec<BlockItem> = expected
        .iter()
        .filter_map(|exp| {
            live.blocks.iter().find(|b| {
                b.id == exp.id
                    && b.block_type == exp.block_type
                    && b.content == exp.content
                    && b.checked == exp.checked
                    && b.indent == exp.indent
                    && b.position == exp.position
            })
        })
        .cloned()
        .collect();
    let mut deleted = Vec::new();
    for item in to_delete {
        if let Err(err) = call_typed_with::<BlockItem>(
            &mut call_raw,
            "delete_block",
            json!({ "id": item.id }),
        ) {
            for prev in &deleted {
                let p = block_to_upsert_params(prev);
                let _: Result<BlockItem, _> = call_typed_with(
                    &mut call_raw,
                    "upsert_block",
                    serde_json::to_value(&p).unwrap_or_else(|_| json!({})),
                );
            }
            return Err(err);
        }
        deleted.push(item);
    }
    Ok(deleted)
}

fn run_save_document(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    plan: &AtomicBlockPlan,
    base_title: &str,
    title: &str,
) -> Result<Option<NoteDetail>, String> {
    if run_apply_atomic_block_plan(&mut call_raw, plan, Some((base_title, title)))?.is_none() {
        return Ok(None);
    }
    // Include concurrent edits to untouched paragraphs in the editor's next baseline.
    call_typed_with(&mut call_raw, "get_note", json!({ "id": plan.note_id })).map(Some)
}

fn run_apply_atomic_block_plan(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    plan: &AtomicBlockPlan,
    document: Option<(&str, &str)>,
) -> Result<Option<AtomicPlanResult>, String> {
    let live: NoteDetail =
        call_typed_with(&mut call_raw, "get_note", json!({ "id": plan.note_id }))?;
    if live.trashed || document.is_some_and(|(base, title)| {
        live.kind != "note" || (title != base && live.title != base && live.title != title)
    }) {
        return Ok(None);
    }
    for guard in &plan.guards {
        let ok = match guard {
            BlockGuard::List => live.kind == "list",
            BlockGuard::Unchanged(old) => live.blocks.iter().any(|b| {
                b.id == old.id && b.position == old.position && b.block_type == old.block_type
                    && b.content == old.content && b.checked == old.checked
                    && b.indent == old.indent && b.props_json == old.props_json
            }),
            BlockGuard::Exists(id) => live.blocks.iter().any(|b| b.id == *id),
            BlockGuard::Absent(id) => live.blocks.iter().all(|b| b.id != *id),
            BlockGuard::MatchesHlc { id, hlc } => live.blocks.iter().any(|b| {
                b.id == *id && (hlc.is_empty() || b.hlc.is_empty() || b.hlc == *hlc)
            }),
            BlockGuard::MatchesBaseline {
                id,
                hlc,
                block_type,
                content,
            } => live.blocks.iter().any(|b| {
                b.id == *id
                    && b.block_type != "divider"
                    && (hlc.is_empty()
                        || b.hlc.is_empty()
                        || b.hlc == *hlc
                        || (b.block_type == *block_type && b.content == *content))
            }),
            BlockGuard::MatchesText {
                id,
                block_type,
                content,
            } => live
                .blocks
                .iter()
                .any(|b| b.id == *id && b.block_type == *block_type && b.content == *content),
            BlockGuard::MatchesState {
                id,
                block_type,
                content,
                checked,
                indent,
            } => live.blocks.iter().any(|b| {
                b.id == *id
                    && b.block_type == *block_type
                    && b.content == *content
                    && b.checked == *checked
                    && b.indent == *indent
            }),
            BlockGuard::MatchesFormat {
                id,
                block_type,
                checked,
                indent,
            } => live.blocks.iter().any(|b| {
                b.id == *id
                    && b.block_type == *block_type
                    && b.checked == *checked
                    && b.indent == *indent
            }),
            BlockGuard::MatchesExact {
                id,
                block_type,
                content,
                checked,
                indent,
                position,
            } => live.blocks.iter().any(|b| {
                b.id == *id
                    && b.block_type == *block_type
                    && b.content == *content
                    && b.checked == *checked
                    && b.indent == *indent
                    && b.position == *position
            }),
        };
        if !ok {
            return Ok(None);
        }
    }

    // Track applied writes so an intermediate error rolls back cleanly (for InMemoryCore / FailingCore;
    // BloodFfiCore also rolls back the entire SQLite BEGIN IMMEDIATE transaction).
    enum UndoWrite {
        Restore(BlockItem),
        Delete(String),
    }
    let mut rollback: Vec<UndoWrite> = Vec::new();
    let mut upserted: Vec<BlockItem> = Vec::new();
    let rollback_all = |call_raw: &mut dyn FnMut(&str) -> Result<String, String>,
                        ops: Vec<UndoWrite>| {
        for op in ops.into_iter().rev() {
            match op {
                UndoWrite::Restore(prev) => {
                    let p = block_to_upsert_params(&prev);
                    let _: Result<BlockItem, _> = call_typed_with(
                        &mut *call_raw,
                        "upsert_block",
                        serde_json::to_value(&p).unwrap_or_else(|_| json!({})),
                    );
                }
                UndoWrite::Delete(id) => {
                    let _: Result<BlockItem, _> =
                        call_typed_with(&mut *call_raw, "delete_block", json!({ "id": id }));
                }
            }
        }
    };

    // Resolve live target & neighbor when `baseline_merge` is set.
    let (prev_target, live_next) = if let Some(merge) = &plan.baseline_merge {
        let idx = live.blocks.iter().position(|b| b.id == merge.target_id);
        let tgt = idx.and_then(|i| live.blocks.get(i).cloned());
        let nxt = idx
            .and_then(|i| live.blocks.get(i + 1))
            .map(|b| (b.id.clone(), b.position.clone()));
        (tgt, nxt)
    } else {
        (None, None)
    };
    let mut prev_insert_pos = prev_target.as_ref().map(|b| b.position.clone());
    let mut prev_insert_id = prev_target.as_ref().map(|b| b.id.clone());

    for (upsert_idx, orig_params) in plan.upserts.iter().enumerate() {
        let mut params = orig_params.clone();
        let mut needs_live_reorder = false;
        if let (Some(merge), Some(tgt)) = (&plan.baseline_merge, &prev_target) {
            if params.id.as_deref() == Some(merge.target_id.as_str()) {
                if merge.preserve_position {
                    params.position = Some(tgt.position.clone());
                }
                if merge.preserve_checked {
                    params.checked = Some(tgt.checked);
                }
                if let Some(delta) = merge.indent_delta {
                    params.indent = Some((tgt.indent + delta).clamp(0, 3));
                } else if merge.preserve_indent {
                    params.indent = Some(tgt.indent);
                }
            } else if params.id.is_none() && merge.insert_after_target {
                if merge.inherit_checked_at == Some(upsert_idx) {
                    params.checked = Some(tgt.checked);
                }
                if merge.inherit_indent_on_insert && params.indent.is_none() {
                    params.indent = Some(tgt.indent);
                }
                if let Some((_, next_pos)) = &live_next {
                    let mid = position_between(prev_insert_pos.as_deref(), Some(next_pos));
                    if mid.is_none() {
                        needs_live_reorder = true;
                    }
                    prev_insert_pos = mid.clone();
                    params.position = mid;
                } else {
                    params.position = None;
                }
            }
        }

        let prev = params
            .id
            .as_deref()
            .and_then(|id| live.blocks.iter().find(|b| b.id == id))
            .cloned();
        let mut saved: BlockItem = match call_typed_with(
            &mut call_raw,
            "upsert_block",
            serde_json::to_value(&params).unwrap_or_else(|_| json!({})),
        ) {
            Ok(b) => b,
            Err(err) => {
                rollback_all(&mut call_raw, rollback);
                return Err(err);
            }
        };
        rollback.push(match prev {
            Some(old) => UndoWrite::Restore(old),
            None => UndoWrite::Delete(saved.id.clone()),
        });
        if needs_live_reorder {
            let mut rp = json!({ "id": saved.id });
            if let Some(aid) = &prev_insert_id {
                rp["after_id"] = json!(aid);
            }
            if let Some((bid, _)) = &live_next {
                rp["before_id"] = json!(bid);
            }
            saved = match call_typed_with(&mut call_raw, "reorder_block", rp) {
                Ok(b) => b,
                Err(err) => {
                    rollback_all(&mut call_raw, rollback);
                    return Err(err);
                }
            };
        }
        if orig_params.id.is_none()
            && plan
                .baseline_merge
                .as_ref()
                .is_some_and(|m| m.insert_after_target)
        {
            prev_insert_pos = Some(saved.position.clone());
            prev_insert_id = Some(saved.id.clone());
        }
        upserted.push(saved);
    }
    for id in &plan.deletes {
        let prev = live.blocks.iter().find(|b| b.id == *id).cloned();
        if let Err(err) =
            call_typed_with::<BlockItem>(&mut call_raw, "delete_block", json!({ "id": id }))
        {
            rollback_all(&mut call_raw, rollback);
            return Err(err);
        }
        if let Some(old) = prev {
            rollback.push(UndoWrite::Restore(old));
        }
    }
    if let Some((base, title)) = document
        && title != base && title != live.title
        && let Err(err) = call_typed_with::<NoteSummary>(
            &mut call_raw, "update_note_meta", json!({ "id": plan.note_id, "title": title }),
        )
    {
        rollback_all(&mut call_raw, rollback);
        return Err(err);
    }
    Ok(Some(AtomicPlanResult {
        upserted,
        prev_target,
    }))
}

/// Recorded type/check transition for one block in `ConvertKind` undo/redo:
/// `(block_id, prev_type, prev_checked, after_type, after_checked)`.
pub type KindBlockDelta = (String, String, bool, String, bool);

/// Confirming Empty Trash must never also erase notes that arrived afterwards.
/// Compare the exact membership under the same lock as the purge.
fn run_empty_confirmed_trash(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    expected: &BTreeSet<String>,
) -> Result<Option<PurgedResult>, String> {
    let rows: Vec<NoteSummary> =
        call_typed_with(&mut call_raw, "list_notes", json!({ "trashed": true }))?;
    if expected.is_empty() || rows.len() != expected.len()
        || rows.iter().any(|note| !expected.contains(&note.id))
    {
        return Ok(None);
    }
    call_typed_with(&mut call_raw, "purge_trash", json!({})).map(Some)
}

fn run_convert_note_kind_atomic(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    target_kind: &str,
    expected_kind: &str,
    restore_types: Option<&[KindBlockDelta]>,
) -> Result<Option<(NoteSummary, Vec<KindBlockDelta>)>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed || live.kind != expected_kind {
        return Ok(None);
    }
    let mut changed: Vec<BlockItem> = Vec::new();
    let mut inverse_types: Vec<KindBlockDelta> = Vec::new();
    let rollback_blocks =
        |call_raw: &mut dyn FnMut(&str) -> Result<String, String>, blocks: &[BlockItem]| {
            for prev in blocks.iter().rev() {
                let p = block_to_upsert_params(prev);
                let _: Result<BlockItem, _> = call_typed_with(
                    &mut *call_raw,
                    "upsert_block",
                    serde_json::to_value(&p).unwrap_or_else(|_| json!({})),
                );
            }
        };

    match restore_types {
        None => {
            if target_kind == "list" {
                for b in &live.blocks {
                    if matches!(b.block_type.as_str(), "paragraph" | "bullet" | "numbered")
                        && !b.content.trim().is_empty()
                    {
                        let next = BlockItem {
                            block_type: "todo".to_string(),
                            checked: false,
                            ..b.clone()
                        };
                        let p = block_to_upsert_params(&next);
                        if let Err(err) = call_typed_with::<BlockItem>(
                            &mut call_raw,
                            "upsert_block",
                            serde_json::to_value(&p).unwrap_or_else(|_| json!({})),
                        ) {
                            rollback_blocks(&mut call_raw, &changed);
                            return Err(err);
                        }
                        inverse_types.push((
                            b.id.clone(),
                            b.block_type.clone(),
                            b.checked,
                            "todo".to_string(),
                            false,
                        ));
                        changed.push(b.clone());
                    }
                }
            }
        }
        Some(prev_types) => {
            for (bid, prev_type, prev_checked, expected_type, expected_checked) in prev_types {
                // Only revert blocks whose type and completion still match what the conversion
                // produced, so remote check-offs or type changes are never destroyed.
                if let Some(b) = live
                    .blocks
                    .iter()
                    .find(|b| {
                        b.id == *bid
                            && b.block_type == *expected_type
                            && b.checked == *expected_checked
                    })
                {
                    let next = BlockItem {
                        block_type: prev_type.clone(),
                        checked: *prev_checked,
                        ..b.clone()
                    };
                    let p = block_to_upsert_params(&next);
                    if let Err(err) = call_typed_with::<BlockItem>(
                        &mut call_raw,
                        "upsert_block",
                        serde_json::to_value(&p).unwrap_or_else(|_| json!({})),
                    ) {
                        rollback_blocks(&mut call_raw, &changed);
                        return Err(err);
                    }
                    inverse_types.push((
                        b.id.clone(),
                        b.block_type.clone(),
                        b.checked,
                        prev_type.clone(),
                        *prev_checked,
                    ));
                    changed.push(b.clone());
                }
            }
        }
    }

    let summary: NoteSummary = match call_typed_with(
        &mut call_raw,
        "update_note_meta",
        json!({ "id": note_id, "kind": target_kind }),
    ) {
        Ok(s) => s,
        Err(err) => {
            rollback_blocks(&mut call_raw, &changed);
            return Err(err);
        }
    };
    Ok(Some((summary, inverse_types)))
}

fn run_clear_completed_atomic(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
) -> Result<Vec<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(Vec::new());
    }
    let cleared: Vec<BlockItem> = live
        .blocks
        .into_iter()
        .filter(|b| b.block_type == "todo" && b.checked)
        .collect();
    if cleared.is_empty() {
        return Ok(Vec::new());
    }
    let _: ClearedResult =
        call_typed_with(&mut call_raw, "clear_completed", json!({ "note_id": note_id }))?;
    Ok(cleared)
}

fn run_uncheck_all_atomic(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
) -> Result<Vec<String>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = live
        .blocks
        .into_iter()
        .filter(|b| b.block_type == "todo" && b.checked)
        .map(|b| b.id)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let _: UncheckedResult =
        call_typed_with(&mut call_raw, "uncheck_all", json!({ "note_id": note_id }))?;
    Ok(ids)
}

fn run_toggle_todo_if_needed(
    mut call_raw: impl FnMut(&str) -> Result<String, String>,
    note_id: &str,
    block_id: &str,
    target_checked: bool,
) -> Result<Option<BlockItem>, String> {
    let live: NoteDetail = call_typed_with(&mut call_raw, "get_note", json!({ "id": note_id }))?;
    if live.trashed {
        return Ok(None);
    }
    let Some(blk) = live.blocks.into_iter().find(|b| b.id == block_id) else {
        return Ok(None);
    };
    if blk.block_type != "todo" || blk.checked == target_checked {
        return Ok(None);
    }
    let updated: BlockItem = call_typed_with(
        &mut call_raw,
        "toggle_todo",
        json!({ "id": block_id, "checked": target_checked }),
    )?;
    Ok(Some(updated))
}

pub trait CoreClient: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn call_raw(&self, req_json: &str) -> Result<String, String>;

    fn list_notes(&self, params: &ListNotesParams) -> Result<Vec<NoteSummary>, String> {
        call_typed(
            self,
            "list_notes",
            serde_json::to_value(params).unwrap_or_else(|_| json!({})),
        )
    }

    fn get_note(&self, id: &str) -> Result<NoteDetail, String> {
        call_typed(self, "get_note", json!({ "id": id }))
    }

    fn create_note(
        &self,
        title: &str,
        kind: &str,
        blocks: Option<Vec<NewBlockInput>>,
        pinned: bool,
    ) -> Result<NoteDetail, String> {
        let mut p = json!({ "title": title, "kind": kind, "pinned": pinned });
        if let Some(b) = blocks {
            p["blocks"] = serde_json::to_value(b).unwrap_or_else(|_| json!([]));
        }
        call_typed(self, "create_note", p)
    }

    fn update_note_meta(
        &self,
        id: &str,
        title: Option<&str>,
        pinned: Option<bool>,
        trashed: Option<bool>,
        kind: Option<&str>,
    ) -> Result<NoteSummary, String> {
        let mut p = json!({ "id": id });
        if let Some(t) = title {
            p["title"] = json!(t);
        }
        if let Some(pin) = pinned {
            p["pinned"] = json!(pin);
        }
        if let Some(tr) = trashed {
            p["trashed"] = json!(tr);
        }
        if let Some(k) = kind {
            p["kind"] = json!(k);
        }
        call_typed(self, "update_note_meta", p)
    }

    fn upsert_block(&self, params: &UpsertBlockParams) -> Result<BlockItem, String> {
        call_typed(
            self,
            "upsert_block",
            serde_json::to_value(params).unwrap_or_else(|_| json!({})),
        )
    }

    fn delete_block(&self, id: &str) -> Result<BlockItem, String> {
        call_typed(self, "delete_block", json!({ "id": id }))
    }

    fn reorder_block(
        &self,
        id: &str,
        after_id: Option<&str>,
        before_id: Option<&str>,
    ) -> Result<BlockItem, String> {
        let mut p = json!({ "id": id });
        if let Some(a) = after_id {
            p["after_id"] = json!(a);
        }
        if let Some(b) = before_id {
            p["before_id"] = json!(b);
        }
        call_typed(self, "reorder_block", p)
    }

    fn toggle_todo(&self, id: &str, checked: Option<bool>) -> Result<BlockItem, String> {
        let mut p = json!({ "id": id });
        if let Some(c) = checked {
            p["checked"] = json!(c);
        }
        call_typed(self, "toggle_todo", p)
    }

    fn add_todo_items(&self, note_id: &str, items: &[String]) -> Result<Vec<BlockItem>, String> {
        call_typed(
            self,
            "add_todo_items",
            json!({ "note_id": note_id, "items": items }),
        )
    }

    fn clear_completed(&self, note_id: &str) -> Result<ClearedResult, String> {
        call_typed(self, "clear_completed", json!({ "note_id": note_id }))
    }

    fn uncheck_all(&self, note_id: &str) -> Result<UncheckedResult, String> {
        call_typed(self, "uncheck_all", json!({ "note_id": note_id }))
    }

    fn replace_note_blocks(&self, note_id: &str, markdown: &str) -> Result<NoteDetail, String> {
        call_typed(
            self,
            "replace_note_blocks",
            json!({ "note_id": note_id, "markdown": markdown }),
        )
    }

    fn export_markdown(&self, id: &str) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Out {
            markdown: String,
        }
        let out: Out = call_typed(self, "export_markdown", json!({ "id": id }))?;
        Ok(out.markdown)
    }

    fn list_tags(&self) -> Result<Vec<TagCount>, String> {
        call_typed(self, "list_tags", json!({}))
    }

    fn search_notes(&self, query: &str, limit: Option<i64>) -> Result<Vec<SearchHit>, String> {
        let mut p = json!({ "query": query });
        if let Some(l) = limit {
            p["limit"] = json!(l);
        }
        call_typed(self, "search_notes", p)
    }

    fn purge_trash(&self, id: Option<&str>) -> Result<PurgedResult, String> {
        let p = match id {
            Some(id) => json!({ "id": id }),
            None => json!({}),
        };
        call_typed(self, "purge_trash", p)
    }

    fn empty_confirmed_trash(
        &self, expected: &BTreeSet<String>,
    ) -> Result<Option<PurgedResult>, String> {
        run_empty_confirmed_trash(|req| self.call_raw(req), expected)
    }

    fn sync_get_config(&self) -> Result<SyncConfig, String> {
        call_typed(self, "sync_get_config", json!({}))
    }

    fn sync_patch_config(
        &self,
        server_url: Option<&str>,
        auth_token: Option<&str>,
        device_id: Option<&str>,
        last_server_seq: Option<i64>,
    ) -> Result<SyncConfig, String> {
        let mut p = json!({});
        if let Some(url) = server_url {
            p["server_url"] = json!(url.trim());
        }
        if let Some(tok) = auth_token {
            p["auth_token"] = json!(tok.trim());
        }
        if let Some(dev) = device_id
            && !dev.trim().is_empty()
        {
            p["device_id"] = json!(dev.trim());
        }
        if let Some(seq) = last_server_seq {
            p["last_server_seq"] = json!(seq);
        }
        call_typed(self, "sync_set_config", p)
    }

    fn sync_set_config(&self, cfg: &SyncConfig) -> Result<SyncConfig, String> {
        self.sync_patch_config(
            Some(&cfg.server_url),
            Some(&cfg.auth_token),
            if cfg.device_id.trim().is_empty() {
                None
            } else {
                Some(&cfg.device_id)
            },
            Some(cfg.last_server_seq),
        )
    }

    fn sync_prepare_push(&self) -> Result<SyncPushPayload, String> {
        call_typed(self, "sync_prepare_push", json!({}))
    }

    /// Run the predicate against the saved configuration under the same lock/transaction
    /// as the operation. Backends without atomic guards must not perform live HTTP sync.
    fn sync_prepare_push_if(
        &self,
        _current: &dyn Fn(&SyncConfig) -> bool,
    ) -> Result<Option<SyncPushPayload>, String> {
        Err("this backend does not support guarded sync".into())
    }

    fn sync_apply_pull_if(
        &self,
        _current: &dyn Fn(&SyncConfig) -> bool,
        _pull: &PullPayload,
    ) -> Result<Option<SyncPullResponse>, String> {
        Err("this backend does not support guarded sync".into())
    }

    fn sync_apply_pull(
        &self,
        server_seq: i64,
        acked_op_ids: &[String],
        ops: &[SyncOp],
    ) -> Result<SyncPullResponse, String> {
        call_typed(
            self,
            "sync_apply_pull",
            json!({
                "server_seq": server_seq,
                "acked_op_ids": acked_op_ids,
                "ops": ops,
            }),
        )
    }

    /// Atomically verifies `expected` against live core state and updates the note title.
    fn cas_update_title(
        &self,
        note_id: &str,
        new_title: &str,
        expected: ExpectedText<'_>,
    ) -> Result<CasOutcome<NoteSummary>, String> {
        run_cas_update_title(|req| self.call_raw(req), note_id, new_title, expected)
    }

    /// Atomically verifies `expected` against live core state and updates a block's content,
    /// preserving any concurrent metadata (position, type, checked, indent, props) from the core.
    fn cas_upsert_block(
        &self,
        note_id: &str,
        block_id: &str,
        new_content: &str,
        expected: ExpectedText<'_>,
    ) -> Result<CasOutcome<BlockItem>, String> {
        run_cas_upsert_block(
            |req| self.call_raw(req),
            note_id,
            block_id,
            new_content,
            expected,
        )
    }

    /// Atomically deletes `block_id` only if the note is not trashed and the block is still an
    /// empty unindented paragraph (never destroying remote content added to an inserted paragraph).
    fn delete_block_if_empty_paragraph(
        &self,
        note_id: &str,
        block_id: &str,
    ) -> Result<Option<BlockItem>, String> {
        run_delete_block_if_empty_paragraph(|req| self.call_raw(req), note_id, block_id)
    }

    /// Atomically restores a previously removed block only if the note is not trashed and the
    /// block is still absent (never overwriting a block restored/edited on another device).
    fn restore_block_if_absent(
        &self,
        params: &UpsertBlockParams,
    ) -> Result<Option<BlockItem>, String> {
        run_restore_block_if_absent(|req| self.call_raw(req), params)
    }

    /// Atomically restores each block in `items` that is still absent from live `note_id`
    /// (skipping any block that came back remotely with newer content).
    fn restore_absent_blocks(
        &self,
        note_id: &str,
        items: &[UpsertBlockParams],
    ) -> Result<Vec<BlockItem>, String> {
        run_restore_absent_blocks(|req| self.call_raw(req), note_id, items)
    }

    /// Atomically deletes only blocks in `expected` whose live type, content, checked state, and
    /// indent still match (never deleting items modified on another device).
    fn delete_matching_blocks(
        &self,
        note_id: &str,
        expected: &[BlockItem],
    ) -> Result<Vec<BlockItem>, String> {
        run_delete_matching_blocks(|req| self.call_raw(req), note_id, expected)
    }

    /// Atomically validates every guard in `plan` against live core state and applies all upserts
    /// and deletes under the single core mutex. Returns `Ok(None)` without writing if any guard fails,
    /// or `Ok(Some(upserted))` containing each newly upserted block in order.
    fn apply_atomic_block_plan(
        &self,
        plan: &AtomicBlockPlan,
    ) -> Result<Option<AtomicPlanResult>, String> {
        run_apply_atomic_block_plan(|req| self.call_raw(req), plan, None)
    }

    /// Validate the document, write its rows and derived title, and return the new
    /// baseline under one lock and, for the persistent backend, one transaction.
    fn save_document(
        &self, plan: &AtomicBlockPlan, base_title: &str, title: &str,
    ) -> Result<Option<NoteDetail>, String> {
        run_save_document(|req| self.call_raw(req), plan, base_title, title)
    }

    /// Atomically converts a note between `"note"` and `"list"` (or undoes a conversion) using
    /// only live blocks so remotely deleted blocks are never resurrected and partial failures roll back.
    fn convert_note_kind_atomic(
        &self,
        note_id: &str,
        target_kind: &str,
        expected_kind: &str,
        restore_types: Option<&[KindBlockDelta]>,
    ) -> Result<Option<(NoteSummary, Vec<KindBlockDelta>)>, String> {
        run_convert_note_kind_atomic(
            |req| self.call_raw(req),
            note_id,
            target_kind,
            expected_kind,
            restore_types,
        )
    }

    /// Atomically snapshots and clears live completed todos under the core mutex.
    fn clear_completed_atomic(&self, note_id: &str) -> Result<Vec<BlockItem>, String> {
        run_clear_completed_atomic(|req| self.call_raw(req), note_id)
    }

    /// Atomically snapshots and unchecks live completed todos under the core mutex.
    fn uncheck_all_atomic(&self, note_id: &str) -> Result<Vec<String>, String> {
        run_uncheck_all_atomic(|req| self.call_raw(req), note_id)
    }

    /// Atomically sets a to-do block to `target_checked` only if the note is not trashed and the
    /// block's live `checked` state differs (returning `Ok(None)` without writing or creating a
    /// phantom undo entry when another device already set it to `target_checked`).
    fn toggle_todo_if_needed(
        &self,
        note_id: &str,
        block_id: &str,
        target_checked: bool,
    ) -> Result<Option<BlockItem>, String> {
        run_toggle_todo_if_needed(|req| self.call_raw(req), note_id, block_id, target_checked)
    }

    /// Cheap lock-free fingerprint of the backing database files (used to detect external writers
    /// such as `blood-notes-mcp` without polling SQLite queries). Returns `None` for in-memory cores.
    fn external_change_stamp(&self) -> Option<u64> {
        None
    }
}

// ============================================================================
// BloodFfiCore (Dynamic libloading to libblood_notes_core)
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
mod ffi_impl {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::{CStr, c_char};
    use std::sync::OnceLock;

    struct BloodLibrary {
        _lib: libloading::Library,
        bn_open: unsafe extern "C" fn(*const u8, usize) -> i64,
        bn_close: unsafe extern "C" fn(i64) -> i32,
        bn_call: unsafe extern "C" fn(i64, *const u8, usize, *mut u8, usize) -> i64,
        bn_drain_out: unsafe extern "C" fn(i64, *mut u8, usize) -> i64,
        bn_version: unsafe extern "C" fn() -> i32,
        blood_thread_enter: Option<unsafe extern "C" fn() -> i32>,
        blood_thread_leave: Option<unsafe extern "C" fn()>,
        blood_last_trap_code: Option<unsafe extern "C" fn() -> i32>,
        blood_last_trap_msg: Option<unsafe extern "C" fn() -> *const c_char>,
    }

    // SAFETY: Loaded C ABI function pointers and the owning Library live for the
    // lifetime of any handle or thread registration that references this Arc.
    unsafe impl Send for BloodLibrary {}
    unsafe impl Sync for BloodLibrary {}

    impl BloodLibrary {
        fn load(path: &Path) -> Result<Arc<Self>, String> {
            let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<BloodLibrary>>>> = OnceLock::new();
            let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            let mut guard = cache
                .lock()
                .map_err(|_| "Blood library cache mutex poisoned".to_string())?;
            if let Some(existing) = guard.get(&key) {
                return Ok(Arc::clone(existing));
            }

            let loaded = unsafe {
                let lib = libloading::Library::new(&key).map_err(|e| {
                    format!(
                        "failed to load Blood core library {}: {e}",
                        path.display()
                    )
                })?;

                let bn_open = *lib
                    .get::<unsafe extern "C" fn(*const u8, usize) -> i64>(b"bn_open\0")
                    .map_err(|e| format!("missing symbol bn_open: {e}"))?;
                let bn_close = *lib
                    .get::<unsafe extern "C" fn(i64) -> i32>(b"bn_close\0")
                    .map_err(|e| format!("missing symbol bn_close: {e}"))?;
                let bn_call = *lib
                    .get::<unsafe extern "C" fn(i64, *const u8, usize, *mut u8, usize) -> i64>(
                        b"bn_call\0",
                    )
                    .map_err(|e| format!("missing symbol bn_call: {e}"))?;
                let bn_drain_out = *lib
                    .get::<unsafe extern "C" fn(i64, *mut u8, usize) -> i64>(b"bn_drain_out\0")
                    .map_err(|e| format!("missing symbol bn_drain_out: {e}"))?;
                let bn_version = *lib
                    .get::<unsafe extern "C" fn() -> i32>(b"bn_version\0")
                    .map_err(|e| format!("missing symbol bn_version: {e}"))?;

                let blood_thread_enter = lib
                    .get::<unsafe extern "C" fn() -> i32>(b"blood_thread_enter\0")
                    .ok()
                    .map(|s| *s);
                let blood_thread_leave = lib
                    .get::<unsafe extern "C" fn()>(b"blood_thread_leave\0")
                    .ok()
                    .map(|s| *s);
                let blood_last_trap_code = lib
                    .get::<unsafe extern "C" fn() -> i32>(b"blood_last_trap_code\0")
                    .ok()
                    .map(|s| *s);
                let blood_last_trap_msg = lib
                    .get::<unsafe extern "C" fn() -> *const c_char>(b"blood_last_trap_msg\0")
                    .ok()
                    .map(|s| *s);

                Arc::new(BloodLibrary {
                    _lib: lib,
                    bn_open,
                    bn_close,
                    bn_call,
                    bn_drain_out,
                    bn_version,
                    blood_thread_enter,
                    blood_thread_leave,
                    blood_last_trap_code,
                    blood_last_trap_msg,
                })
            };

            guard.insert(key, Arc::clone(&loaded));
            Ok(loaded)
        }

        fn last_trap_description(&self, context: &str) -> String {
            let code = self
                .blood_last_trap_code
                .map(|f| unsafe { f() })
                .unwrap_or(0);
            let msg = self
                .blood_last_trap_msg
                .and_then(|f| {
                    let ptr = unsafe { f() };
                    if ptr.is_null() {
                        None
                    } else {
                        Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
                    }
                })
                .filter(|s| !s.is_empty());
            match msg {
                Some(m) if code != 0 => format!("{context}: Blood trap (code {code}): {m}"),
                Some(m) => format!("{context}: Blood trap: {m}"),
                None if code != 0 => format!("{context}: Blood trap (code {code})"),
                None => format!("{context}: Blood trap"),
            }
        }
    }

    struct ThreadGuard {
        lib: Arc<BloodLibrary>,
    }

    impl Drop for ThreadGuard {
        fn drop(&mut self) {
            if let Some(leave) = self.lib.blood_thread_leave {
                unsafe { leave() };
            }
        }
    }

    thread_local! {
        static THREAD_GUARDS: RefCell<Vec<ThreadGuard>> = const { RefCell::new(Vec::new()) };
    }

    /// Ensures `blood_thread_enter()` is called at most once per OS thread for a given
    /// `BloodLibrary`, and pairs it with `blood_thread_leave()` when the thread exits.
    fn ensure_thread_entered(lib: &Arc<BloodLibrary>) -> Result<(), String> {
        let Some(enter) = lib.blood_thread_enter else {
            return Ok(());
        };
        let already = THREAD_GUARDS
            .try_with(|cell| cell.borrow().iter().any(|g| Arc::ptr_eq(&g.lib, lib)))
            .unwrap_or(true);
        if already {
            return Ok(());
        }
        let rc = unsafe { enter() };
        if rc != 0 {
            return Err(format!("blood_thread_enter failed with code {rc}"));
        }
        let _ = THREAD_GUARDS.try_with(|cell| {
            cell.borrow_mut().push(ThreadGuard {
                lib: Arc::clone(lib),
            });
        });
        Ok(())
    }

    pub struct BloodFfiCore {
        lib: Arc<BloodLibrary>,
        handle: i64,
        /// Serializes `(bn_call -> optional bn_drain_out)` on this handle so another thread
        /// sharing the same handle cannot overwrite the buffered `unread` reply before drain.
        call_lock: Mutex<()>,
        version: i32,
        db_path: String,
    }

    // SAFETY: Blood's handle table supports multi-threaded access, every thread enters via
    // `ensure_thread_entered`, and `call_lock` keeps `bn_call` + `bn_drain_out` atomic.
    unsafe impl Send for BloodFfiCore {}
    unsafe impl Sync for BloodFfiCore {}

    impl BloodFfiCore {
        pub fn open(lib_path: &Path, db_path: &str) -> Result<Self, String> {
            let lib = BloodLibrary::load(lib_path)?;
            ensure_thread_entered(&lib)?;

            if db_path != ":memory:"
                && let Some(parent) = Path::new(db_path).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!(
                        "failed to create database directory {}: {e}",
                        parent.display()
                    )
                })?;
            }

            let version = unsafe { (lib.bn_version)() };
            if version != 1 {
                return Err(format!(
                    "unsupported Blood core ABI version {version} (expected 1)"
                ));
            }

            let handle = unsafe { (lib.bn_open)(db_path.as_ptr(), db_path.len()) };
            if handle == 0 {
                return Err(lib.last_trap_description("bn_open"));
            }
            if handle < 0 {
                return Err(format!(
                    "bn_open failed with code {handle} for db {db_path}"
                ));
            }

            Ok(Self {
                lib,
                handle,
                call_lock: Mutex::new(()),
                version,
                db_path: db_path.to_string(),
            })
        }

        pub fn abi_version(&self) -> i32 {
            self.version
        }

        pub fn db_path(&self) -> &str {
            &self.db_path
        }

        /// Attempts to load `libblood_notes_core` if `BLOOD_CORE_LIB` is set in the environment.
        pub fn try_from_env() -> Option<Result<Self, String>> {
            let lib = std::env::var("BLOOD_CORE_LIB").ok()?;
            if lib.trim().is_empty() {
                return None;
            }
            let db = resolve_db_path();
            Some(Self::open(Path::new(&lib), &db))
        }
    }

    impl Drop for BloodFfiCore {
        fn drop(&mut self) {
            if self.handle > 0 {
                let _ = ensure_thread_entered(&self.lib);
                let _guard = self.call_lock.lock();
                unsafe {
                    (self.lib.bn_close)(self.handle);
                }
                self.handle = 0;
            }
        }
    }

    impl BloodFfiCore {
        /// Runs `f` inside both the in-process FFI mutex AND a real SQLite `BEGIN IMMEDIATE`
        /// transaction (`tx_begin` / `tx_commit` / `tx_rollback`), guaranteeing cross-connection
        /// and cross-process (`blood-notes-mcp`) ACID atomicity across validation and mutations.
        fn with_sqlite_tx<T>(
            &self,
            f: impl FnOnce(
                &mut dyn FnMut(&str) -> Result<String, String>,
            ) -> Result<(T, bool), String>,
        ) -> Result<T, String> {
            ensure_thread_entered(&self.lib)?;
            let _guard = self
                .call_lock
                .lock()
                .map_err(|_| "BloodFfiCore call lock poisoned".to_string())?;
            let mut raw = |req: &str| self.call_raw_locked(req);
            let _: bool = call_typed_with(&mut raw, "tx_begin", json!({}))?;
            match f(&mut raw) {
                Ok((val, commit)) => {
                    if commit {
                        if let Err(err) = call_typed_with::<bool>(&mut raw, "tx_commit", json!({}))
                        {
                            let _ = call_typed_with::<bool>(&mut raw, "tx_rollback", json!({}));
                            return Err(err);
                        }
                    } else {
                        let _ = call_typed_with::<bool>(&mut raw, "tx_rollback", json!({}));
                    }
                    Ok(val)
                }
                Err(err) => {
                    let _ = call_typed_with::<bool>(&mut raw, "tx_rollback", json!({}));
                    Err(err)
                }
            }
        }

        fn call_raw_locked(&self, req_json: &str) -> Result<String, String> {
            let mut buf = vec![0u8; 64 * 1024];
            let written = unsafe {
                (self.lib.bn_call)(
                    self.handle,
                    req_json.as_ptr(),
                    req_json.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                )
            };
            if written > 0 {
                buf.truncate(written as usize);
                return String::from_utf8(buf)
                    .map_err(|e| format!("invalid UTF-8 from bn_call: {e}"));
            }
            if written == 0 {
                return Err(self.lib.last_trap_description("bn_call"));
            }

            let needed = (-written) as usize;
            if needed > 64 * 1024 * 1024 {
                return Err(format!(
                    "bn_call requested unreasonable buffer size ({needed} bytes)"
                ));
            }
            let mut resized = vec![0u8; needed + 16];
            let drained = unsafe {
                (self.lib.bn_drain_out)(self.handle, resized.as_mut_ptr(), resized.len())
            };
            if drained > 0 {
                resized.truncate(drained as usize);
                return String::from_utf8(resized)
                    .map_err(|e| format!("invalid UTF-8 from bn_drain_out: {e}"));
            }
            if drained == 0 {
                return Err(self.lib.last_trap_description("bn_drain_out"));
            }
            Err(format!("bn_drain_out failed with code {drained}"))
        }
    }

    impl CoreClient for BloodFfiCore {
        fn backend_name(&self) -> &'static str {
            "blood-ffi"
        }

        fn call_raw(&self, req_json: &str) -> Result<String, String> {
            ensure_thread_entered(&self.lib)?;
            let _guard = self
                .call_lock
                .lock()
                .map_err(|_| "BloodFfiCore call lock poisoned".to_string())?;
            self.call_raw_locked(req_json)
        }

        fn sync_prepare_push_if(
            &self,
            current: &dyn Fn(&SyncConfig) -> bool,
        ) -> Result<Option<SyncPushPayload>, String> {
            self.with_sqlite_tx(|raw| {
                if !current(&call_typed_with(&mut *raw, "sync_get_config", json!({}))?) {
                    return Ok((None, false));
                }
                // End this read-only snapshot without writing the clock or cursor.
                Ok((Some(call_typed_with(raw, "sync_prepare_push", json!({}))?), false))
            })
        }

        fn sync_apply_pull_if(
            &self,
            current: &dyn Fn(&SyncConfig) -> bool,
            pull: &PullPayload,
        ) -> Result<Option<SyncPullResponse>, String> {
            self.with_sqlite_tx(|raw| {
                if !current(&call_typed_with(&mut *raw, "sync_get_config", json!({}))?) {
                    return Ok((None, false));
                }
                Ok((Some(call_typed_with(raw, "sync_apply_pull", json!(pull))?), true))
            })
        }

        fn cas_update_title(
            &self,
            note_id: &str,
            new_title: &str,
            expected: ExpectedText<'_>,
        ) -> Result<CasOutcome<NoteSummary>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_cas_update_title(raw, note_id, new_title, expected)?;
                let commit = matches!(out, CasOutcome::Applied(_));
                Ok((out, commit))
            })
        }

        fn cas_upsert_block(
            &self,
            note_id: &str,
            block_id: &str,
            new_content: &str,
            expected: ExpectedText<'_>,
        ) -> Result<CasOutcome<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_cas_upsert_block(raw, note_id, block_id, new_content, expected)?;
                let commit = matches!(out, CasOutcome::Applied(_));
                Ok((out, commit))
            })
        }

        fn delete_block_if_empty_paragraph(
            &self,
            note_id: &str,
            block_id: &str,
        ) -> Result<Option<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_delete_block_if_empty_paragraph(raw, note_id, block_id)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn restore_block_if_absent(
            &self,
            params: &UpsertBlockParams,
        ) -> Result<Option<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_restore_block_if_absent(raw, params)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn restore_absent_blocks(
            &self,
            note_id: &str,
            items: &[UpsertBlockParams],
        ) -> Result<Vec<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_restore_absent_blocks(raw, note_id, items)?;
                let commit = !out.is_empty();
                Ok((out, commit))
            })
        }

        fn delete_matching_blocks(
            &self,
            note_id: &str,
            expected: &[BlockItem],
        ) -> Result<Vec<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_delete_matching_blocks(raw, note_id, expected)?;
                let commit = !out.is_empty();
                Ok((out, commit))
            })
        }

        fn apply_atomic_block_plan(
            &self,
            plan: &AtomicBlockPlan,
        ) -> Result<Option<AtomicPlanResult>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_apply_atomic_block_plan(raw, plan, None)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn save_document(
            &self, plan: &AtomicBlockPlan, base_title: &str, title: &str,
        ) -> Result<Option<NoteDetail>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_save_document(raw, plan, base_title, title)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn empty_confirmed_trash(
            &self, expected: &BTreeSet<String>,
        ) -> Result<Option<PurgedResult>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_empty_confirmed_trash(raw, expected)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn convert_note_kind_atomic(
            &self,
            note_id: &str,
            target_kind: &str,
            expected_kind: &str,
            restore_types: Option<&[KindBlockDelta]>,
        ) -> Result<Option<(NoteSummary, Vec<KindBlockDelta>)>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_convert_note_kind_atomic(
                    raw,
                    note_id,
                    target_kind,
                    expected_kind,
                    restore_types,
                )?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn clear_completed_atomic(&self, note_id: &str) -> Result<Vec<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_clear_completed_atomic(raw, note_id)?;
                let commit = !out.is_empty();
                Ok((out, commit))
            })
        }

        fn uncheck_all_atomic(&self, note_id: &str) -> Result<Vec<String>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_uncheck_all_atomic(raw, note_id)?;
                let commit = !out.is_empty();
                Ok((out, commit))
            })
        }

        fn toggle_todo_if_needed(
            &self,
            note_id: &str,
            block_id: &str,
            target_checked: bool,
        ) -> Result<Option<BlockItem>, String> {
            self.with_sqlite_tx(|raw| {
                let out = run_toggle_todo_if_needed(raw, note_id, block_id, target_checked)?;
                let commit = out.is_some();
                Ok((out, commit))
            })
        }

        fn external_change_stamp(&self) -> Option<u64> {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            use std::io::{Read, Seek, SeekFrom};

            if self.db_path.is_empty() || self.db_path == ":memory:" {
                return None;
            }
            let mut hasher = DefaultHasher::new();
            let hash_meta = |path: &str, h: &mut DefaultHasher| {
                if let Ok(meta) = std::fs::metadata(path) {
                    1u8.hash(h);
                    meta.len().hash(h);
                    if let Ok(mtime) = meta.modified()
                        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
                    {
                        dur.as_nanos().hash(h);
                    }
                } else {
                    0u8.hash(h);
                }
            };
            hash_meta(&self.db_path, &mut hasher);
            if let Ok(mut f) = std::fs::File::open(&self.db_path) {
                let mut hdr = [0u8; 28];
                if f.read_exact(&mut hdr).is_ok() {
                    // Bytes 24..28 are SQLite's File Change Counter.
                    hdr[24..28].hash(&mut hasher);
                }
            }
            let wal = format!("{}-wal", self.db_path);
            hash_meta(&wal, &mut hasher);
            if let Ok(mut f) = std::fs::File::open(&wal)
                && let Ok(len) = f.metadata().map(|m| m.len())
            {
                let mut head = [0u8; 32];
                if f.read_exact(&mut head).is_ok() {
                    head.hash(&mut hasher);
                }
                if len > 64 && f.seek(SeekFrom::End(-64)).is_ok() {
                    let mut tail = [0u8; 64];
                    if f.read_exact(&mut tail).is_ok() {
                        tail.hash(&mut hasher);
                    }
                }
            }
            let shm = format!("{}-shm", self.db_path);
            hash_meta(&shm, &mut hasher);
            Some(hasher.finish())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use ffi_impl::BloodFfiCore;

// ============================================================================
// Smart Library & Database Path Discovery
// ============================================================================

/// Result of resolving the runtime core backend at startup.
pub struct StartupCore {
    pub core: Arc<dyn CoreClient>,
    pub is_demo: bool,
    /// The real core couldn't open: this one is empty and forgotten on quit.
    pub is_temporary: bool,
}

/// Checks CLI arguments for `--demo`, `--snap`, or `--scene` flags.
pub fn wants_demo_mode_from_args() -> bool {
    std::env::args().skip(1).any(|arg| {
        arg == "--demo"
            || arg == "--snap"
            || arg.starts_with("--snap=")
            || arg == "--scene"
            || arg.starts_with("--scene=")
    })
}

/// Resolves the database path from `BLOOD_NOTES_DB` or the OS standard app-data location.
pub fn resolve_db_path() -> String {
    if let Ok(env_db) = std::env::var("BLOOD_NOTES_DB") {
        let trimmed = env_db.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Blood Notes")
            .join("notes.db")
            .to_string_lossy()
            .into_owned();
    }

    #[cfg(target_os = "android")]
    {
        if let Some(dir) = rune::android::files_dir() {
            return dir.join("notes.db").to_string_lossy().into_owned();
        }
        for key in ["ANDROID_FILES_DIR", "HOME"] {
            if let Ok(dir) = std::env::var(key)
                && !dir.is_empty()
            {
                return PathBuf::from(dir)
                    .join("notes.db")
                    .to_string_lossy()
                    .into_owned();
            }
        }
        return "/data/data/dev.bloodnotes.app/files/notes.db".to_string();
    }

    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg)
                .join("blood-notes")
                .join("notes.db")
                .to_string_lossy()
                .into_owned();
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("blood-notes")
                .join("notes.db")
                .to_string_lossy()
                .into_owned();
        }
    }

    "blood-notes.db".to_string()
}

/// Discovers `libblood_notes_core.{dylib,so}` checking:
/// 1. `BLOOD_CORE_LIB` environment variable
/// 2. Sibling directory of the current executable
/// 3. Workspace-relative `../blood/ffi/` and `blood/ffi/` (from CWD and executable ancestors)
#[cfg(not(target_arch = "wasm32"))]
pub fn discover_blood_core_lib() -> Option<PathBuf> {
    if let Ok(env_lib) = std::env::var("BLOOD_CORE_LIB") {
        let trimmed = env_lib.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    // On Android, `libblood_notes_core.so` is packaged inside the APK under `lib/<abi>/` and
    // resolved directly by Bionic's dynamic linker from the app's native library namespace.
    #[cfg(target_os = "android")]
    {
        return Some(PathBuf::from("libblood_notes_core.so"));
    }

    #[cfg(not(target_os = "android"))]
    {
        let names: &[&str] = if cfg!(target_os = "macos") {
            &["libblood_notes_core.dylib", "libblood_notes_core.so"]
        } else {
            &["libblood_notes_core.so", "libblood_notes_core.dylib"]
        };

        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            for name in names {
                candidates.push(exe_dir.join(name));
            }
            // macOS `.app` bundle layout: `Blood Notes.app/Contents/Frameworks/libblood_notes_core.dylib`
            if let Some(contents_dir) = exe_dir.parent() {
                for name in names {
                    candidates.push(contents_dir.join("Frameworks").join(name));
                }
            }
            // Handle `cargo run` from `app/target/{debug,release}/blood-notes`
            for anc in exe_dir.ancestors().skip(1).take(5) {
                for name in names {
                    candidates.push(anc.join("blood").join("ffi").join(name));
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            for name in names {
                candidates.push(cwd.join("..").join("blood").join("ffi").join(name));
                candidates.push(cwd.join("blood").join("ffi").join(name));
            }
        }

        candidates.into_iter().find(|p| p.is_file())
    }
}

/// Opens the backend for application startup:
/// - `--demo` / `--snap` / `--scene`: the seeded, deterministic `InMemoryCore::new_demo()`
/// - Otherwise the real `BloodFfiCore`, or an honest, empty temporary session when it can't open.
pub fn open_startup_core() -> StartupCore {
    if wants_demo_mode_from_args() {
        return StartupCore {
            core: Arc::new(InMemoryCore::new_demo()),
            is_demo: true,
            is_temporary: false,
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        open_core_at(discover_blood_core_lib().as_deref(), &resolve_db_path())
    }
    #[cfg(target_arch = "wasm32")]
    {
        temporary_core("no native core on this platform")
    }
}

/// Opens the library at `lib` on `db_path`. Without one, nothing typed can be saved, so the
/// session starts empty instead of with demo notes someone could mistake for their own.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_core_at(lib: Option<&Path>, db_path: &str) -> StartupCore {
    let Some(lib) = lib else {
        return temporary_core("libblood_notes_core not found (set BLOOD_CORE_LIB)");
    };
    match BloodFfiCore::open(lib, db_path) {
        Ok(core) => StartupCore {
            core: Arc::new(core),
            is_demo: false,
            is_temporary: false,
        },
        Err(err) => temporary_core(&err),
    }
}

fn temporary_core(reason: &str) -> StartupCore {
    eprintln!("[blood-notes] temporary session, nothing will be saved: {reason}");
    StartupCore {
        core: Arc::new(InMemoryCore::new_empty()),
        is_demo: false,
        is_temporary: true,
    }
}

/// Legacy convenience wrapper returning `Arc<dyn CoreClient>`.
pub fn open_default_core(demo: bool) -> Arc<dyn CoreClient> {
    if !demo {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Ok(core)) = BloodFfiCore::try_from_env() {
            return Arc::new(core);
        }
        return Arc::new(InMemoryCore::new_empty());
    }
    open_startup_core().core
}

// ============================================================================
// InMemoryCore (Complete Local Reference Implementation of All 20 Ops)
// ============================================================================

#[derive(Clone, Debug, Serialize)]
struct StoredNote {
    id: String,
    kind: String,
    title: String,
    pinned: bool,
    trashed: bool,
    created_at: i64,
    updated_at: i64,
    hlc: String,
}

struct InMemoryInner {
    notes: HashMap<String, StoredNote>,
    blocks: HashMap<String, BlockItem>,
    // Blood keeps a content-free note row after purge so a new server also sees the deletion.
    purged_notes: HashMap<String, (String, i64)>,
    sync_config: SyncConfig,
    sync_ops: Vec<SyncOp>,
    next_id: u64,
    hlc_counter: u32,
    clock_ms: i64,
}

pub struct InMemoryCore {
    inner: Mutex<InMemoryInner>,
}

impl InMemoryCore {
    /// Clean empty store for unit & interaction tests.
    pub fn new_empty() -> Self {
        let now = now_ms();
        Self {
            inner: Mutex::new(InMemoryInner {
                notes: HashMap::new(),
                blocks: HashMap::new(),
                purged_notes: HashMap::new(),
                sync_config: SyncConfig {
                    server_url: String::new(),
                    auth_token: String::new(),
                    device_id: "mac-local".to_string(),
                    last_server_seq: 0,
                },
                sync_ops: Vec::new(),
                next_id: 1,
                hlc_counter: 0,
                clock_ms: now,
            }),
        }
    }

    /// Pre-seeded realistic demo workspace for interactive launch & headless `--snap` scenes.
    pub fn new_demo() -> Self {
        let core = Self::new_empty();
        let mut inner = core.inner.lock().unwrap();
        let now = 1_798_000_000_000i64;
        inner.clock_ms = now;
        inner.sync_config = SyncConfig {
            server_url: "https://sync.bloodnotes.dev".to_string(),
            auth_token: "bn_live_9f4c2a8e1b7d".to_string(),
            device_id: "macbook-pro-m4".to_string(),
            last_server_seq: 142,
        };

        // 1. Pinned Notion-style Architecture Note
        inner.seed_note(
            "note-arch",
            "note",
            "Blood Notes — Local-First Architecture",
            true,
            false,
            now - 3 * 3600_000,
            now - 2 * 60_000,
            vec![
                ("h1", "Blood Notes — Local-First Architecture", false, 0),
                ("paragraph", "Every note and checklist item lives in local bsqlite with deterministic HLC last-write-wins sync across macOS, Android, and MCP agents. #blood #rune #sync", false, 0),
                ("h2", "Zero-Conflict Block Sync", false, 0),
                ("paragraph", "Because every checklist item is its own discrete block with a fractional position key, toggling an item offline on Android while appending a new item on macOS merges cleanly without conflict files.", false, 0),
                ("todo", "Expose 5-function C ABI in blood/ffi (bn_open, bn_call, bn_drain_out)", true, 0),
                ("todo", "Ship Geist Light & Dark palette with crimson micro-accents", true, 0),
                ("todo", "Wire WebSocket wakeup loop for sub-100ms cross-device pull", false, 0),
                ("quote", "A minimal instrument: monochrome clarity first, crimson only where attention truly matters.", false, 0),
                ("divider", "", false, 0),
                ("h3", "C ABI Buffer Handshake", false, 0),
                ("code", "let n = bn_call(handle, req.as_ptr(), req.len(), out.as_mut_ptr(), out.len());\nif n < 0 {\n    let mut buf = vec![0u8; (-n) as usize];\n    bn_drain_out(handle, buf.as_mut_ptr(), buf.len());\n}", false, 0),
            ],
        );

        for blk in inner.blocks.values_mut() {
            if blk.note_id == "note-arch" && blk.block_type == "code" {
                blk.props_json = r#"{"lang":"rust"}"#.to_string();
            }
        }

        // 2. Pinned Shopping List
        inner.seed_note(
            "list-market",
            "list",
            "Weekend Market & Pantry",
            true,
            false,
            now - 8 * 3600_000,
            now - 14 * 60_000,
            vec![
                ("todo", "Sourdough country loaf", false, 0),
                ("todo", "Single-origin washed Ethiopian beans (whole bean)", false, 0),
                ("todo", "Heirloom cherry tomatoes & fresh basil", false, 0),
                ("todo", "Maldon flaky sea salt", false, 1),
                ("todo", "Oat barista milk (2 cartons)", false, 0),
                ("todo", "Organic pasture eggs (dozen)", true, 0),
                ("todo", "Grass-fed salted butter", true, 0),
                ("todo", "Honeycrisp apples", true, 0),
                ("todo", "Sparkling mineral water (case) #groceries #home", true, 0),
            ],
        );

        // 3. Release Checklist
        inner.seed_note(
            "list-release",
            "list",
            "v0.1 Launch Checklist",
            false,
            false,
            now - 26 * 3600_000,
            now - 55 * 60_000,
            vec![
                ("todo", "Verify Android arm64-v8a APK manifest & edge-to-edge safe areas #launch", true, 0),
                ("todo", "Run headless Rune interaction test suite #rune", true, 0),
                ("todo", "Audit light & dark contrast ratios across all states", true, 0),
                ("todo", "Deploy blood-notes-server to Railway #blood", false, 0),
                ("todo", "Connect Claude Desktop via stdio MCP #mcp", false, 0),
            ],
        );

        // 4. Sync Protocol Notes
        inner.seed_note(
            "note-sync",
            "note",
            "HLC Clock & Fractional Indexing",
            false,
            false,
            now - 36 * 3600_000,
            now - 4 * 3600_000,
            vec![
                ("h1", "HLC Clock & Fractional Indexing", false, 0),
                ("paragraph", "Hybrid Logical Clocks combine wall-clock milliseconds with a monotonic 4-digit counter and stable device ID suffix. #sync #blood", false, 0),
                ("bullet", "Format: <ms_13>-<counter_4>-<device_8>", false, 0),
                ("bullet", "Ordering: plain lexicographic UTF-8 comparison", false, 0),
                ("bullet", "Midpoint positions avoid renumbering sibling blocks on drag or reorder", false, 0),
            ],
        );

        // 5. Coffee Dial-in
        inner.seed_note(
            "note-coffee",
            "note",
            "Espresso Dial-in Log",
            false,
            false,
            now - 72 * 3600_000,
            now - 22 * 3600_000,
            vec![
                ("h1", "Espresso Dial-in Log", false, 0),
                ("paragraph", "Sey Colombia Pink Bourbon — 18.5g in, 44g out in 29s at 93°C. Bright blood orange acidity and syrupy finish. #coffee", false, 0),
                ("numbered", "Grind setting 2.4 on flat burrs", false, 0),
                ("numbered", "6 second low-pressure pre-infusion at 2 bar", false, 0),
                ("numbered", "Ramp to 8.5 bar, taper down after 22s", false, 0),
            ],
        );

        // 6. Trashed scratch note
        inner.seed_note(
            "note-old",
            "note",
            "Old Migration Scratchpad",
            false,
            true,
            now - 120 * 3600_000,
            now - 96 * 3600_000,
            vec![
                ("h1", "Old Migration Scratchpad", false, 0),
                ("paragraph", "Superseded by bsqlite schema v1. #archive", false, 0),
            ],
        );

        drop(inner);
        core
    }
}

impl InMemoryInner {
    #[allow(clippy::too_many_arguments)]
    fn seed_note(
        &mut self,
        id: &str,
        kind: &str,
        title: &str,
        pinned: bool,
        trashed: bool,
        created_at: i64,
        updated_at: i64,
        blocks: Vec<(&str, &str, bool, i64)>,
    ) {
        let hlc = format!("{updated_at:013}-0000-seed0001");
        self.notes.insert(
            id.to_string(),
            StoredNote {
                id: id.to_string(),
                kind: kind.to_string(),
                title: title.to_string(),
                pinned,
                trashed,
                created_at,
                updated_at,
                hlc: hlc.clone(),
            },
        );
        for (idx, (btype, content, checked, indent)) in blocks.into_iter().enumerate() {
            let bid = format!("{id}-b{:02}", idx + 1);
            let pos = position_for_index(idx);
            self.blocks.insert(
                bid.clone(),
                BlockItem {
                    id: bid,
                    note_id: id.to_string(),
                    position: pos,
                    block_type: btype.to_string(),
                    content: content.to_string(),
                    checked,
                    indent,
                    deleted: false,
                    hlc: hlc.clone(),
                    updated_at,
                    props_json: String::new(),
                },
            );
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let n = self.next_id;
        self.next_id += 1;
        format!("{prefix}-{n:06}")
    }

    fn next_hlc(&mut self) -> (i64, String) {
        let now = now_ms().max(self.clock_ms);
        if now == self.clock_ms {
            self.hlc_counter = self.hlc_counter.saturating_add(1);
        } else {
            self.clock_ms = now;
            self.hlc_counter = 0;
        }
        let dev = self
            .sync_config
            .device_id
            .chars()
            .take(8)
            .collect::<String>();
        let hlc = format!("{:013}-{:04}-{}", self.clock_ms, self.hlc_counter, dev);
        (self.clock_ms, hlc)
    }

    fn record_op(&mut self, entity_type: &str, entity_id: &str, hlc: &str, payload: Value) {
        self.sync_ops
            .retain(|op| !(op.seq == 0 && op.entity_type == entity_type && op.entity_id == entity_id));
        self.append_op(entity_type, entity_id, hlc, payload);
    }

    fn append_op(&mut self, entity_type: &str, entity_id: &str, hlc: &str, mut payload: Value) {
        if entity_type == "block" && payload["deleted"] == true {
            payload["content"] = json!("");
            payload["props_json"] = json!("{}");
        }
        let op_id = self.alloc_id("op");
        self.sync_ops.push(SyncOp {
            seq: 0,
            op_id,
            device_id: self.sync_config.device_id.clone(),
            hlc: hlc.to_string(),
            entity_type: entity_type.to_string(),
            entity_id: entity_id.to_string(),
            payload_json: payload.to_string(),
        });
    }

    fn queue_everything(&mut self) {
        // Pulled entities and seeded demo data have no local op to mark pending.
        self.sync_ops.clear();
        for id in self.notes.keys().cloned().collect::<Vec<_>>() {
            let note = &self.notes[&id];
            let mut payload = json!(note);
            payload["purged"] = json!(false);
            self.append_op("note", &id, &note.hlc.clone(), payload);
        }
        for id in self.blocks.keys().cloned().collect::<Vec<_>>() {
            let block = &self.blocks[&id];
            self.append_op("block", &id, &block.hlc.clone(), json!(block));
        }
        for (id, (hlc, at)) in self.purged_notes.clone() {
            self.queue_purge(&id, &hlc, at);
        }
    }

    fn remember_purge(&mut self, id: &str, hlc: &str, at: i64) {
        self.sync_ops.retain(|op| match op.entity_type.as_str() {
            "note" => op.entity_id != id,
            "block" => self.blocks.get(&op.entity_id).is_none_or(|b| b.note_id != id),
            _ => true,
        });
        self.notes.remove(id);
        self.blocks.retain(|_, block| block.note_id != id);
        self.purged_notes.insert(id.into(), (hlc.into(), at));
    }

    fn queue_purge(&mut self, id: &str, hlc: &str, at: i64) {
        self.append_op("note", id, hlc, json!({
            "id": id, "kind": "note", "title": "", "trashed": true, "pinned": false,
            "created_at": at, "updated_at": at, "hlc": hlc, "purged": true
        }));
    }

    fn blocks_for_note(&self, note_id: &str) -> Vec<BlockItem> {
        let mut out: Vec<BlockItem> = self
            .blocks
            .values()
            .filter(|b| b.note_id == note_id && !b.deleted)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        out
    }

    fn tags_for_note(&self, note: &StoredNote, blocks: &[BlockItem]) -> Vec<String> {
        let mut set = BTreeSet::new();
        extract_tags_into(&note.title, &mut set);
        for b in blocks {
            extract_tags_into(&b.content, &mut set);
        }
        set.into_iter().collect()
    }

    fn build_summary(&self, note: &StoredNote) -> NoteSummary {
        let blocks = self.blocks_for_note(&note.id);
        let tags = self.tags_for_note(note, &blocks);
        let todo_total = blocks.iter().filter(|b| b.block_type == "todo").count() as i64;
        let todo_done = blocks
            .iter()
            .filter(|b| b.block_type == "todo" && b.checked)
            .count() as i64;
        let title_trimmed = note.title.trim();
        let mut skipped_title = false;
        let preview = blocks
            .iter()
            .filter(|b| !b.content.trim().is_empty() && b.block_type != "divider")
            .find(|b| {
                let line = b.content.lines().next().unwrap_or("").trim();
                if !skipped_title
                    && note.kind == "note"
                    && !title_trimmed.is_empty()
                    && line == title_trimmed
                {
                    skipped_title = true;
                    return false;
                }
                true
            })
            .map(|b| b.content.lines().next().unwrap_or("").trim().to_string())
            .unwrap_or_default();
        NoteSummary {
            id: note.id.clone(),
            kind: note.kind.clone(),
            title: note.title.clone(),
            pinned: note.pinned,
            trashed: note.trashed,
            created_at: note.created_at,
            updated_at: note.updated_at,
            hlc: note.hlc.clone(),
            tags,
            todo_total,
            todo_done,
            preview,
        }
    }

    fn build_detail(&self, note_id: &str) -> Result<NoteDetail, String> {
        let note = self
            .notes
            .get(note_id)
            .ok_or_else(|| format!("note {note_id} not found"))?;
        let summary = self.build_summary(note);
        let blocks = self.blocks_for_note(note_id);
        Ok(NoteDetail {
            id: summary.id,
            kind: summary.kind,
            title: summary.title,
            pinned: summary.pinned,
            trashed: summary.trashed,
            created_at: summary.created_at,
            updated_at: summary.updated_at,
            hlc: summary.hlc,
            tags: summary.tags,
            todo_total: summary.todo_total,
            todo_done: summary.todo_done,
            preview: summary.preview,
            blocks,
        })
    }

    fn dispatch(&mut self, op: &str, params: &Value) -> Result<Value, String> {
        match op {
            "list_notes" => {
                let tag = params
                    .get("tag")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().trim_start_matches('#').to_lowercase())
                    .filter(|s| !s.is_empty());
                let kind = params
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let trashed = params
                    .get("trashed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let query = params
                    .get("query")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty());

                let mut list: Vec<NoteSummary> = self
                    .notes
                    .values()
                    .filter(|n| n.trashed == trashed)
                    .filter(|n| kind.is_none_or(|k| n.kind == k))
                    .map(|n| self.build_summary(n))
                    .filter(|s| tag.as_ref().is_none_or(|t| s.tags.iter().any(|nt| nt == t)))
                    .filter(|s| {
                        query.as_ref().is_none_or(|q| {
                            let blocks = self.blocks_for_note(&s.id);
                            score_note(s, &blocks, q).0 > 0
                        })
                    })
                    .collect();
                list.sort_by(|a, b| {
                    b.pinned
                        .cmp(&a.pinned)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                        .then_with(|| b.id.cmp(&a.id))
                });
                Ok(serde_json::to_value(list).unwrap())
            }
            "get_note" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?;
                let detail = self.build_detail(id)?;
                Ok(serde_json::to_value(detail).unwrap())
            }
            "create_note" => {
                let title = params
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let kind = params
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("note")
                    .to_string();
                let pinned = params
                    .get("pinned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let id = self.alloc_id(if kind == "list" { "list" } else { "note" });
                let (now, hlc) = self.next_hlc();
                let stored = StoredNote {
                    id: id.clone(),
                    kind: kind.clone(),
                    title: title.clone(),
                    pinned,
                    trashed: false,
                    created_at: now,
                    updated_at: now,
                    hlc: hlc.clone(),
                };
                self.notes.insert(id.clone(), stored);
                self.record_op(
                    "note",
                    &id,
                    &hlc,
                    json!({
                        "id": id, "kind": kind, "title": title, "pinned": pinned,
                        "trashed": false, "created_at": now, "updated_at": now, "hlc": hlc, "purged": false
                    }),
                );

                let mut next_idx = 0usize;
                let default_type = if kind == "list" { "todo" } else { "paragraph" };
                if let Some(arr) = params.get("blocks").and_then(Value::as_array) {
                    for item in arr {
                        let bid = self.alloc_id("blk");
                        let (bnow, bhlc) = self.next_hlc();
                        let pos = position_for_index(next_idx);
                        next_idx += 1;
                        let blk = if let Some(s) = item.as_str() {
                            BlockItem {
                                id: bid.clone(),
                                note_id: id.clone(),
                                position: pos,
                                block_type: default_type.to_string(),
                                content: s.to_string(),
                                checked: false,
                                indent: 0,
                                deleted: false,
                                hlc: bhlc.clone(),
                                updated_at: bnow,
                                props_json: String::new(),
                            }
                        } else {
                            BlockItem {
                                id: bid.clone(),
                                note_id: id.clone(),
                                position: item
                                    .get("position")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or(pos),
                                block_type: item
                                    .get("block_type")
                                    .and_then(Value::as_str)
                                    .unwrap_or(default_type)
                                    .to_string(),
                                content: item
                                    .get("content")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                checked: item
                                    .get("checked")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                                indent: item
                                    .get("indent")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(0)
                                    .clamp(0, 3),
                                deleted: false,
                                hlc: bhlc.clone(),
                                updated_at: bnow,
                                props_json: item
                                    .get("props_json")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            }
                        };
                        self.record_op("block", &bid, &bhlc, serde_json::to_value(&blk).unwrap());
                        self.blocks.insert(bid, blk);
                    }
                }
                if let Some(items) = params.get("items").and_then(Value::as_array) {
                    for item in items {
                        let Some(s) = item.as_str() else { continue };
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let bid = self.alloc_id("blk");
                        let (bnow, bhlc) = self.next_hlc();
                        let pos = position_for_index(next_idx);
                        next_idx += 1;
                        let blk = BlockItem {
                            id: bid.clone(),
                            note_id: id.clone(),
                            position: pos,
                            block_type: "todo".to_string(),
                            content: trimmed.to_string(),
                            checked: false,
                            indent: 0,
                            deleted: false,
                            hlc: bhlc.clone(),
                            updated_at: bnow,
                            props_json: String::new(),
                        };
                        self.record_op("block", &bid, &bhlc, serde_json::to_value(&blk).unwrap());
                        self.blocks.insert(bid, blk);
                    }
                }

                let detail = self.build_detail(&id)?;
                Ok(serde_json::to_value(detail).unwrap())
            }
            "update_note_meta" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?
                    .to_string();
                let (now, hlc) = self.next_hlc();
                let note = self
                    .notes
                    .get_mut(&id)
                    .ok_or_else(|| format!("note {id} not found"))?;
                if let Some(title) = params.get("title").and_then(Value::as_str) {
                    note.title = title.to_string();
                    note.updated_at = now;
                }
                if let Some(pinned) = params.get("pinned").and_then(Value::as_bool) {
                    note.pinned = pinned;
                }
                if let Some(trashed) = params.get("trashed").and_then(Value::as_bool) {
                    note.trashed = trashed;
                }
                if let Some(kind) = params.get("kind").and_then(Value::as_str) {
                    note.kind = kind.to_string();
                    note.updated_at = now;
                }
                note.hlc = hlc.clone();
                let snapshot = json!({
                    "id": note.id, "kind": note.kind, "title": note.title,
                    "pinned": note.pinned, "trashed": note.trashed,
                    "created_at": note.created_at, "updated_at": note.updated_at,
                    "hlc": note.hlc, "purged": false
                });
                let summary = {
                    let stored = note.clone();
                    self.record_op("note", &id, &hlc, snapshot);
                    self.build_summary(&stored)
                };
                Ok(serde_json::to_value(summary).unwrap())
            }
            "upsert_block" => {
                let note_id = params
                    .get("note_id")
                    .and_then(Value::as_str)
                    .ok_or("note_id is required")?
                    .to_string();
                if !self.notes.contains_key(&note_id) {
                    return Err(format!("note {note_id} not found"));
                }
                let block_type = params
                    .get("block_type")
                    .and_then(Value::as_str)
                    .ok_or("block_type is required")?
                    .to_string();
                let content = params
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or("content is required")?
                    .to_string();
                let (now, hlc) = self.next_hlc();

                let existing_id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let blk = if let Some(ref bid) = existing_id
                    && let Some(existing) = self.blocks.get_mut(bid)
                {
                    existing.block_type = block_type;
                    existing.content = content;
                    if let Some(pos) = params
                        .get("position")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        existing.position = pos.to_string();
                    }
                    if let Some(checked) = params.get("checked").and_then(Value::as_bool) {
                        existing.checked = checked;
                    }
                    if let Some(indent) = params.get("indent").and_then(Value::as_i64) {
                        existing.indent = indent.clamp(0, 3);
                    }
                    if let Some(props) = params.get("props_json").and_then(Value::as_str) {
                        existing.props_json = props.to_string();
                    }
                    existing.deleted = false;
                    existing.hlc = hlc.clone();
                    existing.updated_at = now;
                    existing.clone()
                } else {
                    let bid = existing_id.unwrap_or_else(|| self.alloc_id("blk"));
                    let pos = params
                        .get("position")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            let existing = self.blocks_for_note(&note_id);
                            let last = existing.last().map(|b| b.position.as_str());
                            midpoint_position(last, None)
                        });
                    let blk = BlockItem {
                        id: bid.clone(),
                        note_id: note_id.clone(),
                        position: pos,
                        block_type,
                        content,
                        checked: params
                            .get("checked")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        indent: params
                            .get("indent")
                            .and_then(Value::as_i64)
                            .unwrap_or(0)
                            .clamp(0, 3),
                        deleted: false,
                        hlc: hlc.clone(),
                        updated_at: now,
                        props_json: params
                            .get("props_json")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    };
                    self.blocks.insert(bid, blk.clone());
                    blk
                };
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                self.record_op("block", &blk.id, &hlc, serde_json::to_value(&blk).unwrap());
                Ok(serde_json::to_value(blk).unwrap())
            }
            "delete_block" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?
                    .to_string();
                let (now, hlc) = self.next_hlc();
                let blk = self
                    .blocks
                    .get_mut(&id)
                    .ok_or_else(|| format!("block {id} not found"))?;
                blk.deleted = true;
                blk.hlc = hlc.clone();
                blk.updated_at = now;
                let note_id = blk.note_id.clone();
                let out = blk.clone();
                let snap = serde_json::to_value(&out).unwrap();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                self.record_op("block", &id, &hlc, snap);
                Ok(serde_json::to_value(out).unwrap())
            }
            "reorder_block" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?
                    .to_string();
                let after_pos = params
                    .get("after_id")
                    .and_then(Value::as_str)
                    .and_then(|aid| self.blocks.get(aid))
                    .map(|b| b.position.clone());
                let mut before_pos = params
                    .get("before_id")
                    .and_then(Value::as_str)
                    .and_then(|bid| self.blocks.get(bid))
                    .map(|b| b.position.clone());
                // Two devices can choose the same fractional key. Mirror Blood's
                // place_at by making room in that tied run before inserting.
                if let (Some(lo), Some(hi), Some(before)) = (
                    after_pos.as_deref(), before_pos.as_deref(),
                    params.get("before_id").and_then(Value::as_str),
                ) && lo == hi && let Some(anchor) = self.blocks.get(before) {
                    let peers = self.blocks_for_note(&anchor.note_id);
                    let split = peers.iter().position(|b| b.id == before).unwrap_or(peers.len());
                    let tied = peers[split..].iter().take_while(|b| b.position == lo).count();
                    let mut right = peers.get(split + tied).map(|b| b.position.clone());
                    for peer in peers[split..split + tied].iter().rev() {
                        let (now, hlc) = self.next_hlc();
                        let mut updated = peer.clone();
                        updated.position = midpoint_position(Some(lo), right.as_deref());
                        updated.updated_at = now;
                        updated.hlc = hlc.clone();
                        right = Some(updated.position.clone());
                        self.record_op("block", &updated.id, &hlc, json!(updated));
                        self.blocks.insert(updated.id.clone(), updated);
                    }
                    before_pos = right;
                }
                let new_pos = midpoint_position(after_pos.as_deref(), before_pos.as_deref());
                let (now, hlc) = self.next_hlc();
                let blk = self
                    .blocks
                    .get_mut(&id)
                    .ok_or_else(|| format!("block {id} not found"))?;
                blk.position = new_pos;
                blk.hlc = hlc.clone();
                blk.updated_at = now;
                let note_id = blk.note_id.clone();
                let out = blk.clone();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                self.record_op("block", &id, &hlc, serde_json::to_value(&out).unwrap());
                Ok(serde_json::to_value(out).unwrap())
            }
            "toggle_todo" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?
                    .to_string();
                let explicit = params.get("checked").and_then(Value::as_bool);
                let (now, hlc) = self.next_hlc();
                let blk = self
                    .blocks
                    .get_mut(&id)
                    .ok_or_else(|| format!("block {id} not found"))?;
                blk.checked = explicit.unwrap_or(!blk.checked);
                blk.hlc = hlc.clone();
                blk.updated_at = now;
                let note_id = blk.note_id.clone();
                let out = blk.clone();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                self.record_op("block", &id, &hlc, serde_json::to_value(&out).unwrap());
                Ok(serde_json::to_value(out).unwrap())
            }
            "add_todo_items" => {
                let note_id = params
                    .get("note_id")
                    .and_then(Value::as_str)
                    .ok_or("note_id is required")?
                    .to_string();
                if !self.notes.contains_key(&note_id) {
                    return Err(format!("note {note_id} not found"));
                }
                let items = params
                    .get("items")
                    .and_then(Value::as_array)
                    .ok_or("items is required")?;
                let mut created = Vec::new();
                for item in items {
                    let Some(text) = item.as_str() else { continue };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let existing = self.blocks_for_note(&note_id);
                    let pos = midpoint_position(existing.last().map(|b| b.position.as_str()), None);
                    let bid = self.alloc_id("blk");
                    let (now, hlc) = self.next_hlc();
                    let blk = BlockItem {
                        id: bid.clone(),
                        note_id: note_id.clone(),
                        position: pos,
                        block_type: "todo".to_string(),
                        content: trimmed.to_string(),
                        checked: false,
                        indent: 0,
                        deleted: false,
                        hlc: hlc.clone(),
                        updated_at: now,
                        props_json: String::new(),
                    };
                    self.blocks.insert(bid, blk.clone());
                    self.record_op("block", &blk.id, &hlc, serde_json::to_value(&blk).unwrap());
                    created.push(blk);
                }
                let (now, _) = self.next_hlc();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                Ok(serde_json::to_value(created).unwrap())
            }
            "clear_completed" => {
                let note_id = params
                    .get("note_id")
                    .and_then(Value::as_str)
                    .ok_or("note_id is required")?
                    .to_string();
                let ids: Vec<String> = self
                    .blocks
                    .values()
                    .filter(|b| {
                        b.note_id == note_id && !b.deleted && b.block_type == "todo" && b.checked
                    })
                    .map(|b| b.id.clone())
                    .collect();
                let mut count = 0i64;
                for bid in ids {
                    let (now, hlc) = self.next_hlc();
                    if let Some(blk) = self.blocks.get_mut(&bid) {
                        blk.deleted = true;
                        blk.hlc = hlc.clone();
                        blk.updated_at = now;
                        let snap = serde_json::to_value(blk.clone()).unwrap();
                        self.record_op("block", &bid, &hlc, snap);
                        count += 1;
                    }
                }
                let (now, _) = self.next_hlc();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                Ok(json!({ "cleared": count }))
            }
            "uncheck_all" => {
                let note_id = params
                    .get("note_id")
                    .and_then(Value::as_str)
                    .ok_or("note_id is required")?
                    .to_string();
                let ids: Vec<String> = self
                    .blocks
                    .values()
                    .filter(|b| {
                        b.note_id == note_id && !b.deleted && b.block_type == "todo" && b.checked
                    })
                    .map(|b| b.id.clone())
                    .collect();
                let mut count = 0i64;
                for bid in ids {
                    let (now, hlc) = self.next_hlc();
                    if let Some(blk) = self.blocks.get_mut(&bid) {
                        blk.checked = false;
                        blk.hlc = hlc.clone();
                        blk.updated_at = now;
                        let snap = serde_json::to_value(blk.clone()).unwrap();
                        self.record_op("block", &bid, &hlc, snap);
                        count += 1;
                    }
                }
                let (now, _) = self.next_hlc();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                Ok(json!({ "unchecked": count }))
            }
            "replace_note_blocks" => {
                let note_id = params
                    .get("note_id")
                    .and_then(Value::as_str)
                    .ok_or("note_id is required")?
                    .to_string();
                let md = params
                    .get("markdown")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !self.notes.contains_key(&note_id) {
                    return Err(format!("note {note_id} not found"));
                }
                let existing_ids: Vec<String> = self
                    .blocks
                    .values()
                    .filter(|b| b.note_id == note_id && !b.deleted)
                    .map(|b| b.id.clone())
                    .collect();
                for bid in existing_ids {
                    let (now, hlc) = self.next_hlc();
                    if let Some(blk) = self.blocks.get_mut(&bid) {
                        blk.deleted = true;
                        blk.hlc = hlc.clone();
                        blk.updated_at = now;
                    }
                }
                for (idx, parsed) in parse_markdown_blocks(md).into_iter().enumerate() {
                    let bid = self.alloc_id("blk");
                    let (now, hlc) = self.next_hlc();
                    let blk = BlockItem {
                        id: bid.clone(),
                        note_id: note_id.clone(),
                        position: position_for_index(idx),
                        block_type: parsed.block_type,
                        content: parsed.content,
                        checked: parsed.checked,
                        indent: parsed.indent,
                        deleted: false,
                        hlc: hlc.clone(),
                        updated_at: now,
                        props_json: parsed.props_json,
                    };
                    self.blocks.insert(bid, blk);
                }
                let (now, _) = self.next_hlc();
                if let Some(n) = self.notes.get_mut(&note_id) {
                    n.updated_at = now;
                }
                let detail = self.build_detail(&note_id)?;
                Ok(serde_json::to_value(detail).unwrap())
            }
            "export_markdown" => {
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("id is required")?;
                let detail = self.build_detail(id)?;
                let md = render_note_markdown(&detail);
                Ok(json!({ "markdown": md }))
            }
            "list_tags" => {
                let mut counts: BTreeMap<String, i64> = BTreeMap::new();
                for note in self.notes.values().filter(|n| !n.trashed) {
                    let blocks = self.blocks_for_note(&note.id);
                    for tag in self.tags_for_note(note, &blocks) {
                        *counts.entry(tag).or_insert(0) += 1;
                    }
                }
                let mut out: Vec<TagCount> = counts
                    .into_iter()
                    .map(|(tag, count)| TagCount { tag, count })
                    .collect();
                out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
                Ok(serde_json::to_value(out).unwrap())
            }
            "search_notes" => {
                let query = params
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                let limit = params
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(50)
                    .max(0) as usize;
                if query.is_empty() {
                    return Ok(json!([]));
                }
                let mut scored: Vec<SearchHit> = self
                    .notes
                    .values()
                    .filter(|n| !n.trashed)
                    .filter_map(|n| {
                        let summary = self.build_summary(n);
                        let blocks = self.blocks_for_note(&n.id);
                        let (score, snippet, block_id) = score_note(&summary, &blocks, &query);
                        if score > 0 {
                            Some(SearchHit {
                                snippet: if snippet.is_empty() {
                                    summary.preview.clone()
                                } else {
                                    snippet
                                },
                                block_id,
                                note: summary,
                                score,
                            })
                        } else {
                            None
                        }
                    })
                    .collect();
                scored.sort_by(|a, b| {
                    b.score
                        .cmp(&a.score)
                        .then_with(|| b.note.updated_at.cmp(&a.note.updated_at))
                });
                scored.truncate(limit);
                Ok(serde_json::to_value(scored).unwrap())
            }
            "purge_trash" => {
                let target = params
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let to_remove: Vec<String> = self
                    .notes
                    .values()
                    .filter(|n| n.trashed && target.as_ref().is_none_or(|tid| &n.id == tid))
                    .map(|n| n.id.clone())
                    .collect();
                let count = to_remove.len() as i64;
                for nid in to_remove {
                    let (at, hlc) = self.next_hlc();
                    self.remember_purge(&nid, &hlc, at);
                    self.queue_purge(&nid, &hlc, at);
                }
                Ok(json!({ "purged": count }))
            }
            "sync_get_config" => Ok(serde_json::to_value(&self.sync_config).unwrap()),
            "sync_set_config" => {
                let mut next = self.sync_config.clone();
                if let Some(url) = params.get("server_url").and_then(Value::as_str) {
                    next.server_url = url.trim().to_string();
                }
                if let Some(tok) = params.get("auth_token").and_then(Value::as_str) {
                    next.auth_token = tok.trim().to_string();
                }
                if let Some(dev) = params.get("device_id").and_then(Value::as_str) {
                    if dev.trim().is_empty() {
                        return Err("device_id can't be empty".to_string());
                    }
                    next.device_id = dev.trim().to_string();
                }
                let moved = next.server_url != self.sync_config.server_url
                    || next.auth_token != self.sync_config.auth_token;
                self.sync_config = next;
                if moved {
                    self.sync_config.last_server_seq = 0;
                    self.queue_everything();
                } else if let Some(seq) = params.get("last_server_seq").and_then(Value::as_i64) {
                    self.sync_config.last_server_seq = seq.max(0);
                }
                Ok(serde_json::to_value(&self.sync_config).unwrap())
            }
            "sync_prepare_push" => {
                let pending: Vec<SyncOp> = self
                    .sync_ops
                    .iter()
                    .filter(|op| op.seq == 0)
                    .cloned()
                    .collect();
                Ok(serde_json::to_value(SyncPushPayload {
                    since_seq: self.sync_config.last_server_seq,
                    ops: pending,
                })
                .unwrap())
            }
            "sync_apply_pull" => {
                let server_seq = params
                    .get("server_seq")
                    .and_then(Value::as_i64)
                    .unwrap_or(self.sync_config.last_server_seq);
                let mut acked = 0i64;
                if let Some(acked_ids) = params.get("acked_op_ids").and_then(Value::as_array) {
                    let ack_set: BTreeSet<&str> =
                        acked_ids.iter().filter_map(Value::as_str).collect();
                    for op in &mut self.sync_ops {
                        if op.seq == 0 && ack_set.contains(op.op_id.as_str()) {
                            op.seq = server_seq.max(1);
                            acked += 1;
                        }
                    }
                }
                let mut applied = 0i64;
                if let Some(remote_ops) = params.get("ops").and_then(Value::as_array) {
                    for raw_op in remote_ops {
                        if let Ok(op) = serde_json::from_value::<SyncOp>(raw_op.clone())
                            && self.apply_remote_lww(&op)
                        {
                            applied += 1;
                        }
                    }
                }
                if server_seq >= self.sync_config.last_server_seq {
                    self.sync_config.last_server_seq = server_seq;
                } else {
                    self.sync_config.last_server_seq = 0;
                    self.queue_everything();
                }
                Ok(serde_json::to_value(SyncPullResponse {
                    applied,
                    acked,
                    last_server_seq: self.sync_config.last_server_seq,
                })
                .unwrap())
            }
            other => Err(format!("unknown op \"{other}\"")),
        }
    }

    fn apply_remote_lww(&mut self, op: &SyncOp) -> bool {
        let Ok(payload) = serde_json::from_str::<Value>(&op.payload_json) else {
            return false;
        };
        match op.entity_type.as_str() {
            "note" => {
                if self.purged_notes.contains_key(&op.entity_id) {
                    return false;
                }
                if payload.get("purged").and_then(Value::as_bool) == Some(true) {
                    let at = payload.get("updated_at").and_then(Value::as_i64).unwrap_or(self.clock_ms);
                    self.remember_purge(&op.entity_id, &op.hlc, at);
                    return true;
                }
                let local_hlc = self
                    .notes
                    .get(&op.entity_id)
                    .map(|n| n.hlc.as_str())
                    .unwrap_or("");
                if op.hlc.as_str() <= local_hlc {
                    return false;
                }
                let stored = StoredNote {
                    id: op.entity_id.clone(),
                    kind: payload
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("note")
                        .to_string(),
                    title: payload
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    pinned: payload
                        .get("pinned")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    trashed: payload
                        .get("trashed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    created_at: payload
                        .get("created_at")
                        .and_then(Value::as_i64)
                        .unwrap_or(self.clock_ms),
                    updated_at: payload
                        .get("updated_at")
                        .and_then(Value::as_i64)
                        .unwrap_or(self.clock_ms),
                    hlc: op.hlc.clone(),
                };
                self.notes.insert(op.entity_id.clone(), stored);
                true
            }
            "block" => {
                let local_hlc = self
                    .blocks
                    .get(&op.entity_id)
                    .map(|b| b.hlc.as_str())
                    .unwrap_or("");
                if op.hlc.as_str() <= local_hlc {
                    return false;
                }
                if let Ok(mut blk) = serde_json::from_value::<BlockItem>(payload)
                    && !self.purged_notes.contains_key(&blk.note_id)
                {
                    blk.hlc = op.hlc.clone();
                    self.blocks.insert(op.entity_id.clone(), blk);
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

impl InMemoryInner {
    fn call_raw_locked(&mut self, req_json: &str) -> Result<String, String> {
        let val: Value =
            serde_json::from_str(req_json).map_err(|e| format!("invalid request JSON: {e}"))?;
        let op = val
            .get("op")
            .and_then(Value::as_str)
            .ok_or("op is required")?;
        let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
        match self.dispatch(op, &params) {
            Ok(data) => Ok(json!({ "ok": true, "data": data }).to_string()),
            Err(error) => Ok(json!({ "ok": false, "error": error }).to_string()),
        }
    }
}

impl CoreClient for InMemoryCore {
    fn backend_name(&self) -> &'static str {
        "in-memory"
    }

    fn call_raw(&self, req_json: &str) -> Result<String, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        inner.call_raw_locked(req_json)
    }

    fn sync_prepare_push_if(
        &self,
        current: &dyn Fn(&SyncConfig) -> bool,
    ) -> Result<Option<SyncPushPayload>, String> {
        let mut inner = self.inner.lock().map_err(|_| "InMemoryCore mutex poisoned")?;
        if !current(&inner.sync_config) {
            return Ok(None);
        }
        call_typed_with(|req| inner.call_raw_locked(req), "sync_prepare_push", json!({})).map(Some)
    }

    fn sync_apply_pull_if(
        &self,
        current: &dyn Fn(&SyncConfig) -> bool,
        pull: &PullPayload,
    ) -> Result<Option<SyncPullResponse>, String> {
        let mut inner = self.inner.lock().map_err(|_| "InMemoryCore mutex poisoned")?;
        if !current(&inner.sync_config) {
            return Ok(None);
        }
        call_typed_with(|req| inner.call_raw_locked(req), "sync_apply_pull", json!(pull)).map(Some)
    }

    fn cas_update_title(
        &self,
        note_id: &str,
        new_title: &str,
        expected: ExpectedText<'_>,
    ) -> Result<CasOutcome<NoteSummary>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_cas_update_title(|req| inner.call_raw_locked(req), note_id, new_title, expected)
    }

    fn cas_upsert_block(
        &self,
        note_id: &str,
        block_id: &str,
        new_content: &str,
        expected: ExpectedText<'_>,
    ) -> Result<CasOutcome<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_cas_upsert_block(
            |req| inner.call_raw_locked(req),
            note_id,
            block_id,
            new_content,
            expected,
        )
    }

    fn delete_block_if_empty_paragraph(
        &self,
        note_id: &str,
        block_id: &str,
    ) -> Result<Option<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_delete_block_if_empty_paragraph(|req| inner.call_raw_locked(req), note_id, block_id)
    }

    fn restore_block_if_absent(
        &self,
        params: &UpsertBlockParams,
    ) -> Result<Option<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_restore_block_if_absent(|req| inner.call_raw_locked(req), params)
    }

    fn restore_absent_blocks(
        &self,
        note_id: &str,
        items: &[UpsertBlockParams],
    ) -> Result<Vec<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_restore_absent_blocks(|req| inner.call_raw_locked(req), note_id, items)
    }

    fn delete_matching_blocks(
        &self,
        note_id: &str,
        expected: &[BlockItem],
    ) -> Result<Vec<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_delete_matching_blocks(|req| inner.call_raw_locked(req), note_id, expected)
    }

    fn apply_atomic_block_plan(
        &self,
        plan: &AtomicBlockPlan,
    ) -> Result<Option<AtomicPlanResult>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_apply_atomic_block_plan(|req| inner.call_raw_locked(req), plan, None)
    }

    fn save_document(
        &self, plan: &AtomicBlockPlan, base_title: &str, title: &str,
    ) -> Result<Option<NoteDetail>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_save_document(|req| inner.call_raw_locked(req), plan, base_title, title)
    }

    fn empty_confirmed_trash(
        &self, expected: &BTreeSet<String>,
    ) -> Result<Option<PurgedResult>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_empty_confirmed_trash(|req| inner.call_raw_locked(req), expected)
    }

    fn convert_note_kind_atomic(
        &self,
        note_id: &str,
        target_kind: &str,
        expected_kind: &str,
        restore_types: Option<&[KindBlockDelta]>,
    ) -> Result<Option<(NoteSummary, Vec<KindBlockDelta>)>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_convert_note_kind_atomic(
            |req| inner.call_raw_locked(req),
            note_id,
            target_kind,
            expected_kind,
            restore_types,
        )
    }

    fn clear_completed_atomic(&self, note_id: &str) -> Result<Vec<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_clear_completed_atomic(|req| inner.call_raw_locked(req), note_id)
    }

    fn uncheck_all_atomic(&self, note_id: &str) -> Result<Vec<String>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_uncheck_all_atomic(|req| inner.call_raw_locked(req), note_id)
    }

    fn toggle_todo_if_needed(
        &self,
        note_id: &str,
        block_id: &str,
        target_checked: bool,
    ) -> Result<Option<BlockItem>, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "InMemoryCore mutex poisoned".to_string())?;
        run_toggle_todo_if_needed(
            |req| inner.call_raw_locked(req),
            note_id,
            block_id,
            target_checked,
        )
    }
}

// ============================================================================
// Pure Utilities: Tags, Blood-Compatible Fractional Indexing, Search, Markdown
// ============================================================================

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_798_000_000_000)
}

pub fn extract_tags_into(text: &str, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let boundary_before = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if boundary_before {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'-'
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start && bytes[start].is_ascii_alphabetic() {
                    out.insert(text[start..end].to_ascii_lowercase());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

const FRAC_DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn frac_digit_value(c: u8) -> Option<usize> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as usize),
        b'A'..=b'Z' => Some((c - b'A') as usize + 10),
        b'a'..=b'z' => Some((c - b'a') as usize + 36),
        _ => None,
    }
}

fn frac_integer_len(head: u8) -> Option<usize> {
    match head {
        b'a'..=b'z' => Some((head - b'a') as usize + 2),
        b'A'..=b'Z' => Some((b'Z' - head) as usize + 2),
        _ => None,
    }
}

fn frac_integer_part(key: &str) -> Option<&str> {
    let head = *key.as_bytes().first()?;
    let n = frac_integer_len(head)?;
    if n > key.len() {
        return None;
    }
    Some(&key[..n])
}

/// Validates a fractional index key using the exact rules in `blood/core/order.blood`.
pub fn is_valid_position(key: &str) -> bool {
    if key.is_empty() || !key.bytes().all(|c| frac_digit_value(c).is_some()) {
        return false;
    }
    let Some(int) = frac_integer_part(key) else {
        return false;
    };
    if key.len() == 27 && key.starts_with('A') && key[1..].bytes().all(|b| b == b'0') {
        return false;
    }
    key.len() == int.len() || !key.ends_with('0')
}

fn frac_step_integer(int: &str, up: bool) -> Option<String> {
    let head = int.as_bytes()[0];
    let mut digits: Vec<usize> = int.as_bytes()[1..]
        .iter()
        .map(|&b| frac_digit_value(b).unwrap_or(0))
        .collect();
    let mut carry = true;
    for d in digits.iter_mut().rev() {
        if !carry {
            break;
        }
        if up {
            if *d == 61 {
                *d = 0;
            } else {
                *d += 1;
                carry = false;
            }
        } else if *d == 0 {
            *d = 61;
        } else {
            *d -= 1;
            carry = false;
        }
    }
    let next_head = if carry {
        if up {
            if head == b'z' {
                return None;
            }
            if head == b'Z' { b'a' } else { head + 1 }
        } else {
            if head == b'A' {
                return None;
            }
            if head == b'a' { b'Z' } else { head - 1 }
        }
    } else {
        head
    };
    if carry {
        let want = frac_integer_len(next_head).unwrap_or(2) - 1;
        digits = vec![if up { 0 } else { 61 }; want];
    }
    let mut out = String::with_capacity(1 + digits.len());
    out.push(next_head as char);
    for d in digits {
        out.push(FRAC_DIGITS[d] as char);
    }
    Some(out)
}

fn frac_midpoint(a: &str, b: Option<&str>) -> String {
    let mut out = String::new();
    let mut at = 0usize;
    let mut bounded = b.is_some();
    let hi = b.unwrap_or("");
    loop {
        let lo_d = a
            .as_bytes()
            .get(at)
            .and_then(|&c| frac_digit_value(c))
            .unwrap_or(0);
        let hi_d = if bounded {
            hi.as_bytes()
                .get(at)
                .and_then(|&c| frac_digit_value(c))
                .unwrap_or(62)
        } else {
            62
        };
        if bounded && lo_d == hi_d {
            out.push(FRAC_DIGITS[lo_d] as char);
            at += 1;
            continue;
        }
        if hi_d - lo_d > 1 {
            out.push(FRAC_DIGITS[(lo_d + hi_d + 1) / 2] as char);
            return out;
        }
        if bounded && hi.len() > at + 1 {
            out.push(FRAC_DIGITS[hi_d] as char);
            return out;
        }
        out.push(FRAC_DIGITS[lo_d] as char);
        bounded = false;
        at += 1;
    }
}

/// Computes a Blood-compatible fractional index strictly between `after` and `before`,
/// returning `None` if either bound is malformed or `after >= before`.
pub fn position_between(after: Option<&str>, before: Option<&str>) -> Option<String> {
    if let Some(a) = after
        && !is_valid_position(a)
    {
        return None;
    }
    if let Some(b) = before
        && !is_valid_position(b)
    {
        return None;
    }
    match (after, before) {
        (None, None) => Some("a0".to_string()),
        (None, Some(hi)) => {
            let int = frac_integer_part(hi)?;
            let frac = &hi[int.len()..];
            if int.len() == 27 && int.starts_with('A') && int[1..].bytes().all(|b| b == b'0') {
                return Some(format!("{int}{}", frac_midpoint("", Some(frac))));
            }
            if int < hi {
                return Some(int.to_string());
            }
            Some(
                frac_step_integer(int, false)
                    .unwrap_or_else(|| format!("{int}{}", frac_midpoint("", Some(frac)))),
            )
        }
        (Some(lo), None) => {
            let int = frac_integer_part(lo)?;
            let frac = &lo[int.len()..];
            Some(
                frac_step_integer(int, true)
                    .unwrap_or_else(|| format!("{int}{}", frac_midpoint(frac, None))),
            )
        }
        (Some(lo), Some(hi)) => {
            if lo >= hi {
                return None;
            }
            let lo_int = frac_integer_part(lo)?;
            let hi_int = frac_integer_part(hi)?;
            let lo_frac = &lo[lo_int.len()..];
            if lo_int == hi_int {
                let hi_frac = &hi[hi_int.len()..];
                return Some(format!("{lo_int}{}", frac_midpoint(lo_frac, Some(hi_frac))));
            }
            if let Some(next) = frac_step_integer(lo_int, true)
                && next.as_str() < hi
            {
                return Some(next);
            }
            Some(format!("{lo_int}{}", frac_midpoint(lo_frac, None)))
        }
    }
}

pub fn position_for_index(idx: usize) -> String {
    let mut pos = "a0".to_string();
    for _ in 0..idx {
        pos = position_between(Some(&pos), None).unwrap_or_else(|| format!("{pos}V"));
    }
    pos
}

/// Computes a lexicographically ordered Blood-valid midpoint between `after` and `before`.
pub fn midpoint_position(after: Option<&str>, before: Option<&str>) -> String {
    position_between(after, before).unwrap_or_else(|| match after {
        Some(a) => format!("{a}V"),
        None => "a0".to_string(),
    })
}

fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> i64 {
    if needle.is_empty() {
        return 1;
    }
    let h_lower = haystack.to_lowercase();
    if let Some(pos) = h_lower.find(needle) {
        return if pos == 0 { 120 } else { 80 };
    }
    let mut n_chars = needle.chars().peekable();
    let mut matched = 0i64;
    for ch in h_lower.chars() {
        if n_chars.peek() == Some(&ch) {
            n_chars.next();
            matched += 1;
        }
    }
    if n_chars.peek().is_none() {
        25 + matched * 2
    } else {
        0
    }
}

fn score_note(summary: &NoteSummary, blocks: &[BlockItem], query: &str) -> (i64, String, String) {
    let q = query.trim_start_matches('#');
    let mut score = 0i64;
    let mut snippet = String::new();
    let mut block_id = String::new();

    let title_s = fuzzy_subsequence_score(&summary.title, q);
    if title_s > 0 {
        score += title_s * 3;
    }
    for tag in &summary.tags {
        let ts = fuzzy_subsequence_score(tag, q);
        if ts > 0 {
            score += ts * 2;
        }
    }
    for b in blocks {
        let bs = fuzzy_subsequence_score(&b.content, q);
        if bs > 0 {
            score += bs;
            snippet = b.content.clone();
            block_id = b.id.clone();
            break;
        }
    }
    if score > 0 && summary.pinned {
        score += 10;
    }
    (score, snippet, block_id)
}

pub fn render_note_markdown(note: &NoteDetail) -> String {
    let mut lines = Vec::new();
    if !note.title.trim().is_empty() {
        lines.push(format!("# {}", note.title.trim()));
        lines.push(String::new());
    }
    let mut num_idx = 0usize;
    for b in &note.blocks {
        let indent = "  ".repeat(b.indent.clamp(0, 3) as usize);
        if b.block_type != "numbered" {
            num_idx = 0;
        }
        match b.block_type.as_str() {
            "h1" => lines.push(format!("# {}", b.content)),
            "h2" => lines.push(format!("## {}", b.content)),
            "h3" => lines.push(format!("### {}", b.content)),
            "bullet" => lines.push(format!("{indent}- {}", b.content)),
            "numbered" => {
                num_idx += 1;
                lines.push(format!("{indent}{num_idx}. {}", b.content));
            }
            "todo" => {
                let mark = if b.checked { "x" } else { " " };
                lines.push(format!("{indent}- [{mark}] {}", b.content));
            }
            "quote" => lines.push(format!("> {}", b.content)),
            "code" => {
                let lang = serde_json::from_str::<Value>(&b.props_json)
                    .ok()
                    .and_then(|v| Some(v.get("lang")?.as_str()?.trim().to_string()))
                    .unwrap_or_default();
                lines.push(format!("```{lang}"));
                lines.push(b.content.clone());
                lines.push("```".to_string());
            }
            "divider" => lines.push("---".to_string()),
            _ => lines.push(b.content.clone()),
        }
    }
    lines.join("\n")
}

pub fn parse_markdown_blocks(md: &str) -> Vec<NewBlockInput> {
    let mut out = Vec::new();
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_fence_raw = String::new();
    let mut code_lines: Vec<String> = Vec::new();
    for raw in md.lines() {
        if let Some(rest) = raw.trim_start().strip_prefix("```")
            && (in_code || !rest.contains('`'))
        {
            if in_code {
                let props_json = if code_lang.is_empty() {
                    String::new()
                } else {
                    json!({ "lang": code_lang }).to_string()
                };
                out.push(NewBlockInput {
                    block_type: "code".to_string(),
                    content: code_lines.join("\n"),
                    checked: false,
                    indent: 0,
                    props_json,
                });
                code_lines.clear();
                code_lang.clear();
                code_fence_raw.clear();
                in_code = false;
            } else {
                code_lang = rest.trim().to_string();
                code_fence_raw = raw.to_string();
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(raw.to_string());
            continue;
        }
        let leading_spaces = raw.bytes().take_while(|&b| b == b' ').count();
        let indent = (leading_spaces / 2).min(3) as i64;
        let line = raw.trim_start();
        if line.is_empty() {
            continue;
        }
        if line == "---" || line == "***" {
            out.push(NewBlockInput {
                block_type: "divider".to_string(),
                content: String::new(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("### ") {
            out.push(NewBlockInput {
                block_type: "h3".to_string(),
                content: rest.to_string(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("## ") {
            out.push(NewBlockInput {
                block_type: "h2".to_string(),
                content: rest.to_string(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("# ") {
            out.push(NewBlockInput {
                block_type: "h1".to_string(),
                content: rest.to_string(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        } else if let Some(rest) = line
            .strip_prefix("- [x] ")
            .or_else(|| line.strip_prefix("- [X] "))
            .or_else(|| line.strip_prefix("* [x] "))
            .or_else(|| line.strip_prefix("* [X] "))
            .or_else(|| line.strip_prefix("[x] "))
            .or_else(|| line.strip_prefix("[X] "))
        {
            out.push(NewBlockInput {
                block_type: "todo".to_string(),
                content: rest.to_string(),
                checked: true,
                indent,
                props_json: String::new(),
            });
        } else if let Some(rest) = line
            .strip_prefix("- [ ] ")
            .or_else(|| line.strip_prefix("* [ ] "))
            .or_else(|| line.strip_prefix("[ ] "))
            .or_else(|| line.strip_prefix("[] "))
        {
            out.push(NewBlockInput {
                block_type: "todo".to_string(),
                content: rest.to_string(),
                checked: false,
                indent,
                props_json: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            out.push(NewBlockInput {
                block_type: "bullet".to_string(),
                content: rest.to_string(),
                checked: false,
                indent,
                props_json: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("> ") {
            out.push(NewBlockInput {
                block_type: "quote".to_string(),
                content: rest.to_string(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        } else if let Some(rest) = strip_numbered_prefix(line) {
            out.push(NewBlockInput {
                block_type: "numbered".to_string(),
                content: rest.to_string(),
                checked: false,
                indent,
                props_json: String::new(),
            });
        } else {
            out.push(NewBlockInput {
                block_type: "paragraph".to_string(),
                content: line.to_string(),
                checked: false,
                indent: 0,
                props_json: String::new(),
            });
        }
    }
    if in_code {
        if code_lines.is_empty() {
            out.push(NewBlockInput::paragraph(code_fence_raw));
        } else {
            let props_json = if code_lang.is_empty() {
                String::new()
            } else {
                json!({ "lang": code_lang }).to_string()
            };
            out.push(NewBlockInput {
                block_type: "code".to_string(),
                content: code_lines.join("\n"),
                checked: false,
                indent: 0,
                props_json,
            });
        }
    }
    out
}

fn strip_numbered_prefix(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && line.as_bytes().get(digits..digits + 2) == Some(b". ") {
        Some(&line[digits + 2..])
    } else {
        None
    }
}

pub fn format_relative_time(updated_at: i64, reference_now: i64) -> String {
    let diff_sec = ((reference_now - updated_at) / 1000).max(0);
    if diff_sec < 60 {
        "now".to_string()
    } else if diff_sec < 3600 {
        format!("{}m", diff_sec / 60)
    } else if diff_sec < 86_400 {
        format!("{}h", diff_sec / 3600)
    } else if diff_sec < 172_800 {
        "Yesterday".to_string()
    } else {
        format!("{}d", diff_sec / 86_400)
    }
}
