//! Recovery drafts stay local to the database until the user restores a copy.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Draft {
    source: String,
    kind: String,
    title: String,
    blocks: Vec<NewBlockInput>,
    /// Fields a newer version wrote. They go back into the file untouched.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Draft {
    pub fn markdown(&self) -> String {
        // A rich note already includes its headline in the stored blocks. Use
        // them directly so separate code fences and their languages stay intact.
        if self.kind == "note" {
            return crate::doc::note_markdown(&self.title, &self.blocks);
        }
        let body = crate::doc::blocks_to_markdown(&self.blocks);
        if self.title.trim().is_empty() {
            body
        } else {
            format!("# {}\n\n{body}", self.title)
        }
    }
}

#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
struct LocalFile {
    drafts: Vec<Draft>,
    quick_add: HashMap<String, String>,
    /// Text a window could not save yet, by window. It is that window's until it saves
    /// or the app is launched again, and then it becomes a draft.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unsaved: BTreeMap<String, Vec<Draft>>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Default)]
pub(crate) struct Recovery {
    path: Option<PathBuf>,
    last_written: LocalFile,
    /// The unfinished list items this window held at its last checkpoint. A difference
    /// from them is this window's own change. The file can also hold another window's.
    own_quick_add: HashMap<String, String>,
    /// Names this window in the file's `unsaved`.
    window: String,
    /// Unsaved text other windows left behind, turned into drafts at launch.
    claimed: BTreeMap<String, Vec<Draft>>,
    /// Held while this window's unsaved text is in the file. See [`window_lock`].
    alive: Option<fs::File>,
    pub drafts: Vec<Draft>,
    pub review: Option<usize>,
    pub confirm_discard: bool,
    pub quit_prompt: bool,
    pub confirm_quit: bool,
    pub pending_exit: Option<ExitAction>,
    pub write_failed: bool,
    pub unreadable: bool,
}

impl Recovery {
    pub fn has_file(&self) -> bool {
        self.path.is_some()
    }

    pub fn needs_attention(&self) -> bool {
        !self.drafts.is_empty() || self.write_failed || self.unreadable
    }

    pub fn open(&self) -> bool {
        self.review.is_some() || self.quit_prompt || self.pending_exit.is_some()
    }

    pub fn close(&mut self) {
        self.review = None;
        self.confirm_discard = false;
        self.quit_prompt = false;
        self.confirm_quit = false;
        self.pending_exit = None;
    }

    /// What the end of the process does: this window's unsaved text is left behind.
    #[cfg(test)]
    pub fn end_session(&mut self) {
        self.alive = None;
    }

    pub fn backed_up(&self) -> bool {
        self.path.is_some() && !self.write_failed && !self.unreadable
    }
}

/// A window holds a lock on this file while its unsaved text is in the drafts file.
/// The lock ends with the process however it ends, so a later launch can tell text a
/// window left behind from text a running window still owns.
fn window_lock(path: &Path, window: &str) -> Option<PathBuf> {
    let plain = !window.is_empty() && window.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| path.with_extension(format!("{window}.lock")))
}

fn window_alive(path: &Path, window: &str) -> bool {
    let Some(lock) = window_lock(path, window) else {
        return false;
    };
    let file = match fs::File::open(&lock) {
        Ok(file) => file,
        // Only a missing file says the window is gone. Anything else says nothing.
        Err(e) => return e.kind() != io::ErrorKind::NotFound,
    };
    match file.try_lock() {
        Ok(()) => {}
        // Where files can't be locked, no window could hold one either.
        Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {}
        Err(_) => return true,
    }
    let _ = fs::remove_file(lock);
    false
}

// Replace in the same directory. Never truncate a known-good file on a short write.
fn replace_file(path: &Path, data: &LocalFile) -> io::Result<()> {
    if data.drafts.is_empty()
        && data.quick_add.is_empty()
        && data.unsaved.is_empty()
        && data.extra.is_empty()
    {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), now_ms()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec(data)?)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

impl AppState {
    pub(crate) fn retry_draft_file(&mut self) {
        if self.recovery.unreadable
            && let Some(path) = self.recovery.path.clone()
        {
            self.recovery.unreadable = false;
            let drafts = std::mem::take(&mut self.recovery.drafts);
            let quick_add = std::mem::take(&mut self.quick_add_drafts);
            let active = std::mem::take(&mut self.quick_add_edit);
            self.attach_recovery(path);
            if !active.text.is_empty() || active.preedit().is_some() {
                if self.quick_add_edit.text != active.text
                    && let Some(id) = self.active_note.as_ref().map(|n| n.id.clone())
                {
                    let old = std::mem::take(&mut self.quick_add_edit);
                    self.keep_items(&id, self.title_edit.text.clone(), &old.text);
                }
                self.quick_add_edit = active;
            }
            for (id, current) in quick_add {
                if let Some(old) = self.quick_add_drafts.remove(&id)
                    && old != current
                {
                    let title = self
                        .core
                        .get_note(&id)
                        .map_or_else(|_| "Recovered items".to_string(), |n| n.title);
                    self.keep_items(&id, title, &old);
                }
                self.quick_add_drafts.insert(id, current);
            }
            for draft in drafts {
                if !self.recovery.drafts.contains(&draft) {
                    self.recovery.drafts.push(draft);
                }
            }
        }
        self.checkpoint_drafts();
    }

    pub(crate) fn attach_recovery(&mut self, path: PathBuf) {
        self.recovery.path = Some(path.clone());
        let data = match fs::read(&path).and_then(|b| Ok(serde_json::from_slice::<LocalFile>(&b)?))
        {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) => {
                // Don't replace a file we couldn't read with an empty set of drafts.
                eprintln!("[blood-notes] couldn't read recovery drafts: {e}");
                self.recovery.unreadable = true;
                return;
            }
        };
        self.quick_add_drafts = data.quick_add.clone();
        if let Some(active) = &self.active_note
            && active.kind == "list"
            && !active.trashed
            && let Some(text) = self.quick_add_drafts.remove(&active.id)
        {
            let end = text.len();
            self.quick_add_edit = TextEdit::new(text);
            self.quick_add_edit.set_caret(end);
        }
        self.recovery.drafts = data.drafts.clone();
        // A running window's unsaved text is still that window's.
        let left_behind: BTreeMap<String, Vec<Draft>> = data
            .unsaved
            .iter()
            .filter(|(window, _)| !window_alive(&path, window))
            .map(|(window, drafts)| (window.clone(), drafts.clone()))
            .collect();
        for draft in left_behind.values().flatten() {
            if !self.recovery.drafts.contains(draft) {
                self.recovery.drafts.push(draft.clone());
            }
        }
        self.recovery.claimed = left_behind;
        self.recovery.own_quick_add = self.local_quick_add();
        self.recovery.last_written = data;
        if !self.quick_add_drafts.is_empty() {
            self.refresh_lists();
        }
    }

    /// Take the local version before replacing the editor with a different device's version.
    fn local_draft(&self, id: &str) -> Draft {
        if let Some(p) = self.pending_docs.get(id) {
            return Draft {
                source: id.into(),
                kind: "note".into(),
                title: p.title.clone(),
                blocks: p.blocks.clone(),
                extra: Default::default(),
            };
        }
        let note = self
            .active_note
            .as_ref()
            .filter(|n| n.id == id)
            .cloned()
            .or_else(|| self.core.get_note(id).ok());
        let title = self
            .pending_titles
            .get(id)
            .map(|p| p.title.clone())
            .or_else(|| note.as_ref().map(|n| n.title.clone()))
            .unwrap_or_default();
        let mut blocks = note.map(|n| n.blocks).unwrap_or_default();
        for p in self
            .pending_blocks
            .values()
            .filter(|p| p.block.note_id == id)
        {
            if let Some(b) = blocks.iter_mut().find(|b| b.id == p.block.id) {
                b.content = p.content.clone();
            } else {
                blocks.push(BlockItem {
                    content: p.content.clone(),
                    ..p.block.clone()
                });
            }
        }
        Draft {
            source: id.into(),
            kind: "list".into(),
            title,
            blocks: blocks
                .into_iter()
                .map(|b| NewBlockInput {
                    block_type: b.block_type,
                    content: b.content,
                    checked: b.checked,
                    indent: b.indent,
                    props_json: b.props_json,
                })
                .collect(),
            extra: Default::default(),
        }
    }

    pub(super) fn retain_conflict(&mut self, id: &str) {
        if self.pending_for(id) {
            let draft = self.local_draft(id);
            if !self.recovery.drafts.contains(&draft) {
                self.recovery.drafts.push(draft);
            }
            self.checkpoint_drafts();
        }
    }

    /// Another device deleted the open note for good while this one still had unsaved text.
    /// What is on screen becomes a draft that stays on this device until it is reviewed.
    pub(super) fn keep_detached_draft(&mut self) -> bool {
        self.quick_add_edit.finish_composition();
        let Some(note) = self.take_detached() else {
            return false;
        };
        let mut blocks: Vec<NewBlockInput> = note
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
        // An item typed but not added yet comes along.
        let typed = std::mem::take(&mut self.quick_add_edit).text.clone();
        self.quick_add_drafts.remove(&note.id);
        blocks.extend(quick_add_items(&typed).into_iter().map(|item| NewBlockInput {
            checked: item.checked,
            indent: item.indent,
            ..NewBlockInput::typed("todo", item.content)
        }));
        let draft = Draft {
            source: note.id,
            kind: note.kind,
            title: note.title,
            blocks,
            extra: Default::default(),
        };
        if !self.recovery.drafts.contains(&draft) {
            self.recovery.drafts.push(draft);
        }
        self.checkpoint_drafts();
        true
    }

    /// There is no longer an editable list to receive these items. Keep the
    /// submitted lines in Review without touching the other device's version.
    pub(super) fn retain_quick_add(&mut self, id: &str) {
        self.quick_add_edit.finish_composition();
        let edit = std::mem::take(&mut self.quick_add_edit);
        self.keep_items(id, self.title_edit.text.clone(), &edit.text);
        self.quick_add_drafts.remove(id);
        self.checkpoint_drafts();
    }

    fn keep_items(&mut self, id: &str, title: String, text: &str) {
        let items = quick_add_items(text);
        if items.is_empty() {
            return;
        }
        let draft = Draft {
            source: id.to_owned(),
            kind: "list".into(),
            title,
            blocks: items
                .into_iter()
                .map(|item| NewBlockInput {
                    checked: item.checked,
                    indent: item.indent,
                    ..NewBlockInput::typed("todo", item.content)
                })
                .collect(),
            extra: Default::default(),
        };
        if !self.recovery.drafts.contains(&draft) {
            self.recovery.drafts.push(draft);
        }
    }

    /// An inactive list can be converted or deleted while this device is away.
    /// Use the already-loaded, unfiltered library so a search cannot strand its draft.
    pub(super) fn recover_missing_lists(&mut self, live: &[NoteSummary], trash: &[NoteSummary]) {
        let missing: Vec<_> = self
            .quick_add_drafts
            .keys()
            .filter(|id| {
                !live
                    .iter()
                    .any(|note| &note.id == *id && note.kind == "list")
            })
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        for id in missing {
            let Some(text) = self.quick_add_drafts.remove(&id) else {
                continue;
            };
            let title = live
                .iter()
                .chain(trash)
                .find(|n| n.id == id)
                .map_or_else(|| "Recovered items".to_string(), |n| n.title.clone());
            self.keep_items(&id, title, &text);
            if self.active_note.as_ref().is_some_and(|n| n.id == id)
                && self.quick_add_edit.text == text
            {
                self.quick_add_edit = TextEdit::new("");
            }
        }
        self.checkpoint_drafts();
    }

    fn pending_drafts(&self) -> impl Iterator<Item = Draft> + '_ {
        self.pending_docs
            .keys()
            .chain(self.pending_titles.keys())
            .chain(self.pending_blocks.values().map(|p| &p.block.note_id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|id| self.local_draft(id))
    }

    pub(crate) fn copy_unsaved(&mut self, tx: &mut Tx) {
        let docs = self
            .pending_drafts()
            .map(|draft| draft.markdown())
            .collect::<Vec<_>>();
        if !docs.is_empty() {
            tx.copy(docs.join("\n\n---\n\n"));
            self.show_toast("Unsaved changes copied as Markdown");
        }
    }

    /// Unfinished list items as this window has them, the open list's field included.
    fn local_quick_add(&self) -> HashMap<String, String> {
        let mut items = self.quick_add_drafts.clone();
        if let Some(note) = &self.active_note
            && note.kind == "list"
        {
            if self.quick_add_edit.text.trim().is_empty() {
                items.remove(&note.id);
            } else {
                items.insert(note.id.clone(), self.quick_add_edit.text.clone());
            }
        }
        items
    }

    /// Failed saves go into the emergency file until Retry succeeds. On relaunch,
    /// they become reviewable drafts, with no automatic writes to the original.
    pub(crate) fn checkpoint_drafts(&mut self) {
        self.quick_add_deadline = None;
        if self.recovery.unreadable {
            return;
        }
        let Some(path) = self.recovery.path.clone() else {
            return;
        };
        // A second window on the same database writes the same file. Hold the folder
        // while reading and replacing it, so neither window works from a stale copy.
        // Reading needs no lock. Without one, nothing is written below.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))
            .ok();
        if let Some(file) = &lock {
            let mut held = false;
            for _ in 0..100 {
                match file.try_lock() {
                    Ok(()) => held = true,
                    Err(fs::TryLockError::WouldBlock) => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    // This filesystem has no locks to wait for.
                    Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
                        held = true;
                    }
                    Err(fs::TryLockError::Error(_)) => {}
                }
                break;
            }
            if !held {
                // Another window is still writing, or the lock failed. Writing now
                // could replace that window's changes.
                eprintln!("[blood-notes] couldn't save recovery drafts: the file is in use");
                self.recovery.write_failed = true;
                return;
            }
        }
        let quick_add = match fs::read(&path).map(|b| serde_json::from_slice::<LocalFile>(&b)) {
            Ok(Ok(disk)) => self.merge_recovery_file(disk),
            // Nothing to learn from a missing file. Write what this window has.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.recovery.last_written = LocalFile::default();
                self.local_quick_add()
            }
            Ok(Err(e)) => return self.leave_draft_file(&e),
            Err(e) => return self.leave_draft_file(&e),
        };
        if self.recovery.window.is_empty() {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.recovery.window = format!("{}-{}-{n}", std::process::id(), now_ms());
        }
        // Other windows' unsaved text stays theirs, apart from what this one took over
        // at launch.
        let mut unsaved = self.recovery.last_written.unsaved.clone();
        unsaved.retain(|window, drafts| self.recovery.claimed.get(window) != Some(drafts));
        self.recovery.claimed.retain(|window, _| self.recovery.last_written.unsaved.contains_key(window));
        unsaved.remove(&self.recovery.window);
        if self.save_error.is_some() || self.detached_deleted_note {
            let mine: Vec<Draft> = self
                .pending_drafts()
                .filter(|draft| !self.recovery.drafts.contains(draft))
                .collect();
            if !mine.is_empty() {
                unsaved.insert(self.recovery.window.clone(), mine);
            }
        }
        // Hold this window's lock before its text is in the file, and until it is out.
        let mine = unsaved.contains_key(&self.recovery.window);
        if mine
            && self.recovery.alive.is_none()
            && let Some(lock) = window_lock(&path, &self.recovery.window)
        {
            self.recovery.alive = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(lock)
                .ok()
                .filter(|file| file.try_lock().is_ok());
        }
        let data = LocalFile {
            drafts: self.recovery.drafts.clone(),
            quick_add,
            unsaved,
            extra: self.recovery.last_written.extra.clone(),
        };
        if data != self.recovery.last_written {
            // Without the lock, another window may have written since this one read.
            let written = match &lock {
                Some(_) => replace_file(&path, &data),
                None => Err(io::Error::other("the lock file can't be opened")),
            };
            if let Err(e) = written {
                // What this window held at its last good checkpoint still stands, so
                // the next try sees the same changes to write.
                eprintln!("[blood-notes] couldn't save recovery drafts: {e}");
                self.recovery.write_failed = true;
                return;
            }
            self.recovery.last_written = data;
        }
        self.recovery.write_failed = false;
        self.recovery.own_quick_add = self.local_quick_add();
        if !mine
            && self.recovery.alive.take().is_some()
            && let Some(lock) = window_lock(&path, &self.recovery.window)
        {
            let _ = fs::remove_file(lock);
        }
    }

    /// Whatever is in the file now, it isn't ours to replace.
    fn leave_draft_file(&mut self, error: &dyn std::fmt::Display) {
        eprintln!("[blood-notes] couldn't read recovery drafts: {error}");
        self.recovery.unreadable = true;
    }

    /// Take in what another window saved since this one last looked, and return the
    /// unfinished list items to write. Nothing another window saved is dropped unless
    /// this window changed the same thing, and then the other version goes to Review.
    fn merge_recovery_file(&mut self, disk: LocalFile) -> HashMap<String, String> {
        let known = std::mem::replace(&mut self.recovery.last_written, disk);
        let disk = &self.recovery.last_written;
        let adopted: Vec<Draft> = disk
            .drafts
            .iter()
            .filter(|d| !known.drafts.contains(d) && !self.recovery.drafts.contains(d))
            .cloned()
            .collect();
        self.recovery.drafts.extend(adopted);

        let mine = self.local_quick_add();
        let open = self
            .active_note
            .as_ref()
            .filter(|n| n.kind == "list")
            .map(|n| n.id.clone());
        let mut merged = disk.quick_add.clone();
        let ids: BTreeSet<String> = mine
            .keys()
            .chain(self.recovery.own_quick_add.keys())
            .chain(disk.quick_add.keys())
            .chain(known.quick_add.keys())
            .cloned()
            .collect();
        let mut superseded = Vec::new();
        for id in ids {
            let ours = mine.get(&id);
            let theirs = merged.get(&id).cloned();
            let they_changed = theirs.as_ref() != known.quick_add.get(&id);
            if ours == self.recovery.own_quick_add.get(&id) {
                // Untouched here, so the file's version stands.
                if they_changed && open.as_ref() != Some(&id) {
                    match theirs {
                        Some(text) => self.quick_add_drafts.insert(id, text),
                        None => self.quick_add_drafts.remove(&id),
                    };
                }
                continue;
            }
            // This window's text grew from what it held at its last checkpoint. The open
            // list's field never takes in the file's version, so that is not always what
            // the file last held.
            if theirs.as_ref() != self.recovery.own_quick_add.get(&id)
                && let Some(text) = theirs
                && Some(&text) != ours
            {
                superseded.push((id.clone(), text));
            }
            match ours {
                Some(text) => merged.insert(id, text.clone()),
                None => merged.remove(&id),
            };
        }
        for (id, text) in superseded {
            let title = self
                .core
                .get_note(&id)
                .map_or_else(|_| "Recovered items".to_string(), |n| n.title);
            self.keep_items(&id, title, &text);
        }
        merged
    }

    pub(crate) fn review_draft(&mut self, index: usize, tx: &mut Tx) {
        self.close_overlays();
        tx.blur();
        self.recovery.review = Some(index);
        self.recovery.confirm_discard = false;
    }

    pub(crate) fn remove_reviewed_draft(&mut self) {
        if let Some(index) = self.recovery.review.take() {
            self.recovery.drafts.remove(index);
            self.recovery.close();
            self.checkpoint_drafts();
        }
    }

    pub(crate) fn restore_reviewed_draft(&mut self) {
        let Some(index) = self.recovery.review else {
            return;
        };
        let draft = &self.recovery.drafts[index];
        let result =
            self.core
                .create_note(&draft.title, &draft.kind, Some(draft.blocks.clone()), false);
        if let Some(note) = self.landed(result) {
            self.remove_reviewed_draft();
            self.notify_local_change();
            self.reset_search();
            self.show_note(&note.id);
            self.show_toast("Restored as a new copy");
        }
    }

    /// Called before a voluntary restart or quit, and when focus leaves the app.
    pub(crate) fn save_before_leaving(&mut self, tx: &mut Tx) {
        self.quick_add_edit.finish_composition();
        if self.doc_edit.preedit().is_some() {
            self.doc_edit.finish_composition();
            self.on_doc_changed(tx);
        }
        if self.title_edit.preedit().is_some() {
            self.title_edit.finish_composition();
            self.on_title_changed(tx);
        }
        if let Some(id) = self.focused_block_id.clone()
            && let Some(edit) = self.block_edits.get_mut(&id)
            && edit.preedit().is_some()
        {
            edit.finish_composition();
            self.on_block_changed(&id, tx);
        }
        self.flush_pending_edits();
        self.checkpoint_drafts();
    }

    pub(crate) fn can_end_session(&mut self, tx: &mut Tx) -> bool {
        self.save_before_leaving(tx);
        let detached_saved = self.leave_detached();
        self.checkpoint_drafts();
        !self.has_unsaved_edits()
            && detached_saved
            && !self.recovery.write_failed
            && !(self.recovery.unreadable
                && (!self.recovery.drafts.is_empty()
                    || !self.quick_add_drafts.is_empty()
                    || !self.quick_add_edit.text.trim().is_empty()))
    }

    pub(crate) fn request_quit(&mut self, tx: &mut Tx) -> rune::QuitResponse {
        if self.review_before_exit(ExitAction::Quit, tx) {
            return rune::QuitResponse::Defer;
        }
        if self.can_end_session(tx) {
            return rune::QuitResponse::Quit;
        }
        self.close_overlays();
        self.recovery.close();
        self.recovery.quit_prompt = true;
        tx.focus_when_shown("btn-draft-close", true);
        rune::QuitResponse::Defer
    }

    /// Settings drafts and fallback sessions are kept in memory only.
    pub(super) fn review_before_exit(&mut self, exit: ExitAction, tx: &mut Tx) -> bool {
        if self.is_temporary_session {
            if self.all_count == 0 && self.trash_count == 0 && !self.recovery.needs_attention() {
                return false;
            }
        } else if !self.sync_draft_dirty() {
            return false;
        }
        self.save_before_leaving(tx);
        self.close_overlays();
        self.recovery.close();
        self.recovery.pending_exit = Some(exit);
        let back = if self.is_temporary_session {
            "btn-keep-session"
        } else {
            "btn-return-to-sync"
        };
        tx.focus_when_shown(back, true);
        true
    }

    /// A fallback session has no database to reopen. Include items that the user
    /// has typed into Quick Add, even if they are currently viewing another note.
    pub(crate) fn copy_temporary_session(&mut self, tx: &mut Tx) {
        if !self.is_temporary_session {
            return;
        }
        self.save_before_leaving(tx);
        self.stash_draft();
        let mut docs = Vec::new();
        for trashed in [false, true] {
            let rows = self.core.list_notes(&ListNotesParams {
                trashed: Some(trashed),
                ..Default::default()
            });
            let Some(rows) = self.landed(rows) else {
                return;
            };
            for row in rows {
                let result = self.core.get_note(&row.id);
                let Some(note) = self.landed(result) else {
                    return;
                };
                let mut md = if note.kind == "note" {
                    let edit = crate::doc::note_to_doc_edit(&note);
                    crate::doc::note_markdown(
                        &note.title,
                        &crate::doc::blocks_for_save(&edit, &note.blocks, &note.title),
                    )
                } else {
                    render_note_markdown(&note)
                };
                if let Some(items) = self.quick_add_drafts.get(&row.id) {
                    md.push_str("\n\n## Unsubmitted items\n\n");
                    md.push_str(items);
                }
                if trashed {
                    md.insert_str(0, "In Trash\n\n");
                }
                docs.push(md);
            }
        }
        docs.extend(self.recovery.drafts.iter().map(Draft::markdown));
        if !docs.is_empty() {
            tx.copy(docs.join("\n\n---\n\n"));
            self.show_toast("Temporary notes copied as Markdown");
        }
    }

    pub(crate) fn resolve_exit(&mut self, discard: bool, tx: &mut Tx) {
        let Some(exit) = self.recovery.pending_exit.take() else {
            return;
        };
        if !discard {
            if !self.is_temporary_session {
                self.open_sync_modal();
            }
            return;
        }
        self.discard_sync_draft();
        match exit {
            ExitAction::Quit if self.is_temporary_session => tx.quit(),
            ExitAction::Quit => {
                if self.request_quit(tx) == rune::QuitResponse::Quit {
                    tx.quit();
                }
            }
            ExitAction::Restart => self.restart_after_review(tx),
        }
    }
}
