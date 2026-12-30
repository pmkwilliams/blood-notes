//! Blood Notes — Cross-platform Rune UI for macOS, Android, and headless Linux verification.

pub mod bridge;
pub mod command_palette;
pub mod doc;
pub mod editor;
mod find;
pub mod icons;
mod macos_chrome;
mod recovery_view;
pub mod sidebar;
pub mod state;
pub mod sync_modal;
pub mod sync_worker;
pub mod theme;
pub mod todo_list;
pub mod ui;
pub mod updater;

use crate::command_palette::command_palette_view;
use crate::editor::{
    back_button, editor_view, floating_doc_actions, overflow_menu, slash_menu_popover,
};
use crate::sidebar::{sidebar_view, tag_popover};
use crate::state::{
    AppState, FilterMode, MobilePane, SlashMenuState, WindowFacts, block_input_key,
};
use crate::sync_modal::sync_modal_view;
use crate::theme::{
    BUNDLED_FONTS, FONT_FAMILIES, FRAME_INSET, HEADER_HEIGHT, MOBILE_BREAKPOINT, Palette,
    SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, radius, ty,
};
use crate::todo_list::todo_list_view;
use crate::ui::{ghost_button, toast_view};
use rune::{
    Anim, App, AppSpec, BackGestureEvent, Color, Cursor, Cx, Drag, El, FontSmoothing, Key,
    KeyEvent, Phase, TextEdit, Titlebar, Tx, col, el, row, text,
};

/// The panes, inside the safe areas and above the soft keyboard.
const CONTENT_KEY: &str = "app-content";

/// Root responsive view function for Blood Notes.
pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    // Buttons and checkboxes take focus from the keyboard only. A tapped control that
    // then goes away (the last completed item, Restore) would otherwise hand its focus
    // to the nearest text field, raising the phone's keyboard under the user's thumb.
    cx.keyboard_focus_only();
    let mobile = cx.window_width() < MOBILE_BREAKPOINT;
    s.window.set(WindowFacts {
        mobile,
        compact_editor: !mobile && cx.window_width() - s.sidebar_display_width() < 500.0,
        system_dark: cx.system_dark(),
    });
    let t = Palette::for_mode(s.is_dark());
    let window_h = cx.window_height();
    let [top, right, bottom, left] = cx.safe_area();
    let titlebar_inset = cx.titlebar_inset();
    let bottom_pad = bottom
        .max(cx.keyboard_inset())
        .max(s.simulated_keyboard_inset);

    let editor_visible = !mobile || s.mobile_pane == MobilePane::Editor;
    // Building the rich document or every checklist row can dominate a phone's
    // library search. Construct only panes that will actually be mounted.
    let main_pane = match &s.active_note {
        _ if !editor_visible => el(),
        Some(note) if note.kind == "list" => {
            todo_list_view(s, note, t, mobile, titlebar_inset)
        }
        Some(note) => editor_view(s, note, t, mobile, titlebar_inset),
        None => empty_canvas_view(s, t, mobile, titlebar_inset),
    };

    let body = if mobile {
        // The list stays mounted behind the editor, so Back finds it scrolled where it was.
        let mut stack = col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(sidebar_view(s, t, true, titlebar_inset).hidden(editor_visible));
        if editor_visible {
            stack = stack.child(main_pane.grow(1.0).min_h(0.0));
        }
        let mut col_body = col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .pt(top)
            .pr(right)
            .pb(bottom_pad)
            .pl(left);
        if s.is_temporary_session {
            col_body = col_body.child(temporary_session_bar(
                editor_visible && s.active_note.is_some(),
                t,
                true,
            ));
        }
        if s.save_error.is_some() {
            col_body = col_body.child(save_error_bar(t, true));
        }
        if s.recovery.needs_attention() {
            col_body = col_body.child(recovery_view::bar(s, t, true));
        }
        col_body.child(stack.key(CONTENT_KEY).grow(1.0).min_h(0.0))
    } else {
        // Desktop matches `shadcn-geist` `AppShell` (`src/blocks/app-shell.tsx` & `sidebar-chrome.ts`):
        // - Deep `bg-sidebar` outer host (`#FCFCFC` light / `#000000` dark)
        // - Resizable sidebar with 160ms `--geist-ease-out` snap/toggle motion (instant while dragging)
        // - Framed `radius::BODY` (18pt continuous, concentric with Apple Notes' 26pt macOS Tahoe
        //   outer window corner across the 8pt `FRAME_INSET` gutter) `bg-background` body surface
        //   (`1px` left when sidebar is open so the 1px outer outline isn't clipped)
        // - 10px resize rail centered on the seam with a 1px cursor-centered vertical linear
        //   gradient fading ±192px (25% foreground on hover, crimson ring while dragging)
        let shown_w = s.sidebar_display_width();
        let focus_mode = shown_w <= 0.5;
        // The sidebar toggle stays at the upper left even with the sidebar
        // hidden. Reserve its space (and the window controls) on status lines.
        let banner_left = if !focus_mode {
            14.0
        } else if titlebar_inset > 0.0 {
            titlebar_inset + 56.0
        } else {
            52.0
        };
        let dragging = s.sidebar_drag.as_ref().is_some_and(|d| d.moved);
        let snap_anim: Anim = if dragging || cx.is_reduced_motion() {
            Anim::INSTANT
        } else {
            ui::sidebar_motion().into()
        };

        let sidebar_slot = el()
            .key("sidebar-rail")
            .role("region")
            .label("Sidebar")
            .w(shown_w)
            .h_full()
            .shrink_by(0.0)
            .clip_soft(0.0)
            .frame_motion(snap_anim)
            .child(sidebar_view(s, t, false, titlebar_inset));

        let sidebar_slot = if focus_mode { sidebar_slot.inert() } else { sidebar_slot };
        let mut inner_card = col().w_full().grow(1.0).min_w(0.0).min_h(0.0);
        if !focus_mode {
            inner_card = inner_card
                .radius(radius::BODY)
                .continuous_corners()
                .clip_rounded(radius::BODY);
        }
        if s.is_temporary_session {
            inner_card = inner_card.child(
                temporary_session_bar(s.active_note.is_some(), t, false).pl(banner_left),
            );
        }
        if s.save_error.is_some() {
            inner_card = inner_card.child(save_error_bar(t, false).pl(banner_left));
        }
        if s.recovery.needs_attention() {
            inner_card = inner_card.child(recovery_view::bar(s, t, false).pl(banner_left));
        }
        inner_card = inner_card.child(main_pane.frame_motion(Anim::INSTANT).grow(1.0).min_h(0.0));

        let mut card = col()
            .key("main-pane")
            .role("main")
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .fill(t.canvas);
        if !focus_mode {
            card = card
                .radius(radius::BODY)
                .continuous_corners()
                .border(1.0, t.inset_card_outline())
                .border_layout()
                .box_shadow(t.inset_card_shadow());
        }
        let card = card.child(inner_card);

        let main_col = col()
            .key("main-column")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .pt(if focus_mode { 0.0 } else { FRAME_INSET })
            .pr(if focus_mode { 0.0 } else { FRAME_INSET })
            .pb(if focus_mode { 0.0 } else { FRAME_INSET })
            .pl(if focus_mode { 0.0 } else { 1.0 })
            .frame_motion(snap_anim)
            .child(card);

        let split = row()
            .key(CONTENT_KEY)
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(sidebar_slot)
            .child(main_col);

        // Permanently pinned beside the macOS traffic lights (or top-left on headless/Linux) so
        // toggling between Sidebar Open and Focus Mode never moves, reparents, or animates it
        // past the traffic lights. Matches exact 22pt glyph gap from the green traffic light
        // (`x = 76 + 16 = 92pt`, center `106pt`, `y = 11pt`, center `25pt`).
        let toggle_x = if titlebar_inset > 0.0 {
            titlebar_inset + 16.0
        } else {
            12.0
        };
        let toggle_y = FRAME_INSET + 1.0 + (HEADER_HEIGHT - 28.0) / 2.0;
        let pinned_toggle = ui::sidebar_toggle_button(s, t).absolute(toggle_x, toggle_y);

        let mut shell_wrap = el()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(split)
            .child(sidebar_resize_handle(s, t, window_h, shown_w, snap_anim))
            .child(pinned_toggle);
        // Pin & More float at a fixed top-right window coordinate (`top = 15pt, right = 17pt`,
        // sitting cleanly inside the 18pt inset card corner when open) so toggling Focus Mode never
        // shifts them by a single pixel. If a top status banner (`temporary-session-bar` or
        // `save-error-bar`) is showing, step cleanly below it so Retry / Copy Markdown stay clear.
        if let Some(note) = &s.active_note {
            let banner_offset = (s.is_temporary_session as u8 + s.save_error.is_some() as u8
                + s.recovery.needs_attention() as u8) as f32 * 36.0;
            shell_wrap = shell_wrap.child(
                floating_doc_actions(s, note, t, false).frame_motion(Anim::INSTANT).pin(
                    None,
                    Some(15.0 + banner_offset),
                    Some(17.0),
                    None,
                ),
            );
        }

        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .pt(top)
            .pr(right)
            .pb(bottom_pad)
            .pl(left)
            .child(shell_wrap)
    };

    let mut root = el()
        .key("blood-notes-root")
        .w_full()
        .h_full()
        .fill(if mobile { t.canvas } else { t.sidebar })
        .on_key_preview(handle_global_key)
        .child(body);

    if s.simulated_keyboard_inset > 0.0 {
        root = root.child(simulated_keyboard(s.simulated_keyboard_inset, t));
    }

    // Overlays mount here, above every pane and outside its clipping. Those anchored to
    // something flip and shrink within the content area, which ends above the soft keyboard.
    if editor_visible && let Some(note) = &s.active_note {
        if let Some(menu) = &s.slash_menu {
            let caret_rect = (menu.block_id == "note-doc-input")
                .then(|| cx.caret("note-doc-input"))
                .flatten();
            root = root.child(
                slash_menu_popover(s, &menu.block_id, caret_rect, t, mobile)
                    .anchored_in(CONTENT_KEY),
            );
        }
        if s.overflow_open {
            root = root.child(overflow_menu(s, note, t, mobile).anchored_in(CONTENT_KEY));
        }
    }
    let list_visible = if mobile {
        s.mobile_pane == MobilePane::List
    } else {
        s.sidebar_open()
    };
    if list_visible && s.tag_popover_open {
        root = root.child(tag_popover(s, t, mobile).anchored_in(CONTENT_KEY));
    }
    let insets = (top, bottom_pad);
    if s.palette_open {
        root = root.child(command_palette_view(s, t, mobile, window_h, insets));
    }
    if s.sync_modal_open {
        root = root.child(sync_modal_view(s, t, mobile, window_h, insets));
    }
    if s.recovery.open() {
        root = root.child(recovery_view::dialog(s, t, mobile, window_h, insets));
    }
    if let Some(toast) = &s.toast {
        // Clear the mobile editing dock (~98pt), quick-add bar (~76pt), or desktop bottom edge.
        let mobile_editing_dock = mobile
            && s.mobile_pane == MobilePane::Editor
            && s.active_is_list()
            && s.active_is_editable()
            && s.focused_block_id.is_some();
        let lift = if mobile_editing_dock {
            116.0
        } else if mobile {
            76.0
        } else {
            24.0
        };
        root = root.child(toast_view(toast, bottom_pad + lift, t, mobile));
    }

    root
}

/// `shadcn-geist` `RESIZE_HANDLE_CLASS` (`src/lib/sidebar-chrome.ts`):
/// 10px straddling hit target centered on the sidebar/main boundary (or translated onto the
/// main card's 8px left outline when hidden), painting a 1px vertical linear gradient centered
/// on `--pointer-y` fading ±192px (25% foreground on hover, crimson ring while dragging).
/// Single click (< 3pt movement) toggles the sidebar; >= 3pt drags live.
fn sidebar_resize_handle(
    s: &AppState,
    t: Palette,
    window_h: f32,
    shown_w: f32,
    snap_anim: Anim,
) -> El {
    let dragging = s.sidebar_drag.is_some();
    let hidden = shown_w <= 0.5;
    // Align the 1px gradient line directly on top of `main-pane`'s 1px left border when open,
    // or pin cleanly to the flush left edge (`x = 0`, below the header) in Focus Mode so the user
    // can still pull the sidebar back out by dragging or clicking the left edge.
    let border_x = shown_w + 1.0;
    let cursor = if hidden || shown_w <= SIDEBAR_MIN_WIDTH + 0.5 {
        Cursor::ResizeE
    } else if shown_w >= SIDEBAR_MAX_WIDTH - 0.5 {
        Cursor::ResizeW
    } else {
        Cursor::ResizeEw
    };

    let h = window_h.max(1.0);
    let pointer_y = s.resize_pointer_y.unwrap_or(h * 0.5);
    let fade = 192.0; // 12rem fade above & below pointer Y
    let peak = if dragging {
        Some(t.resize_drag_color())
    } else if s.resize_hovered {
        Some(t.resize_hover_color())
    } else {
        None
    };

    let mut line = el().w(1.0).h_full();
    if let Some(color) = peak {
        let mid = (pointer_y / h).clamp(0.0, 1.0);
        let top = ((pointer_y - fade) / h).clamp(0.0, mid);
        let bot = ((pointer_y + fade) / h).clamp(mid, 1.0);
        let mut stops: Vec<(f32, Color)> = Vec::with_capacity(5);
        if top > 0.0 {
            stops.push((0.0, Color::TRANSPARENT));
        }
        stops.push((top, Color::TRANSPARENT));
        stops.push((mid, color));
        stops.push((bot, Color::TRANSPARENT));
        if bot < 1.0 {
            stops.push((1.0, Color::TRANSPARENT));
        }
        line = line.linear_gradient(std::f32::consts::PI, stops);
    }

    let handle = el()
        .key("sidebar-resize-handle")
        .role("separator")
        .label("Resize sidebar");
    let handle = if hidden {
        handle
            .pin(Some(0.0), Some(HEADER_HEIGHT + FRAME_INSET + 1.0), None, Some(0.0))
            .w(8.0)
            .items_start()
    } else {
        handle
            .pin(Some(border_x - 5.0), Some(0.0), None, Some(0.0))
            .w(11.0)
            .center()
    };
    handle
        .frame_motion(snap_anim)
        .cursor(cursor)
        .on_hover_change(|s: &mut AppState, inside, _| {
            s.resize_hovered = inside;
        })
        .on_pointer_move_local(|s: &mut AppState, ev, _| {
            s.resize_pointer_y = Some(ev.window_y);
        })
        .on_drag(|s: &mut AppState, d: &mut Drag, tx: &mut Tx| {
            let [wx, wy] = d.window_point();
            match d.phase {
                Phase::Down => s.begin_sidebar_resize(wx, wy),
                Phase::Move => {
                    if s.move_sidebar_resize(wx, wy) {
                        tx.instant();
                    } else {
                        tx.live_only();
                    }
                }
                Phase::Up => {
                    tx.motion_curve(ui::sidebar_motion());
                    s.end_sidebar_resize(d.cancelled());
                }
            }
        })
        .child(line)
}

/// Stands in for the soft keyboard in headless snapshots.
fn simulated_keyboard(height: f32, t: Palette) -> El {
    el().key("simulated-keyboard")
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(height)
        .center()
        .fill(t.surface_hover)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(text("Keyboard").font(ty::SMALL).color(t.ink_subtle))
}

/// A quiet line across the top about something that lasts: it has no way to dismiss it.
fn status_bar(key: &'static str, message: &'static str, dot: Color, t: Palette) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(36.0)
        .shrink_by(0.0)
        .pl(14.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .fill(t.surface)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .live_region(rune::LiveRegion::Polite)
        .child(
            el().size(6.0, 6.0)
                .shrink_by(0.0)
                .radius(radius::PILL)
                .fill(dot),
        )
        .child(
            text(message)
                .font(ty::SMALL)
                .color(t.ink_muted)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// Up for the whole of a session the real core couldn't open.
fn temporary_session_bar(note_open: bool, t: Palette, mobile: bool) -> El {
    let bar = status_bar(
        "temporary-session-bar",
        "Temporary session · Changes won't be saved",
        t.ink_subtle,
        t,
    );
    if !note_open {
        return bar;
    }
    bar.child(ghost_button(
        "btn-temporary-copy",
        "Copy Markdown",
        false,
        t,
        mobile,
        |s: &mut AppState, tx: &mut Tx| s.export_active_markdown(tx),
    ))
}

/// Up while typed text can't be saved. It is kept and retried; this retries at once.
fn save_error_bar(t: Palette, mobile: bool) -> El {
    status_bar(
        "save-error-bar",
        "Changes not saved",
        t.error_text,
        t,
    )
    .child(ghost_button(
        "btn-copy-unsaved",
        "Copy",
        false,
        t,
        mobile,
        |s: &mut AppState, tx: &mut Tx| s.copy_unsaved(tx),
    ).label("Copy unsaved changes as Markdown").help("Copy unsaved changes as Markdown"))
    .child(ghost_button(
        "btn-save-retry",
        "Retry",
        false,
        t,
        mobile,
        |s: &mut AppState| s.retry_save(),
    ))
}

fn empty_canvas_view(s: &AppState, t: Palette, mobile: bool, titlebar_inset: f32) -> El {
    let focus_mode = !mobile && s.sidebar_display_width() <= 0.5;
    let searching = !s.search_query().is_empty();
    // The default view needs no explanation. The others say why nothing is shown.
    let (heading, hint) = if searching {
        ("No matches", Some("Try another word or clear your search."))
    } else {
        match s.filter_mode {
            FilterMode::Trash => ("Trash is empty", Some("Notes you move to Trash can be restored here.")),
            FilterMode::Lists => ("No lists yet", Some("Create a list and add your first item.")),
            FilterMode::All => ("Blood Notes", None),
        }
    };
    let action = |key: &'static str, glyph: &'static rune::Icon, label: &'static str, shortcut: &str| {
        row()
            .key(key)
            .label(label)
            .w(208.0)
            .h(if mobile { 48.0 } else { 40.0 })
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(radius::MD)
            .continuous_corners()
            .hover_fill(t.surface)
            .press_scale(0.98)
            .press_motion(ui::press_down(), ui::press_up())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .child(rune::icon(glyph, 18.0).color(t.ink_muted))
            .child(text(label).font(ty::UI_MEDIUM).color(t.ink).grow(1.0))
            .children((!mobile && !shortcut.is_empty()).then(|| ui::keycap(shortcut, t.surface, t)))
    };
    let new_note = || {
        action("empty-new-note", &icons::NOTE_PLUS, "New Note", "⌘N")
            .on_press(|s: &mut AppState, tx: &mut Tx| s.create_new_note("note", Some(tx)))
    };
    let new_list = || {
        action("empty-new-list", &icons::LIST_PLUS, "New List", "⌘⇧L")
            .on_press(|s: &mut AppState, tx: &mut Tx| s.create_new_note("list", Some(tx)))
    };
    let mut center_box = col()
        .w_full()
        .h_full()
        .center()
        .px(14.0)
        .child(
            row()
                .w(208.0)
                .px(10.0)
                .gap(8.0)
                .pb(if hint.is_some() { 4.0 } else { 12.0 })
                .center_y()
                .child(ui::brand_mark(20.0, t))
                .child(text(heading).font(ty::H2).color(t.ink)),
        )
        .children(hint.map(|hint| {
            el().w(208.0)
                .px(10.0)
                .pb(12.0)
                .child(text(hint).font(ty::SMALL).color(t.ink_muted).max_w_full().wrap())
        }));
    center_box = if searching {
        center_box.child(
            action("empty-clear-search", &icons::CLOSE, "Clear search", "")
                .on_press(|s: &mut AppState| s.clear_search()),
        )
    } else {
        match s.filter_mode {
            FilterMode::Trash => center_box.child(
                action("empty-go-all", &icons::CHEVRON_LEFT, "Go to All Notes", "⌘1")
                    .on_press(|s: &mut AppState| s.go_to_filter(FilterMode::All)),
            ),
            FilterMode::Lists => center_box.child(new_list()),
            FilterMode::All => center_box
                .child(new_note())
                .child(new_list())
                .children((!mobile && s.all_count > 0).then(|| {
                    action("empty-search", &icons::SEARCH, "Search", "⌘K")
                        .on_press(|s: &mut AppState, tx: &mut Tx| s.open_palette(Some(tx)))
                })),
        }
    };

    let mut pane = el().w_full().h_full().fill(t.canvas).child(center_box);
    if !mobile || titlebar_inset > 0.0 {
        pane = pane.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(if focus_mode { 36.0 } else { 24.0 })
                .window_drag(),
        );
    }
    if mobile {
        let back_left = if titlebar_inset > 0.0 {
            titlebar_inset + 14.0
        } else {
            crate::theme::MOBILE_GUTTER - 6.0
        };
        let top_inset = if titlebar_inset > 0.0 { 8.0 } else { 6.0 };
        pane = pane.child(
            back_button(t, titlebar_inset > 0.0).pin(Some(back_left), Some(top_inset), None, None),
        );
    }
    pane
}

/// Global keyboard shortcuts. Runs before the focused field sees a key, so anything not meant
/// for the whole app must return `false`.
pub fn handle_global_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.recovery.open() {
        return ev.key == Key::Escape && s.go_back();
    }
    let mods = ev.mods;
    let plain = !mods.cmd && !mods.ctrl && !mods.alt && !mods.shift;
    let dialog_open = s.palette_open || s.sync_modal_open;
    // Shift (or Caps Lock) may deliver the letter in either case.
    let shortcut = match &ev.key {
        Key::Escape if s.find.open => return s.dismiss_find_or_overlay(tx),
        Key::Escape => return s.go_back(),
        Key::Enter if !dialog_open && !mods.cmd && !mods.alt && !mods.ctrl
            && tx.focused() == Some("find-input") && s.find.edit.preedit().is_none() =>
        {
            s.move_find(if mods.shift { -1 } else { 1 }, tx);
            return true;
        }
        Key::Down if plain && s.tag_popover_open => {
            s.move_tag_selection(1, tx);
            return true;
        }
        Key::Up if plain && s.tag_popover_open => {
            s.move_tag_selection(-1, tx);
            return true;
        }
        Key::Enter if plain && s.tag_popover_open => {
            s.apply_tag_selection();
            return true;
        }
        Key::Up | Key::Down if mods.cmd && mods.alt && !mods.shift && !dialog_open => {
            s.select_adjacent_note(if ev.key == Key::Up { -1 } else { 1 }, tx);
            return true;
        }
        Key::Enter if mods.cmd && !mods.alt && !mods.shift && !dialog_open => {
            let in_block = s
                .focused_block_id
                .as_deref()
                .is_some_and(|id| tx.focused() == Some(block_input_key(id).as_str()));
            return in_block && s.toggle_focused_todo(tx);
        }
        // Never while typing, where it deletes to the start of the line, nor held down.
        Key::Backspace
            if mods.cmd
                && !mods.alt
                && !mods.shift
                && !dialog_open
                && !tx.text_focused()
                && !tx.key_repeat()
                && tx.focused().and_then(|key| key.strip_prefix("note-item-"))
                    .is_none_or(|id| s.active_note.as_ref().is_some_and(|n| n.id == id))
                && (!s.window.get().mobile || s.mobile_pane == MobilePane::Editor)
                && s.active_is_editable() =>
        {
            s.trash_active();
            return true;
        }
        Key::Command(ch) => ch.to_ascii_lowercase(),
        Key::Text(text) if mods.cmd && !mods.alt => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => ch.to_ascii_lowercase(),
                _ => return false,
            }
        }
        _ => return false,
    };
    match (shortcut, mods.shift) {
        ('f', false) if !mods.alt && !dialog_open
            && s.active_note.is_some()
            && (!s.window.get().mobile || s.mobile_pane == MobilePane::Editor) =>
        {
            s.open_find(tx);
        }
        ('g', reverse) if !mods.alt && !dialog_open && s.find.open => {
            s.move_find(if reverse { -1 } else { 1 }, tx);
        }
        ('k', _) if s.palette_open => s.close_palette(),
        ('k', _) => s.open_palette(Some(tx)),
        ('n', false) => s.create_new_note("note", Some(tx)),
        ('l', true) => s.create_new_note("list", Some(tx)),
        ('d', true) => s.toggle_theme(),
        ('z', false) => return undo_key(s, tx),
        ('z', true) => return redo_key(s, tx),
        // Where text fields redo with it too.
        ('y', false) if !cfg!(target_os = "macos") => return redo_key(s, tx),
        ('1', false) if !mods.alt => s.go_to_filter(FilterMode::All),
        ('2', false) if !mods.alt => s.go_to_filter(FilterMode::Lists),
        ('3', false) if !mods.alt => s.go_to_filter(FilterMode::Trash),
        ('\\', _) => {
            tx.motion_curve(ui::sidebar_motion());
            s.toggle_sidebar();
        }
        ('b', true) => {
            tx.motion_curve(ui::sidebar_motion());
            s.toggle_sidebar();
        }
        // Typed backticks and tildes stay text, so these are how code and strikethrough start.
        ('e', false) if tx.focused() == Some("note-doc-input") => {
            s.toggle_doc_mark(rune::Mark::Code, tx);
        }
        ('x', true) if tx.focused() == Some("note-doc-input") => {
            s.toggle_doc_mark(rune::Mark::Strike, tx);
        }
        ('v', true)
            if (!mods.alt || cfg!(target_os = "macos"))
                && !(cfg!(target_os = "macos") && mods.ctrl)
                && tx.text_focused() =>
        {
            if tx.focused() == Some("note-doc-input") {
                if s.active_is_editable() && !s.active_is_list() {
                    s.request_doc_paste_plain_text(tx);
                }
            } else {
                tx.request_paste();
            }
        }
        ('b', false) if !tx.text_focused() => {
            tx.motion_curve(ui::sidebar_motion());
            s.toggle_sidebar();
        }
        (',', _) if s.sync_modal_open => s.close_sync_modal(),
        (',', _) => s.open_sync_modal(),
        _ => return false,
    }
    true
}

/// Which undo history the focused text field belongs to.
enum FieldHistory {
    /// The open note's own, with everything else done in it.
    Note,
    /// Single-document rich Note editor: native rich undo/redo when it has steps, falling back to
    /// app-level undo (e.g. Trash) when empty.
    Doc,
    /// Quick-add keeps its own until the item is added, in turns with the note's.
    QuickAdd,
    /// Only the field's.
    Own,
}

fn focused_field<'a>(s: &'a AppState, tx: &Tx) -> Option<(FieldHistory, &'a TextEdit)> {
    Some(match tx.focused()? {
        "note-doc-input" => (FieldHistory::Doc, &s.doc_edit),
        "note-title-input" => (FieldHistory::Note, &s.title_edit),
        "quick-add-input" => (FieldHistory::QuickAdd, &s.quick_add_edit),
        "find-input" => (FieldHistory::Own, &s.find.edit),
        "mobile-search-input" => (FieldHistory::Own, &s.mobile_search_edit),
        key => {
            let mut edits = s.block_edits.iter();
            (FieldHistory::Note, edits.find(|(id, _)| key == block_input_key(id))?.1)
        }
    })
}

/// `⌘Z`: takes back the last thing done in the open note, typing included. Returns `false` when
/// it is the focused field's own to handle.
fn undo_key(s: &mut AppState, tx: &mut Tx) -> bool {
    if s.palette_open || s.sync_modal_open {
        return false;
    }
    if s.window.get().mobile && s.mobile_pane == MobilePane::List {
        return tx.focused() != Some("mobile-search-input");
    }
    let (mut typed, mut in_note) = (0, false);
    if let Some((history, edit)) = focused_field(s, tx) {
        if edit.preedit().is_some() {
            return false;
        }
        match history {
            FieldHistory::Doc => {
                if edit.history_len().0 > 0 {
                    return false;
                }
            }
            FieldHistory::Note => in_note = true,
            FieldHistory::QuickAdd => typed = s.quick_add_last_typed(),
            FieldHistory::Own => return false,
        }
    } else if s.active_is_editable() && !s.active_is_list() && s.doc_edit.history_len().0 > 0 {
        // A sidebar click can leave the document visible without keyboard focus.
        s.doc_undo(tx);
        return true;
    }
    // With nothing left the field must not undo on its own: its steps were all in this history.
    s.undo_newer_than(typed, tx) || in_note
}

/// `⌘⇧Z`: does the last thing undone in the open note over. What was undone in the field alone,
/// in quick-add or from its context menu, is the field's to redo.
fn redo_key(s: &mut AppState, tx: &mut Tx) -> bool {
    if s.palette_open || s.sync_modal_open {
        return false;
    }
    if s.window.get().mobile && s.mobile_pane == MobilePane::List {
        return tx.focused() != Some("mobile-search-input");
    }
    let mut done = false;
    if let Some((history, edit)) = focused_field(s, tx) {
        let field_can_redo = edit.history_len().1 > 0;
        if edit.preedit().is_some() {
            return false;
        }
        match history {
            FieldHistory::Doc => {
                if field_can_redo {
                    return false;
                }
            }
            FieldHistory::Note => done = !field_can_redo,
            FieldHistory::QuickAdd if !field_can_redo => {}
            FieldHistory::QuickAdd | FieldHistory::Own => return false,
        }
    } else if s.active_is_editable() && !s.active_is_list() && s.doc_edit.history_len().1 > 0 {
        s.doc_redo(tx);
        return true;
    }
    s.redo_last(tx) || done
}

/// Android's Back button and gesture. Declining leaves Back to the system, which leaves the app.
fn handle_back_gesture(s: &mut AppState, ev: BackGestureEvent, _: &mut Tx) -> bool {
    ev.is_commit() && s.go_back()
}

fn scene_desktop_dark_note(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.set_sidebar_open(true);
    s.select_note("note-arch");
}

fn scene_desktop_light_list(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = false;
    s.set_sidebar_open(true);
    s.completed_expanded = true;
    s.select_note("list-market");
}

fn scene_desktop_dark_palette(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.set_sidebar_open(true);
    s.select_note("note-arch");
    s.open_palette(None);
}

fn scene_desktop_light_palette(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = false;
    s.set_sidebar_open(true);
    s.select_note("note-arch");
    s.open_palette(None);
}

fn scene_desktop_dark_collapsed(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.set_sidebar_open(false);
    s.select_note("note-arch");
}

/// The `/` menu open inside the single-document Note editor.
fn scene_desktop_dark_slash(s: &mut AppState) {
    scene_desktop_dark_note(s);
    s.doc_focused = true;
    s.slash_menu = Some(SlashMenuState {
        block_id: "note-doc-input".to_string(),
        query: String::new(),
        selected: 1,
        from_button: true,
    });
}

/// The Trash filter with a trashed note open, read-only under its banner.
fn scene_desktop_dark_trash(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.set_sidebar_open(true);
    for id in ["note-coffee", "note-arch"] {
        s.select_note(id);
        s.trash_active();
    }
    s.toast = None;
    s.set_filter_mode(FilterMode::Trash);
    s.select_note("note-arch");
}

fn scene_desktop_dark_sync(s: &mut AppState) {
    scene_desktop_dark_note(s);
    s.open_sync_modal();
    s.sync_url_edit = TextEdit::new("https://sync.example.com");
    s.sync_token_edit = TextEdit::new("bn_live_demo_token_0000");
}

/// The `#` popover open over a list already filtered by one tag.
fn scene_desktop_dark_tags(s: &mut AppState) {
    scene_desktop_dark_note(s);
    s.toggle_tag_filter("blood");
    s.toggle_tag_popover();
}

fn scene_mobile_dark_list(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.completed_expanded = true;
    s.select_note("list-market");
    s.mobile_pane = MobilePane::Editor;
}

fn scene_mobile_dark_sidebar(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.mobile_pane = MobilePane::List;
}

fn scene_mobile_light_sidebar(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = false;
    s.mobile_pane = MobilePane::List;
}

fn scene_mobile_dark_note(s: &mut AppState) {
    *s = AppState::new_demo();
    s.dark = true;
    s.select_note("note-arch");
    s.mobile_pane = MobilePane::Editor;
    s.doc_focused = true;
    s.doc_edit.set_caret(0);
    s.simulated_keyboard_inset = 300.0;
}

fn scene_mobile_dark_keyboard(s: &mut AppState) {
    scene_mobile_dark_list(s);
    s.simulated_keyboard_inset = 300.0;
}

const SCENES: &[(&str, fn(&mut AppState))] = &[
    ("default", scene_desktop_dark_note),
    ("desktop_dark_note", scene_desktop_dark_note),
    ("desktop_light_list", scene_desktop_light_list),
    ("desktop_dark_palette", scene_desktop_dark_palette),
    ("desktop_light_palette", scene_desktop_light_palette),
    ("desktop_dark_slash", scene_desktop_dark_slash),
    ("desktop_dark_trash", scene_desktop_dark_trash),
    ("desktop_dark_sync", scene_desktop_dark_sync),
    ("desktop_dark_tags", scene_desktop_dark_tags),
    ("desktop_dark_collapsed", scene_desktop_dark_collapsed),
    ("mobile_dark_note", scene_mobile_dark_note),
    ("mobile_dark_list", scene_mobile_dark_list),
    ("mobile_dark_sidebar", scene_mobile_dark_sidebar),
    ("mobile_light_sidebar", scene_mobile_light_sidebar),
    ("mobile_dark_keyboard", scene_mobile_dark_keyboard),
];

pub fn build_app_spec() -> AppSpec<AppState> {
    AppSpec {
        fonts: BUNDLED_FONTS,
        families: FONT_FAMILIES,
        scenes: SCENES,
        min_size: Some((360.0, 540.0)),
        setup: Some(|s: &mut AppState, waker| s.attach_waker(waker)),
        poll: Some(|s: &mut AppState, now, tx| s.poll_frame(now, tx)),
        on_key: Some(handle_global_key),
        ..AppSpec::new("Blood Notes", (1280.0, 800.0), AppState::new_default, view)
    }
}

/// Font smoothing mode for the host platform.
///
/// On macOS, Rune defaults to `FontSmoothing::On` (CoreText outline dilation), which visibly
/// thickens and muddies Geist—especially light text on dark surfaces and small UI labels.
/// `FontSmoothing::Off` matches `-webkit-font-smoothing: antialiased` (`ApplePipeline::UNSMOOTHED`,
/// linear coverage with sRGB blending), keeping Geist crisp at its intended weights.
/// On Android, Linux, and Windows, keep `FontSmoothing::WindfoilChromium` for un-dilated GPU
/// outline rendering and vertical TrueType hinting.
pub const fn app_font_smoothing() -> FontSmoothing {
    app_font_smoothing_for(cfg!(target_os = "macos"))
}

const fn app_font_smoothing_for(is_macos: bool) -> FontSmoothing {
    if is_macos {
        FontSmoothing::Off
    } else {
        FontSmoothing::WindfoilChromium
    }
}

fn build_app(spec: AppSpec<AppState>) -> App<AppState> {
    App::new(spec)
        .font_smoothing(app_font_smoothing())
        // Traffic lights at (19, 18) -> center (26, 25), horizontally concentric with the 26pt
        // macOS Tahoe outer window corner and dead-center vertically with the 32pt header inside
        // the 9pt top inset (y = 9..41 -> center y = 25pt).
        .titlebar(Titlebar::new(HEADER_HEIGHT + FRAME_INSET + 1.0).traffic_lights(19.0, 18.0))
        .on_window(macos_chrome::configure_window)
        .on_window_released(macos_chrome::release_window)
        .on_key_capture(handle_global_key)
        .on_back_gesture(handle_back_gesture)
        .on_open_url(|s: &mut AppState, url: &str, _| s.handle_open_url(url))
        .on_focus(|s: &mut AppState, focused, tx| {
            if !focused {
                s.save_before_leaving(tx);
            }
        })
        .on_quit_request(|s: &mut AppState, tx| s.request_quit(tx))
        .on_quit(|s: &mut AppState, _| s.finish_session())
}

pub fn start() {
    build_app(build_app_spec()).run();
}

rune::android_main!(start);

#[cfg(test)]
mod interaction_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{
        BloodFfiCore, CoreClient, InMemoryCore, ListNotesParams, NewBlockInput, SyncConfig,
        UpsertBlockParams,
    };
    use crate::sync_worker::{
        build_ws_url, format_pairing_uri, is_sync_available_frame, parse_pairing_uri,
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn click_key(rt: &mut Runtime<AppState>, key: &str) {
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("expected element with key '{key}' to be mounted"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    fn type_str(rt: &mut Runtime<AppState>, s: &str) {
        for ch in s.chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::NONE,
            });
            rt.frame(1.0 / 60.0);
        }
    }

    fn real_blood_core_so() -> PathBuf {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let lib_name = if cfg!(target_os = "macos") {
            "libblood_notes_core.dylib"
        } else {
            "libblood_notes_core.so"
        };
        let path = manifest_dir
            .join("..")
            .join("blood")
            .join("ffi")
            .join(lib_name);
        assert!(
            path.is_file(),
            "expected compiled Blood core shared library at {}",
            path.display()
        );
        path
    }

    fn temp_db_path(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("blood-notes-test-{pid}-{n}-{label}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("notes.db")
    }

    #[test]
    fn a_document_can_insert_between_paragraphs_at_the_same_position() {
        fn check(core: &dyn CoreClient) {
            let note = core.create_note("A", "note", Some(vec![
                NewBlockInput::paragraph("A"),
                NewBlockInput::paragraph("B"),
            ]), false).unwrap();
            let mut second = crate::bridge::block_to_upsert_params(&note.blocks[1]);
            second.position = Some(note.blocks[0].position.clone());
            core.upsert_block(&second).unwrap();
            // Random IDs decide which paragraph sorts first. Exercise the
            // difficult order deterministically on both backends.
            let tied = core.get_note(&note.id).unwrap();
            core.update_note_meta(&note.id, Some(&tied.blocks[1].content), None, None, None).unwrap();
            let base = core.get_note(&note.id).unwrap();
            assert_eq!(base.blocks[0].position, base.blocks[1].position);
            let edit = crate::doc::note_to_doc_edit(&base);
            let title = crate::doc::doc_edit_title(&edit);
            let mut target = crate::doc::doc_edit_to_blocks(&edit);
            assert_eq!(target.len(), 2);
            target.insert(1, NewBlockInput::paragraph("one"));
            target.insert(2, NewBlockInput::paragraph("two"));
            let saved = crate::doc::sync_doc_to_core(
                core, &base.id, &base.blocks, &target, &title, &base.title,
            ).unwrap().expect("merge did not land");
            assert_eq!(saved.blocks.len(), 4);
            let reopened = crate::doc::note_to_doc_edit(&core.get_note(&base.id).unwrap());
            assert_eq!(crate::doc::doc_edit_to_blocks(&reopened), target);
            assert_eq!(saved.blocks[0].id, base.blocks[0].id);
            assert_eq!(saved.blocks[1].content, "one");
            assert_eq!(saved.blocks[2].content, "two");
            assert_eq!(saved.blocks[3].id, base.blocks[1].id);
        }
        check(&InMemoryCore::new_empty());
        let db = temp_db_path("equal-positions");
        check(&BloodFfiCore::open(&real_blood_core_so(), &db.to_string_lossy()).unwrap());
        std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
    }

    #[test]
    fn bridge_all_20_protocol_ops_round_trip() {
        let core = InMemoryCore::new_empty();

        // 1. create_note + 2. get_note
        let note = core
            .create_note(
                "Spec #blood",
                "note",
                Some(vec![
                    NewBlockInput {
                        block_type: "paragraph".into(),
                        content: "Hello #rune".into(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "todo".into(),
                        content: "Ship FFI".into(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                ]),
                true,
            )
            .unwrap();
        assert_eq!(note.blocks.len(), 2);
        assert_eq!(note.tags, vec!["blood".to_string(), "rune".to_string()]);
        let fetched = core.get_note(&note.id).unwrap();
        assert_eq!(fetched.title, "Spec #blood");

        // 3. list_notes + 4. list_tags + 5. search_notes
        let listed = core.list_notes(&ListNotesParams::default()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].todo_total, 1);
        assert_eq!(listed[0].todo_done, 0);
        let tags = core.list_tags().unwrap();
        assert_eq!(tags.len(), 2);
        let hits = core.search_notes("Ship", Some(5)).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].block_id, note.blocks[1].id);

        // 6. update_note_meta (returns NoteSummary)
        let renamed = core
            .update_note_meta(&note.id, Some("Spec v2 #blood"), Some(true), None, None)
            .unwrap();
        assert_eq!(renamed.title, "Spec v2 #blood");

        // 7. upsert_block + 8. toggle_todo + 9. add_todo_items + 10. reorder_block
        let b_new = core
            .upsert_block(&UpsertBlockParams {
                note_id: note.id.clone(),
                id: None,
                position: None,
                block_type: "h2".into(),
                content: "Section".into(),
                checked: None,
                indent: None,
                props_json: None,
            })
            .unwrap();
        let todo_id = note.blocks[1].id.clone();
        let toggled = core.toggle_todo(&todo_id, Some(true)).unwrap();
        assert!(toggled.checked);
        let added = core
            .add_todo_items(&note.id, &["Buy milk".into(), "Buy eggs".into()])
            .unwrap();
        assert_eq!(added.len(), 2);
        let reordered = core
            .reorder_block(&added[1].id, Some(&b_new.id), Some(&added[0].id))
            .unwrap();
        assert!(reordered.position > b_new.position && reordered.position < added[0].position);

        // 11. uncheck_all + 12. clear_completed
        let unchecked = core.uncheck_all(&note.id).unwrap();
        assert_eq!(unchecked.unchecked, 1);
        assert!(!core.get_note(&note.id).unwrap().blocks.iter().any(|b| b.checked));
        core.toggle_todo(&todo_id, Some(true)).unwrap();
        let cleared = core.clear_completed(&note.id).unwrap();
        assert_eq!(cleared.cleared, 1);
        assert!(core.get_note(&note.id).unwrap().blocks.iter().all(|b| b.id != todo_id));

        // 13. delete_block (returns BlockItem)
        let deleted = core.delete_block(&b_new.id).unwrap();
        assert!(deleted.deleted);
        assert!(core.get_note(&note.id).unwrap().blocks.iter().all(|b| b.id != b_new.id));

        // 14. export_markdown + 15. replace_note_blocks
        let md = core.export_markdown(&note.id).unwrap();
        assert!(md.contains("# Spec v2 #blood"));
        assert!(md.contains("- [ ] Buy milk"));
        let replaced = core
            .replace_note_blocks(&note.id, "## Replaced\n- [x] Done\n> Quote\n---")
            .unwrap();
        assert_eq!(replaced.blocks.len(), 4);
        assert_eq!(replaced.blocks[0].block_type, "h2");
        assert_eq!(replaced.blocks[1].block_type, "todo");
        assert!(replaced.blocks[1].checked);
        assert_eq!(replaced.blocks[3].block_type, "divider");

        // 16. purge_trash
        core.update_note_meta(&note.id, None, None, Some(true), None).unwrap();
        assert_eq!(
            core.list_notes(&ListNotesParams {
                trashed: Some(true),
                ..Default::default()
            })
            .unwrap()
            .len(),
            1
        );
        let purged = core.purge_trash(None).unwrap();
        assert_eq!(purged.purged, 1);
        assert!(core
            .list_notes(&ListNotesParams {
                trashed: Some(true),
                ..Default::default()
            })
            .unwrap()
            .is_empty());

        // 17-20. sync_get_config / sync_set_config / sync_prepare_push / sync_apply_pull
        let saved_cfg = core
            .sync_set_config(&SyncConfig {
                server_url: "https://sync.local".into(),
                auth_token: "tok123".into(),
                device_id: "test-dev".into(),
                last_server_seq: 5,
            })
            .unwrap();
        assert_eq!(saved_cfg.server_url, "https://sync.local");
        assert_eq!(core.sync_get_config().unwrap().auth_token, "tok123");
        let push = core.sync_prepare_push().unwrap();
        assert!(!push.ops.is_empty());
        let ack_ids: Vec<String> = push.ops.iter().map(|o| o.op_id.clone()).collect();
        let pull = core.sync_apply_pull(10, &ack_ids, &[]).unwrap();
        assert_eq!(pull.last_server_seq, 10);
        assert!(core.sync_prepare_push().unwrap().ops.is_empty());
    }

    #[test]
    fn blood_ffi_full_crud_tags_search_and_markdown_round_trip() {
        let lib = real_blood_core_so();
        let db = temp_db_path("crud");
        let db_str = db.to_string_lossy().into_owned();

        let note_id;
        let list_id;
        {
            let core = BloodFfiCore::open(&lib, &db_str).expect("open BloodFfiCore");
            assert_eq!(core.abi_version(), 1);
            assert_eq!(core.backend_name(), "blood-ffi");

            // Create note with blocks + tags
            let note = core
                .create_note(
                    "Architecture Spec #blood",
                    "note",
                    Some(vec![
                        NewBlockInput {
                            block_type: "paragraph".into(),
                            content: "Deterministic HLC merge with #rune UI".into(),
                            checked: false,
                            indent: 0,
                            props_json: String::new(),
                        },
                        NewBlockInput {
                            block_type: "code".into(),
                            content: "fn main() {}".into(),
                            checked: false,
                            indent: 0,
                            props_json: r#"{"lang":"rust"}"#.into(),
                        },
                    ]),
                    true,
                )
                .unwrap();
            note_id = note.id.clone();
            assert_eq!(note.blocks.len(), 2);
            assert_eq!(note.blocks[1].props_json, r#"{"lang":"rust"}"#);
            assert!(note.tags.contains(&"blood".to_string()));
            assert!(note.tags.contains(&"rune".to_string()));

            // Update note metadata (must return NoteSummary without losing blocks)
            let updated_meta = core
                .update_note_meta(&note_id, Some("Architecture Spec v2 #blood"), Some(true), None, None)
                .unwrap();
            assert_eq!(updated_meta.title, "Architecture Spec v2 #blood");
            assert_eq!(core.get_note(&note_id).unwrap().blocks.len(), 2);

            // Create shopping list, add items, toggle, reorder, uncheck_all, clear_completed
            let list = core
                .create_note("Weekend Groceries #home", "list", None, false)
                .unwrap();
            list_id = list.id.clone();
            let added = core
                .add_todo_items(
                    &list_id,
                    &["Sourdough".into(), "Espresso beans".into(), "Oat milk".into()],
                )
                .unwrap();
            assert_eq!(added.len(), 3);

            // Toggle first two todos
            assert!(core.toggle_todo(&added[0].id, Some(true)).unwrap().checked);
            assert!(core.toggle_todo(&added[1].id, None).unwrap().checked);

            // Reorder third item to front
            let moved = core
                .reorder_block(&added[2].id, None, Some(&added[0].id))
                .unwrap();
            assert!(moved.position < added[0].position);

            // Uncheck all then re-check one and clear completed
            let unc = core.uncheck_all(&list_id).unwrap();
            assert_eq!(unc.unchecked, 2);
            core.toggle_todo(&added[1].id, Some(true)).unwrap();
            let clr = core.clear_completed(&list_id).unwrap();
            assert_eq!(clr.cleared, 1);
            let list_after = core.get_note(&list_id).unwrap();
            assert_eq!(list_after.blocks.len(), 2);

            // Tags & Search
            let tags = core.list_tags().unwrap();
            assert!(tags.iter().any(|t| t.tag == "blood" && t.count == 1));
            assert!(tags.iter().any(|t| t.tag == "home" && t.count == 1));
            let hits = core.search_notes("Deterministic", Some(10)).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].note.id, note_id);
            assert!(!hits[0].snippet.is_empty());

            // Export & Replace Markdown round-trip
            let md = core.export_markdown(&note_id).unwrap();
            assert!(md.contains("Architecture Spec v2 #blood"));
            assert!(md.contains("```rust"));
            let replaced = core
                .replace_note_blocks(
                    &note_id,
                    "## Summary\n- [x] Real C ABI\n- [ ] Live Sync\n> Crisp #blood",
                )
                .unwrap();
            assert_eq!(replaced.blocks.len(), 4);
            assert_eq!(replaced.blocks[0].block_type, "h2");
            assert!(replaced.blocks[1].checked);
            assert!(!replaced.blocks[2].checked);
            assert_eq!(replaced.blocks[3].block_type, "quote");

            // Delete a block
            let gone = core.delete_block(&replaced.blocks[3].id).unwrap();
            assert!(gone.deleted);
            assert_eq!(core.get_note(&note_id).unwrap().blocks.len(), 3);

            // Trash & purge a throwaway note
            let scratch = core.create_note("Throwaway", "note", None, false).unwrap();
            core.update_note_meta(&scratch.id, None, None, Some(true), None)
                .unwrap();
            let purged = core.purge_trash(Some(&scratch.id)).unwrap();
            assert_eq!(purged.purged, 1);
        }

        // Reopen the SAME SQLite DB from disk and verify full persistence!
        {
            let reopened = BloodFfiCore::open(&lib, &db_str).expect("reopen BloodFfiCore");
            let notes = reopened.list_notes(&ListNotesParams::default()).unwrap();
            assert_eq!(notes.len(), 2);
            let fetched_note = reopened.get_note(&note_id).unwrap();
            assert_eq!(fetched_note.title, "Architecture Spec v2 #blood");
            assert_eq!(fetched_note.blocks.len(), 3);
            assert_eq!(fetched_note.blocks[0].content, "Summary");

            let fetched_list = reopened.get_note(&list_id).unwrap();
            assert_eq!(fetched_list.blocks.len(), 2);
            assert_eq!(fetched_list.blocks[0].content, "Oat milk");
        }

        let _ = std::fs::remove_dir_all(db.parent().unwrap());
    }

    #[test]
    fn blood_ffi_sync_prepare_push_and_apply_pull_two_handles() {
        let lib = real_blood_core_so();
        let db_a = temp_db_path("sync-a");
        let db_b = temp_db_path("sync-b");

        let core_a = BloodFfiCore::open(&lib, &db_a.to_string_lossy()).unwrap();
        let core_b = BloodFfiCore::open(&lib, &db_b.to_string_lossy()).unwrap();

        // Configure distinct device IDs
        core_a
            .sync_patch_config(Some("https://sync.test"), Some("tok-a"), Some("device-a"), None)
            .unwrap();
        core_b
            .sync_patch_config(Some("https://sync.test"), Some("tok-b"), Some("device-b"), None)
            .unwrap();

        // Device A creates a shopping list with 2 items
        let list_a = core_a
            .create_note("Shared Groceries #sync", "list", None, true)
            .unwrap();
        let items_a = core_a
            .add_todo_items(&list_a.id, &["Milk".into(), "Eggs".into()])
            .unwrap();

        // Device A prepares push batch
        let push_a = core_a.sync_prepare_push().unwrap();
        assert_eq!(push_a.since_seq, 0);
        assert!(push_a.ops.len() >= 3); // note + 2 todo blocks

        // Simulate server assigning seq 1..N and delivering ops to Device B
        let mut seq = 0i64;
        let sequenced_a: Vec<_> = push_a
            .ops
            .iter()
            .cloned()
            .map(|mut op| {
                seq += 1;
                op.seq = seq;
                op
            })
            .collect();
        let ack_a: Vec<String> = sequenced_a.iter().map(|o| o.op_id.clone()).collect();

        // Acknowledge push on Device A -> pending ops cleared
        let res_a = core_a.sync_apply_pull(seq, &ack_a, &[]).unwrap();
        assert_eq!(res_a.last_server_seq, seq);
        assert_eq!(res_a.acked, ack_a.len() as i64);
        assert!(core_a.sync_prepare_push().unwrap().ops.is_empty());

        // Apply Device A's ops onto Device B
        let res_b = core_b.sync_apply_pull(seq, &[], &sequenced_a).unwrap();
        assert!(res_b.applied >= 3);
        assert_eq!(res_b.last_server_seq, seq);

        let list_b = core_b.get_note(&list_a.id).unwrap();
        assert_eq!(list_b.title, "Shared Groceries #sync");
        assert_eq!(list_b.blocks.len(), 2);

        // Concurrent edits: Device B toggles "Milk", Device A adds "Coffee"
        core_b.toggle_todo(&items_a[0].id, Some(true)).unwrap();
        core_a.add_todo_items(&list_a.id, &["Coffee".into()]).unwrap();

        // Exchange both ops cleanly via HLC LWW
        let push_b = core_b.sync_prepare_push().unwrap();
        let push_a2 = core_a.sync_prepare_push().unwrap();
        assert_eq!(push_b.ops.len(), 1);
        assert_eq!(push_a2.ops.len(), 1);

        let next_seq = seq + 2;
        let ack_b: Vec<String> = push_b.ops.iter().map(|o| o.op_id.clone()).collect();
        let ack_a2: Vec<String> = push_a2.ops.iter().map(|o| o.op_id.clone()).collect();

        core_a.sync_apply_pull(next_seq, &ack_a2, &push_b.ops).unwrap();
        core_b.sync_apply_pull(next_seq, &ack_b, &push_a2.ops).unwrap();

        // Both DBs converge with identical blocks & checked states!
        let final_a = core_a.get_note(&list_a.id).unwrap();
        let final_b = core_b.get_note(&list_a.id).unwrap();
        assert_eq!(final_a.blocks.len(), 3);
        assert_eq!(final_b.blocks.len(), 3);
        assert!(final_a.blocks.iter().find(|b| b.id == items_a[0].id).unwrap().checked);
        assert!(final_b.blocks.iter().find(|b| b.id == items_a[0].id).unwrap().checked);
        assert!(final_b.blocks.iter().any(|b| b.content == "Coffee"));

        drop(core_a);
        drop(core_b);
        let _ = std::fs::remove_dir_all(db_a.parent().unwrap());
        let _ = std::fs::remove_dir_all(db_b.parent().unwrap());
    }

    #[test]
    fn rune_runtime_driven_by_real_blood_ffi_core() {
        let lib = real_blood_core_so();
        let db = temp_db_path("rune-rt");
        let db_str = db.to_string_lossy().into_owned();

        let created_note_id;
        let created_list_id;
        let checked_item_id;
        {
            let core: Arc<dyn CoreClient> =
                Arc::new(BloodFfiCore::open(&lib, &db_str).expect("open BloodFfiCore"));
            let mut rt = Runtime::new(
                AppState::with_core(Arc::clone(&core), true),
                view,
                (1280.0, 800.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            assert!(rt.state.notes.is_empty());

            // 1. Click the new-note icon in UI, type automatic headline in the single document
            click_key(&mut rt, "btn-new-note");
            created_note_id = rt.state.active_note.as_ref().unwrap().id.clone();

            click_key(&mut rt, "note-doc-input");
            type_str(&mut rt, "# Shipped on Blood");
            // Press Enter to start a body paragraph and flush edits
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::NONE,
            });
            rt.frame(1.0 / 60.0);
            rt.update(|s, _| s.flush_pending_edits());

            // 2. Click the new-list icon, add two shopping items, toggle the first one
            click_key(&mut rt, "btn-new-list");
            created_list_id = rt.state.active_note.as_ref().unwrap().id.clone();
            click_key(&mut rt, "quick-add-input");
            type_str(&mut rt, "Matcha powder");
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::NONE,
            });
            rt.frame(1.0 / 60.0);

            type_str(&mut rt, "Almond croissants");
            click_key(&mut rt, "btn-quick-add");

            checked_item_id = rt.state.active_note.as_ref().unwrap().blocks[0].id.clone();
            click_key(&mut rt, &format!("todo-check-{checked_item_id}"));
            assert!(rt.find("todo-completed-section").is_some());
            assert!(rt.find(&format!("todo-completed-row-{checked_item_id}")).is_some());

            // Flush any pending edits before closing
            rt.update(|s, _| s.flush_pending_edits());
            rt.frame(1.0 / 60.0);
        }

        // Verify persistence directly in the Blood SQLite DB after reopening!
        {
            let verify_core = BloodFfiCore::open(&lib, &db_str).expect("reopen BloodFfiCore");
            let note = verify_core.get_note(&created_note_id).unwrap();
            assert_eq!(note.blocks[0].block_type, "h1");
            assert_eq!(note.blocks[0].content, "Shipped on Blood");

            let list = verify_core.get_note(&created_list_id).unwrap();
            assert_eq!(list.kind, "list");
            assert_eq!(list.blocks.len(), 2);
            let toggled = list
                .blocks
                .iter()
                .find(|b| b.id == checked_item_id)
                .expect("checked item persisted");
            assert!(toggled.checked);
            assert_eq!(toggled.content, "Matcha powder");
            assert_eq!(list.todo_total, 2);
            assert_eq!(list.todo_done, 1);
        }

        let _ = std::fs::remove_dir_all(db.parent().unwrap());
    }

    #[test]
    fn pairing_uri_round_trip() {
        let server_url = "https://notes.example.com:8443/sub path";
        let token = "bn_live_a+b/c=123&x=y";
        let uri = format_pairing_uri(server_url, token);
        assert!(uri.starts_with("bloodnotes://pair?url="));
        assert!(uri.contains("&token="));

        let parsed = parse_pairing_uri(&uri).expect("parse generated pairing URI");
        assert_eq!(parsed.server_url, server_url);
        assert_eq!(parsed.auth_token, token);

        // Verify WebSocket URL conversion & sync_available frame detection
        assert_eq!(
            build_ws_url("https://sync.example.com/", "tok+1").unwrap(),
            "wss://sync.example.com/ws?token=tok%2B1"
        );
        assert_eq!(
            build_ws_url("http://127.0.0.1:8080", "dev").unwrap(),
            "ws://127.0.0.1:8080/ws?token=dev"
        );
        assert!(is_sync_available_frame(r#"{"type":"sync_available","seq":42}"#));
        assert!(!is_sync_available_frame(r#"{"type":"ping"}"#));

        // Invalid URIs fail cleanly
        assert!(parse_pairing_uri("https://example.com").is_err());
        assert!(parse_pairing_uri("bloodnotes://pair?url=ftp://bad&token=abc").is_err());
        assert!(parse_pairing_uri("bloodnotes://pair?url=https://ok.dev").is_err());

        // A deep link only asks; agreeing applies it.
        let mut state = AppState::new_empty_for_test();
        state.handle_open_url(&uri);
        assert_eq!(state.sync_config.server_url, "");
        state.confirm_pending_pair();
        assert_eq!(state.sync_config.server_url, server_url);
        assert_eq!(state.sync_config.auth_token, token);
    }

    /// Undo brings deleted blocks back and blank notes are purged, which only the real core can
    /// say it allows.
    #[test]
    fn blood_ffi_edits_undo_and_blank_note_cleanup() {
        let db = temp_db_path("undo").to_string_lossy().into_owned();
        let core = Arc::new(BloodFfiCore::open(&real_blood_core_so(), &db).unwrap());
        let lines = ["One two", "three"].map(NewBlockInput::paragraph).to_vec();
        let id = core.create_note("Real", "note", Some(lines), true).unwrap().id;
        let mut rt = Runtime::new(
            AppState::with_core(core.clone(), true),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let stored = |id: &str| -> Vec<String> {
            core.get_note(id).unwrap().blocks.into_iter().map(|b| b.content).collect()
        };
        let first = rt.state.active_note.as_ref().unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&first).unwrap().set_caret(3);
            s.on_block_enter(&first, tx);
        });
        assert_eq!(stored(&id), ["One", " two", "three"]);
        let second = rt.state.active_note.as_ref().unwrap().blocks[1].id.clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&second).unwrap().set_caret(0);
            assert!(s.on_block_backspace(&second, tx));
        });
        assert_eq!(stored(&id), ["One two", "three"]);
        rt.update(|s, tx| assert!(s.undo_last(tx)));
        assert_eq!(stored(&id), ["One", " two", "three"]);
        rt.update(|s, tx| assert!(s.undo_last(tx)));
        assert_eq!(stored(&id), ["One two", "three"]);

        // Lines pasted between two blocks land there in order, and go again in one step.
        rt.update(|s, tx| {
            s.block_edits.insert(first.clone(), TextEdit::new("One two\n- a\n- b\n# c"));
            s.on_block_changed(&first, tx);
        });
        assert_eq!(stored(&id), ["One two", "a", "b", "c", "three"]);
        rt.update(|s, tx| assert!(s.undo_last(tx)));
        assert_eq!(stored(&id), ["One two", "three"]);

        // Trash and back keeps the pin.
        rt.update(|s, _| s.trash_active());
        assert!(core.get_note(&id).unwrap().trashed);
        rt.update(|s, tx| assert!(s.undo_last(tx)));
        let note = core.get_note(&id).unwrap();
        assert!(!note.trashed && note.pinned);

        rt.update(|s, tx| s.create_new_note("note", Some(tx)));
        let blank = rt.state.active_note.as_ref().unwrap().id.clone();
        rt.update(|s, _| s.select_note(&id));
        assert!(core.get_note(&blank).is_err());
        assert_eq!(core.list_notes(&ListNotesParams::default()).unwrap().len(), 1);
    }

    /// Another device deletes the open note forever: the real core refuses every later write, and
    /// the text on screen still ends up in a note.
    #[test]
    fn blood_ffi_remote_purge_keeps_the_open_text() {
        let lib = real_blood_core_so();
        let open = |label: &str| {
            let db = temp_db_path(label).to_string_lossy().into_owned();
            let core = Arc::new(BloodFfiCore::open(&lib, &db).unwrap());
            core.sync_patch_config(Some("https://sync.test"), Some("t"), Some(label), None).unwrap();
            core
        };
        let (here, there) = (open("purge-here"), open("purge-there"));
        let mut seq = 0;
        let mut send = |from: &BloodFfiCore, to: &BloodFfiCore| {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            from.sync_apply_pull(seq, &ids, &[]).unwrap();
            to.sync_apply_pull(seq, &[], &ops).unwrap();
        };
        let lines = vec![
            NewBlockInput::typed("h1", "Shared"),
            NewBlockInput::paragraph("One"),
            NewBlockInput::paragraph("Two"),
        ];
        let id = here.create_note("Shared", "note", Some(lines), false).unwrap().id;
        send(&here, &there);

        let mut rt = Runtime::new(
            AppState::with_core(here.clone(), true),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|s, tx| {
            s.doc_edit = TextEdit::from_parts(
                "Shared\nOne, unsaved\nTwo",
                Vec::new(),
                vec![
                    rune::Block::Heading(1),
                    rune::Block::Paragraph,
                    rune::Block::Paragraph,
                ],
            )
            .rich();
            s.on_doc_changed(tx);
        });
        there.update_note_meta(&id, None, None, Some(true), None).unwrap();
        there.purge_trash(Some(&id)).unwrap();
        send(&there, &here);
        assert!(here.get_note(&id).is_err());

        rt.update(|s, _| {
            s.reload_active_note_preserve_edits();
            s.flush_pending_edits();
        });
        rt.frame(0.1);
        assert!(rt.state.detached_deleted_note && rt.find("deleted-banner").is_some());
        click_key(&mut rt, "btn-deleted-restore");
        let copy = rt.state.active_note.as_ref().unwrap().id.clone();
        assert_ne!(copy, id);
        let copy = here.get_note(&copy).unwrap();
        let text: Vec<_> = copy.blocks.iter().map(|b| b.content.as_str()).collect();
        assert_eq!(
            (copy.title.as_str(), text),
            ("Shared", vec!["Shared", "One, unsaved", "Two"])
        );
        assert!(here.get_note(&id).is_err());
    }

    #[test]
    fn blood_ffi_sync_undo_cas_and_remote_conflict_safety() {
        let Some(lib) = crate::bridge::discover_blood_core_lib() else {
            eprintln!("skipping blood_ffi_sync_undo_cas_and_remote_conflict_safety: lib not built");
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "blood-notes-cas-{}-{}",
            std::process::id(),
            crate::bridge::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |label: &str| {
            let db = dir.join(format!("{label}.db")).to_string_lossy().into_owned();
            let core = Arc::new(BloodFfiCore::open(&lib, &db).unwrap());
            core.sync_patch_config(Some("https://sync.test"), Some("t"), Some(label), None)
                .unwrap();
            core
        };
        let (dev_a, dev_b) = (open("cas-a"), open("cas-b"));
        let mut seq = 0;
        let mut send = |from: &BloodFfiCore, to: &BloodFfiCore| {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            from.sync_apply_pull(seq, &ids, &[]).unwrap();
            to.sync_apply_pull(seq, &[], &ops).unwrap();
        };

        // 1. Device A exits a code block with ⌘Enter; Device B types "remote" into it and syncs;
        //    Device A presses ⌘Z -> must preserve "remote".
        let code_note = dev_a
            .create_note(
                "Code",
                "note",
                Some(vec![
                    NewBlockInput {
                        block_type: "code".to_string(),
                        content: "one".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput::paragraph("after"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);

        let mut rt = build_app(build_app_spec())
            .with_state(AppState::with_core(dev_a.clone(), true))
            .headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let code_id = rt.state.active_note.as_ref().unwrap().blocks[0].id.clone();
        rt.update(|s, tx| s.insert_paragraph_after(&code_id, tx));
        rt.frame(0.05);
        send(&dev_a, &dev_b);
        let inserted = dev_b.get_note(&code_note.id).unwrap().blocks[1].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                note_id: code_note.id.clone(),
                id: Some(inserted.id.clone()),
                position: Some(inserted.position.clone()),
                block_type: inserted.block_type.clone(),
                content: "remote".to_string(),
                checked: Some(inserted.checked),
                indent: Some(inserted.indent),
                props_json: Some(inserted.props_json.clone()),
            })
            .unwrap();
        send(&dev_b, &dev_a);

        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let live = dev_a.get_note(&code_note.id).unwrap();
        assert_eq!(live.blocks.len(), 3);
        assert_eq!(live.blocks[1].content, "remote");

        // 2. Remote block delete during debounce + reload + undo + flush never resurrects block.
        let del_id = live.blocks[2].id.clone();
        rt.update(|s, tx| {
            s.block_edits
                .insert(del_id.clone(), TextEdit::new("after local"));
            s.on_block_changed(&del_id, tx);
        });
        dev_b.delete_block(&del_id).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
            s.flush_pending_edits();
        });
        let after_del = dev_a.get_note(&code_note.id).unwrap();
        assert_eq!(after_del.blocks.len(), 2);
        assert!(!rt.state.has_unsaved_edits());

        // 3. Remote rename + trash during debounce + undo + flush never overwrites Trash.
        rt.update(|s, tx| {
            s.title_edit = TextEdit::new("CodeQ");
            s.on_title_changed(tx);
        });
        dev_b
            .update_note_meta(&code_note.id, Some("remote"), None, Some(true), None)
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.undo_last(tx);
            s.flush_pending_edits();
        });
        let trashed = dev_a.get_note(&code_note.id).unwrap();
        assert!(trashed.trashed);
        assert_eq!(trashed.title, "remote");
        assert!(!rt.state.has_unsaved_edits());

        // 4. Undo "Item removed" (DeleteBlock), Undo "Completed items cleared" (ClearCompleted),
        //    and Quick-add undo (AddQuickTodos) all preserve remotely edited items.
        let list_note = dev_a
            .create_note(
                "List",
                "list",
                Some(vec![
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "item-del".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "done-remote".to_string(),
                        checked: true,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "done-still-gone".to_string(),
                        checked: true,
                        indent: 0,
                        props_json: String::new(),
                    },
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&list_note.id));
        rt.frame(0.05);

        // 4a. Delete item on A, edit same item on B (later write wins -> returns on A), Undo on A.
        let del_item = dev_a.get_note(&list_note.id).unwrap().blocks[0].clone();
        rt.update(|s, _| s.delete_block_by_id(&del_item.id));
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "item-del + REMOTE".to_string(),
                ..crate::bridge::block_to_upsert_params(&del_item)
            })
            .unwrap();
        send(&dev_a, &dev_b);
        send(&dev_b, &dev_a);
        assert_eq!(
            dev_a
                .get_note(&list_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == del_item.id)
                .unwrap()
                .content,
            "item-del + REMOTE",
            "precondition: B's later write must have reached A before Undo"
        );
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        let after_del_undo = dev_a.get_note(&list_note.id).unwrap();
        assert_eq!(
            after_del_undo
                .blocks
                .iter()
                .find(|b| b.id == del_item.id)
                .unwrap()
                .content,
            "item-del + REMOTE"
        );

        // 4b. Clear completed on A, B edits one of the cleared items, Undo on A preserves B's edit and restores the other!
        let done_remote = dev_a.get_note(&list_note.id).unwrap().blocks[1].clone();
        let done_gone = dev_a.get_note(&list_note.id).unwrap().blocks[2].clone();
        rt.update(|s, _| s.clear_completed());
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "done-remote + REMOTE".to_string(),
                ..crate::bridge::block_to_upsert_params(&done_remote)
            })
            .unwrap();
        send(&dev_a, &dev_b);
        send(&dev_b, &dev_a);
        assert_eq!(
            dev_a
                .get_note(&list_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == done_remote.id)
                .unwrap()
                .content,
            "done-remote + REMOTE",
            "precondition: B's later write must have reached A before Undo"
        );
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        let after_clear_undo = dev_a.get_note(&list_note.id).unwrap();
        assert_eq!(
            after_clear_undo
                .blocks
                .iter()
                .find(|b| b.id == done_remote.id)
                .unwrap()
                .content,
            "done-remote + REMOTE"
        );
        assert!(
            after_clear_undo.blocks.iter().any(|b| b.id == done_gone.id),
            "still-absent cleared item should be restored"
        );

        // 4c. Quick-add on A, edit item on B, sync, ⌘Z on A must NOT delete B's edited item.
        rt.update(|s, tx| {
            s.quick_add_edit = TextEdit::new("Milk");
            s.add_quick_todo(tx);
        });
        send(&dev_a, &dev_b);
        let milk = dev_b
            .get_note(&list_note.id)
            .unwrap()
            .blocks
            .into_iter()
            .find(|b| b.content == "Milk")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "Oat Milk".to_string(),
                ..crate::bridge::block_to_upsert_params(&milk)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        assert_eq!(
            dev_a
                .get_note(&list_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == milk.id)
                .unwrap()
                .content,
            "Oat Milk"
        );

        // 5. Undo Backspace merge (EditBlocks), Redo Enter split (JoinBlocks),
        //    and Backspace on a remotely deleted heading during debounce.
        let edit_note = dev_a
            .create_note(
                "Edit",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("Hello world"),
                    NewBlockInput {
                        block_type: "h1".to_string(),
                        content: "Heading".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput::paragraph("Second"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&edit_note.id));
        rt.frame(0.05);

        // 5a. Split block 0 at "Hello |world", undo split, B edits below ("world + REMOTE"), Redo split on A -> preserves remote!
        let p0_id = dev_a.get_note(&edit_note.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&p0_id).unwrap().set_caret(6);
            s.on_block_enter(&p0_id, tx);
        });
        send(&dev_a, &dev_b);
        let split_below = dev_b.get_note(&edit_note.id).unwrap().blocks[1].clone();
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "world + REMOTE".to_string(),
                ..crate::bridge::block_to_upsert_params(&split_below)
            })
            .unwrap();
        send(&dev_a, &dev_b);
        send(&dev_b, &dev_a);
        assert_eq!(
            dev_a
                .get_note(&edit_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == split_below.id)
                .unwrap()
                .content,
            "world + REMOTE",
            "precondition: B's later write must have reached A before Redo"
        );
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.redo_last(tx);
        });
        assert_eq!(
            dev_a
                .get_note(&edit_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == split_below.id)
                .unwrap()
                .content,
            "world + REMOTE"
        );

        // 5b. Backspace merge on A (merges "Second" into preceding block), B edits "Second" -> Undo on A preserves B's text!
        let last_blk = dev_a
            .get_note(&edit_note.id)
            .unwrap()
            .blocks
            .into_iter()
            .find(|b| b.content == "Second")
            .unwrap();
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.block_edits.get_mut(&last_blk.id).unwrap().set_caret(0);
            s.on_block_backspace(&last_blk.id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "Second + REMOTE".to_string(),
                ..crate::bridge::block_to_upsert_params(&last_blk)
            })
            .unwrap();
        send(&dev_a, &dev_b);
        send(&dev_b, &dev_a);
        assert_eq!(
            dev_a
                .get_note(&edit_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == last_blk.id)
                .unwrap()
                .content,
            "Second + REMOTE",
            "precondition: B's later write must have reached A before Undo"
        );
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        assert_eq!(
            dev_a
                .get_note(&edit_note.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == last_blk.id)
                .unwrap()
                .content,
            "Second + REMOTE"
        );

        // 5c. Heading typed in debounce on A, deleted on B, synced, Backspace at start on A before reload -> must NOT resurrect heading!
        let h1 = dev_a
            .get_note(&edit_note.id)
            .unwrap()
            .blocks
            .into_iter()
            .find(|b| b.block_type == "h1")
            .unwrap();
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.block_edits
                .insert(h1.id.clone(), TextEdit::new("Heading edited"));
            s.on_block_changed(&h1.id, tx);
            s.block_edits.get_mut(&h1.id).unwrap().set_caret(0);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.delete_block(&h1.id).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.on_block_backspace(&h1.id, tx);
        });
        assert!(
            dev_a
                .get_note(&edit_note.id)
                .unwrap()
                .blocks
                .iter()
                .all(|b| b.id != h1.id),
            "remote-deleted heading must never be resurrected by Backspace"
        );

        // 6. Enter -> Backspace -> B restores paragraph as "remote paragraph" -> ⌘Z must NOT merge it via SplitBlock!
        let split_note = dev_a
            .create_note("SplitGuard", "note", Some(vec![NewBlockInput::paragraph("Hello")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&split_note.id));
        rt.frame(0.05);
        let hello_id = dev_a.get_note(&split_note.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&hello_id).unwrap().set_caret(5);
            s.on_block_enter(&hello_id, tx);
        });
        send(&dev_a, &dev_b);
        let created_blank = dev_b.get_note(&split_note.id).unwrap().blocks[1].clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&created_blank.id).unwrap().set_caret(0);
            s.on_block_backspace(&created_blank.id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "remote paragraph".to_string(),
                ..crate::bridge::block_to_upsert_params(&created_blank)
            })
            .unwrap();
        send(&dev_a, &dev_b);
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        let split_live = dev_a.get_note(&split_note.id).unwrap();
        assert_eq!(split_live.blocks.len(), 2);
        assert_eq!(split_live.blocks[0].content, "Hello");
        assert_eq!(split_live.blocks[1].content, "remote paragraph");

        // 7. Forward structural edits (Backspace merge, Tab indent, Enter split) on a stale view
        //    never overwrite synced remote/MCP text.
        let stale_note = dev_a
            .create_note(
                "StaleEdits",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("one"),
                    NewBlockInput::paragraph("two"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&stale_note.id));
        rt.frame(0.05);
        let two_blk = dev_a.get_note(&stale_note.id).unwrap().blocks[1].clone();

        // 7a. Backspace merge on stale view
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "REMOTE merge".to_string(),
                ..crate::bridge::block_to_upsert_params(&two_blk)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits.get_mut(&two_blk.id).unwrap().set_caret(0);
            s.on_block_backspace(&two_blk.id, tx);
        });
        let after_bs = dev_a.get_note(&stale_note.id).unwrap();
        assert_eq!(after_bs.blocks.len(), 2);
        assert_eq!(after_bs.blocks[1].content, "REMOTE merge");

        // 7b. Tab indent on stale view
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "REMOTE tab".to_string(),
                ..crate::bridge::block_to_upsert_params(&after_bs.blocks[1])
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.indent_block(&two_blk.id, 1));
        let after_tab = dev_a.get_note(&stale_note.id).unwrap();
        assert_eq!(after_tab.blocks[1].content, "REMOTE tab");
        assert_eq!(after_tab.blocks[1].indent, 0);

        // 7c. Enter split on stale view
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "REMOTE enter".to_string(),
                ..crate::bridge::block_to_upsert_params(&after_tab.blocks[1])
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits.get_mut(&two_blk.id).unwrap().set_caret(1);
            s.on_block_enter(&two_blk.id, tx);
        });
        let after_enter = dev_a.get_note(&stale_note.id).unwrap();
        assert_eq!(after_enter.blocks.len(), 2);
        assert_eq!(after_enter.blocks[1].content, "REMOTE enter");

        // 8. Convert to List on stale view does not resurrect a remotely deleted paragraph.
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.delete_block(&two_blk.id).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.toggle_kind_active());
        let converted = dev_a.get_note(&stale_note.id).unwrap();
        assert_eq!(converted.kind, "list");
        assert_eq!(converted.blocks.len(), 1);

        // 9. Clear Completed on stale view captures live completed items so Toast Undo restores both!
        let clear_note = dev_a
            .create_note(
                "ClearAtomic",
                "list",
                Some(vec![
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "c1".to_string(),
                        checked: true,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "c2".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&clear_note.id));
        rt.frame(0.05);
        let c2_id = dev_a.get_note(&clear_note.id).unwrap().blocks[1].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&c2_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        // Clear completed BEFORE UI refresh, then Undo toast -> both c1 and c2 must return!
        rt.update(|s, _| {
            s.clear_completed();
            s.undo_toast();
        });
        let restored_clear = dev_a.get_note(&clear_note.id).unwrap();
        assert_eq!(restored_clear.blocks.len(), 2);

        // 10. Structural undo never clobbers remote indent change, remote format/check, or remote reorder.
        let struct_note = dev_a
            .create_note(
                "StructUndo",
                "note",
                Some(vec![
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "ind".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "h1".to_string(),
                        content: "hdg".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&struct_note.id));
        rt.frame(0.05);
        let ind_blk = dev_a.get_note(&struct_note.id).unwrap().blocks[0].clone();
        rt.update(|s, _| s.indent_block(&ind_blk.id, 1));
        send(&dev_a, &dev_b);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let ind_b = dev_b.get_note(&struct_note.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&ind_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        assert_eq!(
            dev_a.get_note(&struct_note.id).unwrap().blocks[0].indent,
            2,
            "undo indent 0->1 must not clobber remote indent 2"
        );

        // 11. Out-of-process SQLite writer (simulating `blood-notes-mcp`) is picked up by poll_frame!
        let db_a_path = dir.join("cas-a.db").to_string_lossy().into_owned();
        let mcp_handle = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let hdg_b = mcp_handle.get_note(&struct_note.id).unwrap().blocks[1].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp_handle
            .upsert_block(&UpsertBlockParams {
                content: "hdg MCP updated".to_string(),
                ..crate::bridge::block_to_upsert_params(&hdg_b)
            })
            .unwrap();
        drop(mcp_handle);
        for _ in 0..40 {
            rt.frame(1.0 / 30.0);
        }
        assert_eq!(
            rt.state.active_note.as_ref().unwrap().blocks[1].content,
            "hdg MCP updated",
            "poll_frame must detect external SQLite/MCP writes"
        );

        // 12. Remote Trash during debounce where flush runs BEFORE reload still shows the toast!
        rt.update(|s, tx| {
            s.title_edit = TextEdit::new("StructUndoQ");
            s.on_title_changed(tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .update_note_meta(&struct_note.id, Some("remote trashed"), None, Some(true), None)
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.flush_pending_edits());
        assert!(
            rt.state
                .toast
                .as_ref()
                .is_some_and(|t| t.message.contains("Trash")),
            "remote Trash toast must surface even when debounce flush runs before reload"
        );

        drop(rt);
        drop(dev_a);
        drop(dev_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blood_ffi_sync_and_mcp_round9_conflict_safety() {
        let Some(lib) = crate::bridge::discover_blood_core_lib() else {
            eprintln!("skipping blood_ffi_sync_and_mcp_round9_conflict_safety: lib not built");
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "blood-notes-r9-{}-{}",
            std::process::id(),
            crate::bridge::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |label: &str| {
            let db = dir.join(format!("{label}.db")).to_string_lossy().into_owned();
            let core = Arc::new(BloodFfiCore::open(&lib, &db).unwrap());
            core.sync_patch_config(Some("https://sync.test"), Some("t"), Some(label), None)
                .unwrap();
            core
        };
        let (dev_a, dev_b) = (open("r9-a"), open("r9-b"));
        let mut seq = 0;
        let mut send = |from: &BloodFfiCore, to: &BloodFfiCore| {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            from.sync_apply_pull(seq, &ids, &[]).unwrap();
            to.sync_apply_pull(seq, &[], &ops).unwrap();
        };
        let db_a_path = dir.join("r9-a.db").to_string_lossy().into_owned();

        let mut rt = build_app(build_app_spec())
            .with_state(AppState::with_core(dev_a.clone(), true))
            .headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // 1. Pending Enter & Pending Backspace vs synced remote text -> never overwrite "REMOTE"!
        let n1 = dev_a
            .create_note(
                "PendingStruct",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("first"),
                    NewBlockInput::paragraph("old"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n1.id));
        rt.frame(0.05);
        let b1 = dev_a.get_note(&n1.id).unwrap().blocks[1].clone();
        rt.update(|s, tx| {
            s.block_edits.insert(b1.id.clone(), TextEdit::new("old local"));
            s.on_block_changed(&b1.id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "REMOTE enter".to_string(),
                ..crate::bridge::block_to_upsert_params(&b1)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| s.on_block_enter(&b1.id, tx));
        let live1 = dev_a.get_note(&n1.id).unwrap();
        assert_eq!(live1.blocks.len(), 2);
        assert_eq!(live1.blocks[1].content, "REMOTE enter");

        // Same for pending Backspace:
        let b1_now = live1.blocks[1].clone();
        rt.update(|s, tx| {
            s.block_edits
                .insert(b1_now.id.clone(), TextEdit::new("REMOTE enter local"));
            s.on_block_changed(&b1_now.id, tx);
            s.block_edits.get_mut(&b1_now.id).unwrap().set_caret(0);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "REMOTE bs".to_string(),
                ..crate::bridge::block_to_upsert_params(&b1_now)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.on_block_backspace(&b1_now.id, tx);
        });
        let live1b = dev_a.get_note(&n1.id).unwrap();
        assert_eq!(live1b.blocks.len(), 2);
        assert_eq!(live1b.blocks[1].content, "REMOTE bs");

        // 2. Title save & Pin with an unpolled external MCP block edit -> MCP edit appears immediately!
        let mcp = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let b1_mcp = mcp.get_note(&n1.id).unwrap().blocks[1].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp.upsert_block(&UpsertBlockParams {
            content: "MCP after title".to_string(),
            ..crate::bridge::block_to_upsert_params(&b1_mcp)
        })
        .unwrap();
        drop(mcp);
        rt.update(|s, tx| {
            s.title_edit = TextEdit::new("PendingStruct Renamed");
            s.on_title_changed(tx);
            s.flush_pending_edits();
        });
        assert_eq!(
            rt.state.active_note.as_ref().unwrap().blocks[1].content,
            "MCP after title",
            "title save must surface unpolled MCP block edit"
        );

        let mcp2 = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let b1_mcp2 = mcp2.get_note(&n1.id).unwrap().blocks[1].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp2.upsert_block(&UpsertBlockParams {
            content: "MCP after pin".to_string(),
            ..crate::bridge::block_to_upsert_params(&b1_mcp2)
        })
        .unwrap();
        drop(mcp2);
        rt.update(|s, _| s.toggle_pin_active());
        assert_eq!(
            rt.state.active_note.as_ref().unwrap().blocks[1].content,
            "MCP after pin",
            "pin toggle must surface unpolled MCP block edit"
        );

        // 3. Stale multiline paste, slash-menu Divider, and Markdown shortcuts (`- `, `# `, `---`)
        //    must NEVER overwrite newer MCP/remote text or fall through to debounce save.
        let n_stale = dev_a
            .create_note(
                "StalePasteSlash",
                "note",
                Some(vec![NewBlockInput::paragraph("two")]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_stale.id));
        rt.frame(0.05);
        let p_id = dev_a.get_note(&n_stale.id).unwrap().blocks[0].id.clone();

        // 3a. Multiline paste on stale view
        let mcp3 = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let p_live = mcp3.get_note(&n_stale.id).unwrap().blocks[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp3.upsert_block(&UpsertBlockParams {
            content: "MCP two paste".to_string(),
            ..crate::bridge::block_to_upsert_params(&p_live)
        })
        .unwrap();
        drop(mcp3);
        rt.update(|s, tx| {
            s.block_edits
                .insert(p_id.clone(), TextEdit::new("two x\ny\nz"));
            s.on_block_changed(&p_id, tx);
            s.flush_pending_edits();
        });
        let after_paste = dev_a.get_note(&n_stale.id).unwrap();
        assert_eq!(after_paste.blocks.len(), 1);
        assert_eq!(after_paste.blocks[0].content, "MCP two paste");

        // 3b. Slash-menu Divider on stale view
        rt.update(|s, tx| {
            s.block_edits.insert(p_id.clone(), TextEdit::new("/div"));
            s.on_block_changed(&p_id, tx);
        });
        let mcp4 = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let p_live4 = mcp4.get_note(&n_stale.id).unwrap().blocks[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp4.upsert_block(&UpsertBlockParams {
            content: "MCP divider keep".to_string(),
            ..crate::bridge::block_to_upsert_params(&p_live4)
        })
        .unwrap();
        drop(mcp4);
        rt.update(|s, tx| {
            s.apply_slash_command("divider", tx);
            s.flush_pending_edits();
        });
        let after_div = dev_a.get_note(&n_stale.id).unwrap();
        assert_eq!(after_div.blocks.len(), 1);
        assert_eq!(after_div.blocks[0].block_type, "paragraph");
        assert_eq!(after_div.blocks[0].content, "MCP divider keep");

        // 3c. Markdown shortcut (`- ` and `# `) on stale view (must NOT fall through to debounce save!)
        let mcp5 = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let p_live5 = mcp5.get_note(&n_stale.id).unwrap().blocks[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp5.upsert_block(&UpsertBlockParams {
            content: "MCP shortcut keep".to_string(),
            ..crate::bridge::block_to_upsert_params(&p_live5)
        })
        .unwrap();
        drop(mcp5);
        rt.update(|s, tx| {
            s.block_edits.insert(p_id.clone(), TextEdit::new("- old"));
            s.on_block_changed(&p_id, tx);
            s.flush_pending_edits();
        });
        let after_md = dev_a.get_note(&n_stale.id).unwrap();
        assert_eq!(after_md.blocks[0].block_type, "paragraph");
        assert_eq!(after_md.blocks[0].content, "MCP shortcut keep");

        // 4. Convert to List Undo preserves remote check-off.
        let n_conv = dev_a
            .create_note("Conv", "note", Some(vec![NewBlockInput::paragraph("milk")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_conv.id));
        rt.frame(0.05);
        rt.update(|s, _| s.toggle_kind_active());
        send(&dev_a, &dev_b);
        let milk_id = dev_b.get_note(&n_conv.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&milk_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.undo_toast());
        let after_conv_undo = dev_a.get_note(&n_conv.id).unwrap();
        assert_eq!(after_conv_undo.blocks[0].block_type, "todo");
        assert!(after_conv_undo.blocks[0].checked);

        // 5. Backspace merge Undo does not reverse a remote reorder.
        let n_reord = dev_a
            .create_note(
                "MergeReorder",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("a"),
                    NewBlockInput::paragraph("b"),
                    NewBlockInput::paragraph("c"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_reord.id));
        rt.frame(0.05);
        let b_id = dev_a.get_note(&n_reord.id).unwrap().blocks[1].id.clone();
        rt.update(|s, tx| {
            s.block_edits.get_mut(&b_id).unwrap().set_caret(0);
            s.on_block_backspace(&b_id, tx);
        });
        send(&dev_a, &dev_b);
        let b_blocks = dev_b.get_note(&n_reord.id).unwrap().blocks;
        assert_eq!(b_blocks.len(), 2);
        std::thread::sleep(std::time::Duration::from_millis(2));
        // Reorder [ab, c] -> [c, ab] on B
        dev_b
            .reorder_block(&b_blocks[0].id, Some(&b_blocks[1].id), None)
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        let live_reord = dev_a.get_note(&n_reord.id).unwrap();
        assert_eq!(live_reord.blocks.len(), 2);
        assert_eq!(live_reord.blocks[0].content, "c");
        assert_eq!(live_reord.blocks[1].content, "ab");

        // 6. Tab while local draft is pending and remote ONLY checked the box preserves BOTH draft & checkbox!
        let n_tab = dev_a
            .create_note(
                "TabDraft",
                "list",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "bread".to_string(),
                    checked: false,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_tab.id));
        rt.frame(0.05);
        let bread_id = dev_a.get_note(&n_tab.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits
                .insert(bread_id.clone(), TextEdit::new("sourdough bread"));
            s.on_block_changed(&bread_id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&bread_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.indent_block(&bread_id, 1));
        let live_tab = dev_a.get_note(&n_tab.id).unwrap();
        assert_eq!(live_tab.blocks[0].content, "sourdough bread");
        assert!(live_tab.blocks[0].checked);
        assert_eq!(live_tab.blocks[0].indent, 1);

        // 7. Stale checkbox click after remote completion does NOT uncheck it!
        let n_chk = dev_a
            .create_note(
                "StaleCheck",
                "list",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "eggs".to_string(),
                    checked: false,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_chk.id));
        rt.frame(0.05);
        let eggs_id = dev_a.get_note(&n_chk.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&eggs_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.toggle_todo(&eggs_id));
        assert!(
            dev_a.get_note(&n_chk.id).unwrap().blocks[0].checked,
            "clicking an unchecked box on a stale view must not uncheck a remote completion"
        );

        drop(rt);
        drop(dev_a);
        drop(dev_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blood_ffi_round10_tx_and_baseline_merge_safety() {
        let Some(lib) = crate::bridge::discover_blood_core_lib() else {
            eprintln!("skipping blood_ffi_round10_tx_and_baseline_merge_safety: lib not built");
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "blood-notes-r10-{}-{}",
            std::process::id(),
            crate::bridge::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |label: &str| {
            let db = dir.join(format!("{label}.db")).to_string_lossy().into_owned();
            let core = Arc::new(BloodFfiCore::open(&lib, &db).unwrap());
            core.sync_patch_config(Some("https://sync.test"), Some("t"), Some(label), None)
                .unwrap();
            core
        };
        let (dev_a, dev_b) = (open("r10-a"), open("r10-b"));
        let mut seq = 0;
        let mut send = |from: &BloodFfiCore, to: &BloodFfiCore| {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            from.sync_apply_pull(seq, &ids, &[]).unwrap();
            to.sync_apply_pull(seq, &[], &ops).unwrap();
        };
        let db_a_path = dir.join("r10-a.db").to_string_lossy().into_owned();

        let mut rt = build_app(build_app_spec())
            .with_state(AppState::with_core(dev_a.clone(), true))
            .headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // 1. Multi-keystroke typing + remote check-off, reorder, and pin all merge cleanly!
        let n_merge = dev_a
            .create_note(
                "Trip",
                "list",
                Some(vec![
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "bread".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "milk".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_merge.id));
        rt.frame(0.05);
        let bread_id = dev_a.get_note(&n_merge.id).unwrap().blocks[0].id.clone();
        let milk_id = dev_a.get_note(&n_merge.id).unwrap().blocks[1].id.clone();

        // 1a. Multi-keystroke typing ("bread" -> "bread 2" -> "bread 2x") + remote check-off + Tab:
        rt.update(|s, tx| {
            for draft in ["bread ", "bread 2", "bread 2x"] {
                s.block_edits.insert(bread_id.clone(), TextEdit::new(draft));
                s.on_block_changed(&bread_id, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&bread_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.indent_block(&bread_id, 1));
        let after_tab = dev_a.get_note(&n_merge.id).unwrap();
        let bread = after_tab.blocks.iter().find(|b| b.id == bread_id).unwrap();
        assert_eq!(bread.content, "bread 2x");
        assert!(bread.checked);
        assert_eq!(bread.indent, 1);

        // 1b. Multi-keystroke typing + remote reorder -> ordinary flush keeps BOTH draft & new order!
        rt.update(|s, tx| {
            for draft in ["milk ", "milk oat", "milk oat 2L"] {
                s.block_edits.insert(milk_id.clone(), TextEdit::new(draft));
                s.on_block_changed(&milk_id, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.reorder_block(&milk_id, None, Some(&bread_id)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.flush_pending_edits());
        let after_reord = dev_a.get_note(&n_merge.id).unwrap();
        assert_eq!(after_reord.blocks[0].id, milk_id);
        assert_eq!(after_reord.blocks[0].content, "milk oat 2L");
        send(&dev_a, &dev_b);

        // 1c. Multi-keystroke title typing + remote pin -> flush keeps BOTH title & pin!
        rt.update(|s, tx| {
            for t in ["Trip ", "Trip to", "Trip to Rome"] {
                s.title_edit = TextEdit::new(t);
                s.on_title_changed(tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b
            .update_note_meta(&n_merge.id, None, Some(true), None, None)
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.flush_pending_edits());
        let after_pin = dev_a.get_note(&n_merge.id).unwrap();
        assert_eq!(after_pin.title, "Trip to Rome");
        assert!(after_pin.pinned);

        // 1d. Pending multi-keystroke draft + remote completion + toggle_todo -> keeps BOTH draft & checked,
        //     and pushes NO phantom Undo (⌘Z must NOT uncheck remote completion)!
        rt.update(|s, tx| {
            for draft in ["milk oat 2L!", "milk oat 2L!!"] {
                s.block_edits.insert(milk_id.clone(), TextEdit::new(draft));
                s.on_block_changed(&milk_id, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&milk_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.toggle_todo(&milk_id));
        let after_toggle = dev_a.get_note(&n_merge.id).unwrap();
        let milk_now = after_toggle.blocks.iter().find(|b| b.id == milk_id).unwrap();
        assert_eq!(milk_now.content, "milk oat 2L!!");
        assert!(milk_now.checked);
        // Undo only undoes typing (never unchecking the remote completion!):
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let after_undo = dev_a.get_note(&n_merge.id).unwrap();
        assert!(
            after_undo.blocks.iter().find(|b| b.id == milk_id).unwrap().checked,
            "stale toggle_todo must not push a phantom undo that reverses remote completion"
        );

        // 2. Refreshed slash menu must close when MCP replaces `/div` with `REMOTE text`.
        let n_slash = dev_a
            .create_note("SlashRefresh", "note", Some(vec![NewBlockInput::paragraph("")]), false)
            .unwrap();
        rt.update(|s, _| s.select_note(&n_slash.id));
        rt.frame(0.05);
        let sp_id = dev_a.get_note(&n_slash.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits.insert(sp_id.clone(), TextEdit::new("/div"));
            s.on_block_changed(&sp_id, tx);
            s.flush_pending_edits();
        });
        assert!(rt.state.slash_menu.is_some());
        let mcp = BloodFfiCore::open(&lib, &db_a_path).unwrap();
        let sp_live = mcp.get_note(&n_slash.id).unwrap().blocks[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        mcp.upsert_block(&UpsertBlockParams {
            content: "REMOTE text".to_string(),
            ..crate::bridge::block_to_upsert_params(&sp_live)
        })
        .unwrap();
        drop(mcp);
        for _ in 0..40 {
            rt.frame(1.0 / 30.0);
        }
        assert!(
            rt.state.slash_menu.is_none(),
            "external refresh replacing `/div` must close the slash menu"
        );
        rt.update(|s, tx| s.on_block_enter(&sp_id, tx));
        let live_slash = dev_a.get_note(&n_slash.id).unwrap();
        assert!(
            live_slash.blocks.iter().any(|b| b.content.contains("REMOTE")),
            "REMOTE text must survive after slash menu closes"
        );

        // 3. Cross-connection SQLite BEGIN IMMEDIATE atomicity: 75-line AtomicBlockPlan vs
        //    concurrent 2nd BloodFfiCore handle editing the target block on the same DB!
        let n_tx = dev_a
            .create_note("TxAtomic", "note", Some(vec![NewBlockInput::paragraph("base")]), false)
            .unwrap();
        let target = dev_a.get_note(&n_tx.id).unwrap().blocks[0].clone();
        let mut upserts = Vec::new();
        for i in 1..75 {
            upserts.push(UpsertBlockParams {
                note_id: n_tx.id.clone(),
                id: None,
                position: None,
                block_type: "paragraph".to_string(),
                content: format!("line {i}"),
                checked: Some(false),
                indent: Some(0),
                props_json: None,
            });
        }
        upserts.push(UpsertBlockParams {
            content: "pasted base".to_string(),
            ..crate::bridge::block_to_upsert_params(&target)
        });
        let plan = crate::bridge::AtomicBlockPlan {
            note_id: n_tx.id.clone(),
            guards: vec![crate::bridge::BlockGuard::MatchesHlc {
                id: target.id.clone(),
                hlc: target.hlc.clone(),
            }],
            upserts,
            deletes: Vec::new(),
            baseline_merge: None,
        };
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let b2 = Arc::clone(&barrier);
        let lib2 = lib.clone();
        let db2 = db_a_path.clone();
        let target2 = target.clone();
        let handle2 = std::thread::spawn(move || {
            let other = BloodFfiCore::open(&lib2, &db2).unwrap();
            b2.wait();
            other
                .upsert_block(&UpsertBlockParams {
                    content: "CONCURRENT MCP".to_string(),
                    ..crate::bridge::block_to_upsert_params(&target2)
                })
                .unwrap();
        });
        barrier.wait();
        let _ = dev_a.apply_atomic_block_plan(&plan).unwrap();
        handle2.join().unwrap();
        // Either thread 2 ran before BEGIN IMMEDIATE (so paste aborted cleanly and CONCURRENT MCP survived)
        // OR paste committed inside BEGIN IMMEDIATE first and thread 2 ran after (so CONCURRENT MCP won)!
        // In BOTH serializable orderings, CONCURRENT MCP is NEVER lost!
        let final_tx = dev_a.get_note(&n_tx.id).unwrap();
        let target_final = final_tx.blocks.iter().find(|b| b.id == target.id).unwrap();
        assert_eq!(
            target_final.content, "CONCURRENT MCP",
            "cross-connection SQLite BEGIN IMMEDIATE must never lose concurrent MCP edit"
        );

        // 4. Actual Rune pointer-down blur + pointer-up checkbox click with pending typing +
        //    remote completion preserves BOTH draft AND checked=true!
        let n_click = dev_a
            .create_note(
                "ClickCheck",
                "list",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "apples".to_string(),
                    checked: false,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_click.id));
        rt.frame(0.05);
        let apples_id = dev_a.get_note(&n_click.id).unwrap().blocks[0].id.clone();
        click_key(&mut rt, &crate::state::block_input_key(&apples_id));
        rt.update(|s, tx| {
            for draft in ["apples ", "apples green"] {
                s.block_edits.insert(apples_id.clone(), TextEdit::new(draft));
                s.on_block_changed(&apples_id, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&apples_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        // Real pointer_down (blurs text field -> flushes & reloads checked=true) + pointer_up:
        click_key(&mut rt, &format!("todo-check-{apples_id}"));
        let live_click = dev_a.get_note(&n_click.id).unwrap();
        assert_eq!(live_click.blocks[0].content, "apples green");
        assert!(
            live_click.blocks[0].checked,
            "real checkbox click after remote completion must not uncheck it"
        );

        // 5. Multi-keystroke paste, Markdown shortcut (`# `), and divider (`---`) merge cleanly
        //    with non-text remote updates (remote check-off, indent, reorder)!
        let n_pm = dev_a
            .create_note(
                "PasteMerge",
                "note",
                Some(vec![
                    NewBlockInput {
                        block_type: "todo".to_string(),
                        content: "milk".to_string(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput::paragraph(""),
                    NewBlockInput::paragraph(""),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_pm.id));
        rt.frame(0.05);
        let pm0 = dev_a.get_note(&n_pm.id).unwrap().blocks[0].id.clone();
        let pm1 = dev_a.get_note(&n_pm.id).unwrap().blocks[1].id.clone();
        let pm2 = dev_a.get_note(&n_pm.id).unwrap().blocks[2].id.clone();

        // 5a. Multi-keystroke draft + remote check-off & indent + multiline paste:
        rt.update(|s, tx| {
            for draft in ["milk ", "milk and", "milk and honey"] {
                s.block_edits.insert(pm0.clone(), TextEdit::new(draft));
                s.on_block_changed(&pm0, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        let pm0_b = dev_b.get_note(&n_pm.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                checked: Some(true),
                indent: Some(1),
                ..crate::bridge::block_to_upsert_params(&pm0_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits
                .insert(pm0.clone(), TextEdit::new("milk and honey\nextra line"));
            s.on_block_changed(&pm0, tx);
        });
        let after_pm0 = dev_a.get_note(&n_pm.id).unwrap();
        let pm0_live = after_pm0.blocks.iter().find(|b| b.id == pm0).unwrap();
        assert_eq!(pm0_live.content, "milk and honey");
        assert!(pm0_live.checked);
        assert_eq!(pm0_live.indent, 1);
        assert!(after_pm0.blocks.iter().any(|b| b.content == "extra line"));

        // 5b. Multi-keystroke typing + remote reorder + `# ` heading shortcut:
        rt.update(|s, tx| {
            for draft in ["hello", "hello world"] {
                s.block_edits.insert(pm1.clone(), TextEdit::new(draft));
                s.on_block_changed(&pm1, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.reorder_block(&pm1, Some(&pm2), None).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits
                .insert(pm1.clone(), TextEdit::new("# hello world"));
            s.on_block_changed(&pm1, tx);
        });
        let after_pm1 = dev_a.get_note(&n_pm.id).unwrap();
        let pm1_live = after_pm1.blocks.iter().find(|b| b.id == pm1).unwrap();
        assert_eq!(pm1_live.block_type, "h1");
        assert_eq!(pm1_live.content, "hello world");

        // 5c. Multi-keystroke `---` divider after remote reorder:
        rt.update(|s, tx| {
            for draft in ["-", "--"] {
                s.block_edits.insert(pm2.clone(), TextEdit::new(draft));
                s.on_block_changed(&pm2, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.reorder_block(&pm2, None, Some(&pm0)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits.insert(pm2.clone(), TextEdit::new("---"));
            s.on_block_changed(&pm2, tx);
        });
        let after_pm2 = dev_a.get_note(&n_pm.id).unwrap();
        let pm2_live = after_pm2.blocks.iter().find(|b| b.id == pm2).unwrap();
        assert_eq!(pm2_live.block_type, "divider");

        // 6. Baseline merge NEVER saves typing into a remotely converted divider!
        let n_div = dev_a
            .create_note("DivGuard", "note", Some(vec![NewBlockInput::paragraph("")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_div.id));
        rt.frame(0.05);
        let d_id = dev_a.get_note(&n_div.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            for draft in ["new", "new draft"] {
                s.block_edits.insert(d_id.clone(), TextEdit::new(draft));
                s.on_block_changed(&d_id, tx);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        let d_b = dev_b.get_note(&n_div.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                block_type: "divider".to_string(),
                content: String::new(),
                ..crate::bridge::block_to_upsert_params(&d_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.flush_pending_edits());
        let live_div = dev_a.get_note(&n_div.id).unwrap();
        assert_eq!(live_div.blocks[0].block_type, "divider");
        assert_eq!(
            live_div.blocks[0].content, "",
            "baseline merge must never save text into a divider"
        );

        // 7. ⌘Z on a conflicting pending draft shows toast and does NOT cascade to older saved edit!
        let n_conf = dev_a
            .create_note(
                "PendingUndoStop",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("x"),
                    NewBlockInput::paragraph("y"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_conf.id));
        rt.frame(0.05);
        let x_id = dev_a.get_note(&n_conf.id).unwrap().blocks[0].id.clone();
        let y_id = dev_a.get_note(&n_conf.id).unwrap().blocks[1].id.clone();
        // Save an earlier edit on block 0:
        rt.update(|s, tx| {
            s.block_edits.insert(x_id.clone(), TextEdit::new("x12"));
            s.on_block_changed(&x_id, tx);
            s.flush_pending_edits();
        });
        // Start a pending edit on block 1 while remote edits block 1:
        rt.update(|s, tx| {
            s.block_edits.insert(y_id.clone(), TextEdit::new("y local"));
            s.on_block_changed(&y_id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        let y_b = dev_b.get_note(&n_conf.id).unwrap().blocks[1].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: "y REMOTE".to_string(),
                ..crate::bridge::block_to_upsert_params(&y_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let live_conf = dev_a.get_note(&n_conf.id).unwrap();
        assert_eq!(live_conf.blocks[1].content, "y REMOTE");
        assert_eq!(
            live_conf.blocks[0].content, "x12",
            "conflicting pending draft ⌘Z must stop instead of reverting unrelated earlier edit"
        );
        assert!(
            rt.state
                .toast
                .as_ref()
                .is_some_and(|t| t.message.contains("another device")),
            "conflicting pending draft ⌘Z must surface toast"
        );

        drop(rt);
        drop(dev_a);
        drop(dev_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blood_ffi_round12_undo_pointer_and_baseline_safety() {
        let lib = real_blood_core_so();
        if !lib.exists() {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "blood-notes-r12-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |label: &str| {
            let db = dir.join(format!("{label}.db")).to_string_lossy().into_owned();
            let core = Arc::new(BloodFfiCore::open(&lib, &db).unwrap());
            core.sync_patch_config(Some("https://sync.test"), Some("t"), Some(label), None)
                .unwrap();
            core
        };
        let (dev_a, dev_b) = (open("r12-a"), open("r12-b"));
        let mut seq = 0;
        let mut send = |from: &BloodFfiCore, to: &BloodFfiCore| {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            from.sync_apply_pull(seq, &ids, &[]).unwrap();
            to.sync_apply_pull(seq, &[], &ops).unwrap();
        };
        let mk_todo = |content: &str| NewBlockInput {
            block_type: "todo".to_string(),
            content: content.to_string(),
            checked: false,
            indent: 0,
            props_json: String::new(),
        };

        let mut rt = build_app(build_app_spec())
            .with_state(AppState::with_core(dev_a.clone(), true))
            .headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // 1. Flushed ⌘Z NEVER writes invisible text into a remotely converted divider!
        let n_div = dev_a
            .create_note(
                "FlushedDivUndo",
                "note",
                Some(vec![NewBlockInput::paragraph("previous text")]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_div.id));
        rt.frame(0.05);
        let div_id = dev_a.get_note(&n_div.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits.insert(div_id.clone(), TextEdit::new(""));
            s.on_block_changed(&div_id, tx);
            s.flush_pending_edits();
        });
        send(&dev_a, &dev_b);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let div_b = dev_b.get_note(&n_div.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                block_type: "divider".to_string(),
                content: String::new(),
                ..crate::bridge::block_to_upsert_params(&div_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.reload_active_note_preserve_edits();
            s.undo_last(tx);
        });
        let live_div = dev_a.get_note(&n_div.id).unwrap();
        assert_eq!(live_div.blocks[0].block_type, "divider");
        assert_eq!(
            live_div.blocks[0].content, "",
            "flushed ⌘Z must never write invisible text into a divider"
        );

        // 2. Real pointer-down + intervening render frame + 350ms hold + title blur + mid-press
        //    background refresh ALL preserve remote checkbox completion in List mode!
        let n_cb = dev_a
            .create_note(
                "PointerCheckbox",
                "list",
                Some(vec![
                    mk_todo("draft item"),
                    mk_todo("Milk"),
                    mk_todo("Eggs"),
                    mk_todo("Bread"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_cb.id));
        rt.frame(0.1);
        let p_id = dev_a.get_note(&n_cb.id).unwrap().blocks[0].id.clone();
        let milk_id = dev_a.get_note(&n_cb.id).unwrap().blocks[1].id.clone();
        let eggs_id = dev_a.get_note(&n_cb.id).unwrap().blocks[2].id.clone();
        let bread_id = dev_a.get_note(&n_cb.id).unwrap().blocks[3].id.clone();

        // 2a. Block blur + intervening render frame + 350ms hold
        click_key(&mut rt, &crate::state::block_input_key(&p_id));
        rt.update(|s, tx| {
            s.block_edits
                .insert(p_id.clone(), TextEdit::new("draft item edited"));
            s.on_block_changed(&p_id, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&milk_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        let (mx, my) = rt
            .find(&format!("todo-check-{milk_id}"))
            .expect("milk checkbox rect");
        rt.pointer_move(mx, my);
        rt.pointer_down(mx, my);
        rt.frame(0.15); // intervening render frame flips rendered checkbox to checked
        std::thread::sleep(std::time::Duration::from_millis(350));
        rt.pointer_up(mx, my);
        rt.frame(0.55);
        assert!(
            dev_a
                .get_note(&n_cb.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == milk_id)
                .unwrap()
                .checked,
            "350ms click after block blur must not reverse remote completion"
        );

        // 2b. Title blur + intervening render frame
        click_key(&mut rt, "note-title-input");
        rt.update(|s, tx| {
            s.title_edit = TextEdit::new("PointerCheckbox Edited");
            s.on_title_changed(tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&eggs_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        let (ex, ey) = rt
            .find(&format!("todo-check-{eggs_id}"))
            .expect("eggs checkbox rect");
        rt.pointer_move(ex, ey);
        rt.pointer_down(ex, ey);
        rt.frame(0.6); // intervening render frame after title blur
        rt.pointer_up(ex, ey);
        rt.frame(0.65);
        assert!(
            dev_a
                .get_note(&n_cb.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == eggs_id)
                .unwrap()
                .checked,
            "click after title blur must not reverse remote completion"
        );

        // 2c. Unfocused + mid-press background refresh before pointer-up
        let (bx, by) = rt
            .find(&format!("todo-check-{bread_id}"))
            .expect("bread checkbox rect");
        rt.pointer_move(bx, by);
        rt.pointer_down(bx, by);
        rt.frame(0.7);
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&bread_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, _| s.reload_active_note_preserve_edits());
        rt.frame(0.75); // background refresh re-renders bread as checked mid-press!
        rt.pointer_up(bx, by);
        rt.frame(0.8);
        assert!(
            dev_a
                .get_note(&n_cb.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == bread_id)
                .unwrap()
                .checked,
            "mid-press background refresh must not reverse remote completion"
        );

        // 2d. Once the remote check IS painted on screen, an intentional click unchecks cleanly!
        click_key(&mut rt, &format!("todo-check-{bread_id}"));
        assert!(
            !dev_a
                .get_note(&n_cb.id)
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == bread_id)
                .unwrap()
                .checked,
            "intentional click after remote check is visible must uncheck cleanly"
        );

        // 3. Undoing multiline paste after unsaved typing preserves preceding typing!
        let n_paste = dev_a
            .create_note(
                "PasteUndo",
                "note",
                Some(vec![NewBlockInput::paragraph("milk")]),
                false,
            )
            .unwrap();
        rt.update(|s, _| s.select_note(&n_paste.id));
        rt.frame(0.85);
        let paste_id = dev_a.get_note(&n_paste.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            s.block_edits
                .insert(paste_id.clone(), TextEdit::new("milk and honey"));
            s.on_block_changed(&paste_id, tx);
            s.block_edits
                .insert(paste_id.clone(), TextEdit::new("milk and honey\nextra"));
            s.on_block_changed(&paste_id, tx);
        });
        assert_eq!(dev_a.get_note(&n_paste.id).unwrap().blocks.len(), 2);
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let after_u1 = dev_a.get_note(&n_paste.id).unwrap();
        assert_eq!(after_u1.blocks.len(), 1);
        assert_eq!(
            after_u1.blocks[0].content, "milk and honey",
            "undoing multiline paste must restore pre-paste unsaved typing"
        );
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let after_u2 = dev_a.get_note(&n_paste.id).unwrap();
        assert_eq!(
            after_u2.blocks[0].content, "milk",
            "second ⌘Z restores pre-typing saved text"
        );

        // 4. Slow `/div` slash command undo (after flush) restores "" (not "/div") & keeps earlier
        //    blocks untouched!
        let n_slash = dev_a
            .create_note(
                "SlowSlashDiv",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("Keep"),
                    NewBlockInput::paragraph(""),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_slash.id));
        rt.frame(0.9);
        let k_id = dev_a.get_note(&n_slash.id).unwrap().blocks[0].id.clone();
        let s_id = dev_a.get_note(&n_slash.id).unwrap().blocks[1].id.clone();
        rt.update(|s, tx| {
            s.block_edits.insert(k_id.clone(), TextEdit::new("Keeper"));
            s.on_block_changed(&k_id, tx);
            s.flush_pending_edits();
            s.block_edits.insert(s_id.clone(), TextEdit::new("/div"));
            s.on_block_changed(&s_id, tx);
            s.flush_pending_edits(); // simulate >140ms pause before choosing Divider
        });
        rt.update(|s, tx| s.apply_slash_command("divider", tx));
        assert_eq!(
            dev_a.get_note(&n_slash.id).unwrap().blocks[1].block_type,
            "divider"
        );
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let after_div_undo = dev_a.get_note(&n_slash.id).unwrap();
        assert_eq!(after_div_undo.blocks[1].block_type, "paragraph");
        assert_eq!(
            after_div_undo.blocks[1].content, "",
            "undoing slow /div must return empty line, never literal '/div'"
        );
        assert_eq!(after_div_undo.blocks[0].content, "Keeper");

        // 4b. Slow `/div` after remote clears block to "" is rejected (unmutated baseline!).
        rt.update(|s, tx| {
            s.block_edits.insert(s_id.clone(), TextEdit::new("/div"));
            s.on_block_changed(&s_id, tx);
            s.flush_pending_edits();
        });
        send(&dev_a, &dev_b);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let s_b = dev_b.get_note(&n_slash.id).unwrap().blocks[1].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                content: String::new(),
                ..crate::bridge::block_to_upsert_params(&s_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| s.apply_slash_command("divider", tx));
        let after_stale_div = dev_a.get_note(&n_slash.id).unwrap();
        assert_eq!(
            after_stale_div.blocks[1].block_type, "paragraph",
            "stale /div must not convert a remotely cleared paragraph into a divider"
        );

        // 5. Pressing Enter on an empty indented list item resets `indent` to 0!
        let n_exit = dev_a
            .create_note(
                "ExitIndent",
                "note",
                Some(vec![NewBlockInput {
                    block_type: "bullet".to_string(),
                    content: String::new(),
                    checked: false,
                    indent: 1,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        rt.update(|s, _| s.select_note(&n_exit.id));
        rt.frame(0.95);
        let ex_id = dev_a.get_note(&n_exit.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| s.on_block_enter(&ex_id, tx));
        let exited = dev_a.get_note(&n_exit.id).unwrap();
        assert_eq!(exited.blocks[0].block_type, "paragraph");
        assert_eq!(
            exited.blocks[0].indent, 0,
            "Enter on empty indented bullet must reset indent to 0"
        );
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let undone_exit = dev_a.get_note(&n_exit.id).unwrap();
        assert_eq!(undone_exit.blocks[0].block_type, "bullet");
        assert_eq!(undone_exit.blocks[0].indent, 1);

        // 6. Markdown shortcut `# ` undo preserves remotely merged indent == 2, AND Enter after
        //    a compatible remote reorder merges cleanly!
        let n_md = dev_a
            .create_note(
                "MdIndentAndEnter",
                "note",
                Some(vec![
                    NewBlockInput::paragraph("first"),
                    NewBlockInput::paragraph("second"),
                ]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_md.id));
        rt.frame(1.0);
        let m0 = dev_a.get_note(&n_md.id).unwrap().blocks[0].id.clone();
        let m1 = dev_a.get_note(&n_md.id).unwrap().blocks[1].id.clone();
        // Type `#` pending, remotely indent to 2, finish `# `, verify indent=2 preserved & undo keeps indent=2!
        rt.update(|s, tx| {
            s.block_edits.insert(m0.clone(), TextEdit::new("#"));
            s.on_block_changed(&m0, tx);
        });
        std::thread::sleep(std::time::Duration::from_millis(2));
        let m0_b = dev_b.get_note(&n_md.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&m0_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            s.block_edits.insert(m0.clone(), TextEdit::new("# "));
            s.on_block_changed(&m0, tx);
        });
        let md_after = dev_a.get_note(&n_md.id).unwrap();
        assert_eq!(md_after.blocks[0].block_type, "h1");
        assert_eq!(md_after.blocks[0].indent, 2);
        rt.update(|s, tx| {
            s.undo_last(tx);
        });
        let md_undone = dev_a.get_note(&n_md.id).unwrap();
        assert_eq!(md_undone.blocks[0].block_type, "paragraph");
        assert_eq!(
            md_undone.blocks[0].indent, 2,
            "undoing Markdown shortcut must preserve remotely merged indent"
        );

        // Remote reorder of `m1` before `m0`, then press Enter on `m1` without refreshing first:
        send(&dev_a, &dev_b);
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.reorder_block(&m1, None, Some(&m0)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| s.on_block_enter(&m1, tx));
        let after_enter = dev_a.get_note(&n_md.id).unwrap();
        assert_eq!(
            after_enter.blocks.len(),
            3,
            "Enter after compatible remote reorder must insert a new block"
        );
        assert_eq!(after_enter.blocks[0].id, m1);
        assert_eq!(after_enter.blocks[2].id, m0);

        // 7. Start-of-line Enter (`moves_down`) preserves remote check-off, remote uncheck, AND
        //    remote indent on the moved item, AND mid-line Enter inherits remote indent!
        let n_list = dev_a
            .create_note(
                "EnterMovesDownList",
                "list",
                Some(vec![mk_todo("Milk"), mk_todo("Eggs")]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_list.id));
        rt.frame(1.05);
        let l_milk = dev_a.get_note(&n_list.id).unwrap().blocks[0].id.clone();
        // 7a. Remote checks Milk & indents to 2 before A presses Enter at caret 0 of Milk:
        std::thread::sleep(std::time::Duration::from_millis(2));
        let l_milk_b = dev_b.get_note(&n_list.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                checked: Some(true),
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&l_milk_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            if let Some(ed) = s.block_edits.get_mut(&l_milk) {
                ed.set_caret(0);
            }
            s.on_block_enter(&l_milk, tx);
        });
        let after_md_check = dev_a.get_note(&n_list.id).unwrap();
        let moved_milk = after_md_check
            .blocks
            .iter()
            .find(|b| b.content == "Milk")
            .expect("moved Milk block");
        assert!(
            moved_milk.checked,
            "Enter at start of line must preserve remote check-off on moved item"
        );
        assert_eq!(
            moved_milk.indent, 2,
            "Enter at start of line must preserve remote indent on moved item"
        );
        // 7b. Remote unchecks a checked Note-mode todo before A presses Enter at caret 0:
        let n_uncheck = dev_a
            .create_note(
                "EnterMovesDownUncheck",
                "note",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "Done".to_string(),
                    checked: true,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_uncheck.id));
        rt.frame(1.1);
        let u_done = dev_a.get_note(&n_uncheck.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&u_done, Some(false)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            if let Some(ed) = s.block_edits.get_mut(&u_done) {
                ed.set_caret(0);
            }
            s.on_block_enter(&u_done, tx);
        });
        let after_md_uncheck = dev_a.get_note(&n_uncheck.id).unwrap();
        let moved_done = after_md_uncheck
            .blocks
            .iter()
            .find(|b| b.content == "Done")
            .expect("moved Done block");
        assert!(
            !moved_done.checked,
            "Enter at start of line must preserve remote uncheck on moved item"
        );
        // 7c. Mid-line Enter inherits remote indent on the newly created sibling:
        let n_mid = dev_a
            .create_note("MidIndent", "note", Some(vec![mk_todo("AlphaBeta")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_mid.id));
        rt.frame(1.15);
        let mid_id = dev_a.get_note(&n_mid.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let mid_b = dev_b.get_note(&n_mid.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&mid_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            if let Some(ed) = s.block_edits.get_mut(&mid_id) {
                ed.set_caret(5);
            }
            s.on_block_enter(&mid_id, tx);
        });
        let after_mid = dev_a.get_note(&n_mid.id).unwrap();
        assert_eq!(after_mid.blocks.len(), 2);
        assert_eq!(after_mid.blocks[0].indent, 2);
        assert_eq!(
            after_mid.blocks[1].indent, 2,
            "mid-line Enter must inherit remote indent on new sibling"
        );

        // 8. Caret-0 multiline paste selectively inherits live remote check/uncheck & indent on
        //    the trailing block holding original text, preserves trailing-newline line boundaries,
        //    and List-mode Enter focus falls back to the open row when moved item is completed!
        let n_p8 = dev_a
            .create_note("PasteCaret0Meta", "list", Some(vec![mk_todo("Milk")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_p8.id));
        rt.frame(1.2);
        let p8_id = dev_a.get_note(&n_p8.id).unwrap().blocks[0].id.clone();
        // 8a. Remote checks Milk & sets indent=2; A pastes "Eggs\nOrganic " at caret 0:
        std::thread::sleep(std::time::Duration::from_millis(2));
        let p8_b = dev_b.get_note(&n_p8.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                checked: Some(true),
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&p8_b)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            let mut ed = TextEdit::new("Eggs\nOrganic Milk");
            ed.set_caret("Eggs\nOrganic ".len());
            s.block_edits.insert(p8_id.clone(), ed);
            s.on_block_changed(&p8_id, tx);
        });
        let after_p8a = dev_a.get_note(&n_p8.id).unwrap();
        assert_eq!(after_p8a.blocks.len(), 2);
        assert_eq!(after_p8a.blocks[0].content, "Eggs");
        assert!(!after_p8a.blocks[0].checked, "newly pasted upper line must stay unchecked");
        assert_eq!(after_p8a.blocks[1].content, "Organic Milk");
        assert!(after_p8a.blocks[1].checked, "trailing block must inherit remote completion");
        assert_eq!(after_p8a.blocks[1].indent, 2, "trailing block must inherit remote indent");

        // 8b. Remote unchecks a checked item & sets indent=2; A pastes "Eggs\nBread\n" (trailing \n!) at caret 0:
        let n_p8b = dev_a
            .create_note(
                "PasteCaret0TrailingNl",
                "note",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "Milk".to_string(),
                    checked: true,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_p8b.id));
        rt.frame(1.25);
        let p8b_id = dev_a.get_note(&n_p8b.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let p8b_remote = dev_b.get_note(&n_p8b.id).unwrap().blocks[0].clone();
        dev_b
            .upsert_block(&UpsertBlockParams {
                checked: Some(false),
                indent: Some(2),
                ..crate::bridge::block_to_upsert_params(&p8b_remote)
            })
            .unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            let mut ed = TextEdit::new("Eggs\nBread\nMilk");
            ed.set_caret("Eggs\nBread\n".len());
            s.block_edits.insert(p8b_id.clone(), ed);
            s.on_block_changed(&p8b_id, tx);
        });
        let after_p8b = dev_a.get_note(&n_p8b.id).unwrap();
        assert_eq!(
            after_p8b.blocks.len(),
            3,
            "trailing newline paste before existing text must keep Milk on its own row"
        );
        assert_eq!(after_p8b.blocks[0].content, "Eggs");
        assert_eq!(after_p8b.blocks[1].content, "Bread");
        assert_eq!(after_p8b.blocks[2].content, "Milk");
        assert!(
            !after_p8b.blocks[2].checked,
            "trailing Milk must inherit remote uncheck"
        );
        assert_eq!(after_p8b.blocks[2].indent, 2);

        // 8c. Focus after List-mode Enter `moves_down` on remotely completed item stays on open row:
        let n_foc = dev_a
            .create_note("FocusFallbackList", "list", Some(vec![mk_todo("Milk")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_foc.id));
        rt.frame(1.3);
        let foc_id = dev_a.get_note(&n_foc.id).unwrap().blocks[0].id.clone();
        click_key(&mut rt, &crate::state::block_input_key(&foc_id));
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&foc_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            if let Some(ed) = s.block_edits.get_mut(&foc_id) {
                ed.set_caret(0);
            }
            s.on_block_enter(&foc_id, tx);
        });
        rt.frame(1.35);
        type_str(&mut rt, "X");
        assert_eq!(
            rt.state
                .active_note
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == foc_id)
                .unwrap()
                .content,
            "X",
            "typing after List-mode moves_down on remotely completed item must land in open row"
        );

        // 9. Single-line trailing-newline paste ("Milk\n") does NOT panic, nested Markdown paste
        //    preserves [0, 1, 2] indentation, whitespace-only trailing line preserves boundary,
        //    and List-mode paste focuses the last open item instead of a completed one!
        let n_p9 = dev_a
            .create_note("PasteR15Edge", "note", Some(vec![NewBlockInput::paragraph("")]), false)
            .unwrap();
        rt.update(|s, _| s.select_note(&n_p9.id));
        rt.frame(1.4);
        let p9_id = dev_a.get_note(&n_p9.id).unwrap().blocks[0].id.clone();
        // 9a. Single-line trailing-newline paste ("Milk\n") must never panic:
        rt.update(|s, tx| {
            let mut ed = TextEdit::new("Milk\n");
            ed.set_caret("Milk\n".len());
            s.block_edits.insert(p9_id.clone(), ed);
            s.on_block_changed(&p9_id, tx);
        });
        assert_eq!(dev_a.get_note(&n_p9.id).unwrap().blocks[0].content, "Milk");

        // 9b. Nested Markdown list paste preserves [0, 1, 2] indentation:
        let n_nest = dev_a
            .create_note("PasteNestedMd", "note", Some(vec![NewBlockInput::paragraph("")]), false)
            .unwrap();
        rt.update(|s, _| s.select_note(&n_nest.id));
        rt.frame(1.45);
        let nest_id = dev_a.get_note(&n_nest.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            let txt = "- Groceries\n  - Milk\n    - Oat";
            let mut ed = TextEdit::new(txt);
            ed.set_caret(txt.len());
            s.block_edits.insert(nest_id.clone(), ed);
            s.on_block_changed(&nest_id, tx);
        });
        let nested_indents: Vec<i64> = dev_a
            .get_note(&n_nest.id)
            .unwrap()
            .blocks
            .iter()
            .map(|b| b.indent)
            .collect();
        assert_eq!(
            nested_indents,
            vec![0, 1, 2],
            "pasting nested Markdown must preserve explicit hierarchy"
        );

        // 9c. Whitespace-only trailing line ("Eggs\nBread\n  ") before checked Milk preserves 3 rows:
        let n_ws = dev_a
            .create_note(
                "PasteWsTrail",
                "note",
                Some(vec![NewBlockInput {
                    block_type: "todo".to_string(),
                    content: "Milk".to_string(),
                    checked: true,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        rt.update(|s, _| s.select_note(&n_ws.id));
        rt.frame(1.5);
        let ws_id = dev_a.get_note(&n_ws.id).unwrap().blocks[0].id.clone();
        rt.update(|s, tx| {
            let mut ed = TextEdit::new("Eggs\nBread\n  Milk");
            ed.set_caret("Eggs\nBread\n  ".len());
            s.block_edits.insert(ws_id.clone(), ed);
            s.on_block_changed(&ws_id, tx);
        });
        let after_ws = dev_a.get_note(&n_ws.id).unwrap();
        assert_eq!(after_ws.blocks.len(), 3);
        assert_eq!(after_ws.blocks[1].content, "Bread");
        assert_eq!(after_ws.blocks[2].content, "Milk");
        assert!(after_ws.blocks[2].checked);

        // 9d. List-mode paste where trailing item is completed focuses the last open item:
        let n_pfoc = dev_a
            .create_note("PasteListFocus", "list", Some(vec![mk_todo("")]), false)
            .unwrap();
        rt.update(|s, _| s.select_note(&n_pfoc.id));
        rt.frame(1.55);
        let pfoc_id = dev_a.get_note(&n_pfoc.id).unwrap().blocks[0].id.clone();
        click_key(&mut rt, &crate::state::block_input_key(&pfoc_id));
        rt.update(|s, tx| {
            let txt = "Eggs\n- [x] Bread";
            let mut ed = TextEdit::new(txt);
            ed.set_caret(txt.len());
            s.block_edits.insert(pfoc_id.clone(), ed);
            s.on_block_changed(&pfoc_id, tx);
        });
        rt.frame(1.6);
        type_str(&mut rt, "!");
        assert_eq!(
            rt.state
                .active_note
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == pfoc_id)
                .unwrap()
                .content,
            "Eggs!",
            "List-mode paste must focus open row when trailing pasted item is completed"
        );

        // 9e. List-mode paste with divider + completed item skips divider and focuses open "Eggs":
        let n_pdiv = dev_a
            .create_note("PasteListDivFocus", "list", Some(vec![mk_todo("")]), false)
            .unwrap();
        rt.update(|s, _| s.select_note(&n_pdiv.id));
        rt.frame(1.65);
        let pdiv_id = dev_a.get_note(&n_pdiv.id).unwrap().blocks[0].id.clone();
        click_key(&mut rt, &crate::state::block_input_key(&pdiv_id));
        rt.update(|s, tx| {
            let txt = "Eggs\n---\n- [x] Bread";
            let mut ed = TextEdit::new(txt);
            ed.set_caret(txt.len());
            s.block_edits.insert(pdiv_id.clone(), ed);
            s.on_block_changed(&pdiv_id, tx);
        });
        rt.frame(1.7);
        type_str(&mut rt, "!");
        assert_eq!(
            rt.state
                .active_note
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == pdiv_id)
                .unwrap()
                .content,
            "Eggs!",
            "List-mode paste must skip non-editable dividers when choosing focus target"
        );

        // 9f. Explicit first-line `- [ ]` checkbox paste is NOT overridden by remote completion:
        let n_pexp = dev_a
            .create_note("PasteExplicitFirst", "list", Some(vec![mk_todo("")]), false)
            .unwrap();
        send(&dev_a, &dev_b);
        rt.update(|s, _| s.select_note(&n_pexp.id));
        rt.frame(1.75);
        let pexp_id = dev_a.get_note(&n_pexp.id).unwrap().blocks[0].id.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        dev_b.toggle_todo(&pexp_id, Some(true)).unwrap();
        send(&dev_b, &dev_a);
        rt.update(|s, tx| {
            let txt = "- [ ] Eggs\n- [ ] Bread";
            let mut ed = TextEdit::new(txt);
            ed.set_caret(txt.len());
            s.block_edits.insert(pexp_id.clone(), ed);
            s.on_block_changed(&pexp_id, tx);
        });
        let after_pexp = dev_a.get_note(&n_pexp.id).unwrap();
        assert!(
            !after_pexp.blocks[0].checked,
            "explicit first-line `- [ ]` paste must not be overridden by remote completion"
        );

        // 9g. Indented bare checkbox shortcuts (`[ ] Eggs\n  [x] Bread\n    [ ] Jam`) preserve [0, 1, 2],
        //     and unmatched trailing opening fence preserves literal text:
        let bare = crate::bridge::parse_markdown_blocks("[ ] Eggs\n  [x] Bread\n    [ ] Jam");
        let bare_indents: Vec<i64> = bare.iter().map(|b| b.indent).collect();
        assert_eq!(bare_indents, vec![0, 1, 2]);
        assert!(bare[1].checked);
        let unfenced = crate::bridge::parse_markdown_blocks("Bread\n```text");
        assert_eq!(unfenced.len(), 2);
        assert_eq!(unfenced[1].content, "```text");

        drop(rt);
        drop(dev_a);
        drop(dev_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_create_note_markdown_shortcut_and_slash_menu() {
        let mut rt = Runtime::new(
            AppState::new_empty_for_test(),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.state.notes.is_empty());

        // Create a new note via the sidebar's new-note icon -> single rich document starts on H1.
        click_key(&mut rt, "btn-new-note");
        assert_eq!(rt.state.notes.len(), 1);
        assert_eq!(rt.state.doc_edit.blocks(), &[rune::Block::Heading(1)]);

        // Type "# Hello Blood" -> stays H1 with clean headline text.
        click_key(&mut rt, "note-doc-input");
        type_str(&mut rt, "# Hello Blood");
        assert_eq!(rt.state.doc_edit.text, "Hello Blood");
        assert_eq!(rt.state.doc_edit.blocks(), &[rune::Block::Heading(1)]);

        // Press Enter -> automatically switches line 2 to Paragraph, then `/` slash menu -> Code.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::NONE,
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.doc_edit.blocks(),
            &[rune::Block::Heading(1), rune::Block::Paragraph]
        );

        type_str(&mut rt, "/code");
        assert!(rt.state.slash_menu.is_some());
        assert!(rt.find("slash-menu").is_some());
        click_key(&mut rt, "slash-opt-code");
        assert!(rt.state.slash_menu.is_none());
        assert_eq!(
            rt.state.doc_edit.blocks(),
            &[rune::Block::Heading(1), rune::Block::Code]
        );
        rt.update(|s, _| s.flush_pending_edits());
        let saved = rt.state.active_note.as_ref().unwrap();
        assert_eq!(saved.blocks[0].block_type, "h1");
        assert_eq!(saved.blocks[0].content, "Hello Blood");
        assert_eq!(saved.blocks[1].block_type, "code");
    }

    #[test]
    fn runtime_shopping_list_toggle_auto_sink_clear_and_uncheck() {
        let mut rt = Runtime::new(
            AppState::new_empty_for_test(),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        // Create a Shopping List.
        click_key(&mut rt, "btn-new-list");
        assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");

        // Quick-add two items.
        click_key(&mut rt, "quick-add-input");
        type_str(&mut rt, "Oat milk");
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::NONE,
        });
        rt.frame(1.0 / 60.0);

        type_str(&mut rt, "Sourdough bread");
        click_key(&mut rt, "btn-quick-add");

        let blocks = &rt.state.active_note.as_ref().unwrap().blocks;
        assert_eq!(blocks.len(), 2);
        let milk_id = blocks[0].id.clone();
        assert!(!blocks[0].checked);

        // Toggle "Oat milk" -> it must auto-sink into the Completed section!
        click_key(&mut rt, &format!("todo-check-{milk_id}"));
        assert!(rt.state.active_note.as_ref().unwrap().blocks[0].checked);
        assert!(rt.find("todo-completed-section").is_some());
        assert!(rt.find(&format!("todo-completed-row-{milk_id}")).is_some());

        // Collapse and re-expand Completed section.
        click_key(&mut rt, "btn-toggle-completed");
        assert!(!rt.state.completed_expanded);
        assert!(rt.find(&format!("todo-completed-row-{milk_id}")).is_none());
        click_key(&mut rt, "btn-toggle-completed");
        assert!(rt.state.completed_expanded);
        assert!(rt.find(&format!("todo-completed-row-{milk_id}")).is_some());

        // Uncheck all restores item to active list.
        click_key(&mut rt, "btn-uncheck-all");
        assert!(rt
            .state
            .active_note
            .as_ref()
            .unwrap()
            .blocks
            .iter()
            .all(|b| !b.checked));

        // Re-check and Clear completed removes it cleanly.
        click_key(&mut rt, &format!("todo-check-{milk_id}"));
        click_key(&mut rt, "btn-clear-completed");
        assert_eq!(rt.state.active_note.as_ref().unwrap().blocks.len(), 1);
    }

    #[test]
    fn runtime_tag_filtering_cmd_k_palette_and_theme_toggle() {
        let mut rt = Runtime::new(
            AppState::new_demo(),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let initial_count = rt.state.notes.len();
        assert!(initial_count >= 4);

        // Pick #coffee in the unified `All Notes ▾` dropdown to filter the list.
        click_key(&mut rt, "btn-view-menu");
        click_key(&mut rt, "tag-pill-coffee");
        assert_eq!(rt.state.selected_tag.as_deref(), Some("coffee"));
        assert_eq!(rt.state.notes.len(), 1);
        assert_eq!(rt.state.notes[0].id, "note-coffee");

        // Pick it again to clear the filter.
        click_key(&mut rt, "btn-view-menu");
        click_key(&mut rt, "tag-pill-coffee");
        assert!(rt.state.selected_tag.is_none());
        assert_eq!(rt.state.notes.len(), initial_count);

        // Toggle Light / Dark theme via footer button.
        assert!(rt.state.dark);
        click_key(&mut rt, "footer-theme-btn");
        assert!(!rt.state.dark);

        // Open Cmd+K command palette via sidebar trigger (and verify Cmd+K shortcut closes/opens it).
        click_key(&mut rt, "sidebar-search-trigger");
        assert!(rt.state.palette_open);
        assert!(rt.find("command-palette-dialog").is_some());

        // Filter palette for "Espresso" and click first row to open it.
        rt.update(|s, _| {
            s.palette_edit = TextEdit::new("Espresso");
            s.on_palette_query_changed();
        });
        rt.frame(1.0 / 60.0);
        click_key(&mut rt, "palette-row-0");
        assert!(!rt.state.palette_open);
        assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-coffee");

        // Re-open via Cmd+K key event when the single-document Note input is focused.
        click_key(&mut rt, "note-doc-input");
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::NONE
            },
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.palette_open);
    }

    #[test]
    fn runtime_mobile_viewport_navigation_and_thumb_targets() {
        let mut rt = Runtime::new(
            AppState::new_demo(),
            view,
            (412.0, 915.0),
            Env::new(true, 3.0),
        );
        rt.set_safe_area([36.0, 0.0, 24.0, 0.0]);
        // Start on List pane to test mobile single-pane List -> Editor -> Back navigation.
        rt.update(|s, _| s.mobile_pane = MobilePane::List);
        rt.frame(0.0);

        assert!(rt.find("sidebar-rail").is_some());
        assert!(rt.find("todo-list-pane").is_none());

        // Tap Shopping List item in list pane -> enters Editor pane.
        click_key(&mut rt, "note-item-list-market");
        assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
        assert!(rt.find("todo-list-pane").is_some());
        // The list is still mounted, to keep its scroll offset, but takes no room.
        let rail = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("sidebar-rail"));
        assert_eq!(rail.map(|e| (e.rect[2], e.rect[3])), Some((0.0, 0.0)));

        // Tap first active checkbox in mobile list.
        let first_unchecked = rt
            .state
            .active_note
            .as_ref()
            .unwrap()
            .blocks
            .iter()
            .find(|b| !b.checked)
            .unwrap()
            .id
            .clone();
        click_key(&mut rt, &format!("todo-check-{first_unchecked}"));
        assert!(
            rt.state
                .active_note
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .find(|b| b.id == first_unchecked)
                .unwrap()
                .checked
        );

        // Tap Back button -> returns to List pane.
        click_key(&mut rt, "mobile-back-btn");
        assert_eq!(rt.state.mobile_pane, MobilePane::List);
        assert!(rt.find("sidebar-rail").is_some());
    }

    #[test]
    fn android_manifest_conforms_to_rune_contract() {
        let manifest = include_str!("../android/AndroidManifest.xml");
        assert!(manifest.contains(r#"android:theme="@android:style/Theme.DeviceDefault.NoActionBar""#));
        assert!(manifest.contains(r#"android:name="dev.rune.RuneActivity""#));
        assert!(manifest.contains(r#"android:hardwareAccelerated="false""#));
        assert!(manifest.contains(r#"android:windowSoftInputMode="adjustNothing""#));
        assert!(manifest.contains(r#"android:value="blood_notes""#));
        assert!(manifest.contains(r#"android.permission.ACCESS_NETWORK_STATE"#));
        assert!(manifest.contains(r#"android:scheme="bloodnotes""#));
    }

    #[test]
    fn blood_ffi_single_doc_sync_wal_ticks_and_concurrent_device_qa() {
        let lib = real_blood_core_so();
        let dir = std::env::temp_dir().join(format!(
            "blood-notes-qa-sync-{}-{}",
            std::process::id(),
            crate::bridge::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let db_a = dir.join("dev_a.db").to_string_lossy().into_owned();
        let db_b = dir.join("dev_b.db").to_string_lossy().into_owned();
        let core_a = Arc::new(BloodFfiCore::open(&lib, &db_a).unwrap());
        let core_b = Arc::new(BloodFfiCore::open(&lib, &db_b).unwrap());
        core_a
            .sync_patch_config(Some("https://sync.test"), Some("tok"), Some("devA1111"), None)
            .unwrap();
        core_b
            .sync_patch_config(Some("https://sync.test"), Some("tok"), Some("devB2222"), None)
            .unwrap();

        let mut seq: i64 = 0;
        let mut sync_pair = |from: &BloodFfiCore, to: &BloodFfiCore| -> (i64, i64) {
            let mut ops = from.sync_prepare_push().unwrap().ops;
            for op in &mut ops {
                seq += 1;
                op.seq = seq;
            }
            let ids: Vec<String> = ops.iter().map(|op| op.op_id.clone()).collect();
            let ack_res = from.sync_apply_pull(seq, &ids, &[]).unwrap();
            let pull_res = to.sync_apply_pull(seq, &[], &ops).unwrap();
            (ack_res.applied, pull_res.applied)
        };

        // Seed Note A and Note B on Device A, then sync to Device B.
        let note_a = core_a
            .create_note(
                "Draft Spec",
                "note",
                Some(vec![
                    NewBlockInput::typed("h1", "Draft Spec"),
                    NewBlockInput::paragraph("First line"),
                ]),
                false,
            )
            .unwrap();
        let note_b = core_a
            .create_note(
                "Other Note",
                "note",
                Some(vec![
                    NewBlockInput::typed("h1", "Other Note"),
                    NewBlockInput::paragraph("Quiet"),
                ]),
                false,
            )
            .unwrap();
        sync_pair(&core_a, &core_b);

        let mut rt = Runtime::new(
            AppState::with_core(core_a.clone(), true),
            view,
            (1200.0, 800.0),
            Env::new(false, 2.0),
        );
        rt.update(|s, _| s.select_note(&note_a.id));
        rt.frame(0.0);

        // Scenario 1 (Patrick's exact macOS bug):
        // Flush batch 1 -> start typing batch 2 (`pending_docs` active) -> SyncWorker ack-only
        // `sync_apply_pull` writes to dev_a.db-wal (changing `external_change_stamp()`) ->
        // 500ms `poll_frame` runs -> draft must NEVER revert or show false conflict!
        click_key(&mut rt, "note-doc-input");
        let end = rt.state.doc_edit.text.len();
        rt.update(|s, _| s.doc_edit.set_caret(end));
        type_str(&mut rt, " part one");
        rt.update(|s, _| s.flush_pending_edits());
        rt.frame(0.016);

        // Start batch 2 without flushing yet.
        type_str(&mut rt, " and part two");
        assert!(rt.state.has_unsaved_edits());

        // Real ack-only sync on Device A mutates dev_a.db-wal while batch 2 is pending!
        let (ack_applied, _) = sync_pair(&core_a, &core_b);
        assert_eq!(ack_applied, 0);

        // Trigger the external-change reload while `pending_docs` is still active.
        rt.update(|s, _| s.reload_active_note_preserve_edits());
        rt.frame(0.016);
        assert_eq!(
            rt.state.doc_edit.text,
            "Draft Spec\nFirst line part one and part two"
        );
        assert!(
            rt.state
                .active_note
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .all(|b| !b.id.starts_with("unsaved-")),
            "real SQLite blocks must never be overwritten by synthetic unsaved-* IDs"
        );

        // Flush batch 2 -> must succeed with ZERO conflict toast and sync cleanly to Device B.
        rt.update(|s, _| s.flush_pending_edits());
        rt.frame(0.016);
        assert!(
            rt.state.toast.is_none(),
            "unexpected conflict toast after ack-only WAL tick: {:?}",
            rt.state.toast
        );
        sync_pair(&core_a, &core_b);
        assert_eq!(
            core_b.get_note(&note_a.id).unwrap().blocks[1].content,
            "First line part one and part two"
        );

        // Scenario 2: Device B edits Note B and syncs to Device A while Device A is editing Note A
        // (post-flush, caret mid-line, undo history populated). Note A must be 100% undisturbed.
        let b_blk = core_b.get_note(&note_b.id).unwrap().blocks[1].clone();
        core_b
            .upsert_block(&crate::bridge::UpsertBlockParams {
                note_id: note_b.id.clone(),
                id: Some(b_blk.id),
                position: Some(b_blk.position),
                block_type: b_blk.block_type,
                content: "Edited on Device B".to_string(),
                checked: Some(false),
                indent: Some(0),
                props_json: None,
            })
            .unwrap();
        let mid_caret = rt.state.doc_edit.text.find("part one").unwrap();
        rt.update(|s, _| s.doc_edit.set_caret(mid_caret));
        let undo_depth = rt.state.doc_edit.history_len().0;
        assert!(undo_depth > 0);

        let (_, applied_a) = sync_pair(&core_b, &core_a);
        assert!(applied_a > 0);
        rt.update(|s, _| s.reload_active_note_preserve_edits());
        rt.frame(0.016);
        assert_eq!(rt.state.doc_edit.range(), (mid_caret, mid_caret));
        assert_eq!(rt.state.doc_edit.history_len().0, undo_depth);
        assert_eq!(
            rt.state.doc_edit.text,
            "Draft Spec\nFirst line part one and part two"
        );

        // Scenario 3: Device B appends a brand-new block to Note A while Device A edits Line 0.
        // Both Device A's Line 0 edit AND Device B's appended block survive and surface in doc_edit.
        core_b
            .upsert_block(&crate::bridge::UpsertBlockParams {
                note_id: note_a.id.clone(),
                id: None,
                position: None,
                block_type: "paragraph".to_string(),
                content: "Remote appended line".to_string(),
                checked: Some(false),
                indent: Some(0),
                props_json: None,
            })
            .unwrap();

        rt.update(|s, _| s.doc_edit.set_caret(10)); // end of "Draft Spec"
        type_str(&mut rt, " v2");
        // Pull Device B's new block into Device A's SQLite before Device A flushes.
        sync_pair(&core_b, &core_a);
        rt.update(|s, _| s.flush_pending_edits());
        rt.frame(0.016);

        let after_append = core_a.get_note(&note_a.id).unwrap();
        assert_eq!(after_append.blocks.len(), 3);
        assert_eq!(after_append.blocks[0].content, "Draft Spec v2");
        assert_eq!(after_append.blocks[2].content, "Remote appended line");
        assert!(
            rt.state.doc_edit.text.contains("Remote appended line"),
            "concurrently appended remote block must surface in doc_edit so next keystroke cannot delete it: {:?}",
            rt.state.doc_edit.text
        );

        // Scenario 4: True conflicting remote edit to the SAME block on Note A rejects stale draft,
        // displays conflict toast, reloads remote winner cleanly, and allows subsequent edits.
        sync_pair(&core_a, &core_b);
        let blk1_b = core_b.get_note(&note_a.id).unwrap().blocks[1].clone();
        core_b
            .upsert_block(&crate::bridge::UpsertBlockParams {
                note_id: note_a.id.clone(),
                id: Some(blk1_b.id),
                position: Some(blk1_b.position),
                block_type: blk1_b.block_type,
                content: "Device B conflict winner".to_string(),
                checked: Some(false),
                indent: Some(0),
                props_json: None,
            })
            .unwrap();

        // Device A edits the same block before pulling Device B's change (2 chars so it stays
        // well inside the 140ms debounce window even in unoptimized debug builds).
        let line1_end = rt.state.doc_edit.line_range(1).end;
        rt.update(|s, _| s.doc_edit.set_caret(line1_end));
        type_str(&mut rt, " !");
        assert!(
            rt.state.has_unsaved_edits(),
            "local draft should still be pending before remote pull lands (doc_focused={}, text={:?}, active_blocks={:?})",
            rt.state.doc_focused,
            rt.state.doc_edit.text,
            rt.state
                .active_note
                .as_ref()
                .map(|n| n.blocks.iter().map(|b| &b.content).collect::<Vec<_>>()),
        );

        // Remote edit lands in Device A's SQLite before Device A flushes.
        let (_, applied_conflict) = sync_pair(&core_b, &core_a);
        assert!(applied_conflict > 0, "Device B edit must apply to Device A SQLite");
        rt.update(|s, _| s.flush_pending_edits());
        rt.frame(0.016);

        assert_eq!(
            rt.state.toast.as_ref().map(|t| t.message.as_str()),
            Some("Changed on another device")
        );
        assert!(!rt.state.has_unsaved_edits());
        assert!(
            rt.state.doc_edit.text.contains("Device B conflict winner"),
            "doc_edit must cleanly reload remote winner on true conflict: {:?}",
            rt.state.doc_edit.text
        );
        assert_eq!(
            core_a.get_note(&note_a.id).unwrap().blocks[1].content,
            "Device B conflict winner"
        );

        // Subsequent edit on Device A after conflict resolution saves cleanly!
        let end_after = rt.state.doc_edit.text.len();
        rt.update(|s, _| s.doc_edit.set_caret(end_after));
        type_str(&mut rt, " - followed up");
        rt.update(|s, _| s.flush_pending_edits());
        rt.frame(0.016);
        assert!(
            core_a.get_note(&note_a.id).unwrap().blocks[2]
                .content
                .ends_with(" - followed up")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn font_smoothing_uses_antialiased_on_macos_and_windfoil_chromium_elsewhere() {
        assert_eq!(app_font_smoothing_for(true), FontSmoothing::Off);
        assert_eq!(app_font_smoothing_for(false), FontSmoothing::WindfoilChromium);

        let spec = AppSpec {
            setup: None,
            poll: None,
            ..AppSpec::new("Blood Notes", (1280.0, 800.0), AppState::new_demo, view)
        };
        let rt = build_app(spec).headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
        assert_eq!(rt.font_smoothing(), app_font_smoothing());
    }
}
