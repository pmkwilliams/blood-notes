//! In-page Find and the quieter, single highlight left by a library or palette jump.

use crate::bridge::NoteDetail;
use crate::icons;
use crate::state::AppState;
use crate::theme::{Palette, TOUCH_TARGET, ty};
use crate::ui::icon_button;
use rune::{Align, El, InputMode, TextEdit, TextHighlight, Tx, el, icon, row, text, text_input};
use std::collections::HashMap;
use std::ops::Range;

const CURRENT: &str = "find-current";

#[derive(Default)]
pub(crate) struct Find {
    pub open: bool,
    pub edit: TextEdit,
    index: usize,
    return_to: Option<String>,
    // Empty field ID denotes the document or list title. Empty range is a fuzzy
    // search's scroll anchor, never a claim that the text matched literally.
    passive: Option<(String, Range<usize>)>,
}

// Use the same scalar mapping on both sides, including Greek final sigma.
fn folded(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase().map(|c| if c == 'ς' { 'σ' } else { c })
}

fn needle(query: &str) -> String {
    query.chars().flat_map(folded).collect()
}

/// Match in original byte coordinates even when lowercasing changes UTF-8 length.
fn ranges<'a>(text: &'a str, needle: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut next = 0;
    text.char_indices().filter_map(move |(start, _)| {
        if start < next || needle.is_empty() {
            return None;
        }
        let mut rest = needle.chars();
        for (i, ch) in text[start..].char_indices() {
            for lower in folded(ch) {
                if rest.next() != Some(lower) {
                    return None;
                }
            }
            if rest.as_str().is_empty() {
                next = start + i + ch.len_utf8();
                return Some(start..next);
            }
        }
        None
    })
}

pub(crate) fn first_word(text: &str, query: &str) -> Option<Range<usize>> {
    query
        .split_whitespace()
        .filter_map(|word| ranges(text, &needle(word.trim_start_matches('#'))).next())
        .min_by_key(|r| r.start)
}

/// Rebuilt from live edits in display order. No byte offsets survive an edit to
/// the document, and each row can look up just its own highlights.
#[derive(Default)]
pub(crate) struct Matches<'a> {
    hits: Vec<(&'a str, Range<usize>)>,
    fields: HashMap<&'a str, Range<usize>>,
    index: usize,
}

impl<'a> Matches<'a> {
    fn add(&mut self, field: &'a str, value: &str, needle: &str, find: &Find) {
        let start = self.hits.len();
        if let Some((id, range)) = &find.passive {
            if field == id && value.get(range.clone()) == Some(&find.edit.text) {
                self.hits.push((field, range.clone()));
            }
        } else {
            self.hits.extend(ranges(value, needle).map(|r| (field, r)));
        }
        if self.hits.len() > start {
            self.fields.insert(field, start..self.hits.len());
        }
    }

    pub fn contains(&self, field: &str) -> bool {
        self.fields.contains_key(field)
    }

    pub fn paint(&self, input: El, field: &str, t: Palette) -> El {
        let Some(indices) = self.fields.get(field) else {
            return input;
        };
        input.text_highlights(indices.clone().map(|i| {
            let r = self.hits[i].1.clone();
            if r.is_empty() {
                TextHighlight::caret(r.start, t.canvas.alpha(0.0)).key(CURRENT)
            } else if i == self.index {
                TextHighlight::new(r, t.accent_warm.alpha(0.55)).key(CURRENT)
            } else {
                TextHighlight::new(r, t.accent_warm_soft)
            }
        }))
    }
}

/// Work backwards from the end of the displayed document. A legacy standalone title
/// adds lines at the front. Code (including trailing blank lines) occupies one line
/// per segment, and inline Markdown changes byte lengths but not line counts.
fn doc_range(note: &NoteDetail, text: &str, id: &str) -> Option<Range<usize>> {
    if id.is_empty() {
        return None;
    }
    let mut lines = text.rsplit('\n');
    let mut end = text.len();
    for block in note.blocks.iter().rev() {
        let mut start = end;
        let count = if block.block_type == "divider" {
            1
        } else {
            block.content.split('\n').count()
        };
        for i in 0..count {
            let line = lines.next()?;
            start = start.checked_sub(line.len() + usize::from(i > 0))?;
        }
        if block.id == id {
            return Some(start..end);
        }
        end = start.saturating_sub(1);
    }
    None
}

impl AppState {
    /// Escape and the close button should let desktop users keep typing where
    /// they started. On a phone, closing Find also puts the keyboard away.
    pub(crate) fn dismiss_find_or_overlay(&mut self, tx: &mut Tx) -> bool {
        let return_to = self.find.return_to.clone();
        let handled = self.go_back();
        if !self.find.open && tx.focused().is_some_and(|key| key.starts_with("find-")) {
            if !self.window.get().mobile
                && let Some(key) = return_to
            {
                tx.focus(&key, false);
            } else {
                tx.blur();
            }
        }
        handled
    }

    pub(crate) fn find_matches(&self) -> Matches<'_> {
        let mut matches = Matches::default();
        if self.find.edit.text.is_empty() && self.find.passive.is_none() {
            return matches;
        }
        let needle = needle(&self.find.edit.text);
        let Some(note) = &self.active_note else {
            return matches;
        };
        if note.kind == "list" {
            matches.add("", &self.title_edit.text, &needle, &self.find);
            for done in [false, true] {
                for b in &note.blocks {
                    if b.block_type == "divider" || (b.block_type == "todo" && b.checked) != done {
                        continue;
                    }
                    if !done && !self.shows_in_open_items(b) {
                        continue;
                    }
                    let value = self.block_edits.get(&b.id).map_or(&b.content, |e| &e.text);
                    matches.add(&b.id, value, &needle, &self.find);
                }
            }
        } else {
            matches.add("", &self.doc_edit.text, &needle, &self.find);
        }
        matches.index = self.find.index.min(matches.hits.len().saturating_sub(1));
        matches
    }

    pub(crate) fn open_find(&mut self, tx: &mut Tx) {
        self.overflow_open = false;
        self.tag_popover_open = false;
        self.dismiss_slash_menu();
        if let Some(key) = tx.focused().filter(|key| !key.starts_with("find-")) {
            let source = match key {
                "note-doc-input" => Some(("", &self.doc_edit)),
                "note-title-input" => Some(("", &self.title_edit)),
                _ => key
                    .strip_prefix("block-input-")
                    .and_then(|id| self.block_edits.get(id).map(|edit| (id, edit))),
            };
            if source.is_some() || key == "quick-add-input" {
                self.find.return_to = Some(key.to_owned());
            }
            if let Some((id, edit)) = source {
                let (start, end) = edit.range();
                let value = &edit.text[start..end];
                if !value.trim().is_empty() && !value.contains(['\n', '\r']) {
                    self.find.edit = TextEdit::new(value);
                    self.find.passive = Some((id.to_owned(), start..end));
                }
            }
        }
        self.find.open = true;
        if let Some((id, range)) = self.find.passive.take() {
            self.find.index = self
                .find_matches()
                .hits
                .iter()
                .position(|(field, r)| *field == id && *r == range)
                .unwrap_or(0);
        }
        self.find.edit.set_selection(0, self.find.edit.text.len());
        tx.focus_when_shown("find-input", false);
        self.move_find(0, tx);
    }

    pub(crate) fn move_find(&mut self, delta: isize, tx: &mut Tx) {
        let matches = self.find_matches();
        let len = matches.hits.len();
        if len == 0 {
            self.find.index = 0;
            return;
        }
        let index = (matches.index as isize + delta).rem_euclid(len as isize) as usize;
        let (field, _) = matches.hits[index];
        if !field.is_empty()
            && self.active_note.as_ref().is_some_and(|n| {
                n.blocks
                    .iter()
                    .any(|b| b.id == field && b.block_type == "todo" && b.checked)
            })
        {
            self.completed_expanded = true;
        }
        self.find.index = index;
        tx.scroll_center(CURRENT);
    }

    /// The caller decides whether the desktop caret also moves. Mobile only
    /// scrolls, so inspecting an incoming result never raises the soft keyboard.
    pub(crate) fn mark_search_hit(&mut self, id: &str, query: &str, tx: &mut Tx) -> usize {
        let Some(note) = &self.active_note else {
            return 0;
        };
        let query = query.trim();
        if query.is_empty() {
            return 0;
        }
        let needle = needle(query);
        let locate = |value: &str| {
            ranges(value, &needle)
                .next()
                .or_else(|| first_word(value, query))
        };
        let (field, text, range) = if note.kind == "list" {
            // Search in Trash can return a summary without a block ID.
            if let Some(edit) = self.block_edits.get(id) {
                (id, &edit.text, locate(&edit.text).unwrap_or(0..0))
            } else {
                let title = &self.title_edit.text;
                locate(title)
                    .map(|r| ("", title, r))
                    .or_else(|| {
                        note.blocks.iter().find_map(|b| {
                            let value = &self.block_edits.get(&b.id)?.text;
                            Some((b.id.as_str(), value, locate(value)?))
                        })
                    })
                    .unwrap_or(("", title, 0..0))
            }
        } else {
            let value = &self.doc_edit.text;
            let scope = doc_range(note, value, id).unwrap_or(0..value.len());
            let range = locate(&value[scope.clone()])
                .map(|r| scope.start + r.start..scope.start + r.end)
                // A saved search result can predate an unsaved edit that moved the text.
                .or_else(|| locate(value))
                .unwrap_or(scope.start..scope.start);
            ("", value, range)
        };
        let caret = if id.is_empty() { 0 } else { range.start };
        self.find = Find {
            edit: TextEdit::new(&text[range.clone()]),
            passive: Some((field.to_owned(), range)),
            ..Default::default()
        };
        self.move_find(0, tx);
        caret
    }
}

pub(crate) fn bar(s: &AppState, matches: &Matches, t: Palette, mobile: bool) -> El {
    let size = if mobile { TOUCH_TARGET } else { 32.0 };
    let label = if s.active_is_list() {
        "Find in list"
    } else {
        "Find in note"
    };
    let count = matches.hits.len();
    let status = if s.find.edit.text.is_empty() {
        String::new()
    } else if count == 0 {
        "No matches".to_owned()
    } else {
        format!("{} / {count}", matches.index + 1)
    };
    let step = |key: &str, glyph, label, delta| {
        icon_button(
            key.to_owned(),
            glyph,
            label,
            size,
            false,
            t,
            move |s: &mut AppState, tx: &mut Tx| s.move_find(delta, tx),
        )
        .help(label)
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .disabled(count == 0)
        .opacity(if count == 0 { 0.4 } else { 1.0 })
    };
    row()
        .key("find-bar")
        .w_full()
        .shrink_by(0.0)
        .center_y()
        .pl(14.0)
        .pr(6.0)
        .py(4.0)
        .fill(t.surface)
        .child(icon(&icons::SEARCH, 16.0).color(t.ink_muted))
        .child(
            text_input(&s.find.edit, ty::toolbar(mobile))
                .key("find-input")
                .label(label)
                .placeholder(label, t.ink_subtle)
                .single_line()
                .input_mode(InputMode::Search)
                .align_y(Align::Center)
                .grow(1.0)
                .min_w(0.0)
                .h(size)
                .px(8.0)
                .color(t.ink)
                .caret(t.accent_red, t.selection_bg)
                .on_edit(|s: &mut AppState| &mut s.find.edit)
                .on_input_change(|s: &mut AppState, tx| {
                    s.find.index = 0;
                    s.move_find(0, tx);
                })
                .on_submit(|s: &mut AppState, tx| s.move_find(1, tx)),
        )
        .child(
            text(status)
                .key("find-count")
                .font(ty::SMALL)
                .font_features([(*b"tnum", 1)])
                .color(t.ink_muted)
                .shrink_by(0.0)
                .pr(4.0),
        )
        .child(step("find-prev", &icons::ARROW_UP, "Previous match", -1))
        .child(step("find-next", &icons::ARROW_DOWN, "Next match", 1))
        .child(el().w(1.0).h(18.0).fill(t.border))
        .child(
            icon_button(
                "find-close".into(),
                &icons::CLOSE,
                "Close find",
                size,
                false,
                t,
                |s: &mut AppState, tx: &mut Tx| {
                    s.dismiss_find_or_overlay(tx);
                },
            )
            .focusable(true)
            .press_on_return()
            .focus_ring(1.5, -1.5, t.accent_warm_ink)
            .help("Close find"),
        )
}
