//! Minimal Notion-style discrete block editor (`kind == "note"`), plus the toolbar, title and
//! menus it shares with List mode.

use crate::bridge::{BlockItem, NoteDetail, format_relative_time};
use crate::state::{AppState, block_input_key, code_language, resting_text_len};
use crate::theme::{
    EDITOR_MAX_WIDTH, HEADER_HEIGHT, HEADER_HEIGHT_MOBILE, MOBILE_GUTTER, Palette, TOUCH_TARGET,
    radius, space, ty,
};
use crate::icons;
use crate::todo_list::indent_controls;
use crate::ui::{
    chrome_button, danger_button, ghost_button, icon_button, ink_button, list_progress,
    popover_surface, press_down, press_up, selection_tick, unbounded,
};
use rune::{
    Align, Anim, Color, Curve, Cursor, Easing, El, Key, KeyEvent, ScrollSpec, Side, TextStyle,
    Transition, col, el, icon, row, text, text_input,
};

/// Text column where list-like blocks start, right of their checkbox, bullet or number, and so
/// also one level of indent: a nested marker sits flush under its parent's text.
/// Matches List mode's `(m.row + m.checkbox) / 2.0` (30pt desktop, 38pt mobile) so toggling
/// Note <-> List produces zero horizontal shift.
const MARKER_WIDTH: f32 = 30.0;

pub(crate) const fn marker_width(mobile: bool) -> f32 {
    if mobile { 38.0 } else { MARKER_WIDTH }
}

const fn checkbox_size(mobile: bool) -> f32 {
    if mobile { 22.0 } else { 18.0 }
}

pub fn editor_view(s: &AppState, note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let mut blocks_col = col()
        .key("blocks-col")
        .w_full()
        .gap(if mobile { 6.0 } else { space::S1 });
    let mut counters = [0usize; 4];
    for (idx, blk) in note.blocks.iter().enumerate() {
        let number = next_number(&mut counters, blk);
        blocks_col = blocks_col.child(block_row(s, note, blk, idx, number, t, mobile));
    }

    // UpNote-style unified canvas: no separate title box or metadata divider between the first
    // headline and the body. Only show a quiet fallback H1 if a read-only trashed note still has
    // a legacy separate title that isn't already in Block 0.
    let mut inner = page_column(mobile);
    if note.trashed && !note.title.trim().is_empty() {
        let first_matches = note
            .blocks
            .iter()
            .find(|b| b.block_type != "divider" && !b.content.trim().is_empty())
            .is_some_and(|b| {
                b.content.lines().next().unwrap_or("").trim() == note.title.trim()
            });
        if !first_matches {
            inner = inner.child(
                text(note.title.clone())
                    .font(ty::headline(mobile))
                    .color(t.ink),
            );
        }
    }
    inner = inner.child(blocks_col);

    // Quiet borderless `#tag` pills live unobtrusively below the prose when the note has tags.
    if !note.tags.is_empty() {
        inner = inner.child(el().w_full().pt(space::S2).child(note_tags_strip(note, t, mobile)));
    }

    if !note.trashed {
        let mut add_label = text("+ Add block")
            .font(ty::SMALL)
            .color(t.ink_subtle)
            .group_color(t.ink);
        if !note.blocks.is_empty() {
            add_label = add_label.group_opacity(0.0, 1.0);
        }
        inner = inner.child(
            row()
                .key("btn-add-block")
                .label("Add block")
                .w_full()
                .h(if mobile { TOUCH_TARGET } else { space::S8 })
                .center_y()
                .hover_group()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.append_block("paragraph", tx))
                .child(add_label),
        );
    }

    let pane = page(s, note, "editor-pane", "editor-scroll", inner, t, mobile);
    if mobile && !note.trashed {
        pane.children(mobile_note_dock(s, note, t))
    } else {
        pane
    }
}

/// Compact 48pt UpNote-style formatting bar pinned right above the mobile soft keyboard while
/// editing a note: `/` block menu, To-Do toggle, `H` headline toggle, Undo/Redo, indent controls
/// on list items, and keyboard dismiss.
fn mobile_note_dock(s: &AppState, note: &NoteDetail, t: Palette) -> Option<El> {
    let id = s.focused_block_id.as_deref()?;
    let blk = note.blocks.iter().find(|b| b.id == id)?;
    let is_heading = matches!(blk.block_type.as_str(), "h1" | "h2" | "h3");
    let is_todo = blk.block_type == "todo";
    let is_list_item = matches!(blk.block_type.as_str(), "todo" | "bullet" | "numbered");
    let slash_open = s
        .slash_menu
        .as_ref()
        .is_some_and(|m| m.block_id == blk.id);

    let dock_btn = |key: &'static str, label: &'static str, active: bool| {
        el().key(key)
            .label(label)
            .size(TOUCH_TARGET, TOUCH_TARGET)
            .center()
            .shrink_by(0.0)
            .radius(radius::MD)
            .continuous_corners()
            .fill(if active {
                t.surface_hover
            } else {
                Color::TRANSPARENT
            })
            .press_scale(0.96)
            .press_motion(press_down(), press_up())
            .cursor(Cursor::Pointer)
    };

    let mut left = row()
        .gap(2.0)
        .center_y()
        .child(
            dock_btn("btn-mob-slash", "Block menu", slash_open)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState| s.toggle_slash_for_active_block())
                .child(
                    icon(&icons::SLASH_BOX, 20.0)
                        .color(if slash_open { t.ink } else { t.ink_muted }),
                ),
        )
        .child(
            dock_btn("btn-mob-todo", "Toggle to-do", is_todo)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_todo_active_block(tx))
                .child(
                    icon(&icons::TODO_BOX, 20.0)
                        .color(if is_todo { t.ink } else { t.ink_muted }),
                ),
        )
        .child(
            dock_btn("btn-mob-heading", "Toggle headline", is_heading)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_heading_active_block(tx))
                .child(
                    text("H")
                        .font(ty::toolbar(true))
                        .color(if is_heading { t.ink } else { t.ink_muted }),
                ),
        )
        .child(
            dock_btn("btn-mob-undo", "Undo", false)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.undo_last(tx);
                })
                .child(icon(&icons::UNDO, 19.0).color(t.ink_muted)),
        )
        .child(
            dock_btn("btn-mob-redo", "Redo", false)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.redo_last(tx);
                })
                .child(icon(&icons::REDO, 19.0).color(t.ink_muted)),
        );
    if is_list_item {
        left = left.children(indent_controls(blk, TOUCH_TARGET, t));
    }

    Some(
        row()
            .key("note-edit-dock")
            .w_full()
            .h(48.0)
            .shrink_by(0.0)
            .px(10.0)
            .justify_between()
            .center_y()
            .fill(t.surface)
            .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
            .child(left)
            .child(
                dock_btn("btn-mob-hide-kb", "Done editing", false)
                    .on_press(|s: &mut AppState| s.dismiss_mobile_keyboard())
                    .child(icon(&icons::CHEVRON_DOWN, 20.0).color(t.ink)),
            ),
    )
}

/// Advances the per-indent counters past `blk` and returns its number in a numbered list.
/// Moving back out restarts every deeper level. Any other kind of block ends the runs at its own
/// level and deeper, so a bullet nested under `1.` still lets `2.` follow.
pub fn next_number(counters: &mut [usize; 4], blk: &BlockItem) -> usize {
    let level = blk.indent.clamp(0, 3) as usize;
    if blk.block_type != "numbered" {
        counters[level..].fill(0);
        return 0;
    }
    counters[level] += 1;
    counters[level + 1..].fill(0);
    counters[level]
}

/// The content column Note and List views share, so switching between them never jumps.
pub fn page_column(mobile: bool) -> El {
    col()
        .w_full()
        .max_w(EDITOR_MAX_WIDTH)
        .px(if mobile { MOBILE_GUTTER } else { 44.0 })
        .pt(if mobile { 16.0 } else { 32.0 })
        .gap(10.0)
}

/// Toolbar, Trash banner and the scrolling page around `inner`. Each note scrolls under a key of
/// its own, so opening one always starts at its top.
pub fn page(
    s: &AppState,
    note: &NoteDetail,
    pane_key: &str,
    scroll_key: &str,
    inner: El,
    t: Palette,
    mobile: bool,
) -> El {
    let mut pane = col()
        .key(pane_key.to_string())
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.canvas)
        .child(editor_toolbar(s, note, t, mobile));
    if s.detached_deleted_note {
        pane = pane.child(deleted_banner(t, mobile));
    } else if note.trashed {
        pane = pane.child(trash_banner(s, t, mobile));
    }
    let mut content = col()
        .key(format!("{scroll_key}-{}-{}", note.id, s.opened))
        .w_full()
        .items_center()
        .child(inner.shrink_by(0.0));
    let mut tail = el().w_full().min_h(48.0).grow(1.0).shrink_by(0.0);
    if !note.trashed {
        // The rest of the page below the text is a place to type too.
        tail = tail
            .key("canvas-tail")
            .label("Write below")
            .focusable(false)
            // Never over a row that is still sliding into place, where it would take its press.
            .frame_motion(Anim::INSTANT)
            .cursor(Cursor::Text)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.focus_canvas_tail(tx));
    }
    content = content.child(tail);
    pane.child(
        content
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_margin(space::S3)
            .scroll_edge_fade(20.0)
            .grow(1.0)
            .min_h(0.0),
    )
}

/// Above a note another device deleted for good while it was open: what is on screen is the
/// only copy left. Mobile has room for the actions only on a line of their own.
fn deleted_banner(t: Palette, mobile: bool) -> El {
    let divider = || {
        el().size(1.0, 14.0)
            .mx(if mobile { 6.0 } else { space::S1 })
            .fill(t.border)
    };
    let message = text("Deleted on another device")
        .font(ty::SMALL_MEDIUM)
        .color(t.ink_muted);
    let actions = row()
        .center_y()
        .child(ink_button(
            "btn-deleted-restore",
            "Restore copy",
            t,
            mobile,
            |s: &mut AppState| s.restore_detached_copy(),
        ))
        .child(divider())
        .child(ghost_button(
            "btn-deleted-copy",
            "Copy Markdown",
            false,
            t,
            mobile,
            |s: &mut AppState, tx: &mut rune::Tx| s.export_active_markdown(tx),
        ))
        .child(divider())
        .child(ghost_button(
            "btn-deleted-dismiss",
            "Dismiss",
            false,
            t,
            mobile,
            |s: &mut AppState| s.dismiss_detached(),
        ));
    let banner = row()
        .key("deleted-banner")
        .w_full()
        .shrink_by(0.0)
        .justify_center()
        .center_y()
        .fill(t.surface)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .live_region(rune::LiveRegion::Polite);
    if mobile {
        return banner.child(
            col()
                .w_full()
                .px(MOBILE_GUTTER)
                .pt(space::S3)
                .child(message)
                .child(actions.ml(-space::S2)),
        );
    }
    banner.h(40.0).child(
        row()
            .w_full()
            .max_w(EDITOR_MAX_WIDTH)
            .pl(44.0)
            .pr(44.0 - 9.0)
            .justify_between()
            .center_y()
            .child(message)
            .child(actions),
    )
}

/// One quiet line above a trashed note, aligned to the writing column below. Deleting for good
/// takes a second, inline press.
fn trash_banner(s: &AppState, t: Palette, mobile: bool) -> El {
    let divider = el()
        .size(1.0, 14.0)
        .mx(if mobile { 6.0 } else { space::S1 })
        .fill(t.border);
    let (message, actions) = if s.confirm_purge_active {
        (
            "Delete permanently?",
            row()
                .center_y()
                .child(danger_button(
                    "btn-purge-note-confirm",
                    "Delete",
                    t,
                    mobile,
                    |s: &mut AppState| s.purge_active(),
                ))
                .child(divider)
                .child(ghost_button(
                    "btn-purge-note-cancel",
                    "Cancel",
                    false,
                    t,
                    mobile,
                    |s: &mut AppState| s.confirm_purge_active = false,
                )),
        )
    } else {
        (
            "In Trash",
            row()
                .center_y()
                .child(ink_button(
                    "btn-restore-note",
                    "Restore",
                    t,
                    mobile,
                    |s: &mut AppState| s.restore_active(),
                ))
                .child(divider)
                .child(ghost_button(
                    "btn-purge-note",
                    "Delete permanently",
                    true,
                    t,
                    mobile,
                    |s: &mut AppState| s.confirm_purge_active = true,
                )),
        )
    };
    row()
        .key("trash-banner")
        .w_full()
        .h(if mobile { TOUCH_TARGET } else { 40.0 })
        .shrink_by(0.0)
        .justify_center()
        .center_y()
        .fill(t.surface)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(
            row()
                .w_full()
                .max_w(EDITOR_MAX_WIDTH)
                .pl(if mobile { MOBILE_GUTTER } else { 44.0 })
                .pr(if mobile {
                    MOBILE_GUTTER - space::S2
                } else {
                    44.0 - 9.0
                })
                .justify_between()
                .center_y()
                .child(
                    text(message)
                        .font(ty::SMALL_MEDIUM)
                        .color(if s.confirm_purge_active {
                            t.ink
                        } else {
                            t.ink_muted
                        }),
                )
                .child(actions),
        )
}

pub fn editor_toolbar(s: &AppState, note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let mut left = row().center_y();
    if mobile {
        left = left.child(back_button(t));
    } else if !s.sidebar_open {
        left = left.child(collapsed_sidebar_buttons(t));
    }

    let mut actions = row().gap(space::S1).center_y();
    if !note.trashed {
        let pin_h = if mobile { space::S8 } else { 28.0 };
        actions = actions.child(
            el().key("btn-toggle-pin")
                .label(if note.pinned { "Unpin note" } else { "Pin note" })
                .h(if mobile { TOUCH_TARGET } else { 28.0 })
                .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
                .center()
                .hover_group()
                .press_group()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppState| s.toggle_pin_active())
                .child(
                    row()
                        .h(pin_h)
                        .px(9.0)
                        .gap(6.0)
                        .center_y()
                        .radius(radius::MD)
                        .continuous_corners()
                        .group_press_scale(0.96)
                        .press_motion(press_down(), press_up())
                        .group_fill(t.surface_hover)
                        .children(note.pinned.then(|| {
                            el().size(5.0, 5.0).radius(radius::PILL).fill(t.accent_red)
                        }))
                        .child(
                            text(if note.pinned { "Pinned" } else { "Pin" })
                                .font(ty::toolbar(mobile))
                                .color(if note.pinned { t.ink } else { t.ink_muted })
                                .group_color(t.ink),
                        ),
                ),
        );
    }

    let mut more = chrome_button(
        "btn-overflow-menu",
        &icons::MORE_HORIZONTAL,
        "More actions",
        mobile,
        t,
        |s: &mut AppState| s.overflow_open = !s.overflow_open,
    )
    .expanded(s.overflow_open);
    if s.overflow_open {
        more = more.fill(if mobile { t.surface } else { t.surface_hover });
    }
    actions = actions.child(more);

    toolbar_bar(t, mobile).child(left).child(actions)
}

/// The empty top bar of the main pane; its hairline lines up with the sidebar header's.
pub fn toolbar_bar(t: Palette, mobile: bool) -> El {
    row()
        .key("editor-toolbar")
        .w_full()
        .h(if mobile {
            HEADER_HEIGHT_MOBILE
        } else {
            HEADER_HEIGHT
        })
        .shrink_by(0.0)
        .pl(if mobile { MOBILE_GUTTER } else { 12.0 })
        .pr(if mobile { 4.0 } else { 12.0 })
        .justify_between()
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
}

/// `‹ Notes`, optically nudged left so the chevron tip aligns flush with the mobile title gutter.
pub fn back_button(t: Palette) -> El {
    row()
        .key("mobile-back-btn")
        .label("Back to notes")
        .h(TOUCH_TARGET)
        .min_w(TOUCH_TARGET)
        .ml(-6.0)
        .pr(space::S3)
        .gap(6.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState| s.return_to_list())
        .child(rune::icon(&icons::CHEVRON_LEFT, 20.0).color(t.ink))
        .child(text("Notes").font(ty::toolbar(true)).color(t.ink))
}

/// What the hidden sidebar's header offered: show it again, search, and a new note.
pub fn collapsed_sidebar_buttons(t: Palette) -> El {
    row()
        .gap(2.0)
        .center_y()
        .child(chrome_button(
            "sidebar-open-btn",
            &icons::SIDEBAR,
            "Show sidebar (⌘\\)",
            false,
            t,
            |s: &mut AppState| s.toggle_sidebar(),
        ))
        .child(chrome_button(
            "toolbar-search-btn",
            &icons::SEARCH,
            "Search notes (⌘K)",
            false,
            t,
            |s: &mut AppState, tx: &mut rune::Tx| s.open_palette(Some(tx)),
        ))
        .child(chrome_button(
            "toolbar-new-note-btn",
            &icons::NOTE_PLUS,
            "New note (⌘N)",
            false,
            t,
            |s: &mut AppState, tx: &mut rune::Tx| s.create_new_note("note", Some(tx)),
        ))
}

/// `···` overflow menu for both desktop and mobile. Mounted at the root, anchored under
/// `btn-overflow-menu`. A trashed note can only be copied; its banner has the rest.
pub fn overflow_menu(note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let item = |button: El| button.w_full().justify_start().px(space::S3);
    let copy = item(ghost_button(
        "btn-export-md",
        "Copy Markdown",
        false,
        t,
        mobile,
        |s: &mut AppState, tx: &mut rune::Tx| s.export_active_markdown(tx),
    ));
    let menu = popover_surface(t)
        .key("overflow-menu")
        .role("menu")
        .w(196.0)
        .modal(true, |s: &mut AppState| s.overflow_open = false)
        .anchored_fit(
            "btn-overflow-menu",
            Side::Bottom,
            Align::End,
            if mobile { 2.0 } else { space::S1 },
        );
    if note.trashed {
        return menu.child(copy);
    }
    let trash = if mobile {
        danger_button("btn-trash-note", "Move to Trash", t, true, |s: &mut AppState| {
            s.trash_active()
        })
    } else {
        ghost_button(
            "btn-trash-note",
            "Move to Trash",
            true,
            t,
            false,
            |s: &mut AppState| s.trash_active(),
        )
    };
    menu.child(item(ghost_button(
        "btn-convert-kind",
        if note.kind == "list" {
            "To Note"
        } else {
            "To List"
        },
        false,
        t,
        mobile,
        |s: &mut AppState| s.toggle_kind_active(),
    )))
    .child(copy)
    .child(el().w_full().h(1.0).my(space::S1).fill(t.border))
    .child(item(trash))
}

pub fn note_title_input(s: &AppState, note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let style = if mobile { ty::TITLE_MOBILE } else { ty::TITLE };
    let mut input = text_input(&s.title_edit, style)
        .key("note-title-input")
        .label("Note title")
        .placeholder("Untitled", t.ink_subtle)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .w_full()
        .read_only(note.trashed)
        .on_edit(|s: &mut AppState| &mut s.title_edit)
        .on_input_change(|s: &mut AppState, tx| s.on_title_changed(tx))
        .on_focus_change(|s: &mut AppState, focused, _| {
            s.title_focused = focused;
            if !focused {
                s.flush_pending_edits();
            }
        })
        .on_input_key(|s: &mut AppState, ev: &KeyEvent, tx| {
            let into_body = match ev.key {
                Key::Enter => true,
                Key::Down if !ev.mods.shift && !ev.mods.cmd => {
                    tx.input_at_visual_edge("note-title-input", false) != Some(false)
                }
                _ => false,
            };
            if into_body && s.active_is_editable() {
                s.focus_body_from_title(tx);
            }
            into_body
        });
    if !s.title_focused {
        input = conceal_shown_tags(input, &s.title_edit.text, &note.tags);
    }
    unbounded(input, style)
}

/// Hides trailing `#tags` the header pills already show, while their field is at rest.
fn conceal_shown_tags(input: El, text: &str, tags: &[String]) -> El {
    let shown = resting_text_len(text, tags);
    if shown < text.len() {
        input.conceal([shown..text.len()])
    } else {
        input
    }
}

/// Quiet borderless `#tags` strip shown below a Note's prose when it has tags.
fn note_tags_strip(note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let mut r = row()
        .key("note-meta")
        .w_full()
        .gap(if mobile { space::S1 } else { 6.0 })
        .center_y()
        .flex_wrap();
    for (idx, tag) in note.tags.iter().enumerate() {
        let name = tag.clone();
        let pill = el()
            .h(if mobile { 28.0 } else { 22.0 })
            .px(6.0)
            .center()
            .radius(radius::PILL)
            .group_fill(t.surface)
            .child(
                text(format!("#{tag}"))
                    .font(ty::meta(mobile))
                    .color(t.ink_muted)
                    .group_color(t.ink),
            );
        let mut btn = if idx == 0 {
            row()
                .key(format!("editor-tag-{tag}"))
                .h(if mobile { TOUCH_TARGET } else { 22.0 })
                .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
                .ml(-6.0)
                .center_y()
        } else {
            el().key(format!("editor-tag-{tag}"))
                .h(if mobile { TOUCH_TARGET } else { 22.0 })
                .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
                .center()
        };
        btn = btn
            .hover_group()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut AppState| s.filter_by_note_tag(&name))
            .child(pill);
        r = r.child(btn);
    }
    r
}

/// Quiet borderless `#tags` at rest (subtle pill on hover), then when the note last changed
/// (plus quiet list completion count in List mode).
pub fn meta_tags_row(note: &NoteDetail, now_ms: i64, t: Palette, mobile: bool) -> El {
    let mut r = row()
        .key("note-meta")
        .w_full()
        .gap(if mobile { space::S1 } else { 6.0 })
        .center_y()
        .flex_wrap();
    if mobile && !note.tags.is_empty() {
        r = r.my(-7.0);
    }
    for (idx, tag) in note.tags.iter().enumerate() {
        let name = tag.clone();
        let pill = el()
            .h(if mobile { 26.0 } else { 22.0 })
            .px(6.0)
            .center()
            .radius(radius::PILL)
            .group_fill(t.surface)
            .child(
                text(format!("#{tag}"))
                    .font(ty::meta(mobile))
                    .color(t.ink_muted)
                    .group_color(t.ink),
            );
        let mut btn = if idx == 0 {
            row()
                .key(format!("editor-tag-{tag}"))
                .h(if mobile { TOUCH_TARGET } else { 22.0 })
                .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
                .ml(-6.0)
                .center_y()
        } else {
            el().key(format!("editor-tag-{tag}"))
                .h(if mobile { TOUCH_TARGET } else { 22.0 })
                .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
                .center()
        };
        btn = btn
            .hover_group()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut AppState| s.filter_by_note_tag(&name))
            .child(pill);
        r = r.child(btn);
    }
    let ago = match format_relative_time(note.updated_at, now_ms).as_str() {
        "now" => "just now".to_string(),
        "Yesterday" => "yesterday".to_string(),
        elapsed => format!("{elapsed} ago"),
    };
    let updated = format!("Updated {ago}");
    let mut updated_el = text(updated)
        .font(ty::SMALL)
        .font_features([(*b"tnum", 1)])
        .color(t.ink_subtle);
    if !note.tags.is_empty() {
        updated_el = updated_el.pl(space::S1);
    }
    if note.kind == "list" {
        let total = note.blocks.iter().filter(|b| b.block_type == "todo").count();
        if total > 0 {
            let done = note
                .blocks
                .iter()
                .filter(|b| b.block_type == "todo" && b.checked)
                .count();
            // Keep the completion count and miniature track indivisible so the track never
            // orphans onto a new line on narrow mobile viewports (e.g. 360pt).
            let status = row()
                .gap(8.0)
                .center_y()
                .shrink_by(0.0)
                .child(
                    text(format!("· {done} of {total} done"))
                        .font(ty::SMALL)
                        .font_features([(*b"tnum", 1)])
                        .color(t.ink_subtle),
                )
                .child(list_progress(done as i64, total as i64, t));
            return r.child(updated_el).child(status);
        }
    }
    r.child(updated_el)
}

/// A block's text field, shared by both views. `on_key` runs before the field sees a key.
/// At rest it hides trailing `#tags` the header pills already show; focus brings them back.
pub fn block_input(
    s: &AppState,
    note: &NoteDetail,
    blk: &BlockItem,
    style: TextStyle,
    label: &str,
    placeholder: &str,
    t: Palette,
    on_key: impl Fn(&mut AppState, &str, &KeyEvent, &mut rune::Tx) -> bool + 'static,
) -> El {
    let edit = s
        .block_edits
        .get(&blk.id)
        .expect("block_edits stays synchronized with active_note.blocks");
    let (edit_id, change_id) = (blk.id.clone(), blk.id.clone());
    let (focus_id, key_id) = (blk.id.clone(), blk.id.clone());
    let done = blk.block_type == "todo" && blk.checked;
    let muted = done || blk.block_type == "quote";

    let mut input = text_input(edit, style)
        .key(block_input_key(&blk.id))
        .label(label)
        .placeholder(placeholder, t.ink_subtle)
        .color(match (done, muted) {
            (true, _) => t.ink_subtle,
            (_, true) => t.ink_muted,
            _ => t.ink,
        })
        .caret(t.accent_red, t.selection_bg)
        .w_full()
        .read_only(note.trashed)
        .on_edit_opt(move |s: &mut AppState| s.block_edits.get_mut(&edit_id))
        .on_input_change(move |s: &mut AppState, tx| s.on_block_changed(&change_id, tx))
        .on_focus_change(move |s: &mut AppState, focused, _| s.on_block_focus(&focus_id, focused))
        .on_input_key(move |s: &mut AppState, ev: &KeyEvent, tx| {
            s.active_is_editable() && on_key(s, &key_id, ev, tx)
        });

    if blk.block_type == "code" {
        // Return adds a line instead of submitting the field; ⌘Return leaves the block.
        input = input.return_inserts_newline(true);
    }
    let focused = s.focused_block_id.as_deref() == Some(&blk.id);
    if !focused && blk.block_type != "code" {
        input = conceal_shown_tags(input, &edit.text, &note.tags);
    }
    if done && !edit.text.is_empty() {
        input = input.strike(0, edit.text.len(), Some(t.strike_color()));
    }
    input
}

/// The checkbox glyph itself; callers wrap it in a `.hover_group().press_group()` hit target.
pub fn checkbox_visual(checked: bool, size: f32, t: Palette) -> El {
    let mut square = el()
        .size(size, size)
        .center()
        .radius(radius::SM)
        .continuous_corners()
        .fill(if checked { t.primary_bg } else { t.canvas })
        .border(
            1.25,
            if checked {
                t.primary_bg
            } else {
                t.checkbox_border
            },
        )
        .group_press_scale(0.90)
        .press_motion(press_down(), press_up());
    if !checked {
        square = square.group_border(t.ink_muted).group_fill(t.surface);
    }
    if checked {
        square.child(
            icon(&icons::CHECK, size * 0.72)
                .color(t.primary_fg)
                .transition(Transition::scale(0.90).combined(Transition::opacity()))
                .transition_motion(Curve::tween(0.14, Easing::EASE_OUT), Anim::INSTANT),
        )
    } else {
        square
    }
}

fn block_row(
    s: &AppState,
    note: &NoteDetail,
    blk: &BlockItem,
    idx: usize,
    numbered_idx: usize,
    t: Palette,
    mobile: bool,
) -> El {
    let indent_px = (blk.indent.clamp(0, 3) as f32) * marker_width(mobile);
    if blk.block_type == "divider" {
        let row_el = row().key(format!("block-row-{}", blk.id)).w_full();
        return divider_row(s, row_el, blk, !note.trashed, t, mobile);
    }

    let focused = s.focused_block_id.as_deref() == Some(&blk.id);
    let is_code = blk.block_type == "code";
    let is_heading = matches!(blk.block_type.as_str(), "h1" | "h2" | "h3");
    let is_blank_first = idx == 0 && note.blocks.len() == 1 && s.block_text(blk).trim().is_empty();
    let (style, label, placeholder, top_pad) = match blk.block_type.as_str() {
        "h1" if idx == 0 => (
            ty::headline(mobile),
            "Headline",
            if is_blank_first { "Type / for menu..." } else { "Heading 1" },
            0.0,
        ),
        "h1" => (ty::h1(mobile), "Heading 1", "Heading 1", 28.0),
        "h2" => (ty::h2(mobile), "Heading 2", "Heading 2", if idx == 0 { 0.0 } else { 22.0 }),
        "h3" => (ty::h3(mobile), "Heading 3", "Heading 3", if idx == 0 { 0.0 } else { 16.0 }),
        "quote" => (ty::quote(mobile), "Quote", "Quote", space::S1),
        "code" => (ty::code(mobile), "Code", "Code", space::S1),
        "todo" => (ty::body(mobile), "To-do", "To-do", 2.0),
        "bullet" => (ty::body(mobile), "List item", "List item", 2.0),
        "numbered" => (ty::body(mobile), "Numbered item", "List item", 2.0),
        // The hint shows where typing will land, not on every blank line.
        _ if focused || note.blocks.len() == 1 => {
            (ty::body(mobile), "Paragraph", "Type / for menu...", 2.0)
        }
        _ => (ty::body(mobile), "Paragraph", "", 2.0),
    };
    let input = block_input(
        s,
        note,
        blk,
        style,
        label,
        placeholder,
        t,
        move |s, id, ev, tx| handle_block_key(s, id, is_code, ev, tx),
    );
    let field = unbounded(input, style).grow(1.0).min_w(0.0);
    let block = row()
        .key(format!("block-row-{}", blk.id))
        .w_full()
        .pl(indent_px);
    let mw = marker_width(mobile);

    match blk.block_type.as_str() {
        "code" => block
            .py(6.0)
            .child(code_card(s, blk, field, t, mobile).grow(1.0).min_w(0.0)),
        "quote" => block.py(space::S1).child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .pl(14.0)
                .py(space::S1)
                .child(
                    el().pin(Some(0.0), Some(3.0), None, Some(3.0))
                        .w(2.0)
                        .radius(radius::PILL)
                        .fill(if focused {
                            t.ink_muted
                        } else {
                            t.border_strong
                        }),
                )
                .child(field),
        ),
        "todo" => {
            // The square sits flush with the text column; its hit box overhangs it evenly.
            let cb = checkbox_size(mobile);
            let hit = if mobile { TOUCH_TARGET } else { 26.0 };
            let overhang = (hit - cb) / 2.0;
            let id = blk.id.clone();
            let want_checked = !blk.checked;
            let mut check = el()
                .key(format!("inline-todo-check-{}", blk.id))
                .role("checkbox")
                .label("Done")
                .checked(blk.checked)
                .size(hit, hit)
                .ml(-overhang)
                .center()
                .shrink_by(0.0)
                .radius(radius::MD)
                .continuous_corners()
                .child(checkbox_visual(blk.checked, cb, t));
            if !note.trashed {
                let press_id = id.clone();
                check = check
                    .hover_group()
                    .press_group()
                    .cursor(Cursor::Pointer)
                    .on_pressing_change(move |s: &mut AppState, pressing, tx| {
                        s.on_checkbox_pressing(&press_id, pressing, want_checked, tx);
                    })
                    .on_press(move |s: &mut AppState| s.set_todo_checked(&id, want_checked));
                if !mobile {
                    check = check.hover_fill(t.surface_hover);
                }
            }
            block.py(1.0).items_start().child(check).child(
                el().grow(1.0)
                    .min_w(0.0)
                    .ml((mw - (hit - overhang)).max(0.0))
                    .pt((hit - ty::body_line(mobile)) / 2.0)
                    .child(field),
            )
        }
        kind => {
            let block = block
                .pt(top_pad)
                .pb(if is_heading { 0.0 } else { 2.0 })
                .items_start();
            let marker = match kind {
                "bullet" => Some(text("•").font(ty::body_medium(mobile)).color(t.ink_muted)),
                "numbered" => Some(
                    text(format!("{numbered_idx}."))
                        .font(ty::body(mobile))
                        .color(t.ink_muted),
                ),
                _ => None,
            };
            match marker {
                Some(marker) => block
                    .child(
                        el().w(mw)
                            .shrink_by(0.0)
                            .pl(if kind == "bullet" { 6.0 } else { 0.0 })
                            .child(marker),
                    )
                    .child(field),
                None => block.child(field),
            }
        }
    }
}

/// A full-width rule in `row_el`. Its delete control floats over the right end on hover or focus;
/// touch has neither, so there a tap on the rule shows it.
pub fn divider_row(
    s: &AppState,
    row_el: El,
    blk: &BlockItem,
    editable: bool,
    t: Palette,
    mobile: bool,
) -> El {
    let line = row_el
        .h(if mobile { TOUCH_TARGET } else { 24.0 })
        .gap(8.0)
        .center_y()
        .hover_group()
        .child(el().grow(1.0).h(1.0).fill(t.border_strong))
        .child(
            el().size(3.0, 3.0)
                .shrink_by(0.0)
                .radius(radius::PILL)
                .fill(t.border_strong),
        )
        .child(el().grow(1.0).h(1.0).fill(t.border_strong));
    if !editable {
        return line;
    }
    if !mobile {
        return line.child(
            divider_delete(&blk.id, 24.0, t)
                .pin(None, Some(0.0), Some(0.0), None)
                .fill(t.canvas)
                .group_opacity(0.0, 1.0),
        );
    }
    let id = blk.id.clone();
    let shown = s.active_divider_id.as_deref() == Some(&blk.id);
    line.label("Divider")
        .on_press(move |s: &mut AppState| {
            s.active_divider_id = (s.active_divider_id.as_ref() != Some(&id)).then(|| id.clone());
        })
        .children(shown.then(|| divider_delete(&blk.id, TOUCH_TARGET, t)))
}

fn divider_delete(block_id: &str, size: f32, t: Palette) -> El {
    let id = block_id.to_string();
    icon_button(
        format!("divider-del-{block_id}"),
        &icons::CLOSE,
        "Delete divider",
        size,
        true,
        t,
        move |s: &mut AppState| s.delete_block_by_id(&id),
    )
    .focusable(true)
    .press_on_return()
}

/// Code on a quiet surface, with its language and an inline `Copy` -> `Copied` confirmation button.
fn code_card(s: &AppState, blk: &BlockItem, field: El, t: Palette, mobile: bool) -> El {
    let id = blk.id.clone();
    let copied = s
        .copied_code_block
        .as_ref()
        .is_some_and(|(bid, _)| bid == &blk.id);
    let copy_btn = {
        let mut btn = row()
            .key(format!("btn-copy-code-{}", blk.id))
            .label(if copied { "Copied" } else { "Copy code" })
            .h(if mobile { TOUCH_TARGET } else { 24.0 })
            .min_w(if mobile { 84.0 } else { 78.0 })
            .px(8.0)
            .gap(4.0)
            .justify_end()
            .center_y()
            .shrink_by(0.0)
            .radius(radius::MD)
            .continuous_corners()
            .hover_group()
            .press_scale(0.97)
            .press_motion(press_down(), press_up())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut AppState, tx: &mut rune::Tx| s.copy_code_block(&id, tx));
        if !mobile {
            btn = btn.hover_fill(t.surface_hover);
        }
        if copied {
            btn.child(icon(&icons::CHECK, 12.0).color(t.ink).shrink_by(0.0))
                .child(text("Copied").font(ty::SMALL_MEDIUM).color(t.ink))
        } else {
            btn.child(
                text("Copy")
                    .font(ty::SMALL_MEDIUM)
                    .color(t.ink_muted)
                    .group_color(t.ink),
            )
        }
    };
    let mut card = col()
        .radius(radius::LG)
        .continuous_corners()
        .fill(t.surface)
        .border(1.0, t.border);
    if let Some(rim) = t.card_specular() {
        card = card.box_shadow(rim);
    }
    card.child(
        row()
            .w_full()
            .h(if mobile { TOUCH_TARGET } else { 32.0 })
            .pl(14.0)
            .pr(4.0)
            .justify_between()
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
            .child(
                text(code_language(&blk.props_json))
                    .font(ty::meta(mobile))
                    .color(t.ink_subtle),
            )
            .child(copy_btn),
    )
    .child(el().w_full().px(14.0).py(12.0).child(field))
}

/// Whether an arrow key should leave the field: only from its first or last drawn line, so
/// wrapped and multi-line text is walked line by line first.
pub fn caret_leaves_field(ev: &KeyEvent, block_id: &str, tx: &rune::Tx) -> Option<isize> {
    if ev.mods.shift || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return None;
    }
    let (delta, top) = match ev.key {
        Key::Up => (-1, true),
        Key::Down => (1, false),
        _ => return None,
    };
    (tx.input_at_visual_edge(&block_input_key(block_id), top) != Some(false)).then_some(delta)
}

fn handle_block_key(
    s: &mut AppState,
    block_id: &str,
    is_code: bool,
    ev: &KeyEvent,
    tx: &mut rune::Tx,
) -> bool {
    // Slash menu keyboard navigation takes priority when open on this block.
    if s.slash_menu.as_ref().is_some_and(|m| m.block_id == block_id) {
        match &ev.key {
            Key::Escape => {
                s.dismiss_slash_menu();
                return true;
            }
            Key::Down => {
                s.move_slash_selection(1, tx);
                return true;
            }
            Key::Up => {
                s.move_slash_selection(-1, tx);
                return true;
            }
            Key::Enter => {
                s.on_block_enter(block_id, tx);
                return true;
            }
            _ => {}
        }
    }

    match &ev.key {
        Key::Enter if !is_code && !ev.mods.shift => {
            s.on_block_enter(block_id, tx);
            true
        }
        Key::Enter if is_code && ev.mods.cmd => {
            s.insert_paragraph_after(block_id, tx);
            true
        }
        Key::Backspace if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            s.on_block_backspace(block_id, tx)
        }
        Key::Tab if is_code => {
            s.indent_code_text(block_id, ev.mods.shift, tx);
            true
        }
        Key::Tab => {
            s.indent_block(block_id, if ev.mods.shift { -1 } else { 1 });
            true
        }
        _ => match caret_leaves_field(ev, block_id, tx) {
            Some(delta) if s.focus_adjacent_block(block_id, delta, tx) => true,
            Some(-1) if s.active_is_list() => {
                tx.focus("note-title-input", false);
                true
            }
            _ => false,
        },
    }
}

/// The `/` menu. Mounted at the root and anchored to the block being typed in, so opening it
/// never moves the page; it flips above the line when there is no room below.
pub fn slash_menu_popover(s: &AppState, block_id: &str, t: Palette, mobile: bool) -> El {
    let items = s.filtered_slash_commands();
    let selected = s.slash_menu.as_ref().map_or(0, |m| m.selected);
    let row_h = if mobile { TOUCH_TARGET } else { 32.0 };

    let mut list = col().w_full();
    if items.is_empty() {
        list = list.child(
            row()
                .h(row_h)
                .px(10.0)
                .center_y()
                .child(text("No matching blocks").font(ty::SMALL).color(t.ink_subtle)),
        );
    }
    for (idx, cmd) in items.iter().enumerate() {
        let block_type = cmd.block_type;
        let active = idx == selected;
        let glyph_color = if active { t.ink } else { t.ink_muted };
        let badge_glyph = match block_type {
            "todo" => icon(&icons::TODO_BOX, 12.0).color(glyph_color),
            "code" => icon(&icons::CODE_BRACKETS, 12.0).color(glyph_color),
            "h1" => text("H1").font(ty::MONO_XS).color(glyph_color),
            "h2" => text("H2").font(ty::MONO_XS).color(glyph_color),
            "h3" => text("H3").font(ty::MONO_XS).color(glyph_color),
            "bullet" => text("•").font(ty::SMALL_MEDIUM).color(glyph_color),
            "numbered" => text("1.").font(ty::MONO_XS).color(glyph_color),
            "quote" => icon(&icons::QUOTE_MARK, 12.0).color(glyph_color),
            "divider" => text("—").font(ty::MONO_XS).color(glyph_color),
            _ => text("¶").font(ty::MONO_XS).color(glyph_color),
        };
        let badge = el()
            .size(20.0, 20.0)
            .shrink_by(0.0)
            .center()
            .radius(radius::SM)
            .continuous_corners()
            .fill(if active { t.canvas } else { t.surface })
            .border(1.0, if active { t.border_strong } else { t.border })
            .child(badge_glyph);
        list = list.child(
            row()
                .key(format!("slash-opt-{block_type}"))
                .w_full()
                .h(row_h)
                .shrink_by(0.0)
                .px(10.0)
                .gap(8.0)
                .justify_between()
                .center_y()
                .radius(radius::MD)
                .continuous_corners()
                .fill(if active {
                    t.surface_hover
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active { t.surface_hover } else { t.surface })
                .cursor(Cursor::Pointer)
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.apply_slash_command(block_type, tx);
                })
                .children(active.then(|| selection_tick("slash-active-tick", 12.0, t)))
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(badge)
                        .child(text(cmd.label).font(ty::SMALL_MEDIUM).color(t.ink)),
                )
                .child(
                    text(cmd.shortcut.trim())
                        .font(ty::meta(mobile))
                        .color(if active { t.ink_muted } else { t.ink_subtle }),
                ),
        );
    }

    popover_surface(t)
        .key("slash-menu")
        .w(248.0)
        // Desktop fits every block type; mobile cuts through a row, so it is clear it scrolls.
        .max_h(if mobile { 296.0 } else { 336.0 })
        .preserve_focus_on_press(true)
        .anchored_fit(block_input_key(block_id), Side::Bottom, Align::Start, 6.0)
        .child(
            list.scroll(ScrollSpec {
                stick_bottom: false,
            })
            .key("slash-scroll")
            .scroll_margin(4.0)
            .scroll_edge_fade(20.0)
            .shrink()
            .min_h(0.0),
        )
}
