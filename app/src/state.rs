//! Application state and all user interaction handlers for Blood Notes.

mod recovery;

use crate::bridge::{
    AtomicBlockPlan, BaselineMerge, BlockGuard, BlockItem, CasOutcome, CoreClient, ExpectedText,
    InMemoryCore, KindBlockDelta, ListNotesParams, NewBlockInput, NoteDetail, NoteSummary,
    SearchHit, SyncConfig, TagCount, UpsertBlockParams, block_to_upsert_params, now_ms,
    open_startup_core, parse_markdown_blocks, position_between, render_note_markdown,
    resolve_db_path,
};
use crate::sync_worker::{
    PairingConfig, SyncStatus, SyncWorker, format_pairing_uri, parse_pairing_uri,
};
use crate::updater::{self, CURRENT_VERSION, UpdateStatus, UpdateWorker};
use rune::prefs::Prefs;
use rune::{ColorScheme, InputCause, TextEdit, Tx, WakeKey};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// "Now" for the seeded demo workspace, so its relative timestamps never drift.
pub const DEMO_NOW_MS: i64 = 1_798_000_000_000;

/// Debounce window for rapid keystrokes in blocks and titles (~140ms).
pub const EDIT_DEBOUNCE_MS: u64 = 140;

/// How long a failed save waits before it is tried again.
const SAVE_RETRY: Duration = Duration::from_secs(2);

/// Steps `⌘Z` can take back, typing included.
pub const MAX_UNDO_STEPS: usize = 64;

/// Rune bounds each editor's own history. Keep only a few inactive editors on mobile and desktop.
pub(crate) const MAX_RECENT_DOCS: usize = 4;

/// Seconds a toast stays up before it dismisses itself.
pub const TOAST_SECS: f64 = 2.5;

/// Seconds a toast that offers `Undo` stays up.
pub const UNDO_TOAST_SECS: f64 = 5.0;

/// Seconds a code block shows its inline "Copied" confirmation.
pub const CODE_COPY_SECS: f64 = 1.4;

/// Deepest nesting level for list items and blocks.
pub const MAX_INDENT: i64 = 3;

// What an empty palette query lists, so the commands below stay in view.
const PALETTE_RECENT_NOTES: usize = 4;
const PALETTE_TOP_TAGS: usize = 3;
const PALETTE_SEARCH_LIMIT: i64 = 20;

const TOAST_WAKE: WakeKey = WakeKey::new(1);
const CLOCK_WAKE: WakeKey = WakeKey::new(2);
const EXTERNAL_DB_WAKE: WakeKey = WakeKey::new(3);
const CODE_COPY_WAKE: WakeKey = WakeKey::new(4);
const EXTERNAL_DB_POLL_SECS: f64 = 0.5;

/// What an empty search result offers instead of another try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EmptySearchAction {
    SearchAll,
    Create(String),
}

/// The one check or uncheck that More can take back.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckUndo {
    /// A step in the list's own history.
    List(u64),
    /// The top of the document's native history, as it stood right after the check.
    Inline {
        revision: u64,
        depth: usize,
        checked: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    All,
    Lists,
    Trash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MobilePane {
    List,
    Editor,
}

/// Active drag session on the Geist sidebar resize rail. Movement < 3pt is treated as a
/// single-click toggle; >= 3pt resizes live and suppresses the toggle click.
#[derive(Clone, Copy, Debug)]
pub struct SidebarDragState {
    pub start_x: f32,
    pub start_width: f32,
    pub start_open: bool,
    pub moved: bool,
}

/// One-shot hover hint trigger for `shadcn-geist`'s `SidebarIcon` inner line, driven on
/// Rune's native display-rate GPU `Sequence` clock (no timer polling or view rebuilds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SidebarIconHint {
    pub is_close: bool,
    pub seq: u64,
}

#[derive(Clone, Debug)]
pub struct SlashMenuState {
    pub block_id: String,
    pub query: String,
    pub selected: usize,
    /// Opened from the mobile formatting bar rather than by typing `/`: preserves existing text.
    pub from_button: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SlashCommand {
    pub block_type: &'static str,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand { block_type: "paragraph", label: "Paragraph", shortcut: "text" },
    SlashCommand { block_type: "h1", label: "Heading 1", shortcut: "# " },
    SlashCommand { block_type: "h2", label: "Heading 2", shortcut: "## " },
    SlashCommand { block_type: "h3", label: "Heading 3", shortcut: "### " },
    SlashCommand { block_type: "todo", label: "To-Do", shortcut: "[] " },
    SlashCommand { block_type: "bullet", label: "Bullet List", shortcut: "- " },
    SlashCommand { block_type: "numbered", label: "Numbered List", shortcut: "1. " },
    SlashCommand { block_type: "quote", label: "Quote", shortcut: "> " },
    SlashCommand { block_type: "code", label: "Code Block", shortcut: "```" },
    SlashCommand { block_type: "divider", label: "Divider", shortcut: "---" },
];

#[derive(Clone, Debug)]
pub enum PaletteEntry {
    /// A recent note, or a search result with the text that matched.
    Note(SearchHit),
    Tag(TagCount),
    Command {
        id: &'static str,
        label: &'static str,
        shortcut: &'static str,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitAction {
    Quit,
    Restart,
}

/// A text field of the open note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextTarget {
    Title,
    Block(String),
}

/// One step `⌘Z` or a toast's `Undo` can take back, with all it needs to put things back.
/// Running one gives the step that takes it back again, which is what `⌘⇧Z` runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    Trash {
        note_id: String,
        was_pinned: bool,
    },
    /// A trashed note was restored by undoing: back into Trash with it.
    Restore {
        note_id: String,
    },
    /// Items were removed together.
    ClearCompleted {
        note_id: String,
        items: Vec<BlockItem>,
    },
    /// `To List` or `To Note`, with the before/after type and check of each block it changed.
    ConvertKind {
        note_id: String,
        prev_kind: String,
        prev_types: Vec<KindBlockDelta>,
    },
    /// All of these were checked or unchecked at once; before, they were `prev_checked`.
    UncheckAll {
        note_id: String,
        checked_ids: Vec<String>,
        prev_checked: bool,
    },
    ToggleTodo {
        note_id: String,
        block_id: String,
        prev_checked: bool,
    },
    IndentBlock {
        note_id: String,
        block_id: String,
        prev_indent: i64,
        after_indent: i64,
    },
    ReorderBlock {
        note_id: String,
        block_id: String,
        prev_position: String,
        after_position: String,
    },
    /// Items were added together: one from quick-add, or every line of a paste.
    AddQuickTodos {
        note_id: String,
        items: Vec<BlockItem>,
    },
    /// A single block inserted below `return_to` (e.g. `⌘Enter` exiting a code block).
    InsertBlock {
        note_id: String,
        block_id: String,
        return_to: String,
        return_caret: usize,
    },
    /// Undoing [`Self::InsertBlock`]: redoing puts `item` back and focuses it at 0.
    RestoreInsertedBlock {
        note_id: String,
        item: BlockItem,
        return_to: String,
        return_caret: usize,
    },
    DeleteBlock {
        note_id: String,
        item: BlockItem,
    },
    /// Enter split `before` in two: `above` is what it left there, `below` is the new block.
    SplitBlock {
        note_id: String,
        before: BlockItem,
        above: BlockItem,
        below: BlockItem,
    },
    /// A split was undone: `joined` was `above` and `below`.
    JoinBlocks {
        note_id: String,
        joined: BlockItem,
        above: BlockItem,
        below: BlockItem,
    },
    /// A paste, merge or change of type turned the blocks `before` into `after`.
    EditBlocks {
        note_id: String,
        before: Vec<BlockItem>,
        after: Vec<BlockItem>,
    },
    /// Typing turned the text `before` into `after`.
    TextChange {
        note_id: String,
        target: TextTarget,
        before: String,
        after: String,
        before_caret: usize,
        after_caret: usize,
    },
}

impl Undo {
    pub fn note_id(&self) -> &str {
        match self {
            Self::Trash { note_id, .. }
            | Self::Restore { note_id, .. }
            | Self::ClearCompleted { note_id, .. }
            | Self::ConvertKind { note_id, .. }
            | Self::UncheckAll { note_id, .. }
            | Self::ToggleTodo { note_id, .. }
            | Self::IndentBlock { note_id, .. }
            | Self::ReorderBlock { note_id, .. }
            | Self::AddQuickTodos { note_id, .. }
            | Self::InsertBlock { note_id, .. }
            | Self::RestoreInsertedBlock { note_id, .. }
            | Self::DeleteBlock { note_id, .. }
            | Self::SplitBlock { note_id, .. }
            | Self::JoinBlocks { note_id, .. }
            | Self::EditBlocks { note_id, .. }
            | Self::TextChange { note_id, .. } => note_id,
        }
    }

    fn is_typing_in(&self, block_id: &str) -> bool {
        matches!(self, Self::TextChange { target: TextTarget::Block(id), .. } if id == block_id)
    }

    fn references_block(&self, block_id: &str) -> bool {
        match self {
            Self::TextChange {
                target: TextTarget::Block(id),
                ..
            }
            | Self::ToggleTodo { block_id: id, .. }
            | Self::IndentBlock { block_id: id, .. }
            | Self::ReorderBlock { block_id: id, .. } => id == block_id,
            Self::InsertBlock {
                block_id: id,
                return_to,
                ..
            } => id == block_id || return_to == block_id,
            Self::RestoreInsertedBlock {
                item, return_to, ..
            } => item.id == block_id || return_to == block_id,
            Self::DeleteBlock { item, .. } => item.id == block_id,
            Self::AddQuickTodos { items, .. } | Self::ClearCompleted { items, .. } => {
                items.iter().any(|b| b.id == block_id)
            }
            Self::SplitBlock { above, .. } => above.id == block_id,
            Self::EditBlocks { before, after, .. } => {
                before.iter().chain(after).any(|b| b.id == block_id)
            }
            _ => false,
        }
    }
}

/// Typing still going on in one field. It becomes an [`Undo::TextChange`] when it ends.
#[derive(Clone, Debug)]
struct TypingRun {
    note_id: String,
    target: TextTarget,
    before: String,
    before_caret: usize,
    after: String,
    after_caret: usize,
    /// Undo steps the field itself held at the last edit. It starts another when the caret
    /// moved or typing turned to deleting, and so does this.
    field_steps: usize,
}

/// An [`Undo`] on the stack, and when it happened among the typing in quick-add.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoStep {
    pub undo: Undo,
    seq: u64,
}

/// Outcome of an atomic structural block rewrite.
#[derive(Clone, Debug)]
enum WriteOutcome {
    Saved {
        committed: BlockItem,
        prev: BlockItem,
    },
    /// Rejected because the live block changed on another device or via MCP.
    Stale,
    /// Core I/O error; caller should preserve unsaved text for retry.
    Failed,
}

/// Checkbox toggle intent captured at pointer-down so a blur-flush or background sync refresh
/// arriving while the pointer is held down never flips the user's intended check state.
#[derive(Clone, Debug)]
struct PressedCheckbox {
    block_id: String,
    want_checked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReplaceOutcome {
    Applied,
    Stale,
    PendingConflict,
}

/// What running an [`Undo`] came to.
enum Undone {
    /// Taken back.
    Done {
        /// The step that does it over.
        inverse: Undo,
        /// The caret's place, when the step was an edit of text.
        caret: Option<(TextTarget, usize)>,
    },
    /// What it was about is gone or has changed since (may skip to earlier step).
    Stale,
    /// Active pending draft conflicted with a remote text edit: stop here with feedback.
    Conflict,
}

/// What only the view can see, noted on every render for the handlers that need it.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowFacts {
    /// The single-pane layout is showing.
    pub mobile: bool,
    /// Two panes, but no room for five controls alongside an indented list item.
    pub compact_editor: bool,
    pub system_dark: bool,
}

/// Transient bottom-center feedback, optionally with an `Undo` action.
#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub undo: Option<Undo>,
    /// Frame-clock time it dismisses at; stamped by the first `poll_frame` that sees it.
    expires_at: Option<f64>,
}

#[derive(Clone, Debug)]
struct PendingTitleEdit {
    was_list: bool,
    title: String,
    /// Note HLC in the core when this debounced edit started.
    base_hlc: String,
    /// Original title in the core when this debounced edit started (preserved across keystrokes).
    base_title: String,
    deadline: Instant,
}

#[derive(Clone, Debug)]
struct PendingBlockEdit {
    was_list: bool,
    /// The block as it was when typing started (preserved across subsequent keystrokes).
    block: BlockItem,
    /// Block HLC in the core when this debounced edit started.
    base_hlc: String,
    content: String,
    deadline: Instant,
}

#[derive(Clone, Debug)]
struct PendingDocEdit {
    /// Blocks in the core when this debounced edit burst started (for CAS conflict safety).
    base_blocks: Vec<BlockItem>,
    base_title: String,
    /// Latest serialized blocks & derived title (kept even when switching away on a save error).
    blocks: Vec<NewBlockInput>,
    title: String,
    deadline: Instant,
}

pub struct AppState {
    pub core: Arc<dyn CoreClient>,
    pub sync_worker: Option<SyncWorker>,
    pub last_sync_revision: u64,
    pub update_worker: Option<UpdateWorker>,
    last_update_revision: u64,
    pub update_status: UpdateStatus,
    update_swap_spawned: bool,
    /// Last seen fingerprint of external SQLite DB writers (e.g. `blood-notes-mcp`).
    last_external_stamp: Option<u64>,
    next_external_check_secs: f64,
    /// The real core couldn't open, so nothing in this session is saved.
    pub is_temporary_session: bool,
    /// Why typed text isn't saved yet. The text stays queued and is retried.
    pub save_error: Option<String>,
    pub(crate) recovery: recovery::Recovery,

    /// The chosen theme; unused while `follow_system_theme` is on. Read `is_dark` instead.
    pub dark: bool,
    /// Matches the system until a theme is picked by hand.
    pub follow_system_theme: bool,
    /// The colour scheme the native window was last asked to use.
    native_scheme: ColorScheme,
    pub window: Cell<WindowFacts>,
    /// Saved choices; `None` in demos and tests, which never touch the disk.
    prefs: Option<Prefs>,
    /// Desktop Geist `AppShell` sidebar open state, settled width, live drag state, and resize
    /// rail hover/pointer-Y tracking (`--pointer-y` for the 1px ±192px cursor-centered gradient).
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub sidebar_live_width: Option<f32>,
    pub sidebar_drag: Option<SidebarDragState>,
    pub resize_hovered: bool,
    pub resize_pointer_y: Option<f32>,
    pub sidebar_icon_hint: Option<SidebarIconHint>,
    sidebar_icon_hint_seq: u64,
    pub mobile_pane: MobilePane,
    pub filter_mode: FilterMode,
    pub selected_tag: Option<String>,
    /// The `#` filter popover over the note list.
    pub tag_popover_open: bool,
    /// The popover row the arrow keys are on.
    pub tag_popover_selected: usize,
    pub notes: Vec<NoteSummary>,
    /// Every tag outside Trash.
    pub tags: Vec<TagCount>,
    /// The tags the popover offers, counted within the current tab.
    pub filter_tags: Vec<TagCount>,
    /// The search's best match in each listed note, by note id. Empty without a query.
    pub search_hits: HashMap<String, SearchHit>,
    pub active_note: Option<NoteDetail>,
    /// Another device deleted the open note for good. What was on screen stays, unsaved text
    /// included and read-only like a note in Trash, until it is copied or dismissed.
    pub detached_deleted_note: bool,
    /// Goes up each time a different note opens. Part of its page's scroll key, so a note
    /// never opens at an offset left over from before.
    pub opened: u64,
    /// Notes made here that may still be blank; those that are go away when left.
    fresh_note_ids: Vec<String>,

    // TextEdit models owned by state
    /// Single continuous rich-text document for Note mode (`kind == "note"`).
    pub doc_edit: TextEdit,
    /// A snapshot without undo history. Polling should not re-encode an idle document.
    observed_doc: Option<TextEdit>,
    /// Oldest first. The full saved snapshot guards against replaying edits over a newer revision.
    recent_docs: Vec<(NoteDetail, TextEdit)>,
    /// Whether the single-document Note editor has keyboard focus.
    pub doc_focused: bool,
    pub title_edit: TextEdit,
    /// The title has keyboard focus, so it shows its `#tags` too.
    pub title_focused: bool,
    pub block_edits: HashMap<String, TextEdit>,
    /// The block whose text field really has keyboard focus right now.
    pub focused_block_id: Option<String>,
    /// Block whose slash menu was dismissed with Escape; it stays shut until the `/` is gone.
    slash_dismissed: Option<String>,
    /// Byte range of the typed slash command, or the selection when opened from the dock.
    doc_slash_trigger: (usize, usize),
    pub(crate) find: crate::find::Find,
    pub mobile_search_edit: TextEdit,
    /// The mobile search field is showing while still empty; a query keeps it up by itself.
    pub mobile_search_open: bool,
    pub quick_add_edit: TextEdit,
    /// Items typed but not added yet, by note, for the notes that aren't open.
    pub quick_add_drafts: HashMap<String, String>,
    quick_add_deadline: Option<Instant>,

    // Debounced text persistence queues; an entry leaves only once the core has saved it.
    pending_docs: HashMap<String, PendingDocEdit>,
    pending_titles: HashMap<String, PendingTitleEdit>,
    pending_blocks: HashMap<String, PendingBlockEdit>,
    /// The note a task was last checked in from its document, and the edit that did it.
    last_doc_check: Option<(String, CheckUndo)>,
    /// Checkbox gesture intent captured on pointer-down (`on_pressing_change(true)`).
    pressed_checkbox: Option<PressedCheckbox>,
    /// Remote checkbox flips observed during a pre-input poll or blur-flush reload
    /// (`pre_checked`, `frame_seq`), so a same-frame remote flip never inverts `on_pressing_change`.
    remote_checked_flips: HashMap<String, (bool, u64)>,
    /// Monotonic frame counter advanced once per `poll_frame`.
    frame_seq: u64,

    // List UI
    pub completed_expanded: bool,
    /// Completed row tapped on mobile, which shows its delete control.
    pub active_completed_id: Option<String>,
    /// Divider tapped on mobile, which shows its delete control.
    pub active_divider_id: Option<String>,

    // Sidebar view counts & Trash/overflow UI
    pub all_count: usize,
    pub lists_count: usize,
    pub trash_count: usize,
    trash_ids: BTreeSet<String>,
    pub confirm_empty_trash: bool,
    pub confirm_purge_active: bool,
    pub overflow_open: bool,

    // Slash command menu
    pub slash_menu: Option<SlashMenuState>,

    // Command palette (Cmd+K)
    pub palette_open: bool,
    pub palette_edit: TextEdit,
    pub palette_index: usize,
    /// The one list the palette renders, navigates, clicks and submits.
    pub palette_entries: Vec<PaletteEntry>,
    palette_mobile: bool,

    // Sync pairing modal
    pub sync_modal_open: bool,
    pub sync_config: SyncConfig,
    pub sync_url_edit: TextEdit,
    pub sync_token_edit: TextEdit,
    pub sync_pair_edit: TextEdit,
    pub sync_status: SyncStatus,
    /// What is wrong with the modal's fields. Separate from `sync_status`, which the worker owns.
    pub sync_form_error: Option<String>,
    /// A snapshot of exactly what the confirmation names, separate from the form draft.
    pub pending_pair: Option<PairingConfig>,
    pending_pair_action: SyncAction,

    // Undo history, transient feedback toast & reference clock
    /// Newest last. Toasts come and go without touching it.
    pub undo_stack: Vec<UndoStep>,
    /// What `⌘Z` took back, newest last, until something new is done.
    pub redo_stack: Vec<Undo>,
    /// Typing in the open note that isn't on `undo_stack` yet.
    active_typing: Option<TypingRun>,
    /// Counts steps and typing in quick-add alike, so `⌘Z` knows which came last.
    edit_seq: u64,
    /// When each undo step of the quick-add field, which keeps its own, was typed.
    quick_add_typed_at: Vec<u64>,
    pub toast: Option<Toast>,
    /// Code block currently showing inline "Copied" confirmation (block_id, virtual expiry).
    pub copied_code_block: Option<(String, Option<f64>)>,
    /// Frozen clock for demo scenes and snapshots; `None` follows the wall clock.
    pub fixed_now_ms: Option<i64>,
    last_clock_minute: i64,
    /// Keyboard overlap used by snapshot scenes, where no real keyboard exists.
    pub simulated_keyboard_inset: f32,
}

impl AppState {
    /// Creates the default application state:
    /// - Uses `InMemoryCore::new_demo()` when `--demo` / `--snap` / `--scene` is passed.
    /// - Otherwise discovers and opens `libblood_notes_core`, starting the live `SyncWorker`.
    /// - When that fails, starts an empty temporary session that says so.
    pub fn new_default() -> Self {
        let startup = open_startup_core();
        let enable_sync = !startup.is_demo && !startup.is_temporary;
        let mut state = Self::with_core_opts(startup.core, true, enable_sync);
        state.is_temporary_session = startup.is_temporary;
        if startup.is_demo {
            state.fixed_now_ms = Some(DEMO_NOW_MS);
        } else {
            let db = resolve_db_path();
            if db != ":memory:" {
                state.attach_prefs(&Path::new(&db).with_file_name("prefs.json"));
                if !startup.is_temporary {
                    state.attach_recovery(format!("{db}.recovery.json").into());
                }
            }
        }
        state
    }

    /// Loads saved choices from `path` and keeps them there. With no saved theme, the app
    /// follows the system's.
    pub fn attach_prefs(&mut self, path: &Path) {
        let prefs = Prefs::at(path);
        match prefs.get::<String>("theme").as_deref() {
            Some("dark") => self.dark = true,
            Some("light") => self.dark = false,
            _ => self.follow_system_theme = true,
        }
        if let Some(w) = prefs.get::<f64>("sidebar_width") {
            self.sidebar_width = (w as f32)
                .round()
                .clamp(crate::theme::SIDEBAR_MIN_WIDTH, crate::theme::SIDEBAR_MAX_WIDTH);
        }
        self.prefs = Some(prefs);
    }

    /// Whether the dark theme is showing.
    pub fn is_dark(&self) -> bool {
        if self.follow_system_theme {
            self.window.get().system_dark
        } else {
            self.dark
        }
    }

    /// Creates an app with a clean empty `InMemoryCore` (for unit & interaction tests).
    pub fn new_empty_for_test() -> Self {
        Self::with_core_opts(Arc::new(InMemoryCore::new_empty()), true, false)
    }

    /// Creates an app with pre-seeded demo data (for headless snapshots & demos).
    pub fn new_demo() -> Self {
        let mut state = Self::with_core_opts(Arc::new(InMemoryCore::new_demo()), true, false);
        state.fixed_now_ms = Some(DEMO_NOW_MS);
        state
    }

    /// The empty session that stands in when the real core can't open. Nothing in it is saved.
    pub fn new_temporary() -> Self {
        let mut state = Self::new_empty_for_test();
        state.is_temporary_session = true;
        state
    }

    /// Creates an app backed by any `CoreClient` without spawning background network threads.
    pub fn with_core(core: Arc<dyn CoreClient>, dark: bool) -> Self {
        Self::with_core_opts(core, dark, false)
    }

    /// Creates an app backed by any `CoreClient`, optionally starting the live `SyncWorker`.
    pub fn with_core_opts(core: Arc<dyn CoreClient>, dark: bool, enable_sync_worker: bool) -> Self {
        let sync_worker = if enable_sync_worker {
            Some(SyncWorker::spawn(Arc::clone(&core)))
        } else {
            None
        };
        let update_worker = if enable_sync_worker {
            Some(UpdateWorker::spawn())
        } else {
            None
        };

        let last_external_stamp = core.external_change_stamp();
        let mut state = Self {
            core,
            sync_worker,
            last_sync_revision: 0,
            update_worker,
            last_update_revision: 0,
            update_status: UpdateStatus::Idle,
            update_swap_spawned: false,
            last_external_stamp,
            next_external_check_secs: 0.0,
            is_temporary_session: false,
            save_error: None,
            recovery: Default::default(),
            dark,
            follow_system_theme: false,
            native_scheme: ColorScheme::System,
            window: Cell::default(),
            prefs: None,
            sidebar_open: true,
            sidebar_width: crate::theme::SIDEBAR_WIDTH,
            sidebar_live_width: None,
            sidebar_drag: None,
            resize_hovered: false,
            resize_pointer_y: None,
            sidebar_icon_hint: None,
            sidebar_icon_hint_seq: 0,
            mobile_pane: MobilePane::List,
            filter_mode: FilterMode::All,
            selected_tag: None,
            tag_popover_open: false,
            tag_popover_selected: 0,
            notes: Vec::new(),
            tags: Vec::new(),
            filter_tags: Vec::new(),
            search_hits: HashMap::new(),
            active_note: None,
            detached_deleted_note: false,
            opened: 0,
            fresh_note_ids: Vec::new(),
            doc_edit: crate::doc::empty_doc_edit(),
            observed_doc: None,
            recent_docs: Vec::new(),
            doc_focused: false,
            title_edit: TextEdit::new(""),
            title_focused: false,
            block_edits: HashMap::new(),
            focused_block_id: None,
            slash_dismissed: None,
            doc_slash_trigger: (0, 0),
            find: Default::default(),
            mobile_search_edit: TextEdit::new(""),
            mobile_search_open: false,
            quick_add_edit: TextEdit::new(""),
            quick_add_drafts: HashMap::new(),
            quick_add_deadline: None,
            pending_docs: HashMap::new(),
            pending_titles: HashMap::new(),
            pending_blocks: HashMap::new(),
            last_doc_check: None,
            pressed_checkbox: None,
            remote_checked_flips: HashMap::new(),
            frame_seq: 0,
            completed_expanded: true,
            active_completed_id: None,
            active_divider_id: None,
            all_count: 0,
            lists_count: 0,
            trash_count: 0,
            trash_ids: BTreeSet::new(),
            confirm_empty_trash: false,
            confirm_purge_active: false,
            overflow_open: false,
            slash_menu: None,
            palette_open: false,
            palette_edit: TextEdit::new(""),
            palette_index: 0,
            palette_entries: Vec::new(),
            palette_mobile: false,
            sync_modal_open: false,
            sync_config: SyncConfig::default(),
            sync_url_edit: TextEdit::new(""),
            sync_token_edit: TextEdit::new("").secure(),
            sync_pair_edit: TextEdit::new("").secure(),
            sync_status: SyncStatus::Unconfigured,
            sync_form_error: None,
            pending_pair: None,
            pending_pair_action: SyncAction::Save,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            active_typing: None,
            edit_seq: 0,
            quick_add_typed_at: Vec::new(),
            toast: None,
            copied_code_block: None,
            fixed_now_ms: None,
            last_clock_minute: now_ms() / 60_000,
            simulated_keyboard_inset: 0.0,
        };

        if let Ok(cfg) = state.core.sync_get_config() {
            state.sync_url_edit = TextEdit::new(cfg.server_url.clone());
            state.sync_token_edit = TextEdit::new(cfg.auth_token.clone()).secure();
            state.sync_status = if cfg.server_url.trim().is_empty() || cfg.auth_token.trim().is_empty() {
                SyncStatus::Unconfigured
            } else {
                SyncStatus::Synced {
                    last_sync_ms: 0,
                    server_seq: cfg.last_server_seq,
                }
            };
            state.sync_config = cfg;
        }
        if let Some(worker) = &state.sync_worker {
            state.sync_status = worker.status();
            state.last_sync_revision = worker.revision();
        }
        state.refresh_lists();
        if let Some(first_id) = state.notes.first().map(|n| n.id.clone()) {
            state.select_note(&first_id);
            // Desktop shows the selection beside the library. On a phone, let the user
            // choose what to open instead of dropping them into the first pinned note.
            state.mobile_pane = MobilePane::List;
        }
        state
    }

    /// Attaches Rune's frame waker to the live background workers.
    pub fn attach_waker(&mut self, waker: rune::Waker) {
        if let Some(worker) = &self.sync_worker {
            worker.set_waker(waker.clone());
        }
        if let Some(updater) = &self.update_worker {
            updater.set_waker(waker);
        }
    }

    /// Per-frame poll hook: flushes expired debounced edits and reloads UI state on remote sync.
    pub fn poll_frame(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        self.frame_seq = self.frame_seq.wrapping_add(1);
        let seq = self.frame_seq;
        self.remote_checked_flips.retain(|_, (_, at)| *at == seq);
        self.sync_native_scheme(tx);
        let mut changed = self.poll_toast(now_secs, tx);
        if self.poll_code_copy(now_secs, tx) {
            changed = true;
        }
        changed |= self.poll_clock(tx);
        if self.palette_open && self.palette_mobile != self.window.get().mobile {
            self.on_palette_query_changed();
            changed = true;
        }

        // 0. Pick up formatting-only mutations in `doc_edit` (⌘B, ⌘I, Tab indent, Backspace
        // unformat) that change marks/blocks without firing Rune's text-only `on_input_change`.
        if self.doc_focused {
            self.queue_doc_if_dirty(Some(tx));
        }

        // 1. Flush any debounced edits whose deadline has elapsed.
        let now = Instant::now();
        let mut next_wait: Option<Duration> = None;
        let mut due = |deadline: Instant| {
            if now >= deadline {
                return true;
            }
            let left = deadline.saturating_duration_since(now);
            next_wait = Some(next_wait.map_or(left, |wait| wait.min(left)));
            false
        };
        let due_docs: Vec<String> = self
            .pending_docs
            .iter()
            .filter(|(id, _)| !self.is_detached(id))
            .filter_map(|(id, p)| due(p.deadline).then(|| id.clone()))
            .collect();
        let due_titles: Vec<String> = self
            .pending_titles
            .iter()
            .filter(|(id, _)| !self.is_detached(id))
            .filter_map(|(id, p)| due(p.deadline).then(|| id.clone()))
            .collect();
        let due_blocks: Vec<String> = self
            .pending_blocks
            .iter()
            .filter(|(_, p)| !self.is_detached(&p.block.note_id))
            .filter_map(|(id, p)| due(p.deadline).then(|| id.clone()))
            .collect();
        let quick_add_due = self.quick_add_deadline.is_some_and(due);
        if quick_add_due || !due_docs.is_empty() || !due_titles.is_empty() || !due_blocks.is_empty() {
            for id in due_docs {
                self.flush_pending_doc(&id);
            }
            for id in due_titles {
                self.flush_pending_title(&id);
            }
            for id in due_blocks {
                self.flush_pending_block(&id);
            }
            self.checkpoint_drafts();
            if self.has_unsaved_edits() {
                next_wait = Some(next_wait.map_or(SAVE_RETRY, |wait| wait.min(SAVE_RETRY)));
            }
            changed = true;
        }
        if let Some(wait) = next_wait {
            tx.wake_after(wait.max(Duration::from_millis(16)));
        }

        // 2. Reflect live background SyncWorker status & remote revisions.
        if let Some(worker) = &self.sync_worker {
            let live_status = worker.status();
            if live_status != self.sync_status {
                self.sync_status = live_status;
                changed = true;
            }
            let rev = worker.revision();
            if rev != self.last_sync_revision {
                self.last_sync_revision = rev;
                if let Ok(cfg) = self.core.sync_get_config() {
                    let keep_draft = self.sync_draft_dirty();
                    self.sync_config = cfg;
                    if !keep_draft {
                        self.discard_sync_draft();
                    }
                }
                self.last_external_stamp = self.core.external_change_stamp();
                self.reload_active_note_tracking_remote_flips();
                changed = true;
            }
        }

        // 2b. Reflect live background UpdateWorker status.
        if let Some(updater) = &self.update_worker {
            let rev = updater.revision();
            if rev != self.last_update_revision {
                self.last_update_revision = rev;
                let live = updater.status();
                if live != self.update_status {
                    match &live {
                        UpdateStatus::ReadyToInstall { version, .. } => {
                            self.show_toast(format!("Update v{version} ready — restart to apply"));
                        }
                        UpdateStatus::UpToDate => {
                            self.show_toast(format!("Blood Notes v{CURRENT_VERSION} is up to date"));
                        }
                        UpdateStatus::Failed {
                            message,
                            manual: true,
                        } => {
                            self.show_toast(message.clone());
                        }
                        _ => {}
                    }
                    self.update_status = live;
                    changed = true;
                }
            }
        }

        // 3. Detect out-of-process SQLite writers (e.g. local `blood-notes-mcp`) on a 500ms cadence.
        if self.last_external_stamp.is_some() {
            if now_secs >= self.next_external_check_secs {
                self.next_external_check_secs = now_secs + EXTERNAL_DB_POLL_SECS;
                if let Some(stamp) = self.core.external_change_stamp()
                    && Some(stamp) != self.last_external_stamp
                {
                    self.last_external_stamp = Some(stamp);
                    self.reload_active_note_tracking_remote_flips();
                    changed = true;
                }
            }
            let wait = (self.next_external_check_secs - now_secs).clamp(0.05, EXTERNAL_DB_POLL_SECS);
            tx.wake_after_key(EXTERNAL_DB_WAKE, Duration::from_secs_f64(wait));
        }

        changed
    }

    fn poll_toast(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        let Some(toast) = self.toast.as_mut() else {
            return false;
        };
        let secs = if toast.undo.is_some() {
            UNDO_TOAST_SECS
        } else {
            TOAST_SECS
        };
        let expires = *toast.expires_at.get_or_insert(now_secs + secs);
        if now_secs >= expires {
            self.toast = None;
            return true;
        }
        tx.wake_after_key(TOAST_WAKE, Duration::from_secs_f64(expires - now_secs));
        false
    }

    fn poll_code_copy(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        let Some((_, expires_at)) = self.copied_code_block.as_mut() else {
            return false;
        };
        let expires = *expires_at.get_or_insert(now_secs + CODE_COPY_SECS);
        if now_secs >= expires {
            self.copied_code_block = None;
            return true;
        }
        tx.wake_after_key(CODE_COPY_WAKE, Duration::from_secs_f64(expires - now_secs));
        false
    }

    /// Re-renders relative timestamps once a minute while following the wall clock.
    fn poll_clock(&mut self, tx: &mut Tx) -> bool {
        if self.fixed_now_ms.is_some() {
            return false;
        }
        let now = now_ms();
        tx.wake_after_key(
            CLOCK_WAKE,
            Duration::from_millis((60_000 - now.rem_euclid(60_000)) as u64 + 1),
        );
        let minute = now / 60_000;
        std::mem::replace(&mut self.last_clock_minute, minute) != minute
    }

    /// The time relative timestamps are measured from.
    pub fn clock_ms(&self) -> i64 {
        self.fixed_now_ms.unwrap_or_else(now_ms)
    }

    pub fn show_toast(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast {
            message: message.into(),
            undo: None,
            expires_at: None,
        });
    }

    fn show_undo_toast(&mut self, message: &str, undo: Undo) {
        self.push_undo(undo.clone());
        self.toast = Some(Toast {
            message: message.to_string(),
            undo: Some(undo),
            expires_at: None,
        });
    }

    /// Records something just done, which leaves nothing to redo.
    fn push_undo(&mut self, undo: Undo) {
        self.commit_typing_run();
        self.redo_stack.clear();
        self.push_step(undo);
    }

    fn push_step(&mut self, undo: Undo) {
        self.break_typing_groups();
        self.store_step(undo);
    }

    /// Typing after this is a step of its own, even in the same field.
    fn break_typing_groups(&mut self) {
        for edit in self.block_edits.values_mut() {
            edit.break_history_group();
        }
        self.title_edit.break_history_group();
        self.quick_add_edit.break_history_group();
    }

    fn store_step(&mut self, undo: Undo) {
        self.edit_seq += 1;
        self.undo_stack.push(UndoStep {
            undo,
            seq: self.edit_seq,
        });
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
    }

    fn text_edit_mut(&mut self, target: &TextTarget) -> Option<&mut TextEdit> {
        match target {
            TextTarget::Title => Some(&mut self.title_edit),
            TextTarget::Block(id) => self.block_edits.get_mut(id),
        }
    }

    /// Notes that typing just turned `before` into `after` in a field of the open note.
    fn record_typing(&mut self, note_id: &str, target: TextTarget, before: &str, after: &str) {
        let Some(edit) = self.text_edit_mut(&target) else {
            return;
        };
        let after_caret = edit.range().1;
        let mut field_steps = edit.history_len().0;
        // At its limit the field's own count stands still, which would hide where steps start.
        if field_steps >= TextEdit::MAX_HISTORY_STEPS {
            edit.clear_history();
            field_steps = 0;
        }
        self.redo_stack.clear();
        if let Some(run) = self.active_typing.as_mut().filter(|r| {
            r.note_id == note_id
                && r.target == target
                && r.field_steps == field_steps
                && r.after == before
        }) {
            run.after = after.to_string();
            run.after_caret = after_caret;
            return;
        }
        self.store_typing_run();
        // What follows the caret is what followed it before.
        let tail = after.len().saturating_sub(after_caret);
        self.active_typing = Some(TypingRun {
            note_id: note_id.to_string(),
            target,
            before: before.to_string(),
            before_caret: before.len().saturating_sub(tail),
            after: after.to_string(),
            after_caret,
            field_steps,
        });
    }

    /// Puts the typing so far on the undo stack. The field may go on with a step of its own.
    fn store_typing_run(&mut self) {
        let Some(run) = self.active_typing.take() else {
            return;
        };
        if run.before != run.after {
            self.redo_stack.clear();
            self.store_step(Undo::TextChange {
                note_id: run.note_id,
                target: run.target,
                before: run.before,
                after: run.after,
                before_caret: run.before_caret,
                after_caret: run.after_caret,
            });
        }
    }

    /// Ends the typing going on, as one step to undo. Anything else that is done, and leaving
    /// the field, comes after it. A pause doesn't end it, or slow typing would go letter by letter.
    fn commit_typing_run(&mut self) {
        if self.active_typing.is_some() {
            self.store_typing_run();
            self.break_typing_groups();
        }
    }

    /// Notes when quick-add was typed in.
    fn note_quick_add_typing(&mut self, tx: &Tx) {
        let steps = self.quick_add_edit.history_len().0;
        let cause = tx.input_cause();
        if cause == Some(InputCause::Undo) {
            self.quick_add_typed_at.truncate(steps);
            return;
        }
        self.commit_typing_run();
        self.edit_seq += 1;
        self.quick_add_typed_at.resize(steps, self.edit_seq);
        if let Some(last) = self.quick_add_typed_at.last_mut() {
            *last = self.edit_seq;
        }
        if cause != Some(InputCause::Redo) {
            self.redo_stack.clear();
        }
    }

    /// When the latest undo step quick-add holds was typed; 0 with none.
    pub(crate) fn quick_add_last_typed(&self) -> u64 {
        let Some(last) = self.quick_add_edit.history_len().0.checked_sub(1) else {
            return 0;
        };
        // An edit nobody noted belongs to the field.
        self.quick_add_typed_at.get(last).copied().unwrap_or(u64::MAX)
    }

    /// Whether anything done in a note can still be taken back. Text typed and erased again
    /// doesn't count: that is no reason to keep a blank note.
    fn has_undo_for_note(&self, id: &str) -> bool {
        let toast = self.toast.as_ref().and_then(|t| t.undo.as_ref());
        let steps = self.undo_stack.iter().map(|s| &s.undo);
        steps
            .chain(toast)
            .any(|u| u.note_id() == id && !matches!(u, Undo::TextChange { .. }))
    }

    /// Whether the open note may be changed: everything in Trash is read-only.
    pub fn active_is_editable(&self) -> bool {
        self.active_note.as_ref().is_some_and(|n| !n.trashed)
    }

    pub(crate) fn active_is_list(&self) -> bool {
        self.active_note.as_ref().is_some_and(|n| n.kind == "list")
    }

    fn active_block(&self, block_id: &str) -> Option<&BlockItem> {
        self.active_note
            .as_ref()?
            .blocks
            .iter()
            .find(|b| b.id == block_id)
    }

    /// Live text of a block, including keystrokes that haven't been persisted yet.
    pub fn block_text(&self, block: &BlockItem) -> String {
        self.block_edits
            .get(&block.id)
            .map_or_else(|| block.content.clone(), |e| e.text.clone())
    }

    /// Tracks real keyboard focus on block text fields and commits edits on blur.
    pub fn on_block_focus(&mut self, block_id: &str, focused: bool) {
        if focused {
            self.focused_block_id = Some(block_id.to_string());
            self.pressed_checkbox = None;
            self.active_completed_id = None;
            self.active_divider_id = None;
            return;
        }
        if self.focused_block_id.as_deref() == Some(block_id) {
            self.focused_block_id = None;
        }
        if self.slash_menu.as_ref().is_some_and(|m| m.block_id == block_id) {
            self.slash_menu = None;
        }
        self.flush_pending_edits();
    }

    /// After every write that landed: tells sync, and ends a save error once nothing waits.
    /// Does not overwrite `last_external_stamp` (which `reload_active_note_preserve_edits`
    /// captures *before* `get_note`) so concurrent out-of-process MCP writes are never swallowed.
    fn notify_local_change(&mut self) {
        // Document saves update their own title atomically. An unrelated change
        // (e.g. pinning a note) must never rewrite the current headline.
        if !self.has_unsaved_edits() {
            self.save_error = None;
        }
        if let Some(worker) = &self.sync_worker {
            worker.notify_local_change();
        }
    }

    /// Unwraps a write to the core, saying so when it failed.
    fn landed<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(err) => {
                eprintln!("[blood-notes] write failed: {err}");
                self.show_toast(format!("Couldn't save: {err}"));
                None
            }
        }
    }

    /// Whether typed text is still waiting for the core. What a deleted note held isn't: the
    /// core has no place for it any more.
    pub fn has_unsaved_edits(&self) -> bool {
        self.pending_docs.keys().any(|id| !self.is_detached(id))
            || self.pending_titles.keys().any(|id| !self.is_detached(id))
            || self
                .pending_blocks
                .values()
                .any(|p| !self.is_detached(&p.block.note_id))
    }

    fn pending_for(&self, id: &str) -> bool {
        self.pending_docs.contains_key(id)
            || self.pending_titles.contains_key(id)
            || self.pending_blocks.values().any(|p| p.block.note_id == id)
    }

    /// Whether `note_id` is the open note, and another device deleted it for good.
    fn is_detached(&self, note_id: &str) -> bool {
        self.detached_deleted_note && self.active_note.as_ref().is_some_and(|n| n.id == note_id)
    }

    /// Ends the typing going on, and immediately flushes all queued debounced title & block
    /// edits to the core store. What can't be saved stays queued, and `save_error` says why.
    pub fn flush_pending_edits(&mut self) {
        let _ = self.flush_pending_edits_checked();
    }

    /// Like [`Self::flush_pending_edits`], returning `true` when any queued edit conflicted with
    /// a newer remote/MCP edit and was set aside for recovery.
    fn flush_pending_edits_checked(&mut self) -> bool {
        self.commit_typing_run();
        self.queue_doc_if_dirty(None);
        let mut conflicted = false;
        let docs: Vec<String> = self.pending_docs.keys().cloned().collect();
        for id in docs {
            conflicted |= self.flush_pending_doc(&id);
        }
        let titles: Vec<String> = self.pending_titles.keys().cloned().collect();
        for id in titles {
            conflicted |= self.flush_pending_title(&id);
        }
        let blocks: Vec<String> = self.pending_blocks.keys().cloned().collect();
        for id in blocks {
            conflicted |= self.flush_pending_block(&id);
        }
        self.checkpoint_drafts();
        conflicted
    }

    /// The save error's `Retry`.
    pub fn retry_save(&mut self) {
        self.flush_pending_edits();
        if !self.has_unsaved_edits() {
            self.save_error = None;
        }
    }

    /// Triggers an immediate background check for a newer GitHub Release.
    pub fn check_for_updates(&mut self) {
        if let UpdateStatus::ReadyToInstall { version, .. } = &self.update_status {
            self.show_toast(format!("Update v{version} is ready — click Restart"));
            return;
        }
        if let Some(updater) = &self.update_worker {
            updater.check_now();
            self.update_status = UpdateStatus::Checking;
            self.show_toast("Checking for updates…");
        } else {
            self.show_toast(format!("Blood Notes v{CURRENT_VERSION}"));
        }
    }

    /// Applies a staged macOS update (atomic swap + relaunch) or opens the release download URL
    /// (e.g. Android APK or macOS DMG) in the system handler.
    pub fn apply_or_open_update(&mut self, tx: &mut Tx) {
        match self.update_status.clone() {
            UpdateStatus::ReadyToInstall { .. } => {
                if !self.review_before_exit(ExitAction::Restart, tx) {
                    self.restart_after_review(tx);
                }
            }
            UpdateStatus::Available { download_url, .. } => {
                if let Err(err) = tx.open_url(&download_url) {
                    self.show_toast(format!("Couldn't open update link: {err:?}"));
                }
            }
            _ => self.check_for_updates(),
        }
    }

    fn restart_after_review(&mut self, tx: &mut Tx) {
        let UpdateStatus::ReadyToInstall { staged_app, .. } = self.update_status.clone() else {
            return;
        };
        if !self.can_end_session(tx) || !self.finish_session_core() {
            self.show_toast("Save your changes before restarting");
            return;
        }
        match updater::spawn_macos_bundle_swap(&staged_app, true) {
            Ok(()) => {
                self.update_swap_spawned = true;
                std::process::exit(0);
            }
            Err(err) => self.show_toast(err),
        }
    }

    fn finish_session_core(&mut self) -> bool {
        self.stash_draft();
        self.flush_pending_edits();
        let detached_saved = self.leave_detached();
        self.checkpoint_drafts();
        if !detached_saved || self.has_unsaved_edits() || self.recovery.write_failed {
            return false;
        }
        // Nothing can be undone after this, so nothing is kept for it.
        self.undo_stack.clear();
        self.toast = None;
        self.discard_untouched_notes(None);
        true
    }

    /// Before the app quits.
    pub fn finish_session(&mut self) {
        if self.finish_session_core() && !self.update_swap_spawned
            && let UpdateStatus::ReadyToInstall { staged_app, .. } = &self.update_status
        {
            if updater::spawn_macos_bundle_swap(staged_app, false).is_ok() {
                self.update_swap_spawned = true;
            }
        }
    }

    /// Whether the core works but no longer has the note, so its unsaved text has nowhere to go.
    fn note_is_gone(&self, id: &str) -> bool {
        matches!(self.core.get_note(id), Err(ref e) if e.to_ascii_lowercase().contains("not found"))
            && self.core.list_tags().is_ok()
    }

    /// Drops the steps of a note that is gone.
    fn forget_steps(&mut self, id: &str) {
        self.recent_docs.retain(|(note, _)| note.id != id);
        self.undo_stack.retain(|s| s.undo.note_id() != id);
        self.redo_stack.retain(|u| u.note_id() != id);
    }

    /// Another device deleted `id` for good. If it is open, everything on screen stays, unsaved
    /// text included, under a banner that offers a copy. Returns `false` when it isn't open.
    fn detach(&mut self, id: &str) -> bool {
        let Some(note) = self.active_note.as_mut().filter(|n| n.id == id) else {
            return false;
        };
        // Read-only everywhere a note in Trash is.
        note.trashed = true;
        self.detached_deleted_note = true;
        self.slash_menu = None;
        self.overflow_open = false;
        self.confirm_purge_active = false;
        self.active_typing = None;
        self.forget_steps(id);
        if self.toast.as_ref().is_some_and(|t| t.undo.as_ref().is_some_and(|u| u.note_id() == id)) {
            self.toast = None;
        }
        if !self.has_unsaved_edits() {
            self.save_error = None;
        }
        self.refresh_lists();
        true
    }

    /// Lets go of the deleted note on screen, returning it with its unsaved text.
    fn take_detached(&mut self) -> Option<NoteDetail> {
        if !std::mem::take(&mut self.detached_deleted_note) {
            return None;
        }
        let mut note = self.active_note.take()?;
        if note.kind == "note" {
            let derived = crate::doc::doc_edit_title(&self.doc_edit);
            let blocks = crate::doc::blocks_for_save(&self.doc_edit, &note.blocks, &note.title);
            note.title = derived;
            note.blocks = blocks
                .into_iter()
                .enumerate()
                .map(|(i, b)| BlockItem {
                    id: format!("detached-{i}"),
                    note_id: note.id.clone(),
                    position: format!("a{i:04}"),
                    block_type: b.block_type,
                    content: b.content,
                    checked: b.checked,
                    indent: b.indent,
                    deleted: false,
                    hlc: String::new(),
                    updated_at: 0,
                    props_json: b.props_json,
                })
                .collect();
        } else {
            note.title = self.title_edit.text.clone();
            for block in &mut note.blocks {
                if let Some(edit) = self.block_edits.get(&block.id) {
                    block.content = edit.text.clone();
                }
            }
        }
        self.pending_docs.remove(&note.id);
        self.pending_titles.remove(&note.id);
        self.pending_blocks.retain(|_, p| p.block.note_id != note.id);
        Some(note)
    }

    /// Saves the deleted note on screen as a new one and returns its id. When that fails, the
    /// deleted one stays up.
    fn copy_detached(&mut self) -> Option<String> {
        let unsaved = (
            self.pending_docs.clone(),
            self.pending_titles.clone(),
            self.pending_blocks.clone(),
        );
        let note = self.take_detached()?;
        let blocks = note
            .blocks
            .iter()
            .map(|b| NewBlockInput {
                block_type: b.block_type.clone(),
                content: b.content.clone(),
                checked: b.checked,
                indent: b.indent,
                props_json: b.props_json.clone(),
            })
            .collect();
        let created = self
            .core
            .create_note(&note.title, &note.kind, Some(blocks), note.pinned);
        let Some(copy) = self.landed(created) else {
            (self.pending_docs, self.pending_titles, self.pending_blocks) = unsaved;
            self.active_note = Some(note);
            self.detached_deleted_note = true;
            return None;
        };
        // An item typed but not added yet comes along.
        self.quick_add_drafts.remove(&note.id);
        let draft = self.quick_add_edit.text.clone();
        self.quick_add_edit = TextEdit::new("");
        if !draft.trim().is_empty() {
            self.quick_add_drafts.insert(copy.id.clone(), draft);
        }
        self.notify_local_change();
        Some(copy.id)
    }

    /// The deleted note's `Restore copy`: a new note with all that is on screen.
    pub fn restore_detached_copy(&mut self) {
        if let Some(id) = self.copy_detached() {
            self.show_note(&id);
            self.show_toast("Copy restored");
        }
    }

    /// The deleted note's `Dismiss`.
    pub fn dismiss_detached(&mut self) {
        if self.take_detached().is_some() {
            self.quick_add_edit = TextEdit::new("");
            self.mobile_pane = MobilePane::List;
            self.refresh_lists();
            self.select_neighbor_of(0);
        }
    }

    /// Before another note takes the deleted one's place. Text only this screen had is set
    /// aside as a draft on this device; a note with none is let go, as deleting it meant to.
    /// Only `Restore copy`, here or in the draft's review, makes a note that syncs again.
    /// Returns `false` when the note has to stay up.
    fn leave_detached(&mut self) -> bool {
        let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return true;
        };
        if !self.is_detached(&id) {
            return true;
        }
        let unsaved = self.pending_for(&id) || !self.quick_add_edit.text.trim().is_empty();
        if !unsaved {
            self.take_detached();
        } else if self.keep_detached_draft() {
            self.show_toast("Kept your unsaved text as a draft");
            self.refresh_lists();
        }
        !self.detached_deleted_note
    }

    /// Flushes a queued single-document Note edit atomically into Blood Core.
    /// Returns `true` when the edit conflicted and was set aside for recovery.
    fn flush_pending_doc(&mut self, note_id: &str) -> bool {
        let Some(pending) = self.pending_docs.get(note_id).cloned() else {
            return false;
        };
        if self.is_detached(note_id) {
            return false;
        }
        match crate::doc::sync_doc_to_core(
            self.core.as_ref(),
            note_id,
            &pending.base_blocks,
            &pending.blocks,
            &pending.title,
            &pending.base_title,
        ) {
            Ok(Some(detail)) => {
                self.pending_docs.remove(note_id);
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                if self.active_note.as_ref().is_some_and(|n| n.id == note_id) {
                    // Never clobber `self.doc_edit` on our own successful save: `detail` was just
                    // persisted from `self.doc_edit`, so replacing `self.doc_edit` would only
                    // destroy the user's caret position, selection, and local undo stack.
                    // Only rebuild `self.doc_edit` if a concurrent remote/MCP change (e.g. a newly
                    // inserted remote block, kind conversion, or Trash) appeared in `detail`.
                    let matches_saved = detail.kind == "note"
                        && !detail.trashed
                        && detail.title == pending.title
                        && detail.blocks.len() == pending.blocks.len()
                        && detail.blocks.iter().zip(&pending.blocks).all(|(live, want)| {
                            live.block_type == want.block_type
                                && live.content == want.content
                                && live.checked == want.checked
                                && live.indent == want.indent
                        });
                    if !matches_saved {
                        let mut fresh = crate::doc::note_to_doc_edit(&detail);
                        crate::doc::keep_selection(&self.doc_edit, &mut fresh);
                        fresh.focused = self.doc_edit.focused;
                        self.observed_doc = None;
                        self.doc_edit = fresh;
                    }
                    self.title_edit = TextEdit::new(detail.title.clone());
                    self.block_edits.clear();
                    for b in &detail.blocks {
                        self.block_edits
                            .insert(b.id.clone(), TextEdit::new(b.content.clone()));
                    }
                    self.active_note = Some(detail);
                }
                // Leave the previous stamp in place. A different process may have
                // edited another note between the commit and this refresh.
                self.refresh_lists();
                if let Some(worker) = &self.sync_worker {
                    worker.notify_local_change();
                }
                false
            }
            Ok(None) => {
                self.retain_conflict(note_id);
                self.pending_docs.remove(note_id);
                if self.active_note.as_ref().is_some_and(|n| n.id == note_id) {
                    self.reload_active_note_after_conflict();
                    let trashed = self
                        .active_note
                        .as_ref()
                        .is_some_and(|n| n.id == note_id && n.trashed);
                    if trashed {
                        self.show_toast("Note moved to Trash on another device");
                    } else {
                        self.show_toast("Changed on another device");
                    }
                } else {
                    self.refresh_lists();
                }
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                true
            }
            Err(_) if self.note_is_gone(note_id) => {
                if !self.detach(note_id) {
                    self.retain_conflict(note_id);
                    self.pending_docs.remove(note_id);
                }
                false
            }
            Err(err) => {
                if let Some(pending) = self.pending_docs.get_mut(note_id) {
                    pending.deadline = Instant::now() + SAVE_RETRY;
                }
                self.save_error = Some(err);
                false
            }
        }
    }

    fn flush_pending_title(&mut self, id: &str) -> bool {
        if self.is_detached(id) {
            return false;
        }
        let Some(pending) = self.pending_titles.get(id).cloned() else {
            return false;
        };
        match self.core.cas_update_title(
            id,
            &pending.title,
            ExpectedText::PendingBaseline {
                was_list: pending.was_list,
                base_hlc: &pending.base_hlc,
                base_text: &pending.base_title,
                base_block_type: "",
            },
        ) {
            Ok(CasOutcome::Applied(summary)) => {
                self.pending_titles.remove(id);
                if let Some(active) = self.active_note.as_mut()
                    && active.id == id
                {
                    active.apply_summary(summary);
                }
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                // Reload the open note before restamping external DB state so any concurrent
                // out-of-process MCP block edit is surfaced rather than stamped as seen.
                self.reload_active_note_tracking_remote_flips();
                self.notify_local_change();
                false
            }
            Ok(CasOutcome::Stale) => {
                self.retain_conflict(id);
                self.pending_titles.remove(id);
                if self.active_typing.as_ref().is_some_and(|t| {
                    t.note_id == id && matches!(t.target, TextTarget::Title)
                }) {
                    self.active_typing = None;
                }
                if self.active_note.as_ref().is_some_and(|n| n.id == id) {
                    self.reload_active_note_tracking_remote_flips();
                    let trashed = self
                        .active_note
                        .as_ref()
                        .is_some_and(|n| n.id == id && n.trashed);
                    if trashed {
                        self.show_toast("Note moved to Trash on another device");
                    } else {
                        self.show_toast("Changed on another device");
                    }
                } else {
                    self.pending_blocks.retain(|_, p| p.block.note_id != id);
                    self.refresh_lists();
                }
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                true
            }
            Err(_) if self.note_is_gone(id) => {
                if !self.detach(id) {
                    self.retain_conflict(id);
                    self.pending_titles.remove(id);
                }
                false
            }
            Err(err) => {
                if let Some(pending) = self.pending_titles.get_mut(id) {
                    pending.deadline = Instant::now() + SAVE_RETRY;
                }
                self.save_error = Some(err);
                false
            }
        }
    }

    fn flush_pending_block(&mut self, block_id: &str) -> bool {
        let Some(pending) = self.pending_blocks.get(block_id).cloned() else {
            return false;
        };
        if self.is_detached(&pending.block.note_id) {
            return false;
        }
        let note_id = pending.block.note_id.clone();
        match self.core.cas_upsert_block(
            &note_id,
            block_id,
            &pending.content,
            ExpectedText::PendingBaseline {
                was_list: pending.was_list,
                base_hlc: &pending.base_hlc,
                base_text: &pending.block.content,
                base_block_type: &pending.block.block_type,
            },
        ) {
            Ok(CasOutcome::Applied(_)) => {
                self.pending_blocks.remove(block_id);
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                self.reload_active_note_tracking_remote_flips();
                self.notify_local_change();
                false
            }
            Ok(CasOutcome::Stale) => {
                self.retain_conflict(&note_id);
                self.pending_blocks.remove(block_id);
                if self.active_typing.as_ref().is_some_and(|t| {
                    matches!(&t.target, TextTarget::Block(id) if id == block_id)
                }) {
                    self.active_typing = None;
                }
                if self.active_note.as_ref().is_some_and(|n| n.id == note_id) {
                    self.reload_active_note_tracking_remote_flips();
                    let trashed = self
                        .active_note
                        .as_ref()
                        .is_some_and(|n| n.id == note_id && n.trashed);
                    if trashed {
                        self.show_toast("Note moved to Trash on another device");
                    } else {
                        self.show_toast("Changed on another device");
                    }
                } else {
                    self.refresh_lists();
                }
                if !self.has_unsaved_edits() {
                    self.save_error = None;
                }
                true
            }
            Err(_) if self.note_is_gone(&note_id) => {
                if !self.detach(&note_id) {
                    self.retain_conflict(&note_id);
                    self.pending_blocks.remove(block_id);
                }
                false
            }
            Err(err) => {
                if let Some(pending) = self.pending_blocks.get_mut(block_id) {
                    pending.deadline = Instant::now() + SAVE_RETRY;
                }
                self.save_error = Some(err);
                false
            }
        }
    }

    /// Puts text the core hasn't saved yet back over what it returned (never over Trash).
    /// For single-document Notes (`pending_docs`), `self.doc_edit` is the live editor buffer and
    /// `detail.blocks` MUST retain its real committed DB IDs & HLCs so subsequent saves never
    /// guard on synthetic `"unsaved-*"` IDs.
    fn overlay_unsaved(&self, detail: &mut NoteDetail) {
        if detail.trashed {
            return;
        }
        if self.pending_docs.contains_key(&detail.id) {
            return;
        }
        if let Some(pending) = self.pending_titles.get(&detail.id) {
            detail.title = pending.title.clone();
        }
        for block in &mut detail.blocks {
            if let Some(pending) = self.pending_blocks.get(&block.id) {
                block.content = pending.content.clone();
            }
        }
    }

    /// The text the note list is filtered by.
    pub fn search_query(&self) -> &str {
        self.mobile_search_edit.text.trim()
    }

    /// Empties the search and puts its mobile field away.
    pub fn clear_search(&mut self) {
        self.reset_search();
        self.refresh_lists();
        if self.active_note.is_none() {
            self.reconcile_active();
        }
    }

    fn reset_search(&mut self) {
        self.mobile_search_edit = TextEdit::new("");
        self.mobile_search_open = false;
    }

    /// Whether the mobile list shows its search field.
    pub fn mobile_search_visible(&self) -> bool {
        self.mobile_search_open || !self.mobile_search_edit.text.is_empty()
    }

    /// The mobile search icon: shows the field and focuses it, or puts an empty one away. A
    /// typed query only goes with the field's own `×`, never by a stray tap here.
    pub fn toggle_mobile_search(&mut self, tx: &mut Tx) {
        if self.mobile_search_visible() && self.search_query().is_empty() {
            self.clear_search();
        } else {
            self.mobile_search_open = true;
            tx.focus_when_shown("mobile-search-input", false);
        }
    }

    /// Whether `#` has anything to filter: there are tags, and the list isn't Trash.
    pub fn can_filter_by_tag(&self) -> bool {
        self.filter_mode != FilterMode::Trash
            && (!self.filter_tags.is_empty() || self.selected_tag.is_some())
    }

    /// Rebuild counts from the same two snapshots as the library. Typing in the
    /// search field only needs the ranked hits, not another scan for each counter.
    pub fn refresh_lists(&mut self) {
        let live = self.core.list_notes(&ListNotesParams::default());
        let trash = self.core.list_notes(&ListNotesParams {
            trashed: Some(true),
            ..Default::default()
        });
        let (Ok(live), Ok(trash)) = (live, trash) else {
            // Keep the last good library and counts during a transient read failure.
            return;
        };
        self.recover_missing_lists(&live, &trash);
        self.all_count = live.len();
        self.lists_count = live.iter().filter(|n| n.kind == "list").count();
        let trash_ids = trash.iter().map(|n| n.id.clone()).collect();
        if self.confirm_empty_trash && self.trash_ids != trash_ids {
            self.confirm_empty_trash = false;
            self.show_toast("Trash changed. Review it before emptying.");
        }
        self.trash_ids = trash_ids;
        self.trash_count = trash.len();
        self.tags = tag_counts(live.iter());
        self.filter_tags = match self.filter_mode {
            FilterMode::All => self.tags.clone(),
            FilterMode::Lists => tag_counts(live.iter().filter(|n| n.kind == "list")),
            FilterMode::Trash => Vec::new(),
        };
        if let Some(tag) = &self.selected_tag
            && !self.filter_tags.iter().any(|t| t.tag == *tag)
        {
            self.selected_tag = None;
        }
        if !self.search_query().is_empty() {
            self.refresh_search_results();
            return;
        }
        self.search_hits.clear();
        if self.filter_mode == FilterMode::Trash {
            self.notes = trash;
            self.notes.sort_by_key(|n| std::cmp::Reverse(n.updated_at));
        } else {
            self.notes = live.into_iter().filter(|n| self.in_view(n)).collect();
        }
    }

    fn in_view(&self, note: &NoteSummary) -> bool {
        (self.filter_mode != FilterMode::Lists || note.kind == "list")
            && self.selected_tag.as_ref().is_none_or(|tag| note.tags.contains(tag))
    }

    /// Keep the core's relevance order for both the displayed results and Return.
    /// Search excludes Trash, so use its scoped list endpoint when browsing Trash.
    pub fn refresh_search_results(&mut self) {
        let query = self.search_query();
        if query.is_empty() {
            self.refresh_lists();
        } else if self.filter_mode == FilterMode::Trash {
            if let Ok(mut notes) = self.core.list_notes(&ListNotesParams {
                trashed: Some(true),
                query: Some(query.to_string()),
                ..Default::default()
            }) {
                notes.sort_by_key(|n| std::cmp::Reverse(n.updated_at));
                self.notes = notes;
                self.search_hits.clear();
            }
        } else if let Ok(hits) = self.core.search_notes(query, Some(i64::from(i32::MAX))) {
            let mut rows = Vec::new();
            let mut matches = HashMap::new();
            for hit in hits.into_iter().filter(|hit| self.in_view(&hit.note)) {
                rows.push(hit.note.clone());
                matches.insert(hit.note.id.clone(), show_match(hit, query));
            }
            self.notes = rows;
            self.search_hits = matches;
        }
    }

    /// Opens a note from its row in the list. A search on mobile goes on to the text that
    /// matched, without taking focus, so no keyboard comes up over it.
    pub fn open_listed_note(&mut self, id: &str, tx: &mut Tx) {
        let hit = self.search_hits.get(id).map(|h| h.block_id.clone());
        let query = self.search_query().to_owned();
        self.select_note(id);
        if self.active_note.as_ref().is_none_or(|note| note.id != id) {
            return;
        }
        if self.window.get().mobile {
            tx.blur();
        }
        if !query.is_empty() {
            self.mark_search_hit(hit.as_deref().unwrap_or_default(), &query, tx);
        }
    }

    /// Scrolls the open note to a block, opening Completed when it is in there.
    fn reveal_block(&mut self, block_id: &str, tx: &mut Tx) {
        let Some(block) = self.active_block(block_id) else {
            return;
        };
        let row = if block.block_type == "todo" && block.checked {
            self.completed_expanded = true;
            "todo-completed-row"
        } else {
            "todo-row"
        };
        tx.scroll_into_view(format!("{row}-{block_id}"));
    }

    /// Take the active note, keeping its editor if it has history. Pending drafts have their own
    /// recovery path and cannot be identified by a saved snapshot alone.
    fn leave_active_note(&mut self) {
        let Some(note) = self.active_note.take() else {
            return;
        };
        if note.kind != "note"
            || note.trashed
            || self.pending_for(&note.id)
            || self.doc_edit.history_len() == (0, 0)
            || self.doc_edit.preedit().is_some()
            || self.doc_edit.text.len() > 1024 * 1024
        {
            return;
        }
        let mut edit = std::mem::take(&mut self.doc_edit);
        edit.focused = false;
        edit.set_caret(0);
        edit.break_history_group();
        if self.recent_docs.len() == MAX_RECENT_DOCS {
            self.recent_docs.remove(0);
        }
        self.recent_docs.push((note, edit));
    }

    pub fn select_note(&mut self, id: &str) {
        self.flush_pending_edits();
        if let Ok(mut detail) = self.core.get_note(id) {
            self.overlay_unsaved(&mut detail);
            if !self.leave_detached() {
                return;
            }
            self.find = Default::default();
            self.confirm_purge_active = false;
            self.confirm_empty_trash = false;
            self.overflow_open = false;
            self.tag_popover_open = false;
            self.slash_menu = None;
            let reopening = self.window.get().mobile && self.mobile_pane == MobilePane::List;
            self.mobile_pane = MobilePane::Editor;
            if !detail.trashed && self.active_note.as_ref() == Some(&detail) {
                // A row click in the current editor must not replace any of its text fields.
                self.quick_add_drafts.remove(id);
                if reopening {
                    self.opened += 1;
                    self.doc_edit.set_caret(0);
                }
                return;
            }
            self.stash_draft();
            let switching = self.active_note.as_ref().is_none_or(|n| n.id != id);
            if switching || reopening {
                self.opened += 1;
            }
            self.discard_untouched_notes(Some(id));
            // Take the target out before adding the outgoing editor, even if its revision is stale.
            let cached = self
                .recent_docs
                .iter()
                .position(|(note, _)| note.id == id)
                .map(|index| self.recent_docs.remove(index))
                .filter(|(note, _)| note == &detail)
                .map(|(_, edit)| edit);
            if switching {
                self.leave_active_note();
            }
            self.title_edit = TextEdit::new(detail.title.clone());
            self.block_edits.clear();
            self.quick_add_typed_at.clear();
            self.observed_doc = None;
            for b in &detail.blocks {
                self.block_edits
                    .insert(b.id.clone(), TextEdit::new(b.content.clone()));
            }
            if detail.kind == "note" {
                if !detail.trashed
                    && let Some(pending) = self.pending_docs.get(&detail.id)
                {
                    self.doc_edit =
                        crate::doc::pending_doc_to_edit(&pending.title, &pending.blocks);
                } else {
                    self.doc_edit = cached.unwrap_or_else(|| crate::doc::note_to_doc_edit(&detail));
                }
            } else {
                self.doc_edit = crate::doc::empty_doc_edit();
            }
            self.doc_focused = false;
            self.focused_block_id = None;
            self.pressed_checkbox = None;
            self.copied_code_block = None;
            self.remote_checked_flips.clear();
            self.slash_dismissed = None;
            self.active_completed_id = None;
            self.active_divider_id = None;
            self.active_note = Some(detail);
            let draft = self.quick_add_drafts.remove(id).unwrap_or_default();
            let end = draft.len();
            self.quick_add_edit = TextEdit::new(draft);
            self.quick_add_edit.set_caret(end);
        }
    }

    /// Leaves no note open.
    fn close_note(&mut self) {
        if !self.leave_detached() {
            return;
        }
        self.find = Default::default();
        self.stash_draft();
        self.discard_untouched_notes(None);
        self.leave_active_note();
        self.observed_doc = None;
        self.doc_edit = crate::doc::empty_doc_edit();
        self.doc_focused = false;
        self.focused_block_id = None;
        self.pressed_checkbox = None;
        self.copied_code_block = None;
        self.remote_checked_flips.clear();
        self.slash_menu = None;
        self.overflow_open = false;
    }

    /// Keeps an item typed into quick-add for when its list is opened again.
    fn stash_draft(&mut self) {
        let Some(note) = &self.active_note else {
            return;
        };
        let draft = &self.quick_add_edit.text;
        if draft.trim().is_empty() {
            self.quick_add_drafts.remove(&note.id);
        } else {
            self.quick_add_drafts.insert(note.id.clone(), draft.clone());
        }
    }

    /// Erases the notes made here that are still blank, so `⌘N` pressed by mistake or on the way
    /// elsewhere leaves nothing behind. Call `stash_draft` first. `opening` is left alone.
    fn discard_untouched_notes(&mut self, opening: Option<&str>) {
        for id in std::mem::take(&mut self.fresh_note_ids) {
            // Blank because of something that can still be undone, which needs the note.
            if opening == Some(id.as_str()) || self.has_undo_for_note(&id) {
                self.fresh_note_ids.push(id);
            } else {
                self.discard_if_untouched(&id);
            }
        }
    }

    fn discard_if_untouched(&mut self, id: &str) {
        // Ask the core: another device may have typed in it.
        let untouched = self
            .core
            .get_note(id)
            .is_ok_and(|n| !n.trashed && !n.pinned && is_blank(&n));
        if !untouched || self.pending_for(id) || self.quick_add_drafts.contains_key(id) {
            return;
        }
        if self
            .core
            .update_note_meta(id, None, None, Some(true), None)
            .is_ok()
        {
            let _ = self.core.purge_trash(Some(id));
            self.forget_steps(id);
            if self.active_note.as_ref().is_some_and(|n| n.id == id) {
                self.active_note = None;
            }
            self.refresh_lists();
            self.notify_local_change();
        }
    }

    /// Like [`Self::reload_active_note_preserve_edits`], and records any todo blocks whose
    /// `checked` state flipped remotely during the reload so a same-frame checkbox pointer-down
    /// preserves the user's pre-flip visual intent.
    fn reload_active_note_tracking_remote_flips(&mut self) {
        let prev_note = self.active_note.as_ref().map(|n| {
            let map: HashMap<String, bool> =
                n.blocks.iter().map(|b| (b.id.clone(), b.checked)).collect();
            (n.id.clone(), map)
        });
        self.reload_active_note_preserve_edits();
        if let (Some((prev_id, prev_blocks)), Some(curr)) = (prev_note, &self.active_note)
            && prev_id == curr.id
        {
            let seq = self.frame_seq;
            for b in &curr.blocks {
                if let Some(&was_checked) = prev_blocks.get(&b.id)
                    && was_checked != b.checked
                {
                    self.remote_checked_flips
                        .entry(b.id.clone())
                        .or_insert((was_checked, seq));
                }
            }
        }
    }

    /// Reloads the active note after a genuine CAS conflict discard: skips re-queuing the
    /// rejected local `doc_edit` and unconditionally reloads `doc_edit` from live SQLite.
    fn reload_active_note_after_conflict(&mut self) {
        self.reload_active_note_inner(true);
    }

    pub fn reload_active_note_preserve_edits(&mut self) {
        self.reload_active_note_inner(false);
    }

    fn reload_active_note_inner(&mut self, force_reload_doc: bool) {
        let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            self.refresh_lists();
            return;
        };
        // Capture DB stamp BEFORE reading so any external write landing during `get_note` is
        // never mistakenly marked as already seen.
        let pre_stamp = self.core.external_change_stamp();
        if let Ok(mut detail) = self.core.get_note(&id) {
            self.last_external_stamp = pre_stamp;
            self.detached_deleted_note = false;
            let live_ids: HashSet<String> = detail.blocks.iter().map(|b| b.id.clone()).collect();
            if detail.trashed || self.active_note.as_ref().is_some_and(|n| n.kind != detail.kind) {
                let had_pending = self.pending_for(&id);
                if self.active_is_list() && self.active_is_editable() {
                    self.retain_quick_add(&id);
                }
                self.retain_conflict(&id);
                self.pending_docs.remove(&id);
                self.pending_titles.remove(&id);
                self.pending_blocks.retain(|_, p| p.block.note_id != id);
                if self.active_typing.as_ref().is_some_and(|t| t.note_id == id) {
                    self.active_typing = None;
                }
                self.slash_menu = None;
                self.overflow_open = false;
                if had_pending {
                    self.show_toast(if detail.trashed {
                        "Note moved to Trash on another device"
                    } else {
                        "Changed on another device"
                    });
                }
            } else {
                if self.pending_blocks.iter().any(|(bid, p)| p.block.note_id == id && !live_ids.contains(bid)) {
                    self.retain_conflict(&id);
                }
                self.pending_blocks
                    .retain(|bid, p| p.block.note_id != id || live_ids.contains(bid));
                if self.active_typing.as_ref().is_some_and(|t| {
                    t.note_id == id
                        && matches!(&t.target, TextTarget::Block(bid) if !live_ids.contains(bid))
                }) {
                    self.active_typing = None;
                }
            }
            // Capture any formatting-only changes (`⌘B`, `⌘I`, `Tab`, `Backspace` unformat)
            // into `pending_docs` before evaluating whether a remote DB change arrived
            // (never during a conflict discard, where `doc_edit` holds rejected stale text).
            if !force_reload_doc && !detail.trashed && detail.kind == "note" {
                self.queue_doc_if_dirty(None);
            }
            if !self.has_unsaved_edits() {
                self.save_error = None;
            }
            let doc_changed_in_db = self.active_note.as_ref().is_none_or(|prev| {
                prev.id != detail.id
                    || prev.kind != detail.kind
                    || prev.trashed != detail.trashed
                    || prev.title != detail.title
                    || prev.blocks.len() != detail.blocks.len()
                    || prev.blocks.iter().zip(&detail.blocks).any(|(a, b)| {
                        a.id != b.id
                            || a.hlc != b.hlc
                            || a.position != b.position
                            || a.block_type != b.block_type
                            || a.content != b.content
                            || a.checked != b.checked
                            || a.indent != b.indent
                    })
            });
            self.overlay_unsaved(&mut detail);
            if detail.kind == "note"
                && !self.pending_docs.contains_key(&id)
                && (force_reload_doc || doc_changed_in_db)
            {
                let mut fresh = crate::doc::note_to_doc_edit(&detail);
                if force_reload_doc
                    || fresh.text != self.doc_edit.text
                    || fresh.blocks() != self.doc_edit.blocks()
                    || fresh.soft_breaks() != self.doc_edit.soft_breaks()
                    || fresh.marks() != self.doc_edit.marks()
                {
                    crate::doc::keep_selection(&self.doc_edit, &mut fresh);
                    fresh.focused = self.doc_edit.focused && !detail.trashed;
                    self.observed_doc = None;
                    self.doc_edit = fresh;
                }
            }
            if self.title_edit.text != detail.title {
                let was_focused = self.title_edit.focused && !detail.trashed;
                self.title_edit = TextEdit::new(detail.title.clone());
                self.title_edit.focused = was_focused;
            }

            self.block_edits.retain(|k, _| live_ids.contains(k));
            let mut slash_target_changed = false;
            let slash_block = self.slash_menu.as_ref().map(|m| m.block_id.clone());
            for b in &detail.blocks {
                match self.block_edits.get_mut(&b.id) {
                    Some(ed) if ed.text == b.content => {}
                    _ => {
                        if slash_block.as_deref() == Some(b.id.as_str()) {
                            slash_target_changed = true;
                        }
                        self.block_edits
                            .insert(b.id.clone(), TextEdit::new(b.content.clone()));
                    }
                }
            }
            if let Some(menu) = &self.slash_menu {
                let still_slash = if menu.block_id == "note-doc-input" {
                    detail.kind != "list"
                        && !detail.trashed
                        && (menu.from_button || {
                            let (_, b) = self.doc_edit.range();
                            let r = self.doc_edit.line_range(self.doc_edit.line_of_byte(b));
                            let line = &self.doc_edit.text[r.start..r.end];
                            self.doc_edit.active_block() != rune::Block::Code
                                && line.starts_with('/')
                                && !line.contains(char::is_whitespace)
                        })
                } else {
                    detail.kind != "list"
                        && detail
                            .blocks
                            .iter()
                            .find(|b| b.id == menu.block_id)
                            .is_some_and(|b| {
                                b.block_type != "code"
                                    && (menu.from_button
                                        || (b.content.starts_with('/')
                                            && !b.content.contains(char::is_whitespace)))
                            })
                };
                if (!menu.from_button && slash_target_changed) || !still_slash {
                    self.slash_menu = None;
                }
            }
            self.active_note = Some(detail);
        } else if !self.detached_deleted_note && self.note_is_gone(&id) {
            self.detach(&id);
        }
        self.refresh_lists();
        // Keep the open Note's optimistic sidebar title & preview while an unsaved draft awaits flush.
        if let Some(active) = self.active_note.as_ref()
            && active.kind == "note"
            && let Some(pending) = self.pending_docs.get(&active.id)
            && let Some(row) = self.notes.iter_mut().find(|n| n.id == active.id)
        {
            row.title = pending.title.clone();
            row.preview = crate::doc::doc_edit_preview(&self.doc_edit);
        }
    }

    /// Closes everything that floats over the panes, and any inline confirmation.
    fn close_overlays(&mut self) {
        self.close_palette();
        self.close_sync_modal();
        self.slash_menu = None;
        self.overflow_open = false;
        self.tag_popover_open = false;
        self.confirm_empty_trash = false;
        self.confirm_purge_active = false;
    }

    /// Escape and Android's Back: closes the topmost overlay, then leaves the mobile editor for
    /// the list, then the list's search and tag. Returns `false` when there is nothing to go back from.
    pub fn go_back(&mut self) -> bool {
        if self.recovery.open() {
            self.recovery.close();
        } else if self.palette_open {
            self.close_palette();
        } else if self.sync_modal_open {
            self.cancel_pending_pair();
        } else if self.overflow_open {
            self.overflow_open = false;
        } else if self.tag_popover_open {
            self.tag_popover_open = false;
        } else if self.slash_menu.is_some() {
            self.dismiss_slash_menu();
        } else if self.sidebar_drag.is_some() {
            self.end_sidebar_resize(true);
        } else if self.confirm_empty_trash || self.confirm_purge_active {
            self.confirm_empty_trash = false;
            self.confirm_purge_active = false;
        } else if self.find.open {
            self.find = Default::default();
        } else if self.window.get().mobile && self.mobile_pane == MobilePane::Editor {
            self.return_to_list();
        } else if self.window.get().mobile && self.mobile_search_visible() {
            self.clear_search();
        } else if self.window.get().mobile && self.selected_tag.is_some() {
            self.clear_tag_filter();
        } else {
            return false;
        }
        true
    }

    /// Leaves the mobile editor for the note list, saving first.
    pub fn return_to_list(&mut self) {
        self.flush_pending_edits();
        self.close_overlays();
        if !self.leave_detached() {
            return;
        }
        self.stash_draft();
        self.discard_untouched_notes(None);
        self.find = Default::default();
        self.mobile_pane = MobilePane::List;
    }

    pub fn create_new_note(&mut self, kind: &str, tx: Option<&mut Tx>) {
        self.flush_pending_edits();
        self.close_overlays();
        if self.filter_mode == FilterMode::Trash {
            self.filter_mode = FilterMode::All;
        }
        if kind == "note" && self.filter_mode == FilterMode::Lists {
            self.filter_mode = FilterMode::All;
        }
        // Nothing may hide the new note from the list.
        self.selected_tag = None;
        self.mobile_search_edit = TextEdit::new("");
        self.mobile_search_open = false;
        // A blank one is already what was asked for.
        if self.active_note.as_ref().is_some_and(|n| n.kind == kind) && self.active_is_blank() {
            if kind == "note" {
                self.ensure_blank_note_starts_with_headline();
                self.doc_edit = crate::doc::empty_doc_edit();
            }
            self.refresh_lists();
            self.mobile_pane = MobilePane::Editor;
            if let Some(tx) = tx {
                if kind == "note" {
                    self.doc_focused = true;
                    tx.focus_when_shown("note-doc-input", false);
                } else {
                    tx.focus_when_shown("note-title-input", false);
                }
            }
            return;
        }
        let initial_blocks = if kind == "note" {
            // UpNote-style unified headline: line 1 starts as an ordinary `h1` heading.
            Some(vec![NewBlockInput::typed("h1", "")])
        } else {
            None
        };
        let created = self.core.create_note("", kind, initial_blocks, false);
        if let Some(detail) = self.landed(created) {
            let id = detail.id.clone();
            self.refresh_lists();
            self.select_note(&id);
            self.fresh_note_ids.push(id);
            self.notify_local_change();
            if let Some(tx) = tx {
                if kind == "note" {
                    self.doc_focused = true;
                    tx.focus_when_shown("note-doc-input", false);
                } else {
                    tx.focus_when_shown("note-title-input", false);
                }
            }
        }
    }

    /// Ensures a blank note being reused for "New Note" starts cleanly with a single empty `h1`
    /// headline block (even if it was originally created as empty paragraph(s) on an older version).
    fn ensure_blank_note_starts_with_headline(&mut self) {
        let Some(note) = self.active_note.clone().filter(|n| n.kind == "note" && !n.trashed) else {
            return;
        };
        if note.blocks.len() == 1
            && note.blocks[0].block_type == "h1"
            && note.blocks[0].content.is_empty()
        {
            return;
        }
        // Remove any extra blank blocks beyond Block 0.
        for extra in note.blocks.iter().skip(1) {
            let _ = self.core.delete_block(&extra.id);
        }
        if let Some(first) = note.blocks.first() {
            if first.block_type != "h1" {
                let _ = self.core.upsert_block(&UpsertBlockParams {
                    note_id: note.id.clone(),
                    id: Some(first.id.clone()),
                    position: Some(first.position.clone()),
                    block_type: "h1".to_string(),
                    content: String::new(),
                    checked: Some(false),
                    indent: Some(0),
                    props_json: None,
                });
            }
        } else {
            let _ = self.core.upsert_block(&UpsertBlockParams {
                note_id: note.id.clone(),
                id: None,
                position: None,
                block_type: "h1".to_string(),
                content: String::new(),
                checked: Some(false),
                indent: Some(0),
                props_json: None,
            });
        }
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
    }

    /// Whether the open note has nothing in it, typed drafts included.
    fn active_is_blank(&self) -> bool {
        self.active_note.as_ref().is_some_and(|n| {
            !n.trashed
                && is_blank(n)
                && (n.kind != "note" || self.doc_edit.text.trim().is_empty())
                && self.title_edit.text.trim().is_empty()
                && self.quick_add_edit.text.trim().is_empty()
        })
    }

    pub fn set_filter_mode(&mut self, mode: FilterMode) {
        self.flush_pending_edits();
        self.filter_mode = mode;
        self.confirm_empty_trash = false;
        if mode == FilterMode::Trash {
            self.selected_tag = None;
        }
        self.refresh_lists();
        self.reconcile_active();
    }

    /// Shows a tab from anywhere: over any overlay, and with the sidebar hidden.
    pub fn go_to_filter(&mut self, mode: FilterMode) {
        self.close_overlays();
        self.set_sidebar_open(true);
        self.select_view_mode(mode);
        if self.window.get().mobile {
            self.return_to_list();
        }
    }

    /// After the list was filtered: a note it no longer shows gives way to its first one.
    fn reconcile_active(&mut self) {
        let listed = self
            .active_note
            .as_ref()
            .is_some_and(|a| self.notes.iter().any(|n| n.id == a.id));
        if listed {
            return;
        }
        match self.notes.first().map(|n| n.id.clone()) {
            Some(first) => {
                self.select_note(&first);
                self.mobile_pane = MobilePane::List;
            }
            None => self.close_note(),
        }
    }

    /// `⌥⌘↑` and `⌥⌘↓`: opens the note above or below in the list.
    pub fn select_adjacent_note(&mut self, delta: isize, tx: &mut Tx) {
        let at = self
            .active_note
            .as_ref()
            .and_then(|a| self.notes.iter().position(|n| n.id == a.id));
        let target = match at {
            Some(i) => i.checked_add_signed(delta),
            None if delta > 0 => Some(0),
            None => self.notes.len().checked_sub(1),
        };
        if let Some(id) = target.and_then(|i| self.notes.get(i)).map(|n| n.id.clone()) {
            let pane = self.mobile_pane;
            self.select_note(&id);
            self.mobile_pane = pane;
            tx.scroll_into_view(format!("note-item-{id}"));
        }
    }

    /// Enter in the mobile search field: opens the best match.
    pub fn open_top_match(&mut self, tx: &mut Tx) {
        if self.search_query().is_empty() {
            return;
        }
        if let Some(id) = self.notes.first().map(|n| n.id.clone()) {
            self.open_listed_note(&id, tx);
        }
    }

    /// A filtered miss can only broaden the search. Creation is available
    /// from an empty search of the whole live collection.
    pub(crate) fn empty_search_action(&self) -> Option<EmptySearchAction> {
        if self.filter_mode == FilterMode::Trash {
            return None;
        }
        let query = if self.palette_open {
            if !self.palette_entries.is_empty() || self.palette_edit.preedit().is_some() {
                return None;
            }
            self.palette_edit.text.trim()
        } else {
            if !self.notes.is_empty() || self.mobile_search_edit.preedit().is_some() {
                return None;
            }
            self.search_query()
        };
        if query.is_empty() {
            return None;
        }
        if !self.palette_open
            && (self.filter_mode == FilterMode::Lists || self.selected_tag.is_some())
        {
            return Some(EmptySearchAction::SearchAll);
        }
        if query.contains(['\n', '\r']) || query.split_whitespace().all(|w| w.starts_with('#')) {
            return None;
        }
        Some(EmptySearchAction::Create(query.to_owned()))
    }

    pub(crate) fn act_on_empty_search(&mut self, tx: &mut Tx) {
        let Some(action) = self.empty_search_action() else {
            return;
        };
        let EmptySearchAction::Create(query) = action else {
            // Keep the words. Only the view and tag that hid the matches go.
            self.tag_popover_open = false;
            self.selected_tag = None;
            self.set_filter_mode(FilterMode::All);
            self.refresh_search_results();
            self.mobile_pane = MobilePane::List;
            tx.focus_when_shown("mobile-search-input", false);
            return;
        };
        if self.flush_pending_edits_checked() || self.has_unsaved_edits() || !self.leave_detached()
        {
            return;
        }
        // A match may have arrived since the button was drawn. Keep the
        // query available on a new match or a failed creation.
        if self.palette_open {
            self.on_palette_query_changed();
        } else {
            self.refresh_search_results();
        }
        if self.empty_search_action() != Some(EmptySearchAction::Create(query.clone())) {
            return;
        }
        let blocks = vec![
            NewBlockInput::typed("h1", &query),
            NewBlockInput::paragraph(""),
        ];
        let created = self.core.create_note(&query, "note", Some(blocks), false);
        let Some(note) = self.landed(created) else {
            return;
        };
        self.close_overlays();
        self.filter_mode = FilterMode::All;
        self.selected_tag = None;
        self.clear_search();
        self.select_note(&note.id);
        if self.active_note.as_ref().is_some_and(|n| n.id == note.id) {
            self.doc_edit.set_caret(self.doc_edit.line_range(1).start);
            self.doc_focused = true;
            tx.focus_when_shown("note-doc-input", false);
        }
        self.notify_local_change();
    }

    /// Selects a top-level view (`All Notes`, `Lists`, `Trash`) from the UpNote-style dropdown,
    /// clearing any active tag filter and closing the dropdown.
    pub fn select_view_mode(&mut self, mode: FilterMode) {
        self.tag_popover_open = false;
        self.selected_tag = None;
        self.reset_search();
        self.set_filter_mode(mode);
    }

    /// Shows or hides the unified `All Notes ▾` view & tag dropdown menu.
    pub fn toggle_tag_popover(&mut self) {
        let open = !self.tag_popover_open;
        self.close_overlays();
        self.tag_popover_open = open;
        self.tag_popover_selected = if let Some(tag) = &self.selected_tag {
            self.filter_tags
                .iter()
                .position(|t| &t.tag == tag)
                .map_or(0, |i| 3 + i)
        } else {
            match self.filter_mode {
                FilterMode::All => 0,
                FilterMode::Lists => 1,
                FilterMode::Trash => 2,
            }
        };
    }

    /// Moves the unified view & tag dropdown's highlighted row by `delta`, wrapping, and keeps it
    /// in view. Rows `0..3` are `All Notes`, `Lists`, `Trash`; `3..` are `#tags`.
    pub fn move_tag_selection(&mut self, delta: isize, tx: &mut Tx) {
        let len = 3 + self.filter_tags.len();
        self.tag_popover_selected =
            (self.tag_popover_selected as isize + delta).rem_euclid(len as isize) as usize;
        let key = match self.tag_popover_selected {
            0 => "filter-all".to_string(),
            1 => "filter-lists".to_string(),
            2 => "filter-trash".to_string(),
            idx => format!("tag-pill-{}", self.filter_tags[idx - 3].tag),
        };
        tx.scroll_into_view(key);
    }

    /// Enter in the unified view & tag dropdown: activates its highlighted row.
    pub fn apply_tag_selection(&mut self) {
        match self.tag_popover_selected {
            0 => self.select_view_mode(FilterMode::All),
            1 => self.select_view_mode(FilterMode::Lists),
            2 => self.select_view_mode(FilterMode::Trash),
            idx => {
                if let Some(tag) = self.filter_tags.get(idx - 3) {
                    let tag = tag.tag.clone();
                    self.toggle_tag_filter(&tag);
                }
            }
        }
    }

    pub fn clear_tag_filter(&mut self) {
        self.flush_pending_edits();
        self.tag_popover_open = false;
        self.selected_tag = None;
        self.refresh_lists();
        self.reconcile_active();
    }

    /// A row in the `#` popover: filters by `tag`, or clears it when it is the active one.
    pub fn toggle_tag_filter(&mut self, tag: &str) {
        self.flush_pending_edits();
        self.tag_popover_open = false;
        if self.selected_tag.as_deref() == Some(tag) {
            self.selected_tag = None;
        } else {
            self.selected_tag = Some(tag.to_string());
            if self.filter_mode == FilterMode::Trash {
                self.filter_mode = FilterMode::All;
            }
        }
        self.refresh_lists();
        self.reconcile_active();
    }

    /// Filters by a tag pill in the open note, always selecting the tag and revealing the list.
    pub fn filter_by_note_tag(&mut self, tag: &str) {
        self.flush_pending_edits();
        self.selected_tag = Some(tag.to_string());
        if self.filter_mode == FilterMode::Trash {
            self.filter_mode = FilterMode::All;
        }
        self.set_sidebar_open(true);
        self.refresh_lists();
        self.reconcile_active();
        if self.window.get().mobile {
            self.return_to_list();
        }
        self.mobile_pane = MobilePane::List;
    }

    /// The colour scheme for what macOS draws around the app, such as the titlebar that slides
    /// down in full screen.
    pub(crate) fn window_scheme(&self) -> ColorScheme {
        match (self.follow_system_theme, self.dark) {
            (true, _) => ColorScheme::System,
            (false, true) => ColorScheme::Dark,
            (false, false) => ColorScheme::Light,
        }
    }

    /// Keeps the native window in the theme picked in the app, on macOS.
    fn sync_native_scheme(&mut self, tx: &mut Tx) {
        let scheme = self.window_scheme();
        if cfg!(target_os = "macos") && scheme != self.native_scheme {
            self.native_scheme = scheme;
            tx.set_color_scheme(scheme);
        }
    }

    /// Goes back to following the system's theme.
    pub fn use_system_theme(&mut self) {
        self.follow_system_theme = true;
        if let Some(prefs) = self.prefs.as_mut()
            && let Err(err) = prefs.set("theme", "system")
        {
            eprintln!("[blood-notes] {err}");
        }
        self.show_toast("Following the system theme");
    }

    pub fn toggle_theme(&mut self) {
        self.dark = !self.is_dark();
        self.follow_system_theme = false;
        if let Some(prefs) = self.prefs.as_mut()
            && let Err(err) = prefs.set("theme", if self.dark { "dark" } else { "light" })
        {
            eprintln!("[blood-notes] {err}");
        }
    }

    pub fn sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    /// Current rendered width of the desktop sidebar in points (tracks live drag 1:1, else
    /// settled width when open or `0.0` when hidden).
    pub fn sidebar_display_width(&self) -> f32 {
        if let Some(live) = self.sidebar_live_width {
            live
        } else if self.sidebar_open {
            self.sidebar_width
        } else {
            0.0
        }
    }

    pub fn set_sidebar_open(&mut self, open: bool) {
        if self.sidebar_open != open {
            self.sidebar_icon_hint = None;
        }
        self.sidebar_open = open;
        self.sidebar_live_width = None;
        if !open {
            self.tag_popover_open = false;
        }
    }

    pub fn toggle_sidebar(&mut self) {
        let next = !self.sidebar_open;
        self.set_sidebar_open(next);
    }

    /// Triggers one-shot `shadcn-geist` hover hint animation (`680ms` open / `1050ms` close)
    /// on pointer entry to the sidebar toggle button via Rune's GPU `Sequence` clock.
    pub fn trigger_sidebar_icon_hint(&mut self) {
        self.sidebar_icon_hint_seq = self.sidebar_icon_hint_seq.wrapping_add(1);
        self.sidebar_icon_hint = Some(SidebarIconHint {
            is_close: self.sidebar_open,
            seq: self.sidebar_icon_hint_seq,
        });
    }

    pub fn save_sidebar_width(&mut self, width: f32) {
        if let Some(prefs) = self.prefs.as_mut()
            && let Err(err) = prefs.set("sidebar_width", &(width as f64))
        {
            eprintln!("[blood-notes] {err}");
        }
    }

    pub fn begin_sidebar_resize(&mut self, window_x: f32, window_y: f32) {
        self.resize_pointer_y = Some(window_y);
        let start_width = if self.sidebar_open {
            self.sidebar_width
        } else {
            0.0
        };
        self.sidebar_drag = Some(SidebarDragState {
            start_x: window_x,
            start_width,
            start_open: self.sidebar_open,
            moved: false,
        });
    }

    pub fn move_sidebar_resize(&mut self, window_x: f32, window_y: f32) -> bool {
        let prev_y = self.resize_pointer_y;
        self.resize_pointer_y = Some(window_y);
        let Some(mut drag) = self.sidebar_drag else {
            return prev_y != self.resize_pointer_y;
        };
        let dx = window_x - drag.start_x;
        if !drag.moved && dx.abs() >= 3.0 {
            drag.moved = true;
        }
        self.sidebar_drag = Some(drag);
        if !drag.moved {
            return prev_y != self.resize_pointer_y;
        }
        // Smooth live dragging matching `shadcn-geist` `app-shell-layout.ts`:
        // follows the pointer 1:1 above the collapse threshold and snaps to 0 below 23px.
        let raw = (drag.start_width + dx).clamp(0.0, crate::theme::SIDEBAR_MAX_WIDTH);
        let live = if !drag.start_open && raw < 29.0 {
            0.0
        } else if raw < 23.0 {
            0.0
        } else {
            raw
        };
        let prev_live = self.sidebar_live_width;
        self.sidebar_live_width = Some(live);
        self.tag_popover_open = false;
        prev_live != self.sidebar_live_width || prev_y != self.resize_pointer_y
    }

    pub fn end_sidebar_resize(&mut self, cancelled: bool) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        let live = self.sidebar_live_width.take();
        if cancelled {
            self.sidebar_open = drag.start_open;
            if drag.start_open && drag.start_width >= crate::theme::SIDEBAR_MIN_WIDTH {
                self.sidebar_width = drag.start_width;
            }
            return;
        }
        if !drag.moved {
            // Single click on the resize rail toggles the sidebar cleanly (`shadcn-geist` AppShell).
            self.toggle_sidebar();
            return;
        }
        let final_w = live.unwrap_or(drag.start_width);
        let collapse_at = crate::theme::SIDEBAR_MIN_WIDTH * 0.55; // 110pt collapse hysteresis
        if final_w < collapse_at {
            self.set_sidebar_open(false);
        } else {
            let settled = final_w
                .round()
                .clamp(crate::theme::SIDEBAR_MIN_WIDTH, crate::theme::SIDEBAR_MAX_WIDTH);
            self.sidebar_width = settled;
            self.set_sidebar_open(true);
            self.save_sidebar_width(settled);
        }
    }

    pub fn on_title_changed(&mut self, tx: &mut Tx) {
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        if !self.active_is_editable() {
            return;
        }
        let before = self.active_note.as_ref().map_or_else(String::new, |n| n.title.clone());
        let title = self.title_edit.text.clone();
        self.record_typing(&note_id, TextTarget::Title, &before, &title);
        self.queue_title(note_id, title);
        tx.wake_after(Duration::from_millis(EDIT_DEBOUNCE_MS));
    }

    /// Shows the open note's new title at once and saves it after the debounce.
    fn queue_title(&mut self, note_id: String, title: String) {
        let (base_hlc, base_title) = self
            .pending_titles
            .get(&note_id)
            .map(|p| (p.base_hlc.clone(), p.base_title.clone()))
            .unwrap_or_else(|| {
                self.active_note
                    .as_ref()
                    .filter(|n| n.id == note_id)
                    .map(|n| (n.hlc.clone(), n.title.clone()))
                    .unwrap_or_default()
            });
        if let Some(active) = self.active_note.as_mut() {
            active.title = title.clone();
        }
        if let Some(row) = self.notes.iter_mut().find(|n| n.id == note_id) {
            row.title = title.clone();
        }
        self.pending_titles.insert(
            note_id,
            PendingTitleEdit {
                was_list: self.active_is_list(),
                title,
                base_hlc,
                base_title,
                deadline: Instant::now() + Duration::from_millis(EDIT_DEBOUNCE_MS),
            },
        );
    }

    /// Enter or Down in the title: into the first block, or quick-add for a list.
    pub fn focus_body_from_title(&mut self, tx: &mut Tx) {
        self.flush_pending_edits();
        if self.active_is_list() {
            self.focus_quick_add(tx);
            return;
        }
        match self.nav_block_ids().first().cloned() {
            Some(first) => self.focus_block_at(&first, 0, tx),
            None => self.append_block("paragraph", tx),
        }
    }

    pub fn toggle_pin_active(&mut self) {
        self.flush_pending_edits();
        if !self.active_is_editable() {
            return;
        }
        let Some((id, pinned)) = self.active_note.as_ref().map(|n| (n.id.clone(), n.pinned)) else {
            return;
        };
        let saved = self
            .core
            .update_note_meta(&id, None, Some(!pinned), None, None);
        if self.landed(saved).is_some() {
            // Reload compares the previous kind and title with the committed row.
            // Applying the new metadata first would hide a concurrent conversion.
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
        }
    }

    pub fn toggle_kind_active(&mut self) {
        self.flush_pending_edits();
        self.overflow_open = false;
        if !self.active_is_editable() {
            return;
        }
        let Some((id, kind)) = self
            .active_note
            .as_ref()
            .map(|n| (n.id.clone(), n.kind.clone()))
        else {
            return;
        };
        let next_kind = if kind == "list" { "note" } else { "list" };
        if self.pending_for(&id) {
            self.show_toast("Retry saving your changes before converting");
            return;
        }
        let converted = self
            .core
            .convert_note_kind_atomic(&id, next_kind, &kind, None);
        let Some(applied) = self.landed(converted) else {
            return;
        };
        let Some((_summary, prev_types)) = applied else {
            self.reload_active_note_preserve_edits();
            return;
        };
        self.reload_active_note_inner(true);
        self.notify_local_change();
        self.show_undo_toast(
            if next_kind == "list" {
                "Converted to list"
            } else {
                "Converted to note"
            },
            Undo::ConvertKind {
                note_id: id,
                prev_kind: kind,
                prev_types,
            },
        );
    }

    /// Opens the note next to `id` in the current list, keeping whichever mobile pane is up.
    fn select_neighbor_of(&mut self, index: usize) {
        let pane = self.mobile_pane;
        let next = self
            .notes
            .get(index)
            .or_else(|| self.notes.last())
            .map(|n| n.id.clone());
        match next {
            Some(id) => self.select_note(&id),
            None => self.close_note(),
        }
        self.mobile_pane = pane;
    }

    /// Moves the open note to Trash, offering `Undo`; mobile returns to the list.
    pub fn trash_active(&mut self) {
        self.flush_pending_edits();
        self.overflow_open = false;
        let Some((id, was_pinned)) = self
            .active_note
            .as_ref()
            .filter(|n| !n.trashed)
            .map(|n| (n.id.clone(), n.pinned))
        else {
            return;
        };
        if self.pending_for(&id) {
            self.show_toast("Couldn't save changes — retry before moving to Trash");
            return;
        }
        let trashed = self.move_to_trash(&id);
        if self.landed(trashed).is_some() {
            self.show_undo_toast(
                "Moved to Trash",
                Undo::Trash {
                    note_id: id,
                    was_pinned,
                },
            );
        }
    }

    /// Trashes the open note `id` and opens the one next to it.
    fn move_to_trash(&mut self, id: &str) -> Result<(), String> {
        let index = self.notes.iter().position(|n| n.id == id).unwrap_or(0);
        // The pin stays, so a restored note goes back to where it was.
        self.core
            .update_note_meta(id, None, None, Some(true), None)?;
        if self.active_is_list() && !self.quick_add_edit.text.trim().is_empty() {
            self.retain_quick_add(id);
        }
        self.refresh_lists();
        self.notify_local_change();
        self.mobile_pane = MobilePane::List;
        self.select_neighbor_of(index);
        self.recent_docs.retain(|(note, _)| note.id != id);
        Ok(())
    }

    /// Takes a note out of Trash and opens it, pinned or not as `pinned` says, or as it was.
    fn restore_note(&mut self, id: &str, pinned: Option<bool>) -> Result<(), String> {
        self.flush_pending_edits();
        self.core
            .update_note_meta(id, None, pinned, Some(false), None)?;
        if self.filter_mode == FilterMode::Trash {
            self.filter_mode = FilterMode::All;
        }
        self.confirm_empty_trash = false;
        self.refresh_lists();
        self.notify_local_change();
        self.select_note(id);
        Ok(())
    }

    /// The toast's `Undo`: takes back what the toast is about, whatever came after it.
    pub fn undo_toast(&mut self) {
        let Some(undo) = self.toast.take().and_then(|t| t.undo) else {
            return;
        };
        self.flush_pending_edits();
        let Some(at) = self.undo_stack.iter().rposition(|s| s.undo == undo) else {
            return;
        };
        let step = self.undo_stack.remove(at);
        match self.run_undo(&step.undo) {
            Ok(Undone::Done { inverse, .. }) => self.redo_stack.push(inverse),
            Ok(Undone::Stale | Undone::Conflict) => self.show_toast("Changed on another device"),
            Err(err) => {
                self.undo_stack.insert(at, step);
                self.show_toast(format!("Couldn't undo: {err}"));
            }
        }
    }

    /// Only offer the latest check in the displayed note or list. Anything done
    /// since, in the text or from another device, withdraws the offer.
    pub(crate) fn check_undo(&self) -> Option<(CheckUndo, &'static str)> {
        let note = self.active_note.as_ref()?;
        if !self.active_is_editable() || self.active_typing.is_some() {
            return None;
        }
        let label = |checked| {
            if checked {
                "Undo check"
            } else {
                "Undo uncheck"
            }
        };
        if note.kind == "note" {
            let (id, step) = self.last_doc_check.as_ref()?;
            let CheckUndo::Inline {
                revision,
                depth,
                checked,
            } = *step
            else {
                return None;
            };
            return (*id == note.id
                && self.doc_edit.preedit().is_none()
                && self.doc_edit.content_revision() == revision
                && self.doc_edit.history_len() == (depth, 0))
                .then_some((*step, label(checked)));
        }
        let step = self
            .undo_stack
            .iter()
            .rfind(|s| s.undo.note_id() == note.id)?;
        let Undo::ToggleTodo {
            block_id,
            prev_checked,
            ..
        } = &step.undo
        else {
            return None;
        };
        let item = self.active_block(block_id)?;
        if item.block_type != "todo" || item.checked == *prev_checked {
            return None;
        }
        Some((CheckUndo::List(step.seq), label(item.checked)))
    }

    /// More's `Undo check`. `expected` is what the menu offered when it was drawn.
    pub(crate) fn undo_check(&mut self, expected: CheckUndo, tx: &mut Tx) {
        self.overflow_open = false;
        if self
            .check_undo()
            .is_none_or(|(current, _)| current != expected)
        {
            return;
        }
        let CheckUndo::List(seq) = expected else {
            // No focus change: a tap in the menu must not bring up the keyboard.
            self.doc_edit.undo();
            self.on_doc_changed(tx);
            return;
        };
        let Some(at) = self.undo_stack.iter().position(|s| s.seq == seq) else {
            return;
        };
        let Undo::ToggleTodo { block_id, .. } = &self.undo_stack[at].undo else {
            return;
        };
        let id = block_id.clone();
        // A named action must never skip a stale entry and undo a different change.
        let step = self.undo_stack.remove(at);
        match self.run_undo(&step.undo) {
            Ok(Undone::Done { inverse, .. }) => {
                self.redo_stack.push(inverse);
                self.reveal_block(&id, tx);
            }
            Ok(Undone::Stale | Undone::Conflict) => {
                self.reload_active_note_preserve_edits();
                self.show_toast("Changed on another device");
            }
            Err(err) => {
                self.undo_stack.insert(at, step);
                self.show_toast(format!("Couldn't undo: {err}"));
            }
        }
    }

    /// `⌘Z`: takes back the latest step that still can be. Returns `false` with none left.
    pub fn undo_last(&mut self, tx: &mut Tx) -> bool {
        self.undo_newer_than(0, tx)
    }

    /// [`Self::undo_last`], for steps after `seq` only. Only the open note's count, and moving
    /// notes to Trash, which is seen from anywhere; other notes keep theirs until they are open.
    pub(crate) fn undo_newer_than(&mut self, seq: u64, tx: &mut Tx) -> bool {
        self.commit_typing_run();
        loop {
            let open = self.active_note.as_ref().map(|n| n.id.as_str());
            let newest = self.undo_stack.iter().rposition(|s| {
                matches!(s.undo, Undo::Trash { .. }) || Some(s.undo.note_id()) == open
            });
            let Some(at) = newest.filter(|&at| self.undo_stack[at].seq > seq) else {
                return false;
            };
            let step = self.undo_stack.remove(at);
            if self
                .toast
                .as_ref()
                .is_some_and(|t| t.undo.as_ref() == Some(&step.undo))
            {
                self.toast = None;
            }
            match self.run_undo(&step.undo) {
                Ok(Undone::Done { inverse, caret }) => {
                    self.redo_stack.push(inverse);
                    if let Some((target, at)) = caret {
                        self.focus_text_at(&target, at, tx);
                    }
                    return true;
                }
                Ok(Undone::Stale) => {}
                Ok(Undone::Conflict) => {
                    self.show_toast("Changed on another device");
                    return true;
                }
                Err(err) => {
                    self.undo_stack.insert(at, step);
                    self.show_toast(format!("Couldn't undo: {err}"));
                    return true;
                }
            }
        }
    }

    /// `⌘⇧Z`: does the open note's last undone step over. Returns `false` with none left.
    pub fn redo_last(&mut self, tx: &mut Tx) -> bool {
        self.pressed_checkbox = None;
        self.commit_typing_run();
        loop {
            let open = self.active_note.as_ref().map(|n| n.id.as_str());
            let Some(at) = self
                .redo_stack
                .iter()
                .rposition(|u| Some(u.note_id()) == open)
            else {
                return false;
            };
            let step = self.redo_stack.remove(at);
            match self.run_undo(&step) {
                Ok(Undone::Done { inverse, caret }) => {
                    // The open note just left the screen, so this says where it went.
                    if matches!(inverse, Undo::Trash { .. }) {
                        self.toast = Some(Toast {
                            message: "Moved to Trash".to_string(),
                            undo: Some(inverse.clone()),
                            expires_at: None,
                        });
                    }
                    self.push_step(inverse);
                    if let Some((target, at)) = caret {
                        self.focus_text_at(&target, at, tx);
                    }
                    return true;
                }
                Ok(Undone::Stale) => {}
                Ok(Undone::Conflict) => {
                    self.show_toast("Changed on another device");
                    return true;
                }
                Err(err) => {
                    self.redo_stack.insert(at, step);
                    self.show_toast(format!("Couldn't redo: {err}"));
                    return true;
                }
            }
        }
    }

    fn run_undo(&mut self, undo: &Undo) -> Result<Undone, String> {
        self.pressed_checkbox = None;
        if let Undo::TextChange {
            note_id,
            target,
            before,
            after,
            before_caret,
            after_caret,
        } = undo
        {
            return match self.replace_text(note_id, target, after, before)? {
                ReplaceOutcome::Applied => Ok(Undone::Done {
                    inverse: Undo::TextChange {
                        note_id: note_id.clone(),
                        target: target.clone(),
                        before: after.clone(),
                        after: before.clone(),
                        before_caret: *after_caret,
                        after_caret: *before_caret,
                    },
                    caret: Some((target.clone(), *before_caret)),
                }),
                ReplaceOutcome::Stale => Ok(Undone::Stale),
                ReplaceOutcome::PendingConflict => Ok(Undone::Conflict),
            };
        }
        self.flush_pending_edits();
        let id = undo.note_id();
        let note = match self.core.get_note(id) {
            Ok(note) => note,
            Err(_) if self.note_is_gone(id) => return Ok(Undone::Stale),
            Err(err) => return Err(err),
        };
        // Trash is read-only: only leaving it can be taken back there.
        if note.trashed != matches!(undo, Undo::Trash { .. }) {
            return Ok(Undone::Stale);
        }
        let now = |id: &str| note.blocks.iter().find(|b| b.id == id);
        let note_id = id.to_string();
        let mut caret: Option<(String, usize)> = None;
        let inverse = match undo {
            Undo::TextChange { .. } => return Ok(Undone::Stale),
            Undo::Trash { was_pinned, .. } => {
                self.restore_note(id, Some(*was_pinned))?;
                return Ok(Undone::Done {
                    inverse: Undo::Restore { note_id },
                    caret: None,
                });
            }
            Undo::Restore { .. } => {
                self.move_to_trash(id)?;
                return Ok(Undone::Done {
                    inverse: Undo::Trash {
                        note_id,
                        was_pinned: note.pinned,
                    },
                    caret: None,
                });
            }
            Undo::ClearCompleted { items, .. } => {
                let params: Vec<UpsertBlockParams> =
                    items.iter().map(block_to_upsert_params).collect();
                let restored = self.core.restore_absent_blocks(id, &params)?;
                if restored.is_empty() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::AddQuickTodos {
                    note_id,
                    items: restored,
                }
            }
            Undo::DeleteBlock { item, .. } => {
                let Some(restored) = self
                    .core
                    .restore_block_if_absent(&block_to_upsert_params(item))?
                else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                Undo::AddQuickTodos {
                    note_id,
                    items: vec![restored],
                }
            }
            Undo::InsertBlock {
                block_id,
                return_to,
                return_caret,
                ..
            } => {
                let Some(item) = self.core.delete_block_if_empty_paragraph(id, block_id)? else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                self.notify_local_change();
                self.show_note(id);
                let caret = self.active_block(return_to).map(|b| {
                    (
                        TextTarget::Block(return_to.clone()),
                        (*return_caret).min(b.content.len()),
                    )
                });
                return Ok(Undone::Done {
                    inverse: Undo::RestoreInsertedBlock {
                        note_id,
                        item,
                        return_to: return_to.clone(),
                        return_caret: *return_caret,
                    },
                    caret,
                });
            }
            Undo::RestoreInsertedBlock {
                item,
                return_to,
                return_caret,
                ..
            } => {
                let params = UpsertBlockParams {
                    note_id: item.note_id.clone(),
                    id: Some(item.id.clone()),
                    position: Some(item.position.clone()),
                    block_type: item.block_type.clone(),
                    content: item.content.clone(),
                    checked: Some(item.checked),
                    indent: Some(item.indent),
                    props_json: Some(item.props_json.clone()),
                };
                if self.core.restore_block_if_absent(&params)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                self.notify_local_change();
                self.show_note(id);
                return Ok(Undone::Done {
                    inverse: Undo::InsertBlock {
                        note_id,
                        block_id: item.id.clone(),
                        return_to: return_to.clone(),
                        return_caret: *return_caret,
                    },
                    caret: Some((TextTarget::Block(item.id.clone()), 0)),
                });
            }
            Undo::AddQuickTodos { items, .. } => {
                let deleted = self.core.delete_matching_blocks(id, items)?;
                if deleted.is_empty() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::ClearCompleted {
                    note_id,
                    items: deleted,
                }
            }
            Undo::ConvertKind {
                prev_kind,
                prev_types,
                ..
            } => {
                if note.kind == *prev_kind {
                    return Ok(Undone::Stale);
                }
                let Some((_, types)) = self.core.convert_note_kind_atomic(
                    id,
                    prev_kind,
                    &note.kind,
                    Some(prev_types),
                )?
                else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                Undo::ConvertKind {
                    note_id,
                    prev_kind: note.kind.clone(),
                    prev_types: types,
                }
            }
            Undo::UncheckAll {
                checked_ids,
                prev_checked,
                ..
            } => {
                let mut guards = Vec::new();
                let mut upserts = Vec::new();
                let mut ids = Vec::new();
                for bid in checked_ids {
                    if let Some(block) = now(bid).filter(|b| b.checked != *prev_checked) {
                        guards.push(BlockGuard::MatchesExact {
                            id: block.id.clone(),
                            block_type: block.block_type.clone(),
                            content: block.content.clone(),
                            checked: !prev_checked,
                            indent: block.indent,
                            position: block.position.clone(),
                        });
                        upserts.push(block_to_upsert_params(&BlockItem {
                            checked: *prev_checked,
                            ..block.clone()
                        }));
                        ids.push(bid.clone());
                    }
                }
                if ids.is_empty() {
                    return Ok(Undone::Stale);
                }
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards,
                    upserts,
                    deletes: Vec::new(),
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::UncheckAll {
                    note_id,
                    checked_ids: ids,
                    prev_checked: !prev_checked,
                }
            }
            Undo::ToggleTodo {
                block_id,
                prev_checked,
                ..
            } => {
                let Some(block) = now(block_id).filter(|b| b.checked != *prev_checked) else {
                    return Ok(Undone::Stale);
                };
                let updated = BlockItem {
                    checked: *prev_checked,
                    ..block.clone()
                };
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards: vec![BlockGuard::MatchesExact {
                        id: block.id.clone(),
                        block_type: block.block_type.clone(),
                        content: block.content.clone(),
                        checked: !prev_checked,
                        indent: block.indent,
                        position: block.position.clone(),
                    }],
                    upserts: vec![block_to_upsert_params(&updated)],
                    deletes: Vec::new(),
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::ToggleTodo {
                    note_id,
                    block_id: block_id.clone(),
                    prev_checked: !prev_checked,
                }
            }
            Undo::IndentBlock {
                block_id,
                prev_indent,
                after_indent,
                ..
            } => {
                let Some(block) = now(block_id).filter(|b| b.indent == *after_indent) else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                let updated = BlockItem {
                    indent: *prev_indent,
                    ..block.clone()
                };
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards: vec![BlockGuard::MatchesExact {
                        id: block.id.clone(),
                        block_type: block.block_type.clone(),
                        content: block.content.clone(),
                        checked: block.checked,
                        indent: *after_indent,
                        position: block.position.clone(),
                    }],
                    upserts: vec![block_to_upsert_params(&updated)],
                    deletes: Vec::new(),
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::IndentBlock {
                    note_id,
                    block_id: block_id.clone(),
                    prev_indent: *after_indent,
                    after_indent: *prev_indent,
                }
            }
            Undo::ReorderBlock {
                block_id,
                prev_position,
                after_position,
                ..
            } => {
                let Some(block) = now(block_id).filter(|b| b.position == *after_position) else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                let updated = BlockItem {
                    position: prev_position.clone(),
                    ..block.clone()
                };
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards: vec![BlockGuard::MatchesExact {
                        id: block.id.clone(),
                        block_type: block.block_type.clone(),
                        content: block.content.clone(),
                        checked: block.checked,
                        indent: block.indent,
                        position: after_position.clone(),
                    }],
                    upserts: vec![block_to_upsert_params(&updated)],
                    deletes: Vec::new(),
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                Undo::ReorderBlock {
                    note_id,
                    block_id: block_id.clone(),
                    prev_position: after_position.clone(),
                    after_position: prev_position.clone(),
                }
            }
            Undo::SplitBlock {
                before,
                above,
                below,
                ..
            } => {
                let at = note.blocks.iter().position(|b| b.id == above.id);
                let Some((first, second)) =
                    at.and_then(|i| Some((&note.blocks[i], note.blocks.get(i + 1)?)))
                else {
                    return Ok(Undone::Stale);
                };
                if second.id != below.id
                    || !same_text(first, above)
                    || !same_text(second, below)
                    || first.checked != above.checked
                    || second.checked != below.checked
                    || first.indent != above.indent
                    || second.indent != below.indent
                {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                let joined = BlockItem {
                    position: first.position.clone(),
                    ..before.clone()
                };
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards: vec![
                        BlockGuard::MatchesExact {
                            id: above.id.clone(),
                            block_type: above.block_type.clone(),
                            content: above.content.clone(),
                            checked: above.checked,
                            indent: above.indent,
                            position: first.position.clone(),
                        },
                        BlockGuard::MatchesExact {
                            id: below.id.clone(),
                            block_type: below.block_type.clone(),
                            content: below.content.clone(),
                            checked: below.checked,
                            indent: below.indent,
                            position: second.position.clone(),
                        },
                    ],
                    upserts: vec![block_to_upsert_params(&joined)],
                    deletes: vec![second.id.clone()],
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                caret = Some((joined.id.clone(), first.content.len()));
                Undo::JoinBlocks {
                    note_id,
                    joined,
                    above: first.clone(),
                    below: second.clone(),
                }
            }
            Undo::JoinBlocks {
                joined,
                above,
                below,
                ..
            } => {
                let Some(block) = now(&joined.id).filter(|b| {
                    same_text(b, joined)
                        && b.checked == joined.checked
                        && b.indent == joined.indent
                        && b.position == joined.position
                }) else {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                };
                let above = BlockItem {
                    position: block.position.clone(),
                    ..above.clone()
                };
                let plan = AtomicBlockPlan {
                    note_id: note_id.clone(),
                    guards: vec![
                        BlockGuard::MatchesExact {
                            id: block.id.clone(),
                            block_type: block.block_type.clone(),
                            content: block.content.clone(),
                            checked: block.checked,
                            indent: block.indent,
                            position: joined.position.clone(),
                        },
                        BlockGuard::Absent(below.id.clone()),
                    ],
                    upserts: vec![
                        block_to_upsert_params(below),
                        block_to_upsert_params(&above),
                    ],
                    deletes: Vec::new(),
                    baseline_merge: None,
                };
                if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                    self.reload_active_note_preserve_edits();
                    return Ok(Undone::Stale);
                }
                caret = Some((below.id.clone(), 0));
                Undo::SplitBlock {
                    note_id,
                    before: block.clone(),
                    above,
                    below: below.clone(),
                }
            }
            Undo::EditBlocks { before, after, .. } => {
                caret = before.last().map(|b| {
                    let at = if before.len() > 1 { 0 } else { usize::MAX };
                    (b.id.clone(), at)
                });
                match (before.as_slice(), after.as_slice()) {
                    // Only the type changed: what was typed since stays, but remote format/check changes win.
                    ([old], [new]) if old.id == new.id => {
                        let Some(current) = now(&new.id).filter(|b| {
                            b.block_type == new.block_type
                                && b.checked == new.checked
                                && b.indent == new.indent
                        }) else {
                            self.reload_active_note_preserve_edits();
                            return Ok(Undone::Stale);
                        };
                        let content = if current.content == new.content {
                            old.content.clone()
                        } else {
                            current.content.clone()
                        };
                        let restored = BlockItem {
                            content,
                            position: current.position.clone(),
                            ..old.clone()
                        };
                        let plan = AtomicBlockPlan {
                            note_id: note_id.clone(),
                            guards: vec![
                                BlockGuard::MatchesFormat {
                                    id: new.id.clone(),
                                    block_type: new.block_type.clone(),
                                    checked: new.checked,
                                    indent: new.indent,
                                },
                                BlockGuard::MatchesText {
                                    id: current.id.clone(),
                                    block_type: current.block_type.clone(),
                                    content: current.content.clone(),
                                },
                            ],
                            upserts: vec![block_to_upsert_params(&restored)],
                            deletes: Vec::new(),
                            baseline_merge: None,
                        };
                        if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                            self.reload_active_note_preserve_edits();
                            return Ok(Undone::Stale);
                        }
                        Undo::EditBlocks {
                            note_id,
                            before: vec![current.clone()],
                            after: vec![restored],
                        }
                    }
                    _ => {
                        let mut current = Vec::new();
                        let mut guards = Vec::new();
                        for block in after {
                            let Some(b) = now(&block.id).filter(|b| {
                                same_text(b, block)
                                    && b.checked == block.checked
                                    && b.indent == block.indent
                                    && b.position == block.position
                            }) else {
                                self.reload_active_note_preserve_edits();
                                return Ok(Undone::Stale);
                            };
                            current.push(b.clone());
                            guards.push(BlockGuard::MatchesExact {
                                id: block.id.clone(),
                                block_type: block.block_type.clone(),
                                content: block.content.clone(),
                                checked: block.checked,
                                indent: block.indent,
                                position: block.position.clone(),
                            });
                        }
                        // Never overwrite a block that came back remotely with newer content.
                        for block in before {
                            if !after.iter().any(|b| b.id == block.id) {
                                guards.push(BlockGuard::Absent(block.id.clone()));
                            }
                        }
                        let upserts: Vec<UpsertBlockParams> =
                            before.iter().map(block_to_upsert_params).collect();
                        let deletes: Vec<String> = after
                            .iter()
                            .filter(|b| !before.iter().any(|p| p.id == b.id))
                            .map(|b| b.id.clone())
                            .collect();
                        let plan = AtomicBlockPlan {
                            note_id: note_id.clone(),
                            guards,
                            upserts,
                            deletes,
                            baseline_merge: None,
                        };
                        if self.core.apply_atomic_block_plan(&plan)?.is_none() {
                            self.reload_active_note_preserve_edits();
                            return Ok(Undone::Stale);
                        }
                        Undo::EditBlocks {
                            note_id,
                            before: current,
                            after: before.clone(),
                        }
                    }
                }
            }
        };
        self.show_note(id);
        self.notify_local_change();
        // Text put back may be shorter than what was there.
        let caret = caret.map(|(id, at)| {
            let len = self.active_block(&id).map_or(0, |b| b.content.len());
            (TextTarget::Block(id), at.min(len))
        });
        Ok(Undone::Done { inverse, caret })
    }

    /// Gives a field of the open note the text `to` and saves it atomically, verifying against
    /// the live core under its lock so no concurrent sync pull can interleave between validation
    /// and persistence. Returns `Ok(false)` when stale (modified, deleted, or trashed elsewhere).
    fn replace_text(
        &mut self,
        note_id: &str,
        target: &TextTarget,
        from: &str,
        to: &str,
    ) -> Result<ReplaceOutcome, String> {
        if self.active_note.as_ref().is_none_or(|n| n.id != note_id) {
            return Ok(ReplaceOutcome::Stale);
        }
        if !self.active_is_editable() {
            if !self.is_detached(note_id) {
                self.retain_conflict(note_id);
                self.pending_titles.remove(note_id);
                self.pending_blocks.retain(|_, p| p.block.note_id != note_id);
            }
            return Ok(ReplaceOutcome::Stale);
        }
        if self.text_edit_mut(target).is_none_or(|e| e.text != from) {
            if let TextTarget::Block(id) = target
                && !self.block_edits.contains_key(id)
            {
                self.retain_conflict(note_id);
                self.pending_blocks.remove(id);
            }
            return Ok(ReplaceOutcome::Stale);
        }
        match target {
            TextTarget::Title => {
                let pending = self
                    .pending_titles
                    .get(note_id)
                    .map(|p| (p.base_hlc.clone(), p.base_title.clone()));
                let had_pending = pending.is_some();
                let expected = match pending.as_ref() {
                    Some((hlc, base_text)) => ExpectedText::PendingBaseline {
                        was_list: self.active_is_list(),
                        base_hlc: hlc,
                        base_text,
                        base_block_type: "",
                    },
                    None => ExpectedText::FlushedText { text: from, was_list: self.active_is_list() },
                };
                match self.core.cas_update_title(note_id, to, expected) {
                    Ok(CasOutcome::Applied(summary)) => {
                        self.pending_titles.remove(note_id);
                        self.title_edit = TextEdit::new(to);
                        if let Some(active) = self.active_note.as_mut()
                            && active.id == note_id
                        {
                            active.apply_summary(summary);
                        }
                        if !self.has_unsaved_edits() {
                            self.save_error = None;
                        }
                        self.reload_active_note_preserve_edits();
                        self.notify_local_change();
                        Ok(ReplaceOutcome::Applied)
                    }
                    Ok(CasOutcome::Stale) => {
                        if had_pending {
                            self.retain_conflict(note_id);
                        }
                        self.pending_titles.remove(note_id);
                        self.reload_active_note_preserve_edits();
                        Ok(if had_pending {
                            ReplaceOutcome::PendingConflict
                        } else {
                            ReplaceOutcome::Stale
                        })
                    }
                    Err(_) if self.note_is_gone(note_id) => {
                        self.detach(note_id);
                        Ok(ReplaceOutcome::Stale)
                    }
                    Err(err) => Err(err),
                }
            }
            TextTarget::Block(id) => {
                let pending = self.pending_blocks.get(id).map(|p| {
                    (
                        p.base_hlc.clone(),
                        p.block.content.clone(),
                        p.block.block_type.clone(),
                    )
                });
                let had_pending = pending.is_some();
                let expected = match pending.as_ref() {
                    Some((hlc, base_text, base_bt)) => ExpectedText::PendingBaseline {
                        was_list: self.active_is_list(),
                        base_hlc: hlc,
                        base_text,
                        base_block_type: base_bt,
                    },
                    None => ExpectedText::FlushedText { text: from, was_list: self.active_is_list() },
                };
                match self.core.cas_upsert_block(note_id, id, to, expected) {
                    Ok(CasOutcome::Applied(saved)) => {
                        self.pending_blocks.remove(id);
                        self.block_edits.insert(id.clone(), TextEdit::new(to));
                        self.update_slash_menu(&saved, to);
                        if !self.has_unsaved_edits() {
                            self.save_error = None;
                        }
                        self.reload_active_note_preserve_edits();
                        self.notify_local_change();
                        Ok(ReplaceOutcome::Applied)
                    }
                    Ok(CasOutcome::Stale) => {
                        if had_pending {
                            self.retain_conflict(note_id);
                        }
                        self.pending_blocks.remove(id);
                        self.reload_active_note_preserve_edits();
                        Ok(if had_pending {
                            ReplaceOutcome::PendingConflict
                        } else {
                            ReplaceOutcome::Stale
                        })
                    }
                    Err(_) if self.note_is_gone(note_id) => {
                        self.detach(note_id);
                        Ok(ReplaceOutcome::Stale)
                    }
                    Err(err) => Err(err),
                }
            }
        }
    }

    /// Reloads `note_id` if it's open, or opens it.
    fn show_note(&mut self, note_id: &str) {
        if self.active_note.as_ref().is_some_and(|n| n.id == note_id) {
            self.reload_active_note_preserve_edits();
            return;
        }
        self.refresh_lists();
        if !self.notes.iter().any(|n| n.id == note_id) {
            self.filter_mode = FilterMode::All;
            self.selected_tag = None;
            self.refresh_lists();
        }
        self.select_note(note_id);
    }

    pub fn restore_active(&mut self) {
        let Some(id) = self
            .active_note
            .as_ref()
            .filter(|n| n.trashed && !self.detached_deleted_note)
            .map(|n| n.id.clone())
        else {
            return;
        };
        let restored = self.restore_note(&id, None);
        if self.landed(restored).is_some() {
            self.show_toast("Note restored");
        }
    }

    /// Second step of `Delete permanently` in the Trash banner.
    pub fn purge_active(&mut self) {
        let Some(id) = self
            .active_note
            .as_ref()
            .filter(|n| n.trashed && self.confirm_purge_active)
            .map(|n| n.id.clone())
        else {
            return;
        };
        let index = self.notes.iter().position(|n| n.id == id).unwrap_or(0);
        self.confirm_purge_active = false;
        let purged = self.core.purge_trash(Some(&id));
        if !matches!(&purged, Ok(result) if result.purged > 0) {
            if purged.is_ok() || self.core.get_note(&id).is_ok_and(|n| !n.trashed)
                || self.note_is_gone(&id)
            {
                self.refresh_lists();
                self.reconcile_active();
                self.show_toast("Trash changed. This note is no longer in Trash.");
            } else {
                self.landed(purged);
            }
            return;
        }
        self.forget_steps(&id);
        self.refresh_lists();
        self.notify_local_change();
        self.mobile_pane = MobilePane::List;
        self.select_neighbor_of(index);
        self.show_toast("Note deleted");
    }

    /// First step of `Empty Trash`: asks inline.
    pub fn request_empty_trash(&mut self) {
        self.confirm_empty_trash = self.trash_count > 0;
    }

    /// Second step of `Empty Trash`; does nothing unless it was asked for first.
    pub fn confirm_purge_all_trash(&mut self) {
        if !std::mem::take(&mut self.confirm_empty_trash) {
            return;
        }
        let expected = self.trash_ids.clone();
        self.flush_pending_edits();
        let purged = self.core.empty_confirmed_trash(&expected);
        if let Some(result) = self.landed(purged) {
            if result.is_none() {
                self.refresh_lists();
                self.reconcile_active();
                self.show_toast("Trash changed. Review it before emptying.");
                return;
            }
            self.quick_add_drafts.retain(|id, _| !expected.contains(id));
            self.recent_docs.retain(|(n, _)| !expected.contains(&n.id));
            self.refresh_lists();
            self.notify_local_change();
            if self.active_note.as_ref().is_some_and(|n| n.trashed) {
                self.close_note();
                self.mobile_pane = MobilePane::List;
            }
            self.show_toast("Trash emptied");
        }
    }

    pub fn export_active_markdown(&mut self, tx: &mut Tx) {
        self.flush_pending_edits();
        self.overflow_open = false;
        let Some(note) = &self.active_note else {
            return;
        };
        // Copying is the way out when saving fails, so it must have what only the screen has.
        let markdown = if note.kind == "note" {
            crate::doc::note_markdown(
                &crate::doc::doc_edit_title(&self.doc_edit),
                &crate::doc::blocks_for_save(&self.doc_edit, &note.blocks, &note.title),
            )
        } else if self.detached_deleted_note || self.has_unsaved_edits() {
            render_note_markdown(note)
        } else {
            self.core
                .export_markdown(&note.id)
                .unwrap_or_else(|_| render_note_markdown(note))
        };
        tx.copy(markdown);
        self.show_toast("Markdown copied to clipboard");
    }

    // ------------------------------------------------------------------------
    // Block Editor Operations
    // ------------------------------------------------------------------------

    pub fn copy_code_block(&mut self, block_id: &str, tx: &mut Tx) {
        if let Some(code) = self.active_block(block_id).map(|b| self.block_text(b)) {
            tx.copy(code);
            self.copied_code_block = Some((block_id.to_string(), None));
        }
    }

    pub fn on_block_changed(&mut self, block_id: &str, tx: &mut Tx) {
        if !self.active_is_editable() {
            return;
        }
        self.focused_block_id = Some(block_id.to_string());
        let Some(existing) = self.active_block(block_id).cloned() else {
            return;
        };
        let Some(raw_text) = self.block_edits.get(block_id).map(|e| e.text.clone()) else {
            return;
        };

        // Pasted lines become blocks of their own. A soft line break is typed, so it stays.
        let pasted = matches!(
            tx.input_cause(),
            None | Some(InputCause::Paste | InputCause::Drop | InputCause::ImeCommit)
        );
        if pasted && existing.block_type != "code" && raw_text.contains('\n') {
            match self.split_pasted_lines(&existing, &raw_text, tx) {
                WriteOutcome::Saved { .. } | WriteOutcome::Stale => return,
                WriteOutcome::Failed => {}
            }
        }

        // 1. Check slash command trigger ("/" or "/<query>")
        self.update_slash_menu(&existing, &raw_text);

        // 2. Live Markdown prefix shortcuts (immediate commit — structural change).
        // Skip if the block already held a literal prefix (e.g. a preserved unmatched opening fence).
        let base_empty = self
            .pending_blocks
            .get(block_id)
            .map_or(existing.content.is_empty(), |p| p.block.content.is_empty());
        let can_trigger_md =
            existing.block_type == "paragraph" || (existing.block_type == "h1" && base_empty);
        if can_trigger_md
            && detect_markdown_shortcut(&existing.content).is_none()
            && let Some((new_type, rest, checked)) = detect_markdown_shortcut(&raw_text)
        {
            self.slash_menu = None;
            let outcome = if new_type == "divider" {
                self.turn_into_divider(&existing, &existing.content, tx)
            } else {
                let res = self.change_type(&existing, new_type, rest, checked, &existing.content);
                if matches!(res, WriteOutcome::Saved { .. }) {
                    self.focus_block_at(block_id, rest.len(), tx);
                }
                res
            };
            if matches!(outcome, WriteOutcome::Saved { .. } | WriteOutcome::Stale) {
                return;
            }
            // Transient core I/O failure: keep what was typed as text, still unsaved.
        }

        // 3. Optimistic in-memory update + debounced SQLite persistence (~140ms)
        self.record_typing(
            &existing.note_id,
            TextTarget::Block(existing.id.clone()),
            &existing.content,
            &raw_text,
        );
        self.queue_block(existing, raw_text);
        tx.wake_after(Duration::from_millis(EDIT_DEBOUNCE_MS));
    }

    /// Opens, filters or closes the slash menu for what `block` now says.
    fn update_slash_menu(&mut self, block: &BlockItem, text: &str) {
        if !text.starts_with('/') {
            self.slash_dismissed = None;
        }
        if text.starts_with('/')
            && !text.contains(char::is_whitespace)
            && block.block_type != "code"
            && self.slash_dismissed.as_deref() != Some(block.id.as_str())
            && !self.active_is_list()
        {
            let query = text[1..].to_string();
            self.slash_menu = Some(SlashMenuState {
                block_id: block.id.clone(),
                query,
                selected: 0,
                from_button: false,
            });
        } else if self
            .slash_menu
            .as_ref()
            .is_some_and(|m| m.block_id == block.id)
        {
            self.slash_menu = None;
        }
    }

    /// Shows a block's new text at once and saves it after the debounce. Preserves the original
    /// pre-typing block snapshot and HLC across all subsequent keystrokes until flushed.
    fn queue_block(&mut self, block: BlockItem, content: String) {
        let (orig_block, base_hlc) = self
            .pending_blocks
            .get(&block.id)
            .map(|p| (p.block.clone(), p.base_hlc.clone()))
            .unwrap_or_else(|| {
                let hlc = block.hlc.clone();
                (block.clone(), hlc)
            });
        if let Some(active) = self.active_note.as_mut()
            && let Some(blk) = active.blocks.iter_mut().find(|b| b.id == block.id)
        {
            blk.content = content.clone();
            if active.kind == "note" {
                let derived = derived_note_title(active, &self.block_edits);
                active.title = derived.clone();
                if let Some(row) = self.notes.iter_mut().find(|n| n.id == active.id) {
                    row.title = derived;
                }
            }
        }
        self.pending_blocks.insert(
            block.id.clone(),
            PendingBlockEdit {
                was_list: self.active_is_list(),
                block: orig_block,
                base_hlc,
                content,
                deadline: Instant::now() + Duration::from_millis(EDIT_DEBOUNCE_MS),
            },
        );
    }

    /// Gives `block` a new type and text, as one step to undo. `block` must be the unmutated
    /// pre-edit block so `expected_baseline_guard` checks the true baseline; `undo_content` is
    /// the visible pre-conversion text to restore on `⌘Z` (keeping live transactional metadata).
    fn change_type(
        &mut self,
        block: &BlockItem,
        new_type: &str,
        text: &str,
        checked: bool,
        undo_content: &str,
    ) -> WriteOutcome {
        let outcome = self.rewrite_block(block, new_type, text, checked, block.indent, true);
        if let WriteOutcome::Saved {
            ref committed,
            ref prev,
        } = outcome
        {
            let before_blk = BlockItem {
                content: undo_content.to_string(),
                ..prev.clone()
            };
            self.push_edit_blocks(vec![before_blk], vec![committed.clone()]);
        }
        outcome
    }

    /// Makes `block` a divider and opens an empty paragraph below it atomically under the
    /// block's expected baseline so stale views (remote sync or MCP) never overwrite newer text
    /// while compatible non-text remote changes (e.g. reorder) merge cleanly.
    fn turn_into_divider(
        &mut self,
        block: &BlockItem,
        undo_content: &str,
        tx: &mut Tx,
    ) -> WriteOutcome {
        let below_params = UpsertBlockParams {
            note_id: block.note_id.clone(),
            id: None,
            position: None,
            block_type: "paragraph".to_string(),
            content: String::new(),
            checked: Some(false),
            indent: Some(0),
            props_json: None,
        };
        let divider_params = block_to_upsert_params(&BlockItem {
            block_type: "divider".to_string(),
            content: String::new(),
            checked: false,
            indent: 0,
            props_json: String::new(),
            ..block.clone()
        });
        let plan = AtomicBlockPlan {
            note_id: block.note_id.clone(),
            guards: vec![self.expected_baseline_guard(block)],
            upserts: vec![below_params, divider_params],
            deletes: Vec::new(),
            baseline_merge: Some(BaselineMerge {
                target_id: block.id.clone(),
                preserve_position: true,
                preserve_checked: false,
                preserve_indent: false,
                indent_delta: None,
                insert_after_target: true,
                ..BaselineMerge::default()
            }),
        };
        let saved = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(saved) else {
            return WriteOutcome::Failed;
        };
        let Some(res) = applied else {
            self.retain_conflict(&block.note_id);
            self.pending_blocks.remove(&block.id);
            self.reload_active_note_preserve_edits();
            self.show_toast("Changed on another device");
            return WriteOutcome::Stale;
        };
        let (Some(below), Some(divider)) = (res.upserted.first(), res.upserted.get(1)) else {
            return WriteOutcome::Failed;
        };
        let new_id = below.id.clone();
        self.pending_blocks.remove(&block.id);
        self.block_edits
            .insert(block.id.clone(), TextEdit::new(""));
        self.redo_stack.clear();
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        let prev = res.prev_target.unwrap_or_else(|| block.clone());
        let before_blk = BlockItem {
            content: undo_content.to_string(),
            ..prev.clone()
        };
        self.push_edit_blocks(vec![before_blk], vec![divider.clone(), below.clone()]);
        self.focus_block_at(&new_id, 0, tx);
        WriteOutcome::Saved {
            committed: divider.clone(),
            prev,
        }
    }

    /// Records that `before` became the exact committed blocks `after` (never reading `after`
    /// back from a refreshed view that might include a concurrent MCP write!).
    fn push_edit_blocks(&mut self, before: Vec<BlockItem>, after: Vec<BlockItem>) {
        if let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) {
            self.push_undo(Undo::EditBlocks {
                note_id,
                before,
                after,
            });
        }
    }

    /// Splits text pasted into `block` into a block per line, reading Markdown prefixes. The
    /// first line joins what is before the caret, and what was after it follows the last line.
    /// Returns `false`, with nothing changed, when there are no lines or they can't be saved.
    fn split_pasted_lines(&mut self, block: &BlockItem, text: &str, tx: &mut Tx) -> WriteOutcome {
        let caret = self
            .block_edits
            .get(&block.id)
            .map_or(text.len(), |e| e.range().1);
        let (start, end) = inserted_range(&block.content, text, caret);
        let (head, pasted, tail) = (&text[..start], &text[start..end], &text[end..]);
        if !pasted.contains('\n') || pasted.trim().is_empty() {
            return WriteOutcome::Failed;
        }

        let is_list = self.active_is_list();
        // Plain lines carry on the run they are pasted into.
        let run = match block.block_type.as_str() {
            _ if is_list => "todo",
            kind @ ("todo" | "bullet" | "numbered" | "quote") => kind,
            _ => "paragraph",
        };
        let mut lines = Vec::new();
        // Tracks per-line whether indent should inherit live `tgt.indent` (plain continuation
        // lines & trailing `tail` block) vs keep explicit parsed Markdown indentation.
        let mut inherit_indents = Vec::new();
        // Tracks per-line whether Markdown explicitly parsed a `[ ]`/`[x]` checkbox prefix.
        let mut explicit_todos = Vec::new();
        let mut rest = pasted;
        if !head.trim().is_empty() {
            let (first, others) = pasted.split_once('\n').unwrap_or((pasted, ""));
            lines.push(NewBlockInput {
                block_type: block.block_type.clone(),
                content: format!("{head}{}", first.trim_end()),
                checked: block.checked,
                indent: block.indent,
                props_json: block.props_json.clone(),
            });
            inherit_indents.push(true);
            explicit_todos.push(false);
            rest = others;
        }
        let parsed = parse_markdown_blocks(rest);
        // Trailing newline (including whitespace-only final line like "Eggs\nBread\n  ") starts a
        // new line boundary before `tail` instead of gluing `tail` onto the last pasted item.
        let ends_with_blank_line = pasted
            .rsplit_once('\n')
            .is_some_and(|(_, after)| after.trim().is_empty());
        // The last line runs on into what was after the caret, so a space there counts.
        let runs_on =
            (!tail.is_empty() && !ends_with_blank_line).then(|| parsed.len().wrapping_sub(1));
        for (i, mut line) in parsed.into_iter().enumerate() {
            if line.block_type != "code" && Some(i) != runs_on {
                line.content.truncate(line.content.trim_end().len());
            }
            let mut inherit_indent = false;
            let mut explicit_todo = line.block_type == "todo";
            if line.block_type == "paragraph" {
                if let Some((kind @ "todo", rest, checked)) = detect_markdown_shortcut(&line.content)
                {
                    line = NewBlockInput {
                        block_type: kind.to_string(),
                        content: rest.to_string(),
                        checked,
                        ..line
                    };
                    explicit_todo = true;
                } else if lines.is_empty() {
                    // Pasted over an empty line: it keeps its type (and check state unless an
                    // existing checked item's text is moving onto the trailing line).
                    line.block_type = block.block_type.clone();
                    line.checked = block.checked && tail.is_empty();
                } else {
                    line.block_type = run.to_string();
                }
                if is_item(&line.block_type) {
                    line.indent = block.indent;
                    inherit_indent = true;
                }
            }
            if is_list && matches!(line.block_type.as_str(), "bullet" | "numbered") {
                line.block_type = "todo".to_string();
            }
            lines.push(line);
            inherit_indents.push(inherit_indent);
            explicit_todos.push(explicit_todo);
        }
        let Some(last) = lines.last_mut() else {
            return WriteOutcome::Failed;
        };
        let tail_indent = if is_item(run) { block.indent } else { 0 };
        let tail_checked = head.is_empty()
            && !tail.is_empty()
            && block.block_type == "todo"
            && run == "todo"
            && block.checked;
        if matches!(last.block_type.as_str(), "divider" | "code")
            || (ends_with_blank_line && !tail.is_empty())
        {
            if last.block_type == "divider" || !tail.is_empty() {
                lines.push(NewBlockInput {
                    block_type: run.to_string(),
                    content: tail.to_string(),
                    checked: tail_checked,
                    indent: tail_indent,
                    props_json: String::new(),
                });
                inherit_indents.push(is_item(run));
                explicit_todos.push(false);
            }
        } else {
            last.content.push_str(tail);
            if head.is_empty()
                && !tail.is_empty()
                && block.block_type == "todo"
                && last.block_type == "todo"
                && !explicit_todos.last().copied().unwrap_or(false)
                && block.checked
            {
                last.checked = true;
            }
        }

        // Insert new blocks and rewrite the target block in ONE SQLite `BEGIN IMMEDIATE` plan
        // guarded by the target's pre-typing baseline so remote non-text changes (check-off,
        // indent, reorder) merge cleanly while true remote text/MCP edits are never overwritten.
        let mut upserts = Vec::with_capacity(lines.len());
        for (line, &inh_indent) in lines[1..].iter().zip(inherit_indents[1..].iter()) {
            upserts.push(UpsertBlockParams {
                note_id: block.note_id.clone(),
                id: None,
                position: None,
                block_type: line.block_type.clone(),
                content: line.content.clone(),
                checked: Some(line.checked),
                indent: if inh_indent { None } else { Some(line.indent) },
                props_json: (!line.props_json.is_empty()).then(|| line.props_json.clone()),
            });
        }
        let first = &lines[0];
        let tail_carries_todo = head.is_empty() && !tail.is_empty() && lines.len() > 1;
        let inherit_checked_at = (tail_carries_todo
            && block.block_type == "todo"
            && lines.last().is_some_and(|l| l.block_type == "todo")
            && !explicit_todos.last().copied().unwrap_or(false))
        .then(|| lines.len() - 2);
        let preserve_checked = !explicit_todos[0]
            && first.block_type == "todo"
            && first.checked == block.checked
            && !tail_carries_todo;
        let preserve_indent = inherit_indents[0] && first.indent == block.indent;
        upserts.push(block_to_upsert_params(&BlockItem {
            block_type: first.block_type.clone(),
            content: first.content.clone(),
            checked: first.checked,
            indent: first.indent,
            // A code block's language.
            props_json: first.props_json.clone(),
            ..block.clone()
        }));
        let plan = AtomicBlockPlan {
            note_id: block.note_id.clone(),
            guards: vec![self.expected_baseline_guard(block)],
            upserts,
            deletes: Vec::new(),
            baseline_merge: Some(BaselineMerge {
                target_id: block.id.clone(),
                preserve_position: true,
                preserve_checked,
                preserve_indent,
                indent_delta: None,
                insert_after_target: true,
                inherit_checked_at,
                inherit_indent_on_insert: true,
            }),
        };
        let saved = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(saved) else {
            return WriteOutcome::Failed;
        };
        let Some(res) = applied else {
            // Paste reaches this atomic operation before normal debounced typing.
            // Retain every pasted line, including the text not yet in the queue.
            self.queue_block(block.clone(), text.to_owned());
            self.retain_conflict(&block.note_id);
            self.pending_blocks.remove(&block.id);
            self.reload_active_note_preserve_edits();
            self.show_toast("Changed on another device");
            return WriteOutcome::Stale;
        };
        let new_count = lines.len().saturating_sub(1);
        let new_blocks: Vec<BlockItem> = res.upserted.iter().take(new_count).cloned().collect();
        let Some(rewritten_first) = res.upserted.get(new_count).cloned() else {
            return WriteOutcome::Failed;
        };
        self.pending_blocks.remove(&block.id);
        self.block_edits
            .insert(block.id.clone(), TextEdit::new(first.content.clone()));
        self.redo_stack.clear();
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        let mut after_blocks = Vec::with_capacity(new_blocks.len() + 1);
        after_blocks.push(rewritten_first.clone());
        after_blocks.extend(new_blocks.iter().cloned());
        let prev = res.prev_target.unwrap_or_else(|| block.clone());
        let before_blk = BlockItem {
            content: block.content.clone(),
            ..prev.clone()
        };
        self.push_edit_blocks(vec![before_blk], after_blocks.clone());
        self.slash_menu = None;
        let caret = lines[lines.len() - 1].content.len().saturating_sub(tail.len());
        if self.active_is_list() {
            let last_open = after_blocks.iter().rev().find(|b| {
                b.block_type != "divider"
                    && !(b.block_type == "todo" && b.checked)
                    && !(b.block_type == "paragraph" && b.content.trim().is_empty())
            });
            match last_open {
                Some(b) if b.id == after_blocks.last().unwrap().id => {
                    self.focus_block_at(&b.id, caret, tx);
                }
                Some(b) => {
                    self.focus_block_at(&b.id, b.content.len(), tx);
                }
                None => {
                    self.focused_block_id = None;
                    self.focus_quick_add(tx);
                }
            }
        } else {
            let focus = new_blocks
                .last()
                .map(|b| b.id.clone())
                .unwrap_or_else(|| block.id.clone());
            self.focus_block_at(&focus, caret, tx);
        }
        WriteOutcome::Saved {
            committed: rewritten_first,
            prev,
        }
    }

    pub fn filtered_slash_commands(&self) -> Vec<SlashCommand> {
        let q = self
            .slash_menu
            .as_ref()
            .map(|m| m.query.to_lowercase())
            .unwrap_or_default();
        SLASH_COMMANDS
            .iter()
            .copied()
            .filter(|cmd| {
                q.is_empty()
                    || cmd.label.to_lowercase().contains(&q)
                    || cmd.block_type.contains(&q)
            })
            .collect()
    }

    /// Closes the slash menu and keeps it closed while the typed `/` stays.
    pub fn dismiss_slash_menu(&mut self) {
        self.slash_dismissed = self.slash_menu.take().map(|m| m.block_id);
    }

    /// Moves the slash menu selection by `delta`, wrapping, and keeps it in view.
    pub fn move_slash_selection(&mut self, delta: isize, tx: &mut Tx) {
        let items = self.filtered_slash_commands();
        if let Some(menu) = self.slash_menu.as_mut()
            && !items.is_empty()
        {
            menu.selected =
                (menu.selected as isize + delta).rem_euclid(items.len() as isize) as usize;
            tx.scroll_into_view(format!("slash-opt-{}", items[menu.selected].block_type));
        }
    }

    pub fn apply_slash_command(&mut self, block_type: &str, tx: &mut Tx) {
        let Some(menu) = self.slash_menu.take() else {
            return;
        };
        if !self.active_is_editable() {
            return;
        }
        let Some(existing) = self.active_block(&menu.block_id).cloned() else {
            return;
        };

        let existing_text = self
            .block_edits
            .get(&existing.id)
            .map(|e| e.text.clone())
            .unwrap_or_else(|| existing.content.clone());
        if !menu.from_button && !existing_text.starts_with('/') {
            return;
        }
        let cleaned = if menu.from_button && !existing_text.starts_with('/') {
            existing_text.clone()
        } else {
            String::new()
        };

        let outcome = if block_type == "divider" {
            self.turn_into_divider(&existing, &cleaned, tx)
        } else {
            let res = self.change_type(&existing, block_type, &cleaned, false, &cleaned);
            if matches!(res, WriteOutcome::Saved { .. }) {
                self.focus_block_at(&existing.id, cleaned.len(), tx);
            }
            res
        };
        if matches!(outcome, WriteOutcome::Saved { .. }) && !menu.from_button {
            // Undo gives back the line without the command typed into it: rewrite the typing
            // step directly beneath the just-pushed EditBlocks step.
            let edit_step = self.undo_stack.pop();
            self.forget_command_typing(&existing, &cleaned);
            if let Some(step) = edit_step {
                self.undo_stack.push(step);
            }
        }
    }

    /// Mobile formatting bar: toggles the focused block between Heading 1 and Body paragraph.
    pub fn toggle_heading_active_block(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() {
            return;
        }
        let Some(block_id) = self.focused_block_id.clone() else {
            return;
        };
        if self.flush_pending_edits_checked() {
            return;
        }
        let Some(existing) = self.active_block(&block_id).cloned() else {
            return;
        };
        if existing.block_type == "divider" || existing.block_type == "code" {
            return;
        }
        let caret = self
            .block_edits
            .get(&block_id)
            .map(|e| e.range().1)
            .unwrap_or(existing.content.len());
        let text = self.block_text(&existing);
        let next_type = if matches!(existing.block_type.as_str(), "h1" | "h2" | "h3") {
            "paragraph"
        } else {
            "h1"
        };
        self.slash_menu = None;
        if matches!(
            self.change_type(&existing, next_type, &text, false, &text),
            WriteOutcome::Saved { .. }
        ) {
            self.focus_block_at(&block_id, caret.min(text.len()), tx);
        }
    }

    /// Mobile formatting bar: toggles the focused block between a To-Do item and Body paragraph.
    pub fn toggle_todo_active_block(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() {
            return;
        }
        let Some(block_id) = self.focused_block_id.clone() else {
            return;
        };
        if self.flush_pending_edits_checked() {
            return;
        }
        let Some(existing) = self.active_block(&block_id).cloned() else {
            return;
        };
        if existing.block_type == "divider" || existing.block_type == "code" {
            return;
        }
        let caret = self
            .block_edits
            .get(&block_id)
            .map(|e| e.range().1)
            .unwrap_or(existing.content.len());
        let text = self.block_text(&existing);
        let next_type = if existing.block_type == "todo" {
            "paragraph"
        } else {
            "todo"
        };
        self.slash_menu = None;
        if matches!(
            self.change_type(&existing, next_type, &text, false, &text),
            WriteOutcome::Saved { .. }
        ) {
            self.focus_block_at(&block_id, caret.min(text.len()), tx);
        }
    }

    /// Mobile formatting bar: opens or closes the `/` block menu for the focused block without
    /// erasing its text.
    pub fn toggle_slash_for_active_block(&mut self) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        let Some(block_id) = self.focused_block_id.clone() else {
            return;
        };
        if self
            .slash_menu
            .as_ref()
            .is_some_and(|m| m.block_id == block_id)
        {
            self.slash_menu = None;
            return;
        }
        let Some(existing) = self.active_block(&block_id) else {
            return;
        };
        if existing.block_type == "code" || existing.block_type == "divider" {
            return;
        }
        self.slash_dismissed = None;
        self.slash_menu = Some(SlashMenuState {
            block_id,
            query: String::new(),
            selected: 0,
            from_button: true,
        });
    }

    /// Mobile formatting bar: dismisses the soft keyboard cleanly while saving edits.
    pub fn dismiss_mobile_keyboard(&mut self, tx: &mut Tx) {
        self.flush_pending_edits();
        self.slash_menu = None;
        self.doc_focused = false;
        self.focused_block_id = None;
        tx.blur();
    }

    // ------------------------------------------------------------------------
    // Single-Document Rich Note Editor (`TextEdit::rich()`)
    // ------------------------------------------------------------------------

    pub fn on_doc_focus(&mut self, focused: bool) {
        self.doc_focused = focused;
        if focused {
            self.active_completed_id = None;
            self.active_divider_id = None;
            return;
        }
        if self
            .slash_menu
            .as_ref()
            .is_some_and(|m| m.block_id == "note-doc-input")
        {
            self.slash_menu = None;
        }
        self.flush_pending_edits();
    }

    /// Formats pasted Markdown text into rich blocks and inline marks inside the Note editor.
    /// Leaves genuine rich HTML pastes, code-block pastes, and plain non-Markdown text to Rune.
    pub fn on_doc_paste(&mut self, content: &rune::ClipboardContent, tx: &mut Tx) -> bool {
        if !self.active_is_editable() || self.active_is_list() {
            return false;
        }
        if !content.has_plain() || content.text().is_empty() {
            return false;
        }
        if let Some(html) = content.html()
            && crate::doc::html_has_kept_formatting(html)
        {
            return false;
        }
        if !crate::doc::paste_markdown(&mut self.doc_edit, content.text()) {
            return false;
        }
        self.doc_edit.mark_edited();
        self.slash_menu = None;
        self.slash_dismissed = None;
        self.on_doc_changed(tx);
        true
    }

    /// Reads the clipboard and pastes its plain text verbatim into the rich Note editor without
    /// HTML or Markdown formatting (`⇧⌘V` / `Ctrl+Shift+V` or right-click → Paste Plain Text).
    pub fn request_doc_paste_plain_text(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        tx.read_clipboard(move |s: &mut AppState, content, tx| {
            if !s.active_is_editable()
                || s.active_is_list()
                || s.active_note.as_ref().map(|n| n.id.as_str()) != Some(note_id.as_str())
                || tx.focused() != Some("note-doc-input")
            {
                return;
            }
            s.paste_doc_plain_text(content, tx);
        });
    }

    /// Pastes plain text from `content` verbatim into the rich Note editor as a single undo step,
    /// bypassing both HTML rich-paste and Markdown parsing.
    pub fn paste_doc_plain_text(&mut self, content: &rune::ClipboardContent, tx: &mut Tx) -> bool {
        if !self.active_is_editable() || self.active_is_list() {
            return false;
        }
        let Some(plain) = crate::doc::clipboard_plain_text(content) else {
            return false;
        };
        self.doc_edit.paste(&plain);
        self.doc_edit.mark_edited();
        self.slash_menu = None;
        self.slash_dismissed = None;
        tx.instant();
        self.on_doc_changed(tx);
        true
    }

    /// Handles every keystroke, paste, format toggle, or undo/redo inside the single-document
    /// rich Note editor: live Markdown shortcuts, `/` slash menu, optimistic sidebar title/preview
    /// updates, and debounced atomic persistence to Blood Core.
    pub fn on_doc_changed(&mut self, tx: &mut Tx) {
        self.last_doc_check = None;
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }

        // A toolbar action has no input cause. Neither it nor a history replay should
        // interpret restored text as a command.
        let typing = matches!(tx.input_cause(), Some(InputCause::Typed | InputCause::ImeCommit));
        let edit = &mut self.doc_edit;
        if typing && !edit.has_extra_carets() && edit.anchor == edit.focus {
            let line_index = edit.line_of_byte(edit.focus);
            let r = edit.line_range(line_index);
            let line = &edit.text[r.clone()];
            let task = line.starts_with("[] ") || crate::doc::task_marker(line).is_some();
            let block = edit.active_block();
            if !edit.soft_breaks().contains(&(line_index as u32))
                && (matches!(block, rune::Block::Paragraph | rune::Block::Heading(1))
                || (task && matches!(block, rune::Block::Bullet(_))))
                && let Some((len, target)) = crate::doc::detect_doc_markdown_shortcut(line)
                && edit.focus == r.start + len
            {
                let checked = crate::doc::task_marker(line) == Some(true);
                edit.undo_group(|edit| {
                    edit.set_selection(r.start, r.start + len);
                    if task {
                        edit.insert(if checked { "[x] " } else { "[ ] " });
                        if !matches!(block, rune::Block::Bullet(_)) {
                            edit.set_block(target);
                        }
                    } else {
                        edit.insert("");
                        if target == rune::Block::Rule {
                            edit.insert_rule();
                        } else {
                            edit.set_block(target);
                        }
                    }
                });
            }
        }

        if typing || tx.input_cause() == Some(InputCause::Delete) {
            self.update_doc_slash_menu();
        } else {
            self.slash_menu = None;
            self.slash_dismissed = None;
        }

        self.queue_current_doc(Some(tx));
    }

    /// Rune's inline formatting and indentation can change without a text change event.
    fn queue_doc_if_dirty(&mut self, tx: Option<&mut Tx>) {
        if self.doc_edit.history_len() != (0, 0) && self.active_is_editable() && !self.active_is_list() {
            self.queue_current_doc(tx);
        }
    }

    fn queue_current_doc(&mut self, tx: Option<&mut Tx>) {
        let Some(note) = self.active_note.as_ref() else {
            return;
        };
        let edit = &self.doc_edit;
        if let Some(previous) = &mut self.observed_doc {
            if edit.text == previous.text && edit.blocks() == previous.blocks()
                && edit.soft_breaks() == previous.soft_breaks() && edit.marks() == previous.marks()
            {
                return;
            }
            edit.refresh_view_snapshot_into(previous);
        } else {
            self.observed_doc = Some(edit.view_snapshot());
        }
        let source = self.pending_docs.get(&note.id)
            .map_or(note.blocks.as_slice(), |p| &p.base_blocks);
        let saved_title = self.pending_docs.get(&note.id).map_or(&note.title, |p| &p.base_title);
        let blocks = crate::doc::blocks_for_save(&self.doc_edit, source, saved_title);
        let title = crate::doc::title_for_save(&self.doc_edit, source, &blocks, saved_title);
        let same_block = |a_bt: &str, a_c: &str, a_ck: bool, a_in: i64, b: &NewBlockInput| {
            a_bt == b.block_type && a_c == b.content && a_ck == b.checked && a_in == b.indent
        };
        let unchanged = if let Some(pending) = self.pending_docs.get(&note.id) {
            pending.title == title
                && pending.blocks.len() == blocks.len()
                && pending
                    .blocks
                    .iter()
                    .zip(&blocks)
                    .all(|(a, b)| same_block(&a.block_type, &a.content, a.checked, a.indent, b))
        } else {
            note.title == title
                && note.blocks.len() == blocks.len()
                && note
                    .blocks
                    .iter()
                    .zip(&blocks)
                    .all(|(a, b)| same_block(&a.block_type, &a.content, a.checked, a.indent, b))
        };
        if unchanged {
            return;
        }
        let note_id = note.id.clone();
        let (base_blocks, base_title) = self
            .pending_docs
            .remove(&note_id)
            .map(|p| (p.base_blocks, p.base_title))
            .unwrap_or_else(|| (note.blocks.clone(), note.title.clone()));
        let preview = crate::doc::doc_edit_preview(&self.doc_edit);
        if let Some(row) = self.notes.iter_mut().find(|n| n.id == note_id) {
            row.title = title.clone();
            row.preview = preview;
        }
        self.pending_docs.insert(
            note_id,
            PendingDocEdit {
                base_blocks,
                base_title,
                blocks,
                title,
                deadline: Instant::now() + Duration::from_millis(EDIT_DEBOUNCE_MS),
            },
        );
        if let Some(tx) = tx {
            tx.wake_after(Duration::from_millis(EDIT_DEBOUNCE_MS));
        }
    }

    fn doc_slash_query(&self) -> Option<(usize, &str)> {
        let edit = &self.doc_edit;
        if edit.anchor != edit.focus || edit.has_extra_carets() {
            return None;
        }
        let index = edit.line_of_byte(edit.focus);
        if edit.soft_breaks().contains(&(index as u32)) {
            return None;
        }
        let r = edit.line_range(index);
        let query = edit.text[r.clone()].strip_prefix('/')?;
        if edit.focus != r.end || query.contains(char::is_whitespace)
            || edit.active_block() == rune::Block::Code
        {
            return None;
        }
        Some((r.start, query))
    }

    fn update_doc_slash_menu(&mut self) {
        self.slash_menu = None;
        let Some((start, query)) = self.doc_slash_query() else {
            self.slash_dismissed = None;
            return;
        };
        if self.slash_dismissed.as_deref() == Some("note-doc-input")
            && self.doc_slash_trigger.0 == start
        {
            return;
        }
        self.slash_menu = Some(SlashMenuState {
            block_id: "note-doc-input".to_string(),
            query: query.to_string(),
            selected: 0,
            from_button: false,
        });
        self.slash_dismissed = None;
        if self.filtered_slash_commands().is_empty() {
            self.slash_menu = None;
        } else {
            self.doc_slash_trigger = (start, self.doc_edit.focus);
        }
    }

    /// Also validate immediately before dispatch. A programmatic selection change or a
    /// menu press can arrive without a preceding Rune selection callback.
    pub fn dismiss_stale_doc_slash(&mut self) {
        let Some(menu) = self.slash_menu.as_ref().filter(|m| m.block_id == "note-doc-input") else {
            return;
        };
        let (start, end) = self.doc_slash_trigger;
        let current = if menu.from_button {
            self.doc_edit.range() == (start, end)
        } else {
            self.doc_edit.focus == end && self.doc_slash_query() == Some((start, menu.query.as_str()))
        };
        if !current {
            self.slash_menu = None;
        }
    }

    pub fn apply_doc_slash_command(&mut self, block_type: &str, tx: &mut Tx) {
        self.dismiss_stale_doc_slash();
        let Some(menu) = self.slash_menu.take() else {
            return;
        };
        if menu.block_id != "note-doc-input" || !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.doc_edit.undo_group(|edit| {
            if !menu.from_button {
                let (start, end) = self.doc_slash_trigger;
                edit.set_selection(start, end);
                edit.insert("");
            }
            match block_type {
                "h1" => edit.set_block(rune::Block::Heading(1)),
                "h2" => edit.set_block(rune::Block::Heading(2)),
                "h3" => edit.set_block(rune::Block::Heading(3)),
                "bullet" => edit.set_block(rune::Block::Bullet(0)),
                "numbered" => edit.set_block(rune::Block::Numbered(0)),
                "quote" => edit.set_block(rune::Block::Quote),
                "code" => edit.set_block(rune::Block::Code),
                "divider" => edit.insert_rule(),
                "todo" => Self::make_doc_tasks(edit),
                _ => edit.set_block(rune::Block::Paragraph),
            }
        });
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    /// Work backwards so each line's original offsets stay valid. Keep the selection on
    /// the original text, including its direction, when invoked from the formatting bar.
    fn make_doc_tasks(edit: &mut TextEdit) {
        let (start, end) = edit.range();
        let mut line = edit.line_of_byte(start);
        while line > 0 && edit.soft_breaks().contains(&(line as u32)) {
            line -= 1;
        }
        let first = edit.line_range(line).start;
        let (mut anchor, mut focus) = (edit.anchor, edit.focus);
        for p in edit.paragraphs().into_iter().rev() {
            let at = p.range.start;
            if p.soft_break || at < first || at > end || (at == end && start != end)
                || p.block == rune::Block::Rule
            {
                continue;
            }
            let level = match p.block {
                rune::Block::Bullet(l) | rune::Block::Numbered(l) => l,
                _ => 0,
            };
            edit.set_caret(at);
            edit.set_block(rune::Block::Bullet(level));
            if crate::doc::task_marker(&edit.text[p.range]).is_none() {
                edit.insert("[ ] ");
                if anchor >= at {
                    anchor += 4;
                }
                if focus >= at {
                    focus += 4;
                }
            }
        }
        edit.set_selection(anchor, focus);
    }

    /// A pointer must hit the marker itself. A keyboard command acts on the caret line.
    pub fn toggle_doc_task(&mut self, glyph: Option<usize>, tx: &mut Tx) -> bool {
        if !self.active_is_editable() || self.active_is_list() {
            return false;
        }
        let edit = &mut self.doc_edit;
        let mut line = edit.line_of_byte(glyph.unwrap_or(edit.focus));
        while line > 0 && edit.soft_breaks().contains(&(line as u32)) {
            line -= 1;
        }
        let r = edit.line_range(line);
        let at = r.start;
        if !matches!(edit.blocks().get(line), Some(rune::Block::Bullet(_)))
            || glyph.is_some_and(|byte| byte >= at + 3)
        {
            return false;
        }
        let Some(checked) = crate::doc::task_marker(&edit.text[r]) else {
            return false;
        };
        edit.undo_group(|edit| {
            let carets = edit.snapshot_carets();
            edit.set_selection(at + 1, at + 2);
            edit.insert(if checked { " " } else { "x" });
            edit.restore_carets(&carets);
        });
        self.on_doc_changed(tx);
        if let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) {
            let step = CheckUndo::Inline {
                revision: self.doc_edit.content_revision(),
                depth: self.doc_edit.history_len().0,
                checked: !checked,
            };
            self.last_doc_check = Some((id, step));
        }
        true
    }

    pub fn toggle_doc_heading(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.slash_menu = None;
        if self.doc_edit.active_block().is_heading() {
            self.doc_edit.set_block(rune::Block::Paragraph);
        } else {
            self.doc_edit.set_block(rune::Block::Heading(1));
        }
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn toggle_doc_bold(&mut self, tx: &mut Tx) {
        self.toggle_doc_mark(rune::Mark::Bold, tx);
    }

    pub fn toggle_doc_mark(&mut self, mark: rune::Mark, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.slash_menu = None;
        self.doc_edit.toggle_mark(mark);
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn toggle_doc_bullet(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.slash_menu = None;
        self.doc_edit.toggle_block(rune::Block::Bullet(0));
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn toggle_doc_slash(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        if self
            .slash_menu
            .as_ref()
            .is_some_and(|m| m.block_id == "note-doc-input")
        {
            self.slash_menu = None;
            return;
        }
        self.slash_dismissed = None;
        self.doc_slash_trigger = self.doc_edit.range();
        self.slash_menu = Some(SlashMenuState {
            block_id: "note-doc-input".to_string(),
            query: String::new(),
            selected: 0,
            from_button: true,
        });
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn doc_indent_list(&mut self, delta: i8, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        let changed = if delta > 0 {
            self.doc_edit.indent_list()
        } else {
            self.doc_edit.outdent_list()
        };
        if changed {
            self.on_doc_changed(tx);
        }
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn doc_undo(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.doc_edit.undo();
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn doc_redo(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() || self.active_is_list() {
            return;
        }
        self.doc_edit.redo();
        self.on_doc_changed(tx);
        tx.focus_when_shown("note-doc-input", false);
    }

    /// Takes the slash command typed into `block` out of the undo steps, as if the line had gone
    /// straight to `cleaned`.
    fn forget_command_typing(&mut self, block: &BlockItem, cleaned: &str) {
        self.commit_typing_run();
        let mut start = None;
        while let Some(UndoStep {
            undo: undo @ Undo::TextChange { before, after, before_caret, .. },
            ..
        }) = self.undo_stack.last()
            && undo.is_typing_in(&block.id)
            && after.starts_with('/')
        {
            start = Some((before.clone(), *before_caret));
            self.undo_stack.pop();
        }
        if let Some((before, before_caret)) = start.filter(|(before, _)| before != cleaned) {
            self.store_step(Undo::TextChange {
                note_id: block.note_id.clone(),
                target: TextTarget::Block(block.id.clone()),
                before,
                after: cleaned.to_string(),
                before_caret,
                after_caret: cleaned.len(),
            });
        }
    }

    /// Writes `new` blocks below `after_id`, in order, and returns their ids. When one can't be
    /// saved, takes back the others and returns `None`.
    fn insert_after(&mut self, after_id: &str, new: &[NewBlockInput]) -> Option<Vec<String>> {
        self.flush_pending_edits();
        let note = self.active_note.as_ref().filter(|n| !n.trashed)?;
        let note_id = note.id.clone();
        let place = |b: &BlockItem| (b.id.clone(), b.position.clone());
        let at = note.blocks.iter().position(|b| b.id == after_id);
        let mut above = at.map(|i| place(&note.blocks[i]));
        let below = at.and_then(|i| note.blocks.get(i + 1)).map(place);

        let mut ids: Vec<String> = Vec::new();
        for block in new {
            // When appending at the end, omit `position` so Blood assigns its own jittered key.
            // When inserting between two blocks, compute a Blood-valid fractional midpoint; if
            // neighbors collide, fall back to creating and calling `reorder_block`.
            let position = below.as_ref().and_then(|(_, before)| {
                position_between(above.as_ref().map(|(_, p)| p.as_str()), Some(before))
            });
            let needs_reorder = below.is_some() && position.is_none();
            let mut saved = self.core.upsert_block(&UpsertBlockParams {
                note_id: note_id.clone(),
                id: None,
                position,
                block_type: block.block_type.clone(),
                content: block.content.clone(),
                checked: Some(block.checked),
                indent: Some(block.indent),
                props_json: (!block.props_json.is_empty()).then(|| block.props_json.clone()),
            });
            if let Ok(created) = &saved {
                ids.push(created.id.clone());
                if needs_reorder {
                    saved = self.core.reorder_block(
                        &created.id,
                        above.as_ref().map(|(id, _)| id.as_str()),
                        below.as_ref().map(|(id, _)| id.as_str()),
                    );
                }
            }
            match self.landed(saved) {
                Some(created) => above = Some(place(&created)),
                None => {
                    self.take_back(&ids);
                    return None;
                }
            }
        }
        self.redo_stack.clear();
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        Some(ids)
    }

    /// `⌘Enter` in a code block: out of it, into a new paragraph below.
    pub fn insert_paragraph_after(&mut self, block_id: &str, tx: &mut Tx) {
        self.commit_typing_run();
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        let return_caret = self
            .block_edits
            .get(block_id)
            .map(|e| e.range().1)
            .unwrap_or(0);
        let new = NewBlockInput::paragraph("");
        if let Some(new_id) = self.insert_after(block_id, &[new]).and_then(first) {
            self.push_undo(Undo::InsertBlock {
                note_id,
                block_id: new_id.clone(),
                return_to: block_id.to_string(),
                return_caret,
            });
            self.focus_block_at(&new_id, 0, tx);
        }
    }

    /// Deletes blocks just written, after the rest of their change failed.
    fn take_back(&mut self, ids: &[String]) {
        for id in ids {
            let _ = self.core.delete_block(id);
        }
        self.reload_active_note_preserve_edits();
    }

    pub fn append_block(&mut self, block_type: &str, tx: &mut Tx) {
        self.flush_pending_edits();
        let Some(note) = self.active_note.clone().filter(|n| !n.trashed) else {
            return;
        };
        if let Some(last) = note.blocks.last() {
            // An empty trailing paragraph (or the initial empty headline on a fresh note) is
            // already the place to type — never append a duplicate empty paragraph beneath it.
            let reuse = last.content.is_empty()
                && (last.block_type == block_type
                    || (block_type == "paragraph" && last.block_type == "h1"));
            if reuse {
                self.focus_block_at(&last.id, 0, tx);
                return;
            }
        }
        let target_type = if note.blocks.is_empty() && note.kind == "note" && block_type == "paragraph"
        {
            "h1"
        } else {
            block_type
        };
        let last = note.blocks.last().map_or("", |b| b.id.as_str());
        let new = NewBlockInput {
            block_type: target_type.to_string(),
            ..NewBlockInput::paragraph("")
        };
        if let Some(new_id) = self.insert_after(last, &[new]).and_then(first) {
            self.focus_block_at(&new_id, 0, tx);
        }
    }

    /// A tap on the empty page below the text: puts the caret at the end of the document.
    pub fn focus_canvas_tail(&mut self, tx: &mut Tx) {
        if !self.active_is_editable() {
            return;
        }
        self.overflow_open = false;
        self.slash_menu = None;
        if self.active_is_list() {
            // On mobile quick-add is already in view, and a stray tap shouldn't open a keyboard.
            if !self.window.get().mobile {
                self.focus_quick_add(tx);
            }
            return;
        }
        let end = self.doc_edit.text.len();
        self.doc_edit.set_caret(end);
        self.doc_focused = true;
        tx.focus_when_shown("note-doc-input", false);
    }

    pub fn on_block_enter(&mut self, block_id: &str, tx: &mut Tx) {
        if let Some(menu) = self.slash_menu.as_ref()
            && menu.block_id == block_id
        {
            let items = self.filtered_slash_commands();
            if let Some(cmd) = items.get(menu.selected).or_else(|| items.first()) {
                let bt = cmd.block_type;
                self.apply_slash_command(bt, tx);
            } else {
                self.slash_menu = None;
            }
            return;
        }

        if self.flush_pending_edits_checked() {
            return;
        }
        // Unsaved text must not move between blocks: a write that fails could drop it.
        if !self.active_is_editable() || self.pending_blocks.contains_key(block_id) {
            return;
        }
        let Some(existing) = self.active_block(block_id).cloned() else {
            return;
        };
        let content = self.block_text(&existing);
        let is_list = self.active_is_list();
        let is_item = is_item(&existing.block_type);

        // An empty item ends the run: back to a paragraph, or to quick-add in List mode.
        if content.trim().is_empty() {
            if is_list && existing.block_type == "todo" {
                self.delete_block_by_id(block_id);
                self.focus_quick_add(tx);
                return;
            }
            if is_item || existing.block_type == "quote" {
                if let WriteOutcome::Saved { committed, prev } =
                    self.rewrite_block(&existing, "paragraph", "", false, 0, false)
                {
                    self.push_edit_blocks(vec![prev], vec![committed]);
                    self.focus_block_at(block_id, 0, tx);
                }
                return;
            }
        }

        let (start, end) = self
            .block_edits
            .get(block_id)
            .map_or((content.len(), content.len()), TextEdit::range);
        let (before, after) = (&content[..start], &content[end..]);
        let next_type = match existing.block_type.as_str() {
            _ if is_list => "todo",
            kind if is_item => kind,
            _ => "paragraph",
        };

        // At the very start of a line the whole block moves down, keeping its type and check
        // state, and an empty line opens above it.
        let moves_down = before.is_empty() && !after.is_empty();
        let below_params = UpsertBlockParams {
            note_id: existing.note_id.clone(),
            id: None,
            position: None,
            block_type: if moves_down {
                existing.block_type.clone()
            } else {
                next_type.to_string()
            },
            content: after.to_string(),
            checked: Some(moves_down && existing.checked),
            indent: None,
            props_json: None,
        };
        let (above_type, above_checked) = if moves_down {
            (next_type, false)
        } else {
            (existing.block_type.as_str(), existing.checked)
        };
        // The new block first, then the trimmed original, all inside ONE SQLite `BEGIN IMMEDIATE`
        // transaction guarded by `existing`'s baseline (merging live position, indent, and — when
        // moving an item down from caret 0 — live completion state inside the tx).
        let mut upserts = vec![below_params];
        if before.len() != content.len() {
            let keeps_props = above_type == existing.block_type;
            upserts.push(block_to_upsert_params(&BlockItem {
                block_type: above_type.to_string(),
                content: before.to_string(),
                checked: above_checked,
                props_json: if keeps_props {
                    existing.props_json.clone()
                } else {
                    String::new()
                },
                ..existing.clone()
            }));
        }
        let plan = AtomicBlockPlan {
            note_id: existing.note_id.clone(),
            guards: vec![self.expected_baseline_guard(&existing)],
            upserts,
            deletes: Vec::new(),
            baseline_merge: Some(BaselineMerge {
                target_id: existing.id.clone(),
                preserve_position: true,
                preserve_checked: !moves_down,
                preserve_indent: true,
                indent_delta: None,
                insert_after_target: true,
                inherit_checked_at: moves_down.then_some(0),
                inherit_indent_on_insert: true,
            }),
        };
        let saved = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(saved) else {
            return;
        };
        let Some(res) = applied else {
            self.reload_active_note_preserve_edits();
            self.show_toast("Changed on another device");
            return;
        };
        let Some(created_below) = res.upserted.first().cloned() else {
            return;
        };
        let prev_before = res.prev_target.unwrap_or_else(|| existing.clone());
        let committed_above = res
            .upserted
            .get(1)
            .cloned()
            .unwrap_or_else(|| prev_before.clone());
        let new_id = created_below.id.clone();
        let below_completed_in_list =
            self.active_is_list() && created_below.block_type == "todo" && created_below.checked;
        self.pending_blocks.remove(&existing.id);
        self.redo_stack.clear();
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        self.push_undo(Undo::SplitBlock {
            note_id: existing.note_id.clone(),
            before: prev_before,
            above: committed_above,
            below: created_below,
        });
        if below_completed_in_list {
            self.focus_block_at(&existing.id, 0, tx);
        } else {
            self.focus_block_at(&new_id, 0, tx);
        }
    }

    /// Persists new type, text and state for an existing block and reloads its editor. Returns
    /// whether it was saved; if not, nothing changed and unsaved text stays queued.
    fn rewrite_block(
        &mut self,
        block: &BlockItem,
        block_type: &str,
        content: &str,
        checked: bool,
        indent: i64,
        preserve_indent: bool,
    ) -> WriteOutcome {
        let keeps_props = block_type == block.block_type;
        let next = BlockItem {
            block_type: block_type.to_string(),
            content: content.to_string(),
            checked,
            indent,
            props_json: if keeps_props {
                block.props_json.clone()
            } else {
                String::new()
            },
            ..block.clone()
        };
        self.write_block(block, next, preserve_indent)
    }

    /// Core HLC expected for `block` before a local structural mutation (the pre-debounce HLC if
    /// text is still pending, otherwise the loaded block's HLC).
    fn expected_block_hlc(&self, block: &BlockItem) -> String {
        self.pending_blocks
            .get(&block.id)
            .map(|p| p.base_hlc.clone())
            .unwrap_or_else(|| block.hlc.clone())
    }

    /// Guard requiring `block` to still have its expected HLC OR its original pre-typing
    /// `(block_type, content)` (allowing non-text remote changes like check-off, indent, or
    /// reorder to merge cleanly while rejecting true remote text edits or divider conversions).
    fn expected_baseline_guard(&self, block: &BlockItem) -> BlockGuard {
        match self.pending_blocks.get(&block.id) {
            Some(p) => BlockGuard::MatchesBaseline {
                id: block.id.clone(),
                hlc: p.base_hlc.clone(),
                block_type: p.block.block_type.clone(),
                content: p.block.content.clone(),
            },
            None => BlockGuard::MatchesBaseline {
                id: block.id.clone(),
                hlc: block.hlc.clone(),
                block_type: block.block_type.clone(),
                content: block.content.clone(),
            },
        }
    }

    /// [`Self::rewrite_block`], with the unmutated pre-edit `original` block and the target
    /// `next` block. Verifies atomically that the note is still editable and `original` matches
    /// its expected baseline so structural edits never resurrect a remotely deleted block or
    /// overwrite newer remote/MCP text, while compatible non-text remote changes merge cleanly.
    fn write_block(
        &mut self,
        original: &BlockItem,
        next: BlockItem,
        preserve_indent: bool,
    ) -> WriteOutcome {
        let plan = AtomicBlockPlan {
            note_id: original.note_id.clone(),
            guards: vec![self.expected_baseline_guard(original)],
            upserts: vec![block_to_upsert_params(&next)],
            deletes: Vec::new(),
            baseline_merge: Some(BaselineMerge {
                target_id: original.id.clone(),
                preserve_position: true,
                preserve_checked: false,
                preserve_indent,
                indent_delta: None,
                insert_after_target: false,
                ..BaselineMerge::default()
            }),
        };
        let saved = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(saved) else {
            return WriteOutcome::Failed;
        };
        let Some(res) = applied else {
            self.retain_conflict(&original.note_id);
            self.pending_blocks.remove(&original.id);
            self.reload_active_note_preserve_edits();
            self.show_toast("Changed on another device");
            return WriteOutcome::Stale;
        };
        let prev = res.prev_target.unwrap_or_else(|| original.clone());
        let committed = res.upserted.into_iter().next().unwrap_or(next);
        self.pending_blocks.remove(&original.id);
        self.block_edits
            .insert(original.id.clone(), TextEdit::new(committed.content.clone()));
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        WriteOutcome::Saved { committed, prev }
    }

    fn focus_text_at(&mut self, target: &TextTarget, caret: usize, tx: &mut Tx) {
        match target {
            TextTarget::Title => {
                self.title_edit.set_caret(caret);
                tx.focus_when_shown("note-title-input", false);
            }
            TextTarget::Block(id) => self.focus_block_at(id, caret, tx),
        }
    }

    /// Focuses a block's text field with the caret at byte `caret`.
    fn focus_block_at(&mut self, block_id: &str, caret: usize, tx: &mut Tx) {
        if let Some(edit) = self.block_edits.get_mut(block_id) {
            edit.set_caret(caret);
        }
        self.focused_block_id = Some(block_id.to_string());
        tx.focus_when_shown(block_input_key(block_id), false);
    }

    /// Editable blocks in the order they are drawn, which is the order the caret walks them.
    /// A list leaves out completed items (they aren't text fields) and blank paragraphs.
    pub fn nav_block_ids(&self) -> Vec<String> {
        let Some(note) = &self.active_note else {
            return Vec::new();
        };
        let is_list = note.kind == "list";
        note.blocks
            .iter()
            .filter(|b| b.block_type != "divider")
            .filter(|b| !is_list || self.shows_in_open_items(b))
            .map(|b| b.id.clone())
            .collect()
    }

    /// Whether List mode draws this block among the open items: everything but completed
    /// to-dos and blank paragraphs.
    pub fn shows_in_open_items(&self, block: &BlockItem) -> bool {
        match block.block_type.as_str() {
            "todo" => !block.checked,
            "paragraph" => {
                !self.block_text(block).trim().is_empty()
                    || self.focused_block_id.as_deref() == Some(&block.id)
            }
            _ => true,
        }
    }

    /// Backspace with the caret at the start of a block. Formatting goes first: one level of
    /// indent per press, then the block's type. Only a plain paragraph (or, in a list, a plain
    /// item) merges onto the end of the previous text block, is removed when empty, or removes a
    /// divider right above it.
    /// Returns `false` when the field should handle the key itself.
    pub fn on_block_backspace(&mut self, block_id: &str, tx: &mut Tx) -> bool {
        if !self.active_is_editable()
            || self
                .block_edits
                .get(block_id)
                .is_none_or(|e| e.range() != (0, 0))
        {
            return false;
        }
        if self.flush_pending_edits_checked() {
            return true;
        }
        // Re-check live state AFTER flush: a remote delete or Trash clears the block/note,
        // and unsaved text whose save failed must not move between blocks.
        if !self.active_is_editable() || self.pending_blocks.contains_key(block_id) {
            return true;
        }
        let Some(block) = self.active_block(block_id).cloned() else {
            return true;
        };
        let text = self.block_text(&block);
        let block = BlockItem {
            content: text.clone(),
            ..block
        };
        if block.indent > 0 {
            self.indent_block(block_id, -1);
            return true;
        }
        // An item is what a list is made of, so there it counts as unformatted.
        let plain = block.block_type == "paragraph"
            || (block.block_type == "todo" && self.active_is_list());
        if !plain {
            self.slash_menu = None;
            if matches!(
                self.change_type(&block, "paragraph", &text, false, &text),
                WriteOutcome::Saved { .. }
            ) {
                self.focus_block_at(block_id, 0, tx);
            }
            return true;
        }
        let above = self.active_note.as_ref().and_then(|n| {
            let i = n.blocks.iter().position(|b| b.id == block_id)?;
            n.blocks.get(i.checked_sub(1)?)
        });
        if let Some(divider) = above.filter(|b| b.block_type == "divider") {
            let id = divider.id.clone();
            self.delete_block_by_id(&id);
            return true;
        }

        let order = self.nav_block_ids();
        let at = order.iter().position(|id| id == block_id);
        let previous = at
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.active_block(&order[i]))
            .cloned();

        let Some(previous) = previous else {
            if text.is_empty() && (order.len() > 1 || self.active_is_list()) {
                let next = at.and_then(|i| order.get(i + 1)).cloned();
                if self.remove_block_silent(block_id) {
                    self.push_blank_removal(block);
                    match next {
                        Some(next) => self.focus_block_at(&next, 0, tx),
                        None => {
                    self.focused_block_id = None;
                    self.focus_quick_add(tx);
                }
                    }
                }
            } else {
                return false;
            }
            return true;
        };

        let previous_text = self.block_text(&previous);
        let join = previous_text.len();
        let previous = BlockItem {
            content: previous_text,
            ..previous
        };
        // Code takes no prose: there only the caret moves.
        if text.is_empty() || previous.block_type != "code" {
            // Merge `previous` and delete `block` in one atomic plan guarded by both HLCs so
            // stale views (remote sync or MCP writes) never overwrite newer text.
            let mut upserts = Vec::new();
            if !text.is_empty() {
                let merged = format!("{}{text}", previous.content);
                upserts.push(block_to_upsert_params(&BlockItem {
                    content: merged,
                    ..previous.clone()
                }));
            }
            let plan = AtomicBlockPlan {
                note_id: block.note_id.clone(),
                guards: vec![
                    BlockGuard::MatchesHlc {
                        id: previous.id.clone(),
                        hlc: self.expected_block_hlc(&previous),
                    },
                    BlockGuard::MatchesHlc {
                        id: block.id.clone(),
                        hlc: self.expected_block_hlc(&block),
                    },
                ],
                upserts,
                deletes: vec![block.id.clone()],
                baseline_merge: None,
            };
            let saved = self.core.apply_atomic_block_plan(&plan);
            let Some(applied) = self.landed(saved) else {
                return true;
            };
            let Some(res) = applied else {
                self.reload_active_note_preserve_edits();
                self.show_toast("Changed on another device");
                return true;
            };
            let committed_prev = res
                .upserted
                .into_iter()
                .next()
                .unwrap_or_else(|| previous.clone());
            if !text.is_empty() {
                self.pending_blocks.remove(&previous.id);
            }
            self.pending_blocks.remove(&block.id);
            self.block_edits.remove(&block.id);
            if self.focused_block_id.as_deref() == Some(block_id) {
                self.focused_block_id = None;
            }
            self.redo_stack.clear();
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            self.push_edit_blocks(vec![previous.clone(), block], vec![committed_prev]);
        }
        self.focus_block_at(&previous.id, join, tx);
        true
    }

    /// Moves the caret into the block above (`-1`) or below (`1`), keeping its column.
    /// Returns `false` at either end.
    pub fn focus_adjacent_block(&mut self, block_id: &str, delta: isize, tx: &mut Tx) -> bool {
        let order = self.nav_block_ids();
        let Some(target) = order
            .iter()
            .position(|id| id == block_id)
            .and_then(|i| i.checked_add_signed(delta))
            .and_then(|i| order.get(i))
            .cloned()
        else {
            return false;
        };
        let column = tx.input_caret(&block_input_key(block_id)).map(|c| c[0]);
        self.flush_pending_edits();
        let edge = if delta < 0 {
            self.block_edits.get(&target).map_or(0, |e| e.text.len())
        } else {
            0
        };
        self.focus_block_at(&target, edge, tx);
        if let Some(x) = column {
            tx.text_offset_on_edge_line(
                block_input_key(&target),
                delta > 0,
                x,
                move |s: &mut AppState, offset, _| {
                    if let (Some(offset), Some(edit)) = (offset, s.block_edits.get_mut(&target)) {
                        edit.set_caret(offset);
                    }
                },
            );
        }
        true
    }

    /// From quick-add into the list: its first open item, or its last.
    pub fn focus_list_edge(&mut self, first: bool, tx: &mut Tx) -> bool {
        let order = self.nav_block_ids();
        let Some(id) = (if first { order.first() } else { order.last() }) else {
            return false;
        };
        let caret = if first {
            0
        } else {
            self.block_edits.get(id).map_or(0, |e| e.text.len())
        };
        self.focus_block_at(id, caret, tx);
        true
    }

    pub fn indent_block(&mut self, block_id: &str, delta: i64) {
        if !self.active_is_editable() {
            return;
        }
        let Some(existing) = self.active_block(block_id).cloned() else {
            return;
        };
        let next_indent = (existing.indent + delta).clamp(0, MAX_INDENT);
        // Already at the limit: leave any debounced text edit queued.
        if next_indent == existing.indent {
            return;
        }
        let content = self.block_text(&existing);
        let updated = BlockItem {
            content,
            indent: next_indent,
            ..existing.clone()
        };
        // Execute inside ONE SQLite `BEGIN IMMEDIATE` transaction with baseline merge so remote
        // non-text updates (checkbox, reorder, indent) merge cleanly with multi-keystroke drafts
        // and transient read errors never occur on a separate recovery path!
        let plan = AtomicBlockPlan {
            note_id: updated.note_id.clone(),
            guards: vec![self.expected_baseline_guard(&existing)],
            upserts: vec![block_to_upsert_params(&updated)],
            deletes: Vec::new(),
            baseline_merge: Some(BaselineMerge {
                target_id: updated.id.clone(),
                preserve_position: true,
                preserve_checked: true,
                preserve_indent: false,
                indent_delta: Some(delta),
                insert_after_target: false,
                ..BaselineMerge::default()
            }),
        };
        let had_pending = self.pending_blocks.contains_key(block_id);
        let saved = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(saved) else {
            // Transient I/O failure: keep pending draft and save_error intact for Retry.
            return;
        };
        let Some(res) = applied else {
            if had_pending {
                self.retain_conflict(&updated.note_id);
            }
            self.pending_blocks.remove(block_id);
            self.reload_active_note_preserve_edits();
            let trashed = self
                .active_note
                .as_ref()
                .is_some_and(|n| n.id == updated.note_id && n.trashed);
            if trashed && had_pending {
                self.show_toast("Note moved to Trash on another device");
            } else {
                self.show_toast("Changed on another device");
            }
            return;
        };
        self.pending_blocks.remove(block_id);
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        if let (Some(prev), Some(committed)) = (res.prev_target, res.upserted.into_iter().next())
            && committed.indent != prev.indent
        {
            self.push_undo(Undo::IndentBlock {
                note_id: committed.note_id,
                block_id: block_id.to_string(),
                prev_indent: prev.indent,
                after_indent: committed.indent,
            });
        }
    }

    /// Tab inside a code block: two spaces at the caret, or two per selected line.
    /// Shift+Tab takes up to two leading spaces off each line.
    pub fn indent_code_text(&mut self, block_id: &str, outdent: bool, tx: &mut Tx) {
        if !self.active_is_editable() {
            return;
        }
        let Some(edit) = self.block_edits.get_mut(block_id) else {
            return;
        };
        let (mut start, mut end) = edit.range();
        if start == end && !outdent {
            edit.insert("  ");
        } else {
            let first = edit.text[..start].rfind('\n').map_or(0, |i| i + 1);
            let mut lines = vec![first];
            lines.extend(
                edit.text[first..end]
                    .match_indices('\n')
                    .map(|(i, _)| first + i + 1),
            );
            for &line in lines.iter().rev() {
                if outdent {
                    let spaces = edit.text[line..]
                        .bytes()
                        .take(2)
                        .take_while(|b| *b == b' ')
                        .count();
                    if spaces == 0 {
                        continue;
                    }
                    edit.set_selection(line, line + spaces);
                    edit.insert("");
                    start = start.saturating_sub(if line < start { spaces } else { 0 }).max(first);
                    end = end.saturating_sub(spaces).max(start);
                } else {
                    edit.set_caret(line);
                    edit.insert("  ");
                    start += if line <= start { 2 } else { 0 };
                    end += 2;
                }
            }
            edit.set_selection(start, end);
        }
        self.on_block_changed(block_id, tx);
    }

    fn remove_block_silent(&mut self, block_id: &str) -> bool {
        if !self.active_is_editable() {
            return false;
        }
        let Some(block) = self.active_block(block_id).cloned() else {
            return false;
        };
        let plan = AtomicBlockPlan {
            note_id: block.note_id.clone(),
            guards: vec![BlockGuard::MatchesHlc {
                id: block.id.clone(),
                hlc: self.expected_block_hlc(&block),
            }],
            upserts: Vec::new(),
            deletes: vec![block.id.clone()],
            baseline_merge: None,
        };
        let deleted = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(deleted) else {
            return false;
        };
        if applied.is_none() {
            self.pending_blocks.remove(block_id);
            self.reload_active_note_preserve_edits();
            self.show_toast("Changed on another device");
            return false;
        }
        self.pending_blocks.remove(block_id);
        self.block_edits.remove(block_id);
        if self.focused_block_id.as_deref() == Some(block_id) {
            self.focused_block_id = None;
        }
        self.redo_stack.clear();
        self.reload_active_note_preserve_edits();
        self.notify_local_change();
        true
    }

    pub fn delete_block_by_id(&mut self, block_id: &str) {
        if !self.active_is_editable() {
            return;
        }
        self.flush_pending_edits();
        let removed = self.active_note.as_ref().and_then(|n| {
            n.blocks
                .iter()
                .find(|b| b.id == block_id)
                .map(|b| (n.id.clone(), b.clone()))
        });
        if self.remove_block_silent(block_id)
            && let Some((note_id, item)) = removed
        {
            if !item.content.trim().is_empty() || item.block_type == "divider" {
                self.show_undo_toast("Item removed", Undo::DeleteBlock { note_id, item });
            } else {
                self.push_blank_removal(item);
            }
        }
    }

    /// Records that a blank block was removed, when earlier steps still refer to it.
    fn push_blank_removal(&mut self, item: BlockItem) {
        if self
            .undo_stack
            .iter()
            .any(|s| s.undo.references_block(&item.id))
        {
            self.push_undo(Undo::DeleteBlock {
                note_id: item.note_id.clone(),
                item,
            });
        }
    }

    // ------------------------------------------------------------------------
    // List / To-Do Operations
    // ------------------------------------------------------------------------

    pub fn toggle_todo(&mut self, block_id: &str) {
        if !self.active_is_editable() {
            return;
        }
        let Some(prev_checked) = self.active_block(block_id).map(|b| b.checked) else {
            return;
        };
        self.toggle_todo_target(block_id, !prev_checked);
    }

    /// Captures checkbox toggle intent at pointer-down (before any blur-flush or mid-press
    /// background refresh can re-render the checkbox). If a remote check flip occurred during
    /// this very frame's pre-input poll/blur reload before the user ever saw the updated state,
    /// preserves the pre-flip intent.
    pub fn on_checkbox_pressing(
        &mut self,
        block_id: &str,
        pressing: bool,
        want_checked: bool,
        _tx: &mut Tx,
    ) {
        if pressing {
            let effective_want = if let Some(&(pre_flip_checked, flip_seq)) =
                self.remote_checked_flips.get(block_id)
                && flip_seq == self.frame_seq
                && want_checked == pre_flip_checked
            {
                !pre_flip_checked
            } else {
                want_checked
            };
            self.pressed_checkbox = Some(PressedCheckbox {
                block_id: block_id.to_string(),
                want_checked: effective_want,
            });
        }
    }

    /// Checkbox button press with explicit pre-click intent (`want_checked`), honoring the
    /// pointer-down gesture intent when present so mid-press blurs or sync refreshes never
    /// reverse a remote completion regardless of hold duration.
    pub fn set_todo_checked(&mut self, block_id: &str, want_checked: bool) {
        if !self.active_is_editable() {
            self.pressed_checkbox = None;
            return;
        }
        let target = match self.pressed_checkbox.take() {
            Some(p) if p.block_id == block_id => p.want_checked,
            _ => want_checked,
        };
        self.toggle_todo_target(block_id, target);
    }

    fn toggle_todo_target(&mut self, block_id: &str, target_checked: bool) {
        let Some(note_id) = self.active_block(block_id).map(|b| b.note_id.clone()) else {
            return;
        };
        self.flush_pending_edits();
        if !self.active_is_editable() {
            return;
        }
        let toggled = self
            .core
            .toggle_todo_if_needed(&note_id, block_id, target_checked);
        let Some(applied) = self.landed(toggled) else {
            return;
        };
        if let Some(block) = applied {
            self.remote_checked_flips.remove(&block.id);
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            self.push_undo(Undo::ToggleTodo {
                note_id: block.note_id,
                block_id: block.id,
                prev_checked: !block.checked,
            });
        } else {
            // Already in target state remotely (or trashed/deleted): refresh without a phantom undo.
            self.reload_active_note_preserve_edits();
        }
    }

    /// `⌘Enter`: toggles the to-do being edited. A list moves a checked item away, so the caret
    /// goes on to the next open one. Returns `false` when the block isn't a to-do.
    pub fn toggle_focused_todo(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.focused_block_id.clone() else {
            return false;
        };
        if !self.active_is_editable() || self.active_block(&id).is_none_or(|b| b.block_type != "todo")
        {
            return false;
        }
        let order = self.nav_block_ids();
        self.toggle_todo(&id);
        if self.active_is_list() && self.active_block(&id).is_some_and(|b| b.checked) {
            let at = order.iter().position(|o| *o == id).unwrap_or(0);
            let next = order.get(at + 1).or_else(|| order.get(at.checked_sub(1)?));
            match next {
                Some(next) => {
                    let end = self.block_edits.get(next).map_or(0, |e| e.text.len());
                    self.focus_block_at(next, end, tx);
                }
                None => {
                    self.focused_block_id = None;
                    self.focus_quick_add(tx);
                }
            }
        }
        true
    }

    pub fn focus_quick_add(&mut self, tx: &mut Tx) {
        // Find occupies the mobile dock in place of quick-add.
        if self.window.get().mobile {
            self.find = Default::default();
        }
        tx.focus_when_shown("quick-add-input", false);
    }

    pub fn add_quick_todo(&mut self, tx: &mut Tx) {
        self.flush_pending_edits();
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        // The Add button preserves focus, so Rune won't commit the visible word on blur.
        self.quick_add_edit.finish_composition();
        let entries = quick_add_items(&self.quick_add_edit.text);
        if entries.is_empty() {
            return;
        }
        if !self.active_is_editable() {
            return;
        }
        let plan = AtomicBlockPlan {
            note_id: note_id.clone(),
            guards: vec![BlockGuard::List],
            upserts: entries.into_iter().map(|e| UpsertBlockParams {
                note_id: note_id.clone(),
                id: None,
                position: None,
                block_type: "todo".to_string(),
                content: e.content,
                checked: Some(e.checked),
                indent: Some(e.indent),
                props_json: None,
            }).collect(),
            deletes: Vec::new(),
            baseline_merge: None,
        };
        let result = self.core.apply_atomic_block_plan(&plan);
        let Some(applied) = self.landed(result) else {
            self.checkpoint_drafts();
            return;
        };
        let Some(added) = applied.map(|p| p.upserted) else {
            self.retain_quick_add(&note_id);
            self.reload_active_note_preserve_edits();
            self.show_toast("List changed on another device");
            return;
        };
        if !added.is_empty() {
            self.quick_add_edit = TextEdit::new("");
            self.quick_add_drafts.remove(&note_id);
            self.checkpoint_drafts();
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            if let Some(item) = added.iter().rev().find(|b| !b.checked).or_else(|| added.last()) {
                self.reveal_block(&item.id, tx);
            }
            self.focus_quick_add(tx);
            self.push_undo(Undo::AddQuickTodos {
                note_id,
                items: added,
            });
        }
    }

    /// Every change to quick-add. Pasted lines are a list already, so they go straight in.
    pub fn on_quick_add_changed(&mut self, tx: &mut Tx) {
        self.note_quick_add_typing(tx);
        if self.recovery.has_file() {
            self.quick_add_deadline = Some(Instant::now() + Duration::from_millis(EDIT_DEBOUNCE_MS));
            tx.wake_after(Duration::from_millis(EDIT_DEBOUNCE_MS));
        }
        if self.quick_add_edit.text.trim().contains('\n') {
            self.add_quick_todo(tx);
        }
    }

    pub fn reorder_todo_delta(&mut self, block_id: &str, delta: isize) {
        self.flush_pending_edits();
        if !self.active_is_editable() {
            return;
        }
        let Some(note) = self.active_note.as_ref() else {
            return;
        };
        let active: Vec<&BlockItem> = note
            .blocks
            .iter()
            .filter(|b| self.shows_in_open_items(b))
            .collect();
        let Some(pos) = active.iter().position(|b| b.id == block_id) else {
            return;
        };
        let target = pos as isize + delta;
        if target < 0 || (target as usize) >= active.len() {
            return;
        }
        let target = target as usize;
        let (after_id, before_id) = if delta < 0 {
            let after = target
                .checked_sub(1)
                .and_then(|i| active.get(i))
                .map(|b| b.id.clone());
            let before = active.get(target).map(|b| b.id.clone());
            (after, before)
        } else {
            let after = active.get(target).map(|b| b.id.clone());
            let before = active.get(target + 1).map(|b| b.id.clone());
            (after, before)
        };
        let prev_position = active[pos].position.clone();
        let note_id = note.id.clone();
        let moved = self
            .core
            .reorder_block(block_id, after_id.as_deref(), before_id.as_deref());
        if let Some(updated) = self.landed(moved) {
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            self.push_undo(Undo::ReorderBlock {
                note_id,
                block_id: block_id.to_string(),
                prev_position,
                after_position: updated.position,
            });
        }
    }

    pub fn clear_completed(&mut self) {
        self.flush_pending_edits();
        if !self.active_is_editable() {
            return;
        }
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        let cleared = self.core.clear_completed_atomic(&note_id);
        if let Some(items) = self.landed(cleared)
            && !items.is_empty()
        {
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            self.show_undo_toast(
                "Completed items cleared",
                Undo::ClearCompleted { note_id, items },
            );
        }
    }

    pub fn uncheck_all(&mut self) {
        self.pressed_checkbox = None;
        self.flush_pending_edits();
        if !self.active_is_editable() {
            return;
        }
        let Some(note_id) = self.active_note.as_ref().map(|n| n.id.clone()) else {
            return;
        };
        let unchecked = self.core.uncheck_all_atomic(&note_id);
        if let Some(checked_ids) = self.landed(unchecked)
            && !checked_ids.is_empty()
        {
            self.reload_active_note_preserve_edits();
            self.notify_local_change();
            self.show_undo_toast(
                "All items unchecked",
                Undo::UncheckAll {
                    note_id,
                    checked_ids,
                    prev_checked: true,
                },
            );
        }
    }

    // ------------------------------------------------------------------------
    // Command Palette (Cmd+K)
    // ------------------------------------------------------------------------

    pub fn open_palette(&mut self, tx: Option<&mut Tx>) {
        self.flush_pending_edits();
        self.close_overlays();
        self.palette_open = true;
        self.palette_edit = TextEdit::new("");
        self.on_palette_query_changed();
        if let Some(tx) = tx {
            tx.focus_when_shown("palette-input", false);
        }
    }

    pub fn close_palette(&mut self) {
        self.palette_open = false;
    }

    /// Never preselect a destructive action as the user narrows a search.
    pub fn on_palette_query_changed(&mut self) {
        self.palette_mobile = self.window.get().mobile;
        self.palette_entries = self.find_palette_entries();
        self.palette_index = if matches!(
            self.palette_entries.first(),
            Some(PaletteEntry::Command { id: "trash", .. })
        ) {
            self.palette_entries.len()
        } else {
            0
        };
    }

    /// Moves the palette selection by `delta`, wrapping, and keeps it in view.
    pub fn move_palette_selection(&mut self, delta: isize, tx: &mut Tx) {
        let len = self.palette_entries.len();
        if len == 0 {
            return;
        }
        self.palette_index = if self.palette_index >= len && delta > 0 {
            0
        } else {
            (self.palette_index as isize + delta).rem_euclid(len as isize) as usize
        };
        if self.palette_index == 0 {
            // Bring the first section's header back too.
            tx.scroll_to_y("palette-scroll", 0.0);
        } else {
            tx.scroll_into_view(format!("palette-row-{}", self.palette_index));
        }
    }

    /// Runs the entry drawn at `index`, for both clicks and Enter.
    pub fn execute_palette_index(&mut self, index: usize, tx: &mut Tx) {
        if let Some(entry) = self.palette_entries.get(index).cloned() {
            self.execute_palette_entry(entry, tx);
        } else if !self.palette_entries.is_empty() {
            // Return arms the row when the only match is destructive.
            self.palette_index = 0;
        }
    }

    fn find_palette_entries(&self) -> Vec<PaletteEntry> {
        let q = self.palette_edit.text.trim().to_string();
        let q_lower = q.to_lowercase();
        let mut entries = Vec::new();

        // 1. Every note & list outside Trash, whatever the sidebar is filtered to.
        if q.is_empty() {
            if let Ok(recent) = self.core.list_notes(&ListNotesParams::default()) {
                entries.extend(
                    recent
                        .into_iter()
                        .filter(|n| !n.trashed)
                        .take(PALETTE_RECENT_NOTES)
                        .map(|note| {
                            PaletteEntry::Note(SearchHit {
                                note,
                                score: 0,
                                snippet: String::new(),
                                block_id: String::new(),
                            })
                        }),
                );
            }
        } else if let Ok(hits) = self.core.search_notes(&q, Some(PALETTE_SEARCH_LIMIT)) {
            entries.extend(
                hits.into_iter()
                    .filter(|h| !h.note.trashed)
                    .map(|h| PaletteEntry::Note(show_match(h, &q))),
            );
        }

        // 2. Matching #tags
        let tag_query = q_lower.trim_start_matches('#');
        let tag_limit = if q.is_empty() {
            PALETTE_TOP_TAGS
        } else {
            usize::MAX
        };
        entries.extend(
            self.tags
                .iter()
                .filter(|tc| tc.tag.contains(tag_query))
                .take(tag_limit)
                .cloned()
                .map(PaletteEntry::Tag),
        );

        // 3. Quick commands
        for (id, label, shortcut, aliases) in self.palette_commands() {
            if q_lower.is_empty()
                || label.to_lowercase().contains(&q_lower)
                || aliases.contains(&q_lower)
            {
                entries.push(PaletteEntry::Command {
                    id,
                    label,
                    shortcut,
                });
            }
        }
        entries
    }

    /// `(id, label, shortcut, other words that find it)` for all that can be done right now.
    fn palette_commands(&self) -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
        let mut commands = vec![
            ("new_note", "New Note", "⌘N", "create"),
            ("new_list", "New List", "⌘⇧L", "create shopping todo to-do"),
        ];
        let visible = !self.window.get().mobile || self.mobile_pane == MobilePane::Editor;
        if let Some(note) = self.active_note.as_ref().filter(|_| visible) {
            if !note.trashed {
                let pin = if note.pinned { "Unpin Note" } else { "Pin Note" };
                let convert = if note.kind == "list" {
                    "Convert to Note"
                } else {
                    "Convert to List"
                };
                commands.push(("toggle_pin", pin, "", "favorite"));
                commands.push(("toggle_kind", convert, "", "shopping todo to-do"));
            }
            commands.push(("copy_markdown", "Copy Markdown", "", "export"));
            commands.push(("find", if note.kind == "list" { "Find in List" } else { "Find in Note" }, "⌘F", "search"));
        }
        commands.extend([
            ("go_all", "Go to All Notes", "⌘1", ""),
            ("go_lists", "Go to Lists", "⌘2", "shopping todo to-do"),
            ("go_trash", "Go to Trash", "⌘3", "deleted"),
        ]);
        if visible && self.active_is_editable() {
            commands.push(("trash", "Move to Trash", "⌘⌫", "delete remove"));
        }
        if !self.window.get().mobile {
            commands.push(("toggle_sidebar", "Toggle Sidebar", "⌘\\", "hide show"));
        }
        commands.extend([
            ("toggle_theme", "Toggle Light / Dark Theme", "⌘⇧D", "appearance"),
            ("system_theme", "Use System Theme", "", "appearance auto"),
            ("sync_settings", "Sync Settings & Pairing", "⌘,", ""),
        ]);
        match &self.update_status {
            UpdateStatus::ReadyToInstall { .. } => {
                commands.push((
                    "install_update",
                    "Restart to Install Update",
                    "",
                    "upgrade version latest",
                ));
            }
            UpdateStatus::Available { .. } => {
                commands.push((
                    "install_update",
                    "Download Latest Update",
                    "",
                    "upgrade version latest",
                ));
            }
            _ => {}
        }
        commands.push((
            "check_updates",
            "Check for Updates",
            "",
            "upgrade version latest",
        ));
        commands
    }

    /// Puts the caret in the open note: at `query` in the block that matched, or at its start.
    fn focus_match(&mut self, block_id: &str, query: &str, tx: &mut Tx) {
        let caret = self.mark_search_hit(block_id, query, tx);
        if self.window.get().mobile || !self.active_is_editable() {
            tx.blur();
            return;
        }
        if !self.active_is_list() {
            self.doc_edit.set_caret(caret);
            self.doc_focused = true;
            tx.focus_when_shown("note-doc-input", false);
            return;
        }
        if let Some(block) = self.active_block(block_id).cloned() {
            if self.nav_block_ids().iter().any(|id| id == block_id) {
                self.focus_block_at(block_id, caret, tx);
                return;
            }
            if block.block_type == "todo" && block.checked {
                tx.blur();
                return;
            }
        }
        self.focus_quick_add(tx);
    }

    pub fn execute_palette_entry(&mut self, entry: PaletteEntry, tx: &mut Tx) {
        // A resize or external change may invalidate a row between drawing it and
        // the Return/click handler. Never run a command on a hidden selection.
        if let PaletteEntry::Command { id, label, .. } = &entry
            && !self.palette_commands().iter().any(|(key, name, ..)| key == id && name == label)
        {
            self.on_palette_query_changed();
            return;
        }
        self.palette_open = false;
        match entry {
            PaletteEntry::Note(hit) => {
                self.filter_mode = FilterMode::All;
                self.selected_tag = None;
                self.reset_search();
                self.refresh_lists();
                self.select_note(&hit.note.id);
                if self.active_note.as_ref().is_some_and(|n| n.id == hit.note.id) {
                    let query = self.palette_edit.text.clone();
                    self.focus_match(&hit.block_id, &query, tx);
                }
            }
            PaletteEntry::Tag(tc) => {
                self.filter_mode = FilterMode::All;
                self.selected_tag = Some(tc.tag);
                self.reset_search();
                tx.motion_curve(crate::ui::sidebar_motion());
                self.set_sidebar_open(true);
                self.refresh_lists();
                self.reconcile_active();
                if self.window.get().mobile {
                    self.return_to_list();
                }
                self.mobile_pane = MobilePane::List;
            }
            PaletteEntry::Command { id, .. } => match id {
                "new_note" => self.create_new_note("note", Some(tx)),
                "new_list" => self.create_new_note("list", Some(tx)),
                "toggle_pin" => self.toggle_pin_active(),
                "toggle_kind" => self.toggle_kind_active(),
                "copy_markdown" => self.export_active_markdown(tx),
                "find" => self.open_find(tx),
                "trash" => self.trash_active(),
                "go_all" => self.go_to_filter(FilterMode::All),
                "go_lists" => self.go_to_filter(FilterMode::Lists),
                "go_trash" => self.go_to_filter(FilterMode::Trash),
                "toggle_sidebar" => {
                    tx.motion_curve(crate::ui::sidebar_motion());
                    self.toggle_sidebar();
                }
                "toggle_theme" => self.toggle_theme(),
                "system_theme" => self.use_system_theme(),
                "sync_settings" => self.open_sync_modal(),
                "install_update" => self.apply_or_open_update(tx),
                "check_updates" => self.check_for_updates(),
                _ => {}
            },
        }
    }

    // ------------------------------------------------------------------------
    // Sync Pairing Modal & Deep-Link Handling (`bloodnotes://pair`)
    // ------------------------------------------------------------------------

    pub fn open_sync_modal(&mut self) {
        self.flush_pending_edits();
        self.close_overlays();
        let keep_draft = self.sync_draft_dirty();
        if let Ok(cfg) = self.core.sync_get_config() {
            self.sync_config = cfg;
            if !keep_draft {
                self.discard_sync_draft();
            }
        }
        if let Some(worker) = &self.sync_worker {
            self.sync_status = worker.status();
        }
        self.sync_modal_open = true;
    }

    pub fn close_sync_modal(&mut self) {
        self.sync_modal_open = false;
        self.sync_form_error = None;
        self.pending_pair = None;
    }

    pub fn sync_draft_dirty(&self) -> bool {
        !self.sync_pair_edit.text.is_empty()
            || self.sync_url_edit.text != self.sync_config.server_url
            || self.sync_token_edit.text != self.sync_config.auth_token
    }

    pub fn discard_sync_draft(&mut self) {
        self.sync_pair_edit = TextEdit::new("").secure();
        self.sync_url_edit = TextEdit::new(self.sync_config.server_url.clone());
        self.sync_token_edit = TextEdit::new(self.sync_config.auth_token.clone()).secure();
        self.sync_form_error = None;
    }

    fn sync_is_refused(&mut self) -> bool {
        if self.is_temporary_session {
            self.sync_form_error =
                Some("Sync is off. Copy your work before restarting Blood Notes.".into());
        }
        self.is_temporary_session
    }

    pub fn save_sync_config(&mut self) {
        self.submit_sync_form(SyncAction::Save);
    }

    pub fn trigger_sync_now(&mut self) {
        self.submit_sync_form(SyncAction::SyncNow);
    }

    pub fn apply_pasted_pairing_uri(&mut self) {
        self.submit_sync_form(SyncAction::Pair);
    }

    fn submit_sync_form(&mut self, action: SyncAction) {
        if self.pending_pair.is_some() || self.sync_is_refused() {
            return;
        }
        self.sync_form_error = None;
        let pasted = self.sync_pair_edit.text.trim();
        let url = self.sync_url_edit.text.trim();
        let token = self.sync_token_edit.text.trim();
        // A pasted link always takes precedence over the manual fields.
        let is_link = url.get(..11).is_some_and(|scheme| scheme.eq_ignore_ascii_case("bloodnotes:"));
        if !pasted.is_empty() || is_link {
            let uri = if pasted.is_empty() { url } else { pasted };
            self.review_link(parse_pairing_uri(uri), action);
        } else if action == SyncAction::Pair && url.is_empty() && token.is_empty() {
            self.sync_form_error = Some("Paste a pairing URI first.".into());
        } else if let Err(message) = validate_sync_config(url, token) {
            self.sync_form_error = Some(message.into());
        } else {
            let pair = PairingConfig {
                server_url: url.into(),
                auth_token: token.into(),
            };
            // Only an exact match with the current saved destination can skip review.
            let Ok(saved) = self.core.sync_get_config() else {
                self.sync_form_error = Some("Couldn’t read sync settings. Try again.".into());
                return;
            };
            self.sync_config = saved;
            if self.sync_config.server_url != url || self.sync_config.auth_token != token {
                self.review_pair(pair, action);
            } else {
                self.persist_sync_config(&pair, action);
            }
        }
    }

    /// Only share the saved pair, never a draft host with another server's token.
    pub fn pairing_uri(&self) -> Option<String> {
        if self.sync_draft_dirty() || self.pending_pair.is_some() || self.is_temporary_session {
            return None;
        }
        let url = self.sync_config.server_url.trim();
        let tok = self.sync_config.auth_token.trim();
        validate_sync_config(url, tok).ok()?;
        Some(format_pairing_uri(url, tok))
    }

    /// Only the explicit copy action should expose the complete URI.
    pub fn pairing_uri_display(&self) -> Option<String> {
        let uri = self.pairing_uri()?;
        let (head, _) = uri.split_once("&token=")?;
        Some(format!("{head}&token=••••••••"))
    }

    pub fn copy_pairing_uri(&mut self, tx: &mut Tx) {
        let Some(uri) = self.pairing_uri() else {
            return;
        };
        tx.copy(uri);
        self.show_toast("Pairing URI copied");
    }

    /// Links can come from any page. They can open a review but never commit settings.
    pub fn handle_open_url(&mut self, url: &str) {
        let url = url.trim();
        // The parser accepts the scheme in any letter case, and so does this.
        if !url.get(..17).is_some_and(|start| start.eq_ignore_ascii_case("bloodnotes://pair")) {
            return;
        }
        self.open_sync_modal();
        if !self.sync_is_refused() {
            self.review_link(parse_pairing_uri(url), SyncAction::OpenLink);
        }
    }

    fn review_link(&mut self, parsed: Result<PairingConfig, String>, action: SyncAction) {
        let Ok(pair) = parsed else {
            self.sync_form_error =
                Some("Use a pairing URI with an HTTP(S) server URL and token.".into());
            return;
        };
        if let Err(message) = validate_sync_config(&pair.server_url, &pair.auth_token) {
            self.sync_form_error = Some(message.into());
            return;
        }
        self.review_pair(pair, action);
    }

    fn review_pair(&mut self, pair: PairingConfig, action: SyncAction) {
        self.pending_pair = Some(pair);
        self.pending_pair_action = action;
        self.sync_form_error = None;
    }

    pub fn request_disconnect(&mut self) {
        if self.pending_pair.is_some() || self.sync_is_refused() {
            return;
        }
        let pair = PairingConfig {
            server_url: self.sync_config.server_url.clone(),
            auth_token: self.sync_config.auth_token.clone(),
        };
        if !pair.server_url.is_empty() || !pair.auth_token.is_empty() {
            self.review_pair(pair, SyncAction::Disconnect);
        }
    }

    pub fn reviewing_disconnect(&self) -> bool {
        self.pending_pair.is_some() && self.pending_pair_action == SyncAction::Disconnect
    }

    /// What the pairing confirmation asks, and the button that agrees.
    pub fn pending_pair_prompt(&self) -> Option<(String, &'static str)> {
        let url = &self.pending_pair.as_ref()?.server_url;
        let new = url_host(url);
        let current = url_host(&self.sync_config.server_url);
        Some(if self.reviewing_disconnect() {
            ("Disconnect this device?".into(), "Disconnect")
        } else if current.is_empty() {
            (format!("Pair with {new}?"), "Pair")
        } else if self.sync_config.server_url == *url {
            (format!("Replace the saved token for {new}?"), "Replace")
        } else if current == new {
            (format!("Change the sync URL for {new}?"), "Replace")
        } else {
            (format!("Replace {current} with {new}?"), "Replace")
        })
    }

    pub fn confirm_pending_pair(&mut self) {
        if self.sync_is_refused() {
            return;
        }
        if self.reviewing_disconnect() {
            self.disconnect_sync();
        } else if let Some(pair) = self.pending_pair.clone() {
            self.persist_sync_config(&pair, self.pending_pair_action);
        }
    }

    /// Return to the draft for in-app review. OS links opened a standalone dialog.
    pub fn cancel_pending_pair(&mut self) {
        if self.pending_pair.take().is_some() && self.pending_pair_action != SyncAction::OpenLink {
            self.sync_form_error = None;
        } else {
            self.close_sync_modal();
        }
    }

    fn disconnect_sync(&mut self) {
        // Stop sending changes even if the local note store has a pending write.
        let Ok(saved) = self.core.sync_patch_config(Some(""), Some(""), None, Some(0)) else {
            self.sync_form_error = Some("Couldn’t disconnect. Try again.".into());
            return;
        };
        self.sync_config = saved;
        self.pending_pair = None;
        self.discard_sync_draft();
        if let Some(worker) = &self.sync_worker {
            worker.notify_config_changed();
        }
        self.sync_status = SyncStatus::Unconfigured;
        self.show_toast("Disconnected. Notes kept on this device.");
    }

    fn persist_sync_config(&mut self, pair: &PairingConfig, action: SyncAction) {
        if self.flush_pending_edits_checked()
            || self.has_unsaved_edits()
            || self.save_error.is_some()
        {
            self.sync_form_error = Some("Resolve unsaved note changes before syncing.".into());
            return;
        }
        let Ok(saved) = self.core.sync_patch_config(
            Some(&pair.server_url),
            Some(&pair.auth_token),
            None,
            None,
        ) else {
            self.sync_form_error = Some("Couldn’t save sync settings. Try again.".into());
            return;
        };
        // An incoming link is independent of anything typed in the settings form.
        let keep_draft = action == SyncAction::OpenLink && self.sync_draft_dirty();
        self.sync_config = saved;
        self.pending_pair = None;
        self.sync_form_error = None;
        if keep_draft {
            self.show_toast("Paired. Your unsaved setup is still in the form.");
        } else {
            self.discard_sync_draft();
            self.show_toast("Sync settings saved");
        }
        if let Some(worker) = &self.sync_worker {
            // A config change already forces an immediate HTTP sync and WS reconnect.
            worker.notify_config_changed();
            self.sync_status = SyncStatus::Syncing;
        } else if action == SyncAction::SyncNow {
            self.sync_status = match self.sync_demo_now() {
                Ok(()) => SyncStatus::Synced {
                    last_sync_ms: now_ms(),
                    server_seq: self.sync_config.last_server_seq,
                },
                Err(reason) => SyncStatus::Offline { reason },
            };
        }
    }

    /// Local-only demo/test fallback when the background worker is disabled.
    fn sync_demo_now(&mut self) -> Result<(), String> {
        let payload = self.core.sync_prepare_push()?;
        let op_ids: Vec<String> = payload.ops.into_iter().map(|o| o.op_id).collect();
        let next_seq = self.sync_config.last_server_seq + op_ids.len() as i64;
        self.core.sync_apply_pull(next_seq, &op_ids, &[])?;
        self.sync_config = self.core.sync_get_config()?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncAction {
    OpenLink,
    Disconnect,
    Pair,
    Save,
    SyncNow,
}

/// Sync appends paths for HTTP and WebSocket requests. Only accept an unambiguous
/// base URL, with no embedded credentials, query, fragment or hidden host delimiters.
fn validate_sync_config(url: &str, token: &str) -> Result<(), &'static str> {
    if url.is_empty() && token.is_empty() {
        return Err("Enter a server URL and bearer token first");
    }
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else {
        return Err("Enter a server URL starting with https:// or http://.");
    };
    if !rest.is_ascii() || rest.contains(['<', '>', '"', '{', '}', '`']) {
        return Err("Use an ASCII hostname and URL-encoded path.");
    }
    if rest.contains(['?', '#', '\\']) || rest.chars().any(char::is_control) {
        return Err("Use a server URL without a query, fragment or backslash.");
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return Err("Remove the username and password from the server URL.");
    }
    let (host, port) = if authority.ends_with(']') {
        (authority, None)
    } else {
        authority.rsplit_once(':').map_or((authority, None), |(host, port)| (host, Some(port)))
    };
    if let Some(port) = port
        && !port.parse::<u16>().is_ok_and(|n| n > 0 && !port.starts_with('+'))
    {
        return Err("Enter a server port from 1 to 65535.");
    }
    let valid_host = if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        ip.parse::<std::net::Ipv6Addr>().is_ok()
    } else if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        host.parse::<std::net::Ipv4Addr>().is_ok()
    } else {
        let domain = host.strip_suffix('.').unwrap_or(host);
        domain.len() <= 253 && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    };
    if !valid_host {
        return Err("Enter a valid server hostname or IP address.");
    }
    if token.is_empty() {
        return Err("Enter the bearer token for this server.");
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) || token.starts_with("bloodnotes:") {
        return Err("Enter just the bearer token, without spaces or a pairing URI.");
    }
    Ok(())
}

/// Derives a Note's stored title from the first non-empty line of its first non-empty block
/// (UpNote-style unified headline: Block 0 is not a separate field).
pub fn derived_note_title(note: &NoteDetail, edits: &HashMap<String, TextEdit>) -> String {
    for blk in &note.blocks {
        if blk.block_type == "divider" {
            continue;
        }
        let raw = edits
            .get(&blk.id)
            .map(|e| e.text.as_str())
            .unwrap_or(blk.content.as_str());
        for line in raw.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(160).collect();
            }
        }
    }
    String::new()
}

/// Whether nothing is written in a note: no title, no text, no divider.
fn is_blank(note: &NoteDetail) -> bool {
    note.title.trim().is_empty()
        && note
            .blocks
            .iter()
            .all(|b| b.block_type != "divider" && b.content.trim().is_empty())
}

fn is_item(block_type: &str) -> bool {
    matches!(block_type, "todo" | "bullet" | "numbered")
}

/// Whether two versions of a block read the same, wherever they are.
fn same_text(a: &BlockItem, b: &BlockItem) -> bool {
    a.block_type == b.block_type
        && a.content == b.content
        && a.checked == b.checked
        && a.indent == b.indent
}

fn first(ids: Vec<String>) -> Option<String> {
    ids.into_iter().next()
}

/// The part of `new` that was inserted into `old`, given the caret after inserting it.
fn inserted_range(old: &str, new: &str, caret: usize) -> (usize, usize) {
    let shared = |a: &str, b: &str| -> usize {
        a.chars()
            .zip(b.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum()
    };
    let tail = match new.get(caret..) {
        Some(tail) if old.ends_with(tail) => tail.len(),
        _ => old
            .chars()
            .rev()
            .zip(new.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum(),
    };
    let end = new.len() - tail;
    (shared(&old[..old.len() - tail], &new[..end]), end)
}

struct QuickAddItem {
    content: String,
    checked: bool,
    indent: i64,
}

/// The items typed or pasted into quick-add: one per line, preserving parsed checklist hierarchy
/// and completion state when pasting multiple lines.
fn quick_add_items(text: &str) -> Vec<QuickAddItem> {
    let pasted = text.contains('\n');
    if !pasted {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        return vec![QuickAddItem {
            content: trimmed.to_string(),
            checked: false,
            indent: 0,
        }];
    }
    text.lines()
        .filter_map(|raw| {
            let leading_spaces = raw.bytes().take_while(|&b| b == b' ').count();
            let indent = (leading_spaces / 2).min(3) as i64;
            let mut line = raw.trim();
            if line.is_empty() {
                return None;
            }
            for bullet in ["- ", "* ", "• "] {
                if let Some(rest) = line.strip_prefix(bullet) {
                    line = rest.trim_start();
                    break;
                }
            }
            let mut checked = false;
            if let Some(rest) = line
                .strip_prefix("[x]")
                .or_else(|| line.strip_prefix("[X]"))
            {
                checked = true;
                line = rest.trim_start();
            } else if let Some(rest) = line
                .strip_prefix("[ ]")
                .or_else(|| line.strip_prefix("[]"))
            {
                line = rest.trim_start();
            }
            if matches!(line, "" | "-" | "*" | "•") {
                return None;
            }
            Some(QuickAddItem {
                content: line.to_string(),
                checked,
                indent,
            })
        })
        .collect()
}

/// Tags in the current view, ordered by count then name just like the store.
fn tag_counts<'a>(notes: impl Iterator<Item = &'a NoteSummary>) -> Vec<TagCount> {
    let mut counts = HashMap::new();
    for tag in notes.flat_map(|n| &n.tags) {
        *counts.entry(tag).or_insert(0) += 1;
    }
    let mut tags: Vec<_> = counts
        .into_iter()
        .map(|(tag, count)| TagCount { tag: tag.clone(), count })
        .collect();
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
    tags
}

/// Byte offset in `text` of the first place a word of `query` appears, ignoring case.
fn find_word(text: &str, query: &str) -> Option<usize> {
    crate::find::first_word(text, query).map(|range| range.start)
}

/// Characters of a match's text shown ahead of the matching word.
const SNIPPET_LEAD: usize = 24;

/// Readies a search result for its row: the text around the match on one line, or no text when
/// the title is what matched.
fn show_match(mut hit: SearchHit, query: &str) -> SearchHit {
    let line = hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    let at = find_word(&line, query);
    if hit.block_id.is_empty() || (at.is_none() && find_word(&hit.note.title, query).is_some()) {
        hit.block_id.clear();
        hit.snippet.clear();
        return hit;
    }
    let before = &line[..at.unwrap_or(0)];
    let start = before
        .char_indices()
        .rev()
        .nth(SNIPPET_LEAD)
        .map_or(0, |(i, _)| {
            // From the next whole word.
            before[i..].find(' ').map_or(before.len(), |space| i + space + 1)
        });
    hit.snippet = if start > 0 {
        format!("…{}", &line[start..])
    } else {
        line
    };
    hit
}

/// The host, and port if any, a server URL points at.
fn url_host(url: &str) -> &str {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    // What comes before an `@` is a user name, however much it looks like a host.
    authority.rsplit('@').next().unwrap_or("")
}

pub fn block_input_key(block_id: &str) -> String {
    format!("block-input-{block_id}")
}

/// Detects live Markdown prefix shortcuts typed at the start of a paragraph block.
pub fn detect_markdown_shortcut(input: &str) -> Option<(&'static str, &str, bool)> {
    if let Some(rest) = input.strip_prefix("### ") {
        return Some(("h3", rest, false));
    }
    if let Some(rest) = input.strip_prefix("## ") {
        return Some(("h2", rest, false));
    }
    if let Some(rest) = input.strip_prefix("# ") {
        return Some(("h1", rest, false));
    }
    if let Some(rest) = input
        .strip_prefix("[] ")
        .or_else(|| input.strip_prefix("[ ] "))
    {
        return Some(("todo", rest, false));
    }
    if let Some(rest) = input
        .strip_prefix("[x] ")
        .or_else(|| input.strip_prefix("[X] "))
    {
        return Some(("todo", rest, true));
    }
    if let Some(rest) = input
        .strip_prefix("- ")
        .or_else(|| input.strip_prefix("* "))
    {
        return Some(("bullet", rest, false));
    }
    if let Some(rest) = input.strip_prefix("1. ") {
        return Some(("numbered", rest, false));
    }
    if let Some(rest) = input.strip_prefix("> ") {
        return Some(("quote", rest, false));
    }
    if input == "---" {
        return Some(("divider", "", false));
    }
    if let Some(rest) = input.strip_prefix("```") {
        return Some(("code", rest.trim_start(), false));
    }
    None
}

/// Byte length of `text` to show while its field is at rest: everything before the trailing
/// `#tag` tokens that `tags` (the note's header pills) already shows. Text that is nothing but
/// tags is kept whole, so a block never looks empty.
pub fn resting_text_len(text: &str, tags: &[String]) -> usize {
    let mut len = text.trim_end().len();
    loop {
        let head = &text[..len];
        let start = head
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + head[i..].chars().next().map_or(1, char::len_utf8));
        let redundant = head[start..]
            .strip_prefix('#')
            .is_some_and(|tag| tags.iter().any(|t| t.eq_ignore_ascii_case(tag)));
        if !redundant {
            break;
        }
        len = head[..start].trim_end().len();
        if len == 0 {
            return text.len();
        }
    }
    if len == text.trim_end().len() {
        text.len()
    } else {
        len
    }
}

/// A code block's language from `props_json` (`{"lang": "rust"}`), or `"code"`.
pub fn code_language(props_json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(props_json)
        .ok()
        .and_then(|v| v.get("lang")?.as_str().map(|l| l.trim().to_lowercase()))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "code".to_string())
}
