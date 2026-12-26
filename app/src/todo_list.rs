//! Dedicated List / To-Do mode (`note.kind == "list"`).
//!
//! Rows show a checkbox and text, nothing else. Desktop reveals row controls on hover or focus
//! in slots that are always reserved, so text never shifts. Mobile puts them in the bottom dock
//! while an item is being edited, away from the edge a thumb scrolls along.

use crate::bridge::{BlockItem, NoteDetail};
use crate::editor::{
    block_input, caret_leaves_field, checkbox_visual, divider_row, meta_tags_row,
    note_title_input, page, page_column,
};
use crate::find::Matches;
use crate::icons;
use crate::state::{AppState, MAX_INDENT, resting_text_len};
use crate::theme::{MOBILE_GUTTER, Palette, TOUCH_TARGET, radius, space, ty};
use crate::ui::{ghost_button, icon_button, press_down, press_up, unbounded};
use rune::{
    Anim, Color, Curve, Cursor, Easing, El, Key, KeyEvent, Spring, Transition, col, el, icon, row,
    text, text_input,
};

/// Row metrics for one form factor.
#[derive(Clone, Copy)]
struct Metrics {
    row: f32,
    checkbox: f32,
    text_pad: f32,
    control: f32,
}

fn metrics(mobile: bool) -> Metrics {
    if mobile {
        Metrics { row: 54.0, checkbox: 22.0, text_pad: 13.0, control: TOUCH_TARGET }
    } else {
        Metrics { row: 44.0, checkbox: 19.0, text_pad: 9.0, control: 26.0 }
    }
}

pub fn todo_list_view(
    s: &AppState,
    note: &NoteDetail,
    t: Palette,
    mobile: bool,
    titlebar_inset: f32,
) -> El {
    let matches = s.find_matches();
    let open: Vec<&BlockItem> = note
        .blocks
        .iter()
        .filter(|b| s.shows_in_open_items(b))
        .collect();
    let completed: Vec<&BlockItem> = note
        .blocks
        .iter()
        .filter(|b| b.block_type == "todo" && b.checked)
        .collect();
    let total = note.blocks.iter().filter(|b| b.block_type == "todo").count();

    let focus_mode = !mobile && s.sidebar_display_width() <= 0.5;
    let mut inner = page_column(mobile, focus_mode)
        .child(note_title_input(s, note, &matches, t, mobile))
        .child(meta_tags_row(note, s.clock_ms(), t, mobile));
    if !mobile && !note.trashed {
        inner = inner.child(el().w_full().pt(6.0).child(quick_add_bar(s, t, false)));
    }
    inner = inner.child(open_items(s, &matches, note, &open, total, t, mobile));
    if !completed.is_empty() {
        inner = inner.child(completed_section(s, &matches, note, &completed, t, mobile));
    }

    let pane = page(
        s,
        note,
        "todo-list-pane",
        "todo-list-scroll",
        inner,
        t,
        mobile,
        titlebar_inset,
    );
    if s.find.open {
        pane.child(crate::find::bar(s, &matches, t, mobile))
    } else if mobile && !note.trashed {
        pane.child(mobile_dock(s, &open, t))
    } else {
        pane
    }
}

/// A Return commit replaces the selection or composing word before Rune calls on_change.
/// Keep what the field was showing so Return submits it just like the Enter key.
pub(crate) fn return_text(edit: &rune::TextEdit) -> String {
    let (a, b) = edit.range();
    edit.preedit().map_or_else(|| edit.text[a..b].to_owned(), |(word, _)| word.to_owned())
}

/// Only a standalone IME line break is a submit. Multi-line commits still paste as a list.
pub(crate) fn take_ime_return(edit: &mut rune::TextEdit, shown: &str, tx: &rune::Tx) -> bool {
    if tx.input_cause() != Some(rune::InputCause::ImeCommit) {
        return false;
    }
    let Some(change) = edit.last_edit() else {
        return false;
    };
    let start = change.at as usize;
    let end = start + change.inserted as usize;
    if !matches!(edit.text.get(start..end), Some("\n" | "\r" | "\r\n")) {
        return false;
    }
    let mut text = edit.text.clone();
    text.replace_range(start..end, shown);
    edit.amend_text(text);
    edit.set_caret(start + shown.len());
    true
}

fn quick_add_bar(s: &AppState, t: Palette, mobile: bool) -> El {
    let h = if mobile { 46.0 } else { 40.0 };

    let shown = return_text(&s.quick_add_edit);
    let has_text = !s.quick_add_edit.text.trim().is_empty() || !shown.trim().is_empty();
    let input = text_input(&s.quick_add_edit, ty::body(mobile))
        .key("quick-add-input")
        .label("Add item")
        .align_y(rune::Align::Center)
        .placeholder("Add an item…", t.ink_subtle)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .grow(1.0)
        .min_w(0.0)
        .h(h)
        .px(14.0)
        .on_edit(|s: &mut AppState| &mut s.quick_add_edit)
        .on_input_change(move |s: &mut AppState, tx| {
            if take_ime_return(&mut s.quick_add_edit, &shown, tx) {
                s.add_quick_todo(tx);
            } else {
                s.on_quick_add_changed(tx);
            }
        })
        .on_input_key(move |s: &mut AppState, ev: &KeyEvent, tx| match ev.key {
            Key::Enter => {
                s.add_quick_todo(tx);
                true
            }
            // The bar sits above the items on desktop and below them on mobile.
            Key::Down if !mobile => s.focus_list_edge(true, tx),
            Key::Up if mobile => s.focus_list_edge(false, tx),
            Key::Up => {
                tx.focus("note-title-input", false);
                true
            }
            _ => false,
        });

    let add = el()
        .key("btn-quick-add")
        .label("Add item")
        .h(h)
        .min_w(TOUCH_TARGET)
        .pr(5.0)
        .center()
        .shrink_by(0.0)
        .hover_group()
        .press_group()
        .cursor(Cursor::Pointer)
        // Adding keeps the caret (and the mobile keyboard) where it is.
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            if has_text {
                s.add_quick_todo(tx);
            } else {
                s.focus_quick_add(tx);
            }
        })
        .child(
            el().h(if mobile { 36.0 } else { 30.0 })
                .px(14.0)
                .center()
                .radius(radius::MD)
                .continuous_corners()
                .group_press_scale(0.97)
                .press_motion(press_down(), press_up())
                .fill(if has_text {
                    t.primary_bg
                } else {
                    Color::TRANSPARENT
                })
                .group_fill(if has_text {
                    t.primary_bg
                } else {
                    t.surface_hover
                })
                .child(
                    text("Add")
                        .font(if mobile {
                            ty::UI_MEDIUM
                        } else {
                            ty::SMALL_MEDIUM
                        })
                        .color(if has_text {
                            t.primary_fg
                        } else {
                            t.ink_subtle
                        }),
                ),
        );

    row()
        .key("quick-add-bar")
        .w_full()
        .h(h)
        .center_y()
        .radius(radius::LG)
        .continuous_corners()
        .fill(t.surface)
        .border(1.0, t.border)
        .focus_within_ring(1.0, -1.0, t.ink_subtle)
        .child(input)
        .child(add)
}

/// Quick-add pinned under the list, above the safe area or keyboard (the root pads for both).
/// While an item is being edited, its controls sit on top.
fn mobile_dock(s: &AppState, open: &[&BlockItem], t: Palette) -> El {
    let mut dock = col()
        .key("quick-add-dock")
        .w_full()
        .shrink_by(0.0)
        .px(MOBILE_GUTTER)
        .pb(8.0)
        .fill(t.canvas)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border);
    let editing = s
        .focused_block_id
        .as_deref()
        .and_then(|id| open.iter().position(|b| b.id == id));
    dock = match editing {
        Some(idx) => dock.child(
            row_controls(open[idx], idx, open.len(), t, true)
                .w_full()
                .justify_between(),
        ),
        None => dock.pt(8.0),
    };
    dock.child(quick_add_bar(s, t, true))
}

fn open_items(
    s: &AppState,
    matches: &Matches,
    note: &NoteDetail,
    items: &[&BlockItem],
    total: usize,
    t: Palette,
    mobile: bool,
) -> El {
    let mut list = col().key("todo-active-list").w_full();
    if items.is_empty() {
        if total == 0 {
            let mut empty = col()
                .key("list-empty")
                .w_full()
                .py(20.0)
                .gap(space::S1)
                .items_start()
                .child(text("No items yet").font(ty::UI_MEDIUM).color(t.ink_muted));
            if !note.trashed {
                empty = empty
                    .label("Add your first item")
                    .cursor(Cursor::Text)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                        s.focus_quick_add(tx);
                    })
                    .child(
                        text("Type an item or paste a list")
                            .font(ty::SMALL)
                            .color(t.ink_subtle),
                    );
            }
            return list.child(empty);
        }
        let m = metrics(mobile);
        return list.child(
            row()
                .key("list-all-done")
                .w_full()
                .py(20.0)
                .gap((m.row - m.checkbox) / 2.0)
                .center_y()
                .child(
                    el().w(m.checkbox)
                        .shrink_by(0.0)
                        .center()
                        .child(
                            icon(&icons::CHECK, 16.0)
                                .color(t.ink_muted)
                                .transition(Transition::scale(0.85).combined(Transition::opacity()))
                                .transition_motion(
                                    Curve::tween(0.16, Easing::EASE_OUT),
                                    Anim::INSTANT,
                                ),
                        ),
                )
                .child(text("All done").font(ty::UI_MEDIUM).color(t.ink)),
        );
    }
    for (idx, blk) in items.iter().enumerate() {
        let row = if blk.block_type == "todo" {
            open_todo_row(s, matches, note, blk, idx, items.len(), t, mobile)
        } else {
            plain_row(s, matches, note, blk, idx, items.len(), t, mobile)
        };
        list = list.child(row);
    }
    list
}

/// Everything after the checkbox: text, the inset hairline under it (omitted on the last
/// item), and reserved controls.
fn row_body(content: El, controls: Option<El>, last: bool, t: Palette, mobile: bool, stacked: bool) -> El {
    let m = metrics(mobile);
    let mut body = if stacked { col() } else { row() }
        .grow(1.0)
        .min_w(0.0)
        .min_h(m.row)
        .items_start()
        .child(
            (if stacked { el().w_full() } else { el().grow(1.0) })
                .min_w(0.0)
                .py(m.text_pad)
                .child(content),
        );
    if !last {
        body = body.border_sides([0.0, 0.0, 1.0, 0.0], t.border);
    }
    if let Some(controls) = controls {
        body = body.child(if stacked {
            controls.h(32.0).shrink_by(0.0)
        } else {
            controls.h(m.row).pl(space::S2)
        });
    }
    body
}

/// Shows desktop controls while the row is hovered or its text has focus.
fn revealed(controls: El, focused: bool) -> El {
    if focused {
        controls
    } else {
        controls.group_opacity(0.0, 1.0)
    }
}

fn checkbox(blk: &BlockItem, editable: bool, t: Palette, mobile: bool) -> El {
    let m = metrics(mobile);
    let id = blk.id.clone();
    // The square sits flush with the title; its hit box overhangs the gutter evenly.
    let item = blk.content.trim();
    let mut hit = el()
        .key(format!("todo-check-{}", blk.id))
        .role("checkbox")
        .label(if item.is_empty() {
            "Done, untitled item".to_string()
        } else {
            format!("Done, {item}")
        })
        .checked(blk.checked)
        .size(m.row, m.row)
        .ml(-(m.row - m.checkbox) / 2.0)
        .center()
        .shrink_by(0.0)
        .child(checkbox_visual(blk.checked, m.checkbox, t));
    if editable {
        let press_id = id.clone();
        let want_checked = !blk.checked;
        hit = hit
            .focusable(true)
            .press_on_return()
            .focus_ring(1.5, -1.5, t.accent_warm_ink)
            .hover_group()
            .press_group()
            .cursor(Cursor::Pointer)
            .on_pressing_change(move |s: &mut AppState, pressing, tx| {
                s.on_checkbox_pressing(&press_id, pressing, want_checked, tx);
            })
            .on_press(move |s: &mut AppState| s.set_todo_checked(&id, want_checked));
    }
    hit
}

fn list_row(key: String, blk: &BlockItem, mobile: bool) -> El {
    let m = metrics(mobile);
    let indent_step = (m.row + m.checkbox) / 2.0;
    row()
        .key(key)
        .w_full()
        .pl((blk.indent.clamp(0, MAX_INDENT) as f32) * indent_step)
        .items_start()
        .hover_group()
}

fn open_todo_row(
    s: &AppState,
    matches: &Matches,
    note: &NoteDetail,
    blk: &BlockItem,
    idx: usize,
    count: usize,
    t: Palette,
    mobile: bool,
) -> El {
    let focused = s.focused_block_id.as_deref() == Some(&blk.id);
    let last = idx + 1 == count;
    let input = block_input(
        s,
        matches,
        note,
        blk,
        ty::body(mobile),
        "To-do item",
        "List item",
        t,
        move |s, id, ev, tx| handle_list_key(s, id, mobile, ev, tx),
    );
    let compact = s.window.get().compact_editor;
    let controls = (!mobile && !note.trashed && (!compact || focused))
        .then(|| revealed(row_controls(blk, idx, count, t, false), focused));
    list_row(format!("todo-row-{}", blk.id), blk, mobile)
        .child(checkbox(blk, !note.trashed, t, mobile))
        .child(row_body(
            unbounded(input, ty::body(mobile)),
            controls,
            last,
            t,
            mobile,
            compact,
        ))
}

/// Headings, paragraphs, quotes, code and dividers a converted note brought along.
fn plain_row(
    s: &AppState,
    matches: &Matches,
    note: &NoteDetail,
    blk: &BlockItem,
    idx: usize,
    count: usize,
    t: Palette,
    mobile: bool,
) -> El {
    let row_el = list_row(format!("todo-row-{}", blk.id), blk, mobile);
    if blk.block_type == "divider" {
        return divider_row(s, row_el, blk, !note.trashed, t, mobile);
    }
    let (style, label) = match blk.block_type.as_str() {
        "h1" | "h2" | "h3" => (ty::h3(mobile), "Heading"),
        "quote" => (ty::quote(mobile), "Quote"),
        "code" => (ty::code(mobile), "Code"),
        _ => (ty::body(mobile), "Text"),
    };
    let is_code = blk.block_type == "code";
    let input = block_input(s, matches, note, blk, style, label, label, t, move |s, id, ev, tx| {
        if is_code && ev.key == Key::Enter {
            return false;
        }
        if is_code && ev.key == Key::Tab {
            s.indent_code_text(id, ev.mods.shift, tx);
            return true;
        }
        handle_list_key(s, id, mobile, ev, tx)
    });
    let focused = s.focused_block_id.as_deref() == Some(&blk.id);
    let compact = s.window.get().compact_editor;
    let controls = (!mobile && !note.trashed && (!compact || focused))
        .then(|| revealed(row_controls(blk, idx, count, t, false), focused));
    // No hairline: these read as text between items, not as items.
    row_el.child(row_body(unbounded(input, style), controls, true, t, mobile, compact))
}

fn handle_list_key(
    s: &mut AppState,
    block_id: &str,
    mobile: bool,
    ev: &KeyEvent,
    tx: &mut rune::Tx,
) -> bool {
    match &ev.key {
        Key::Tab => {
            s.indent_block(block_id, if ev.mods.shift { -1 } else { 1 });
            true
        }
        Key::Enter if !ev.mods.shift => {
            s.on_block_enter(block_id, tx);
            true
        }
        Key::Backspace if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            s.on_block_backspace(block_id, tx)
        }
        _ => match caret_leaves_field(ev, block_id, tx) {
            Some(delta) if s.focus_adjacent_block(block_id, delta, tx) => true,
            // Past the first or last item: whatever is drawn there.
            Some(-1) if mobile => {
                tx.focus("note-title-input", false);
                true
            }
            Some(-1) => {
                s.focus_quick_add(tx);
                true
            }
            Some(_) if mobile => {
                s.focus_quick_add(tx);
                true
            }
            _ => false,
        },
    }
}

/// A control in its own fixed slot; one that can't act leaves the slot empty.
fn control_slot(
    blk: &BlockItem,
    key: &str,
    glyph: &'static rune::Icon,
    label: &'static str,
    enabled: bool,
    size: f32,
    t: Palette,
    act: fn(&mut AppState, &str),
) -> El {
    let id = blk.id.clone();
    if !enabled {
        return el().size(size, size).shrink_by(0.0);
    }
    icon_button(
        format!("todo-{key}-{id}"),
        glyph,
        label,
        size,
        key == "del",
        t,
        move |s: &mut AppState| act(s, &id),
    )
}

/// `‹ ›` for the item `blk`, shared with the mobile note editor.
pub fn indent_controls(blk: &BlockItem, size: f32, t: Palette) -> [El; 2] {
    let is_item = matches!(blk.block_type.as_str(), "todo" | "bullet" | "numbered");
    [
        control_slot(
            blk,
            "outdent",
            &icons::CHEVRON_LEFT,
            "Outdent item",
            is_item && blk.indent > 0,
            size,
            t,
            |s, id| s.indent_block(id, -1),
        ),
        control_slot(
            blk,
            "indent",
            &icons::CHEVRON_RIGHT,
            "Indent item",
            is_item && blk.indent < MAX_INDENT,
            size,
            t,
            |s, id| s.indent_block(id, 1),
        ),
    ]
}

/// `‹ › ↑ ↓ ×`.
fn row_controls(blk: &BlockItem, idx: usize, count: usize, t: Palette, mobile: bool) -> El {
    let size = metrics(mobile).control;
    let slot = |key, glyph, label, enabled, act| {
        control_slot(blk, key, glyph, label, enabled, size, t, act)
    };
    row()
        .center_y()
        .shrink_by(0.0)
        .children(indent_controls(blk, size, t))
        .child(slot("up", &icons::ARROW_UP, "Move item up", idx > 0, |s, id| {
            s.reorder_todo_delta(id, -1)
        }))
        .child(slot(
            "down",
            &icons::ARROW_DOWN,
            "Move item down",
            idx + 1 < count,
            |s, id| s.reorder_todo_delta(id, 1),
        ))
        .child(slot("del", &icons::CLOSE, "Delete item", true, |s, id| {
            s.delete_block_by_id(id)
        }))
}

fn completed_section(
    s: &AppState,
    matches: &Matches,
    note: &NoteDetail,
    items: &[&BlockItem],
    t: Palette,
    mobile: bool,
) -> El {
    let count = items.len();
    let m = metrics(mobile);
    let toggle = row()
        .key("btn-toggle-completed")
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .label(format!("Completed ({count})"))
        .expanded(s.completed_expanded)
        .h(if mobile { TOUCH_TARGET } else { 28.0 })
        .grow(1.0)
        // Puts the label on the same column as the item text below it.
        .gap((m.row - m.checkbox) / 2.0)
        .center_y()
        .hover_group()
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState| s.completed_expanded = !s.completed_expanded)
        .child(
            // Centered on the checkboxes below it; smoothly pivots 90° when toggled.
            el().key("completed-chevron")
                .w(m.checkbox)
                .shrink_by(0.0)
                .center()
                .child(
                    icon(&icons::CHEVRON_RIGHT, 12.0)
                        .icon_rotation(if s.completed_expanded {
                            std::f32::consts::FRAC_PI_2
                        } else {
                            0.0
                        })
                        .rotate_motion(Spring::new(0.20, 0.08))
                        .color(t.ink_subtle)
                        .group_color(t.ink),
                ),
        )
        .child(
            text(format!("Completed ({count})"))
                .font(ty::SMALL_MEDIUM)
                .font_features([(*b"tnum", 1)])
                .color(t.ink_muted)
                .group_color(t.ink),
        );

    let mut header = row()
        .w_full()
        .flex_wrap()
        .gaps(0.0, if mobile { 12.0 } else { 0.0 })
        .justify_end()
        .center_y()
        .child(toggle);
    if !note.trashed {
        // Wrap both actions together below the count on narrow phones.
        let actions = row()
            .gap(if mobile { 12.0 } else { 0.0 })
            .shrink_by(0.0)
            .child(ghost_button(
                "btn-uncheck-all",
                "Uncheck all",
                false,
                t,
                mobile,
                |s: &mut AppState| s.uncheck_all(),
            ))
            .child(
                ghost_button(
                    "btn-clear-completed",
                    "Clear",
                    true,
                    t,
                    mobile,
                    |s: &mut AppState| s.clear_completed(),
                )
                .label("Clear completed items")
                // The label, not its hover padding, lines up with the right edge.
                .mr(if mobile { -8.0 } else { -9.0 }),
            );
        header = header.child(actions);
    }

    let mut section = col()
        .key("todo-completed-section")
        .w_full()
        .pt(space::S3)
        .child(header);
    if s.completed_expanded {
        for (idx, blk) in items.iter().enumerate() {
            let last = idx + 1 == items.len();
            section = section.child(completed_row(s, matches, note, blk, last, t, mobile));
        }
    }
    section
}

fn completed_row(
    s: &AppState,
    matches: &Matches,
    note: &NoteDetail,
    blk: &BlockItem,
    last: bool,
    t: Palette,
    mobile: bool,
) -> El {
    let value = s.block_edits.get(&blk.id).map_or(&blk.content, |e| &e.text);
    let shown = if matches.contains(&blk.id) {
        value.clone()
    } else {
        value[..resting_text_len(value, &note.tags)].to_string()
    };
    let len = shown.len();
    let label = text(shown)
        .font(ty::body(mobile))
        .color(t.ink_subtle)
        .strike(0, len, Some(t.strike_color()))
        .wrap()
        .w_full();

    let size = metrics(mobile).control;
    let id = blk.id.clone();
    let delete = icon_button(
        format!("todo-del-{}", blk.id),
        &icons::CLOSE,
        "Delete item",
        size,
        true,
        t,
        move |s: &mut AppState| s.delete_block_by_id(&id),
    );
    let slot = row().center_y().shrink_by(0.0);
    let controls = match (note.trashed, mobile) {
        (true, _) => None,
        (_, false) => Some(revealed(slot.child(delete), false)),
        // No hover on touch: tapping the row's text shows its delete control.
        (_, true) if s.active_completed_id.as_deref() == Some(&blk.id) => Some(slot.child(delete)),
        (_, true) => Some(slot.child(el().size(size, size))),
    };

    let mut body = row_body(matches.paint(label, &blk.id, t), controls, last, t, mobile, false);
    if mobile && !note.trashed {
        let id = blk.id.clone();
        body = body
            .key(format!("todo-completed-text-{}", blk.id))
            .on_press(move |s: &mut AppState| {
                s.active_completed_id =
                    (s.active_completed_id.as_ref() != Some(&id)).then(|| id.clone());
            });
    }
    list_row(format!("todo-completed-row-{}", blk.id), blk, mobile)
        .child(checkbox(blk, !note.trashed, t, mobile))
        .child(body)
}
