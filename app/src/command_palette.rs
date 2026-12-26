//! Command Palette (`Cmd+K`): instant search across notes, `#tags`, and commands.
//!
//! Draws `AppState::palette_entries` as is. Arrow keys, clicks and Enter index the same list.

use crate::sidebar::resting_title;
use crate::state::{AppState, PaletteEntry};
use crate::theme::{Palette, radius, space, ty};
use crate::ui::{
    dialog_rule, elevate_modal, keycap, keycap_sized, list_progress, mini_keycap, press_down,
    press_up, selection_tick,
};
use rune::{Color, Cursor, El, Key, KeyEvent, ScrollSpec, col, el, row, text, text_input};

/// `insets` is the top safe area and the bottom safe area or keyboard overlap.
pub fn command_palette_view(
    s: &AppState,
    t: Palette,
    mobile: bool,
    window_h: f32,
    insets: (f32, f32),
) -> El {
    let search_input = text_input(&s.palette_edit, ty::body(mobile))
        .key("palette-input")
        .single_line()
        .input_mode(rune::InputMode::Search)
        .label("Search notes, tags, or commands")
        .align_y(rune::Align::Center)
        .autofocus()
        .placeholder("Search notes, #tags, or commands...", t.ink_subtle)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .grow(1.0)
        .min_w(0.0)
        .h(46.0)
        .on_edit(|s: &mut AppState| &mut s.palette_edit)
        .on_input_change(|s: &mut AppState, tx| {
            s.on_palette_query_changed();
            tx.scroll_to_y("palette-scroll", 0.0);
        })
        .on_submit(|s: &mut AppState, tx| {
            if !tx.key_repeat() {
                s.execute_palette_index(s.palette_index, tx);
            }
        })
        .on_input_key(|s: &mut AppState, ev: &KeyEvent, tx| match &ev.key {
            Key::Escape => {
                s.close_palette();
                true
            }
            Key::Down => {
                s.move_palette_selection(1, tx);
                true
            }
            Key::Up => {
                s.move_palette_selection(-1, tx);
                true
            }
            Key::Enter => {
                if !tx.key_repeat() {
                    if ev.mods.cmd && !ev.mods.alt && !ev.mods.shift {
                        if s.palette_edit.preedit().is_none() {
                            s.act_on_empty_search(tx);
                        }
                    } else {
                        s.execute_palette_index(s.palette_index, tx);
                    }
                }
                true
            }
            _ => false,
        });

    let header = row()
        .w_full()
        .pl(18.0)
        .pr(if mobile { space::S2 } else { 18.0 })
        .gap(10.0)
        .center_y()
        .shrink_by(0.0)
        .child(search_input)
        .child(
            el().key("palette-close")
                .label("Close")
                .h(if mobile { 44.0 } else { 28.0 })
                .min_w(if mobile { 44.0 } else { 28.0 })
                .center()
                .shrink_by(0.0)
                .press_offset(0.0, 1.0)
                .press_motion(press_down(), press_up())
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppState| s.close_palette())
                .child(keycap_sized("ESC", t.surface, t, mobile)),
        )
        .child(dialog_rule(false, t));

    let mut list = col().w_full().padding(space::S2).gap(2.0);
    if s.palette_entries.is_empty() {
        list = list.child(
            el().w_full().py(28.0).center().child(
                text(format!("No matches for '{}'", s.palette_edit.text.trim()))
                    .font(ty::SMALL)
                    .max_w_full()
                    .truncate()
                    .color(t.ink_subtle),
            ),
        )
        .children(crate::ui::empty_search_button(s, t, mobile));
    }
    let mut last_section = "";
    for (idx, entry) in s.palette_entries.iter().enumerate() {
        let section = match entry {
            PaletteEntry::Note(_) => "Notes & lists",
            PaletteEntry::Tag(_) => "Tags",
            PaletteEntry::Command { .. } => "Commands",
        };
        if section != last_section {
            list = list.child(
                el().px(10.0)
                    .pt(if last_section.is_empty() { space::S1 } else { 10.0 })
                    .pb(space::S1)
                    .child(text(section).font(ty::group(mobile)).color(t.ink_subtle)),
            );
            last_section = section;
        }
        list = list.child(palette_row(entry, idx, idx == s.palette_index, t, mobile));
    }

    let top = insets.0 + if mobile { 12.0 } else { 68.0 };
    let bottom = insets.1 + 12.0;
    // Tall enough for everything an empty query lists: recent notes, top tags, every command.
    let tallest = if mobile { 680.0 } else { 574.0 };
    let mut dialog = elevate_modal(
        col()
            .key("command-palette-dialog")
            .w(560.0)
            .max_w_full()
            .max_h((window_h - top - bottom).clamp(160.0, tallest))
            .radius(radius::XL)
            .fill(t.modal_bg)
            .border(1.0, t.border_strong),
        t,
    )
    .modal(true, |s: &mut AppState| s.close_palette())
    .child(header)
    .child(
        list.scroll(ScrollSpec {
            stick_bottom: false,
        })
        .key("palette-scroll")
        .scroll_margin(8.0)
        .scroll_edge_fade(24.0)
        .w_full()
        .shrink()
        .min_h(0.0),
    );
    if !mobile {
        let action = if matches!(s.palette_entries.get(s.palette_index),
            Some(PaletteEntry::Command { id: "trash", .. }))
        {
            "move to Trash"
        } else if !s.palette_entries.is_empty() && s.palette_index >= s.palette_entries.len() {
            "select Move to Trash"
        } else {
            "open"
        };
        dialog = dialog.child(
            row()
                .w_full()
                .px(18.0)
                .py(8.0)
                .gap(6.0)
                .center_y()
                .shrink_by(0.0)
                .child(mini_keycap("↑", t))
                .child(mini_keycap("↓", t))
                .child(text("navigate").font(ty::MONO_XS).color(t.ink_subtle))
                .child(el().w(6.0))
                .child(mini_keycap("↵", t))
                .child(text(action).font(ty::MONO_XS).color(t.ink_subtle))
                .child(dialog_rule(true, t)),
        );
    }

    // Full-viewport backdrop scrim
    col()
        .key("command-palette-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(top)
        .px(16.0)
        .items_center()
        .fill(t.scrim)
        .child(dialog)
}

/// One row: the title on a shared left gutter, quiet metadata or a keycap on the right.
fn palette_row(entry: &PaletteEntry, idx: usize, active: bool, t: Palette, mobile: bool) -> El {
    let meta_color = if active { t.ink_muted } else { t.ink_subtle };
    let meta = |label: String| {
        text(label)
            .font(ty::meta(mobile))
            .font_features([(*b"tnum", 1)])
            .color(meta_color)
            .shrink_by(0.0)
    };
    let mut snippet = "";
    let (title, right) = match entry {
        PaletteEntry::Note(hit) => (
            {
                snippet = &hit.snippet;
                resting_title(&hit.note)
            },
            if hit.note.kind == "list" && hit.note.todo_total > 0 {
                row()
                    .gap(8.0)
                    .center_y()
                    .shrink_by(0.0)
                    .child(meta(format!("{}/{}", hit.note.todo_done, hit.note.todo_total)))
                    .child(list_progress(hit.note.todo_done, hit.note.todo_total, t))
            } else if hit.note.kind == "list" {
                meta("list".to_string())
            } else {
                hit.note.tags.first().map_or_else(el, |tag| {
                    meta(format!("#{tag}")).max_w(if mobile { 78.0 } else { 142.0 }).truncate()
                })
            },
        ),
        PaletteEntry::Tag(tc) => (
            format!("#{}", tc.tag),
            meta(format!(
                "{} {}",
                tc.count,
                if tc.count == 1 { "note" } else { "notes" }
            )),
        ),
        PaletteEntry::Command {
            label, shortcut, ..
        } => (
            label.to_string(),
            if mobile || shortcut.is_empty() {
                el()
            } else {
                keycap(shortcut, if active { t.canvas } else { t.surface }, t)
            },
        ),
    };

    row()
        .key(format!("palette-row-{idx}"))
        .label(title.clone())
        .w_full()
        .h(match (snippet.is_empty(), mobile) {
            (true, true) => 44.0,
            (true, false) => 34.0,
            (false, true) => 62.0,
            (false, false) => 52.0,
        })
        .px(10.0)
        .gap(12.0)
        .center_y()
        .shrink_by(0.0)
        .radius(radius::MD)
        .continuous_corners()
        .fill(if active {
            t.surface_hover
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if active { t.surface_hover } else { t.surface })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| s.execute_palette_index(idx, tx))
        .children(active.then(|| selection_tick("palette-active-tick", 14.0, t)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title)
                        .font(ty::row_title(mobile))
                        .color(if matches!(entry, PaletteEntry::Command { id: "trash", .. }) {
                            t.error_text
                        } else if matches!(entry, PaletteEntry::Tag(_)) {
                            t.accent_warm_ink
                        } else {
                            t.ink
                        })
                        .truncate()
                        .w_full(),
                )
                .children((!snippet.is_empty()).then(|| {
                    text(snippet.to_string())
                        .key(format!("palette-snippet-{idx}"))
                        .font(ty::preview(mobile))
                        .color(t.ink_muted)
                        .truncate()
                        .w_full()
                })),
        )
        .child(right)
}
