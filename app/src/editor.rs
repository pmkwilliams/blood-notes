//! Single-document rich Note editor (`kind == "note"`), plus the toolbar, title and menus
//! shared with dedicated List mode (`kind == "list"`).

use crate::bridge::{BlockItem, NoteDetail};
use crate::state::{AppState, block_input_key, resting_text_len};
use crate::theme::{
    EDITOR_MAX_WIDTH, MOBILE_GUTTER, Palette, TOUCH_TARGET, radius, space, ty,
};
use crate::icons;
use crate::ui::{
    danger_button, ghost_button, icon_button, ink_button,
    popover_surface, press_down, press_up, selection_tick, unbounded,
};
use rune::{
    Align, Anim, Block, CodeBlockStyle, Color, Curve, Cursor, Easing, El, FieldMenuContext, Key,
    KeyEvent, Mark, PopupEntry, PopupItem, PopupMenu, RichStyle, ScrollFade, ScrollSpec, Shortcut,
    Side, TextStyle, Transition, col, el, icon, row, text, text_input,
};

const PASTE_PLAIN_TEXT_MENU_ID: &str = "paste-plain-text";

pub fn editor_view(
    s: &AppState,
    note: &NoteDetail,
    t: Palette,
    mobile: bool,
    titlebar_inset: f32,
) -> El {
    let matches = s.find_matches();
    let base_style = ty::body(mobile);
    // With no text to style, Rune draws the caret and hint in the base font.
    // Match the native H1 until the first typed or composing character takes over.
    let empty_title = s.doc_edit.text.is_empty()
        && s.doc_edit.preedit().is_none()
        && s.doc_edit.blocks().first() == Some(&Block::Heading(1));
    let (field_style, hint, hint_color) = if empty_title {
        let size = Block::Heading(1).heading_size(base_style.size).unwrap_or(base_style.size);
        let style = TextStyle {
            size,
            weight: base_style.weight + 250.0,
            line_height: base_style.line_px() * size / base_style.size,
            ..base_style
        };
        (style, "Untitled", t.ink_subtle.alpha(0.78))
    } else {
        (base_style, "Type / for menu…", t.ink_subtle)
    };
    let rich_style = RichStyle {
        code_fg: Some(t.accent_warm_ink),
        code_bg: t.surface_hover,
        code_block_bg: t.surface,
        link: t.accent_warm_ink,
        quote_bar: t.accent_warm,
        marker: Some(t.stone),
    };
    let code_style = CodeBlockStyle::new().padding(14.0, 12.0).spacing(8.0);
    // Completion is presentation only. Keep the author's rich marks and Markdown intact.
    let mut checked = false;
    let completed = s.doc_edit.paragraphs().into_iter().filter_map(|p| {
        let r = p.range;
        if !p.soft_break {
            checked = matches!(p.block, Block::Bullet(_))
                && crate::doc::task_marker(&s.doc_edit.text[r.clone()]) == Some(true);
        }
        let body = if p.soft_break { r.start } else { r.start + 4 };
        (checked && body < r.end).then_some((body, r.end, Some(t.ink_muted)))
    });
    let mut doc_field = text_input(&s.doc_edit, field_style)
        .key("note-doc-input")
        .label("Note document")
        .w_full()
        .min_h(base_style.line_px() * 6.0)
        .return_inserts_newline(true)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .rich_style(rich_style)
        .strikes(completed)
        .code_block_style(code_style)
        .placeholder(hint, hint_color)
        .read_only(note.trashed);

    if !note.trashed {
        doc_field = doc_field
            .on_edit(|s: &mut AppState| &mut s.doc_edit)
            .on_input_paste(|s: &mut AppState, content, tx| s.on_doc_paste(content, tx))
            .on_input_change(|s: &mut AppState, tx| s.on_doc_changed(tx))
            .on_input_selection(|s: &mut AppState, _| s.dismiss_stale_doc_slash())
            .on_input_press(|s: &mut AppState, press, tx| {
                press.mods() == rune::Mods::NONE
                    && press.glyph_offset().is_some_and(|byte| s.toggle_doc_task(Some(byte), tx))
            })
            .on_input_key(handle_doc_key)
            .field_menu(build_doc_field_menu, pick_doc_field_menu)
            .on_focus_change(|s: &mut AppState, focused, _| s.on_doc_focus(focused));
    }

    let focus_mode = !mobile && s.sidebar_display_width() <= 0.5;
    let mut inner = page_column(mobile, focus_mode).child(matches.paint(doc_field, "", t));

    // Quiet borderless `#tag` pills live unobtrusively below the prose when the note has tags.
    if !note.tags.is_empty() {
        inner = inner.child(el().w_full().pt(space::S2).child(note_tags_strip(note, t, mobile)));
    }

    let pane = page(
        s,
        note,
        "editor-pane",
        "editor-scroll",
        inner,
        t,
        mobile,
        titlebar_inset,
    );
    if s.find.open {
        pane.child(crate::find::bar(s, &matches, t, mobile))
    } else if mobile && !note.trashed {
        pane.children(mobile_note_dock(s, t))
    } else {
        pane
    }
}

fn build_doc_field_menu(
    s: &mut AppState,
    _ctx: &FieldMenuContext,
    menu: PopupMenu,
) -> PopupMenu {
    let enabled = s.active_is_editable()
        && !s.active_is_list()
        && menu.find("paste").is_none_or(PopupItem::is_enabled);
    let mut item = PopupItem::new(PASTE_PLAIN_TEXT_MENU_ID, "Paste Plain Text").enabled(enabled);
    if let Ok(shortcut) = "mod+shift+v".parse::<Shortcut>() {
        item = item.key_equivalent(shortcut);
    }
    insert_after_paste(menu, item)
}

fn pick_doc_field_menu(
    s: &mut AppState,
    id: &str,
    _ctx: &FieldMenuContext,
    tx: &mut rune::Tx,
) {
    if id == PASTE_PLAIN_TEXT_MENU_ID {
        s.request_doc_paste_plain_text(tx);
    }
}

fn insert_after_paste(menu: PopupMenu, extra: PopupItem) -> PopupMenu {
    let mut out = PopupMenu::new();
    if let Some(selected) = menu.selected_id() {
        out = out.selected(selected);
    }
    if let Some(style) = menu.menu_style() {
        out = out.style(style.clone());
    }
    if let Some(key) = menu.access_key_char() {
        out = out.access_key(key);
    }
    let mut inserted = false;
    for entry in menu.entries() {
        match entry {
            PopupEntry::Item(it) => {
                let is_paste = it.id() == "paste";
                out = out.item(it.clone());
                if is_paste && !inserted {
                    out = out.item(extra.clone());
                    inserted = true;
                }
            }
            PopupEntry::Separator => {
                out = out.separator();
            }
            PopupEntry::Submenu {
                title,
                menu: sub,
                enabled,
            } => {
                out = out.submenu_enabled(title.clone(), sub.clone(), *enabled);
            }
            _ => {}
        }
    }
    if !inserted {
        out = out.item(extra);
    }
    out
}

fn handle_doc_key(s: &mut AppState, ev: &KeyEvent, tx: &mut rune::Tx) -> bool {
    s.dismiss_stale_doc_slash();
    if ev.key == Key::Enter && ev.mods.cmd && !ev.mods.alt && !ev.mods.shift {
        return s.toggle_doc_task(None, tx);
    }
    if ev.mods == rune::Mods::NONE
        && s.slash_menu
            .as_ref()
            .is_some_and(|m| m.block_id == "note-doc-input")
    {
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
                let items = s.filtered_slash_commands();
                let selected = s.slash_menu.as_ref().map_or(0, |m| m.selected);
                if let Some(cmd) = items.get(selected).or_else(|| items.first()) {
                    s.apply_doc_slash_command(cmd.block_type, tx);
                    return true;
                }
                s.slash_menu = None;
                return false;
            }
            _ => {}
        }
    }
    // Keep Shift+Tab at indent level 0 inside a list from moving focus out of the note document
    // onto chrome controls like `sidebar-toggle`.
    if ev.key == Key::Tab
        && ev.mods.shift
        && !ev.mods.cmd
        && !ev.mods.ctrl
        && !ev.mods.alt
        && matches!(
            s.doc_edit.active_block(),
            Block::Bullet(0) | Block::Numbered(0)
        )
        && s.doc_edit.focus == s.doc_edit.anchor
    {
        return true;
    }
    false
}

/// Compact 48pt UpNote-style formatting bar pinned right above the mobile soft keyboard while
/// editing a single-document note: `/` block menu, `H` headline, `B` bold, `•` bullet list,
/// Undo/Redo, list indent/outdent, and keyboard dismiss.
fn mobile_note_dock(s: &AppState, t: Palette) -> Option<El> {
    if !s.doc_focused {
        return None;
    }
    let active_blk = s.doc_edit.active_block();
    let is_heading = active_blk.is_heading();
    let is_bold = !is_heading && s.doc_edit.has_mark(&Mark::Bold);
    let in_list = s.doc_edit.selection_in_list();
    let slash_open = s
        .slash_menu
        .as_ref()
        .is_some_and(|m| m.block_id == "note-doc-input");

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

    // Seven targets fit at 320pt. Lists exchange the block shortcuts for indentation.
    // Heading and bullet remain available from the slash menu.
    let dock = row()
        .key("note-edit-dock")
        .w_full()
        .h(48.0)
        .shrink_by(0.0)
        .px(4.0)
        .justify_between()
        .center_y()
        .fill(t.surface)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(
            dock_btn("btn-mob-slash", "Block menu", slash_open)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_doc_slash(tx))
                .child(
                    icon(&icons::SLASH_BOX, 20.0)
                        .color(if slash_open { t.ink } else { t.ink_muted }),
                ),
        )
        .child(
            dock_btn("btn-mob-bold", "Toggle bold", is_bold)
                .preserve_focus_on_press(true)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_doc_bold(tx))
                .child(
                    text("B")
                        .font(ty::toolbar(true))
                        .color(if is_bold { t.ink } else { t.ink_muted }),
                ),
        );
    let dock = if in_list {
        dock
            .child(
                dock_btn("btn-mob-outdent", "Outdent", false)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.doc_indent_list(-1, tx))
                    .child(icon(&icons::CHEVRON_LEFT, 18.0).color(t.ink_muted)),
            )
            .child(
                dock_btn("btn-mob-indent", "Indent", false)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.doc_indent_list(1, tx))
                    .child(icon(&icons::CHEVRON_RIGHT, 18.0).color(t.ink_muted)),
            )
    } else {
        dock
            .child(
                dock_btn("btn-mob-heading", "Toggle headline", is_heading)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_doc_heading(tx))
                    .child(
                        text("H")
                            .font(ty::toolbar(true))
                            .color(if is_heading { t.ink } else { t.ink_muted }),
                    ),
            )
            .child(
                dock_btn("btn-mob-bullet", "Toggle bullet list", false)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.toggle_doc_bullet(tx))
                    .child(icon(&icons::BULLET_LIST, 20.0).color(t.ink_muted)),
            )
    };
    Some(
        dock
            .child(
                dock_btn("btn-mob-undo", "Undo", false)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.doc_undo(tx))
                    .child(icon(&icons::UNDO, 19.0).color(t.ink_muted)),
            )
            .child(
                dock_btn("btn-mob-redo", "Redo", false)
                    .preserve_focus_on_press(true)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.doc_redo(tx))
                    .child(icon(&icons::REDO, 19.0).color(t.ink_muted)),
            )
            .child(
                dock_btn("btn-mob-hide-kb", "Done editing", false)
                    .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.dismiss_mobile_keyboard(tx))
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
/// In desktop Focus Mode the outer 8pt card padding + 1pt border disappear, so top padding
/// absorbs those exact 9pt (`56 + 9 = 65pt`) to keep the document's `y` rock-solid.
pub fn page_column(mobile: bool, focus_mode: bool) -> El {
    col()
        .key("page-column")
        .w_full()
        .max_w(EDITOR_MAX_WIDTH)
        .px(if mobile { MOBILE_GUTTER } else { 44.0 })
        .pt(if mobile {
            58.0
        } else if focus_mode {
            65.0
        } else {
            56.0
        })
        .pb(48.0)
        .gap(10.0)
}

/// Borderless, header-free scrolling page around `inner` with top & bottom progressive blur and
/// floating frosted controls (`Pin`, `⋯`, and mobile `‹ Notes`). Each note scrolls under a key
/// of its own, so opening one always starts at its top.
pub fn page(
    s: &AppState,
    note: &NoteDetail,
    pane_key: &str,
    scroll_key: &str,
    inner: El,
    t: Palette,
    mobile: bool,
    titlebar_inset: f32,
) -> El {
    let focus_mode = !mobile && s.sidebar_display_width() <= 0.5;
    let mut stack = col().w_full().h_full().min_w(0.0).min_h(0.0);
    if s.detached_deleted_note {
        stack = stack.child(
            el().w_full()
                .pt(if mobile { 54.0 } else { 44.0 })
                .shrink_by(0.0)
                .child(deleted_banner(t, mobile)),
        );
    } else if note.trashed {
        stack = stack.child(
            el().w_full()
                .pt(if mobile { 54.0 } else { 44.0 })
                .shrink_by(0.0)
                .child(trash_banner(s, t, mobile)),
        );
    }
    // Trash already has a fixed header. On an editable page the first lines
    // scroll behind the floating window controls, so fade them before overlap.
    let (inner, reveal_margin, fade) = if note.trashed {
        (inner.pt(18.0), 24.0, ScrollFade::strength(24.0).blur(4.0))
    } else {
        let clearance = if mobile { 56.0 } else { 46.0 };
        let fade = ScrollFade::strength(clearance + 12.0)
            .stops(&[(0.53, 0.02), (0.74, 0.18), (0.9, 0.86)])
            .blur(7.0)
            .with_end(ScrollFade::strength(34.0).blur(5.0));
        (inner, clearance, fade)
    };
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
    // Keep the blur behind the floating controls. Above an opaque dock a shorter
    // fade leaves the last full line legible, even with the keyboard open.
    let docked = mobile && !note.trashed && (note.kind == "list" || s.doc_focused);
    stack = stack.child(
        content
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_margin(reveal_margin)
            .scroll_fade(if docked {
                fade.with_end(ScrollFade::strength(12.0))
            } else {
                fade
            })
            .grow(1.0)
            .min_h(0.0),
    );

    let top_inset = if titlebar_inset > 0.0 { 8.0 } else { 6.0 };

    let mut canvas_area = el()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(stack);

    // Subtle top drag strip so the window remains draggable from the top margin without a header.
    if !mobile || titlebar_inset > 0.0 {
        canvas_area = canvas_area.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(if focus_mode { 36.0 } else { 24.0 })
                .window_drag(),
        );
    }

    // Mobile mounts floating Back + top-right Pin/More inside the editor pane; on desktop,
    // `floating_doc_actions` is pinned directly at the shell root so toggling Focus Mode never
    // shifts the Pin or More buttons by a single pixel.
    if mobile {
        let back_left = if titlebar_inset > 0.0 {
            titlebar_inset + 14.0
        } else {
            MOBILE_GUTTER - 6.0
        };
        canvas_area = canvas_area
            .child(
                back_button(t, titlebar_inset > 0.0)
                    .pin(Some(back_left), Some(top_inset), None, None),
            )
            .child(floating_doc_actions(s, note, t, true).pin(None, Some(top_inset), Some(8.0), None));
    }

    // Outer container stays a `col()` so callers (`editor_view`, `todo_list_view`) can append
    // mobile bottom docks directly beneath the document area.
    col()
        .key(pane_key.to_string())
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.canvas)
        .child(canvas_area)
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
                    |s: &mut AppState, tx: &mut rune::Tx| {
                        s.confirm_purge_active = true;
                        tx.focus_when_shown("btn-purge-note-cancel", true);
                    },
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

/// Floating top-right Pin & More controls with translucent document fill + small backdrop blur.
pub fn floating_doc_actions(s: &AppState, note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let mut actions = row().gap(space::S1).center_y();
    if !note.trashed {
        actions = actions.child(pin_button(note, t, mobile));
    }
    actions.child(more_button(s, t, mobile))
}

fn pin_button(note: &NoteDetail, t: Palette, mobile: bool) -> El {
    let size = if mobile { TOUCH_TARGET } else { 34.0 };
    let glyph = if note.pinned { &icons::PIN_FILLED } else { &icons::PIN };
    let rest_color = if note.pinned { t.accent_red } else { t.ink_muted };
    let hover_color = if note.pinned { t.accent_red } else { t.ink };
    let label = if note.pinned { "Unpin note" } else { "Pin note" };
    let btn = el()
        .key("btn-toggle-pin")
        .label(label)
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .size(size, size)
        .shrink_by(0.0)
        .center()
        .radius(radius::MD)
        .continuous_corners()
        .fill(t.floating_control_bg())
        .backdrop_blur(8.0)
        .hover_group()
        .press_scale(0.96)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState| s.toggle_pin_active())
        .child(
            icon(glyph, if mobile { 21.0 } else { 19.0 })
                .color(rest_color)
                .group_color(hover_color),
        );
    if mobile {
        btn
    } else {
        btn.hover_fill(t.surface_hover).help(label)
    }
}

fn more_button(s: &AppState, t: Palette, mobile: bool) -> El {
    let size = if mobile { TOUCH_TARGET } else { 34.0 };
    let mut more = el()
        .key("btn-overflow-menu")
        .label("More actions")
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .size(size, size)
        .shrink_by(0.0)
        .center()
        .radius(radius::MD)
        .continuous_corners()
        .fill(if s.overflow_open {
            if mobile { t.surface } else { t.surface_hover }
        } else {
            t.floating_control_bg()
        })
        .backdrop_blur(8.0)
        .hover_group()
        .press_scale(0.96)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .expanded(s.overflow_open)
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            s.overflow_open = !s.overflow_open;
            if s.overflow_open && tx.focus_visible() {
                tx.focus_when_shown("btn-find", true);
            }
        })
        .child(
            icon(&icons::MORE_HORIZONTAL, if mobile { 22.0 } else { 20.0 })
                .color(t.ink_muted)
                .group_color(t.ink),
        );
    if !mobile {
        more = more.hover_fill(t.surface_hover).help("More actions");
    }
    more
}

/// `‹ Notes` floating pill on mobile with translucent document background + small backdrop blur.
pub fn back_button(t: Palette, has_titlebar_inset: bool) -> El {
    row()
        .key("mobile-back-btn")
        .label("Back to notes")
        .h(TOUCH_TARGET)
        .min_w(TOUCH_TARGET)
        .px(if has_titlebar_inset { 10.0 } else { 8.0 })
        .gap(6.0)
        .center_y()
        .radius(radius::MD)
        .continuous_corners()
        .fill(t.floating_control_bg())
        .backdrop_blur(8.0)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState| s.return_to_list())
        .child(rune::icon(&icons::CHEVRON_LEFT, 20.0).color(t.ink))
        .child(text("Notes").font(ty::toolbar(true)).color(t.ink))
}

/// `···` overflow menu for both desktop and mobile. Mounted at the root, anchored under
/// `btn-overflow-menu`. Find and Copy also work in Trash.
pub fn overflow_menu(s: &AppState, note: &NoteDetail, t: Palette, mobile: bool) -> El {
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
        )
        .child(item(ghost_button(
            "btn-find",
            if note.kind == "list" { "Find in list" } else { "Find in note" },
            false,
            t,
            mobile,
            |s: &mut AppState, tx: &mut rune::Tx| s.open_find(tx),
        )));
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
    let undo = s.check_undo().map(|(step, label)| {
        item(ghost_button(
            "btn-undo-check",
            label,
            false,
            t,
            mobile,
            move |s: &mut AppState, tx: &mut rune::Tx| s.undo_check(step, tx),
        ))
    });
    menu.children(undo).child(item(ghost_button(
        "btn-convert-kind",
        if note.kind == "list" {
            "Convert to Note"
        } else {
            "Convert to List"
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

pub(crate) fn note_title_input(
    s: &AppState,
    note: &NoteDetail,
    matches: &crate::find::Matches,
    t: Palette,
    mobile: bool,
) -> El {
    let style = if mobile { ty::TITLE_MOBILE } else { ty::TITLE };
    let shown = crate::todo_list::return_text(&s.title_edit);
    let mut input = text_input(&s.title_edit, style)
        .key("note-title-input")
        .label("Note title")
        .placeholder("Untitled", t.ink_subtle)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .w_full()
        .wrap_anywhere()
        .read_only(note.trashed)
        .on_edit(|s: &mut AppState| &mut s.title_edit)
        .on_input_change(move |s: &mut AppState, tx| {
            let submit = crate::todo_list::take_ime_return(&mut s.title_edit, &shown, tx);
            if !submit || s.active_note.as_ref().is_some_and(|n| n.title != s.title_edit.text) {
                s.on_title_changed(tx);
            }
            if submit && s.active_is_editable() {
                s.focus_body_from_title(tx);
            }
        })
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
    if !s.title_focused && !matches.contains("") {
        input = conceal_shown_tags(input, &s.title_edit.text, &note.tags);
    }
    unbounded(matches.paint(input, "", t), style)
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

/// Tag shortcuts below the prose of a note or the title of a list.
pub fn note_tags_strip(note: &NoteDetail, t: Palette, mobile: bool) -> El {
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
                    .color(t.accent_warm_ink)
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

/// A block's text field, shared by both views. `on_key` runs before the field sees a key.
/// At rest it hides trailing `#tags` the header pills already show; focus brings them back.
pub(crate) fn block_input(
    s: &AppState,
    matches: &crate::find::Matches,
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
        .wrap_anywhere()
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
    if !focused && blk.block_type != "code" && !matches.contains(&blk.id) {
        input = conceal_shown_tags(input, &edit.text, &note.tags);
    }
    if done && !edit.text.is_empty() {
        input = input.strike(0, edit.text.len(), Some(t.strike_color()));
    }
    matches.paint(input, &blk.id, t)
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
                .fill(t.accent_warm),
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

/// The `/` menu. Mounted at the root and anchored to the block being typed in, so opening it
/// never moves the page; it flips above the line when there is no room below.
pub fn slash_menu_popover(
    s: &AppState,
    block_id: &str,
    caret_rect: Option<[f32; 4]>,
    t: Palette,
    mobile: bool,
) -> El {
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
                    if s.slash_menu
                        .as_ref()
                        .is_some_and(|m| m.block_id == "note-doc-input")
                    {
                        s.apply_doc_slash_command(block_type, tx);
                    } else {
                        s.apply_slash_command(block_type, tx);
                    }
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

    let pop = popover_surface(t)
        .key("slash-menu")
        .w(248.0)
        // Desktop fits every block type; mobile cuts through a row, so it is clear it scrolls.
        .max_h(if mobile { 296.0 } else { 336.0 })
        .preserve_focus_on_press(true);
    let pop = if let Some(caret) = caret_rect {
        pop.anchored_rect_fit(caret, Side::Bottom, Align::Start, 6.0)
    } else {
        let anchor_key = if block_id == "note-doc-input" {
            "note-doc-input".to_string()
        } else {
            block_input_key(block_id)
        };
        pop.anchored_fit(anchor_key, Side::Bottom, Align::Start, 6.0)
    };
    pop.child(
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
