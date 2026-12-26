//! Left rail (desktop 276px) & full-screen note list (mobile < 720px).
//!
//! Two quiet rows of chrome, then notes. Text starts on one gutter and icon glyphs, timestamps
//! and counts end on another, so the rail holds together without boxes.

use crate::bridge::{NoteSummary, SearchHit, format_relative_time};
use crate::icons;
use crate::state::{AppState, FilterMode, resting_text_len};
use crate::sync_worker::SyncStatus;
use crate::updater::UpdateStatus;
use crate::theme::{
    FRAME_INSET, HEADER_HEIGHT, HEADER_HEIGHT_MOBILE, MOBILE_GUTTER, Palette, TOUCH_TARGET,
    radius, space, ty,
};
use crate::ui::{
    brand_mark, chrome_button, danger_button, ghost_button, list_progress, popover_surface,
    press_down, press_up, selection_tick, sync_dot,
};
use rune::{
    Align, Color, Current, Cursor, El, InputMode, ScrollSpec, Side, col, el, icon, row, text,
    text_input,
};

/// Left and right edge of anything with a fill: rows, chips, the search field.
fn gutter(mobile: bool) -> f32 {
    if mobile { MOBILE_GUTTER } else { 12.0 }
}

/// Space between a fill's edge and its text. Mobile rows are flat, so text sits on the gutter.
fn inset(mobile: bool) -> f32 {
    if mobile { 0.0 } else { 10.0 }
}

/// Right padding that ends an icon button's glyph, not its target, on the text's right edge.
fn icon_gutter(mobile: bool) -> f32 {
    if mobile { 4.0 } else { 16.0 }
}

pub fn sidebar_view(s: &AppState, t: Palette, mobile: bool, titlebar_inset: f32) -> El {
    let mut rail = col().h_full().min_h(0.0);

    if mobile {
        rail = rail
            .key("sidebar-rail")
            .w_full()
            .fill(t.canvas)
            .child(header_row(s, t, true, titlebar_inset));
        if s.mobile_search_visible() {
            rail = rail.child(mobile_search_bar(s, t));
        }
    } else {
        // Desktop inner sidebar content keeps its settled width so rows never re-wrap while
        // the outer `sidebar-rail` container animates width over 160ms `--geist-ease-out`.
        rail = rail
            .w(s.sidebar_width)
            .shrink_by(0.0)
            .fill(t.sidebar)
            .child(header_row(s, t, false, titlebar_inset))
            .child(desktop_view_row(s, t));
    }
    rail.children(active_filters(s, t, mobile))
        .child(note_list_scroll(s, t, mobile))
        .children(update_banner(s, t, mobile))
        .child(if mobile {
            mobile_bottom_bar(s, t)
        } else {
            desktop_footer(s, t)
        })
}

/// Active view label for the UpNote-style dropdown trigger (`All Notes ▾`, `Lists ▾`, `Trash ▾`,
/// or `#tag ▾`).
fn view_menu_label(s: &AppState) -> String {
    if let Some(tag) = &s.selected_tag {
        if s.filter_mode == FilterMode::Lists {
            return format!("Lists · #{tag}");
        }
        return format!("#{tag}");
    }
    match s.filter_mode {
        FilterMode::All => "All Notes".to_string(),
        FilterMode::Lists => "Lists".to_string(),
        FilterMode::Trash => "Trash".to_string(),
    }
}

/// UpNote-style dropdown trigger (`All Notes ▾`) plus an optional one-tap `×` clear button when
/// filtering by a `#tag`.
fn view_menu_trigger(s: &AppState, t: Palette, mobile: bool) -> El {
    let label = view_menu_label(s);
    let has_tag = s.selected_tag.is_some();
    let trigger_h = if mobile { TOUCH_TARGET } else { 30.0 };
    let mut btn = row()
        .key("btn-view-menu")
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .min_w(0.0)
        .label(format!("Switch view ({label})"))
        .h(trigger_h)
        .px(if mobile { 6.0 } else { 8.0 })
        .ml(if mobile { -6.0 } else { -8.0 })
        .gap(6.0)
        .center_y()
        .radius(radius::MD)
        .continuous_corners()
        .hover_group()
        .press_scale(0.98)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .expanded(s.tag_popover_open)
        .on_press(|s: &mut AppState| s.toggle_tag_popover());

    if mobile {
        btn = btn.child(brand_mark(12.0, t));
    } else {
        btn = btn.hover_fill(t.surface_hover).help("Switch view or tag");
        if s.tag_popover_open {
            btn = btn.fill(t.surface_hover);
        }
    }
    if has_tag {
        btn = btn.child(
            el().size(5.0, 5.0)
                .shrink_by(0.0)
                .radius(radius::PILL)
                .fill(t.accent_red),
        );
    }
    btn = btn
        .child(
            text(label)
                .font(if mobile {
                    ty::brand(true)
                } else {
                    ty::filter(false)
                })
                .color(t.ink)
                .truncate()
                .min_w(0.0),
        )
        .child(
            icon(&icons::CHEVRON_DOWN, if mobile { 15.0 } else { 14.0 })
                .color(t.ink_muted)
                .group_color(t.ink)
                .shrink_by(0.0),
        );

    let mut group = row().gap(2.0).center_y().min_w(0.0).child(btn.shrink());
    if has_tag {
        let clear_size = if mobile { TOUCH_TARGET } else { 24.0 };
        let mut clear = el()
            .key("active-tag-chip")
            .label("Clear tag filter")
            .size(clear_size, clear_size)
            .center()
            .shrink_by(0.0)
            .radius(radius::MD)
            .continuous_corners()
            .hover_group()
            .press_scale(0.94)
            .press_motion(press_down(), press_up())
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut AppState| s.clear_tag_filter())
            .child(
                icon(&icons::CLOSE, if mobile { 14.0 } else { 11.0 })
                    .color(t.ink_muted)
                    .group_color(t.ink),
            );
        if !mobile {
            clear = clear.hover_fill(t.surface_hover).help("Clear tag filter");
        }
        group = group.child(clear);
    }
    group
}

fn header_row(s: &AppState, t: Palette, mobile: bool, titlebar_inset: f32) -> El {
    if mobile {
        let on_macos_window = titlebar_inset > 0.0;
        let mut header = row()
            .key("sidebar-header")
            .w_full()
            .h(if on_macos_window {
                TOUCH_TARGET + FRAME_INSET
            } else {
                HEADER_HEIGHT_MOBILE
            })
            .shrink_by(0.0)
            .pl(if on_macos_window {
                titlebar_inset + 14.0
            } else {
                gutter(true)
            })
            .pr(icon_gutter(true))
            .justify_between()
            .center_y()
            .window_drag();
        if on_macos_window {
            header = header.pt(FRAME_INSET);
        }
        return header
            .gap(4.0)
            .child(view_menu_trigger(s, t, true).shrink().min_w(0.0))
            .child(chrome_button(
                "btn-mobile-search-toggle",
                &icons::SEARCH,
                "Search notes",
                true,
                t,
                |s: &mut AppState, tx: &mut rune::Tx| s.toggle_mobile_search(tx),
            ));
    }

    // Desktop sidebar header (`mt: 9pt`, `h: 32pt`, center `y = 25pt`): `sidebar-toggle` is
    // permanently pinned beside the traffic lights at the shell root; right-aligned icons sit
    // on a crisp 30pt center-to-center pitch with `+` (New Note) on the far right.
    row()
        .key("sidebar-header")
        .w_full()
        .h(HEADER_HEIGHT)
        .mt(FRAME_INSET + 1.0)
        .shrink_by(0.0)
        .pl(if titlebar_inset > 0.0 {
            titlebar_inset + 48.0
        } else {
            46.0
        })
        .pr(9.0)
        .gap(0.0)
        .justify_end()
        .center_y()
        .window_drag()
        .child(chrome_button(
            "sidebar-search-trigger",
            &icons::SEARCH,
            "Search notes (⌘K)",
            false,
            t,
            |s: &mut AppState, tx: &mut rune::Tx| s.open_palette(Some(tx)),
        ))
        .child(chrome_button(
            "btn-new-list",
            &icons::LIST_PLUS,
            "New list (⌘⇧L)",
            false,
            t,
            |s: &mut AppState, tx: &mut rune::Tx| s.create_new_note("list", Some(tx)),
        ))
        .child(chrome_button(
            "btn-new-note",
            &icons::PLUS,
            "New note (⌘N)",
            false,
            t,
            |s: &mut AppState, tx: &mut rune::Tx| s.create_new_note("note", Some(tx)),
        ))
}

/// Quiet, borderless desktop view switcher (`All Notes ▾`) positioned cleanly below the top icons
/// (matching the 24pt glyph-to-label rhythm) and aligned on the rail's 22pt text gutter.
fn desktop_view_row(s: &AppState, t: Palette) -> El {
    row()
        .key("desktop-view-row")
        .w_full()
        .h(28.0)
        .mt(6.0)
        .shrink_by(0.0)
        .pl(gutter(false) + inset(false))
        .pr(10.0)
        .center_y()
        .child(view_menu_trigger(s, t, false).shrink().min_w(0.0))
}

/// The inline search field, up while it is in use. Desktop searches in the `⌘K` palette.
fn mobile_search_bar(s: &AppState, t: Palette) -> El {
    el().w_full().px(gutter(true)).shrink_by(0.0).child(
        row()
            .key("mobile-search-bar")
            .w_full()
            .h(TOUCH_TARGET)
            .center_y()
            .radius(radius::LG)
            .continuous_corners()
            .fill(t.surface)
            .focus_within_ring(1.0, -1.0, t.ink_subtle)
            .child(
                text_input(&s.mobile_search_edit, ty::body(true))
                    .key("mobile-search-input")
                    .single_line()
                    .input_mode(InputMode::Search)
                    .label("Search notes and tags")
                    .align_y(Align::Center)
                    .placeholder("Search notes & #tags...", t.ink_subtle)
                    .color(t.ink)
                    .caret(t.accent_red, t.selection_bg)
                    .grow(1.0)
                    .min_w(0.0)
                    .h(TOUCH_TARGET)
                    .pl(12.0)
                    .on_edit(|s: &mut AppState| &mut s.mobile_search_edit)
                    .on_input_change(|s: &mut AppState, tx| {
                        s.refresh_search_results();
                        tx.scroll_to_y("note-list-scroll", 0.0);
                    })
                    .on_input_key(|s: &mut AppState, ev: &rune::KeyEvent, tx| {
                        let create = ev.key == rune::Key::Enter
                            && ev.mods.cmd
                            && !ev.mods.alt
                            && !ev.mods.shift;
                        if create && !tx.key_repeat() && s.mobile_search_edit.preedit().is_none() {
                            s.act_on_empty_search(tx);
                        }
                        create
                    })
                    .on_submit(|s: &mut AppState, tx| s.open_top_match(tx)),
            )
            .child(
                el().key("mobile-search-clear")
                    .label("Close search")
                    .size(TOUCH_TARGET, TOUCH_TARGET)
                    .shrink_by(0.0)
                    .center()
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut AppState| s.clear_search())
                    .child(icon(&icons::CLOSE, 16.0).color(t.ink_muted)),
            ),
    )
}

/// Cross-breakpoint search chip (only visible on desktop when a mobile search query is active).
fn active_filters(s: &AppState, t: Palette, mobile: bool) -> Option<El> {
    let query = s.search_query();
    if mobile || query.is_empty() {
        return None;
    }
    Some(
        row()
            .key("active-filters")
            .w_full()
            .px(gutter(false))
            .pt(4.0)
            .gap(6.0)
            .shrink_by(0.0)
            .child(filter_chip(
                "sidebar-search-pill",
                "Clear search".to_string(),
                format!("\"{query}\""),
                false,
                t,
                false,
                |s: &mut AppState| s.clear_search(),
            )),
    )
}

fn filter_chip(
    key: &'static str,
    label: String,
    name: String,
    tag: bool,
    t: Palette,
    mobile: bool,
    clear: fn(&mut AppState),
) -> El {
    let chip = row()
        .h(if mobile { 30.0 } else { 24.0 })
        .max_w_full()
        .min_w(0.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(radius::PILL)
        .fill(t.surface)
        .group_fill(t.surface_hover);
    // The target is a full 44pt on mobile; the chip drawn in it stays small.
    row()
        .key(key)
        .label(label)
        .h(if mobile { TOUCH_TARGET } else { 24.0 })
        .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
        .center_y()
        .hover_group()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppState| clear(s))
        .child(
            chip.child(
                text(name)
                    .font(if tag { ty::meta(mobile) } else { ty::SMALL })
                    .color(if tag { t.accent_warm_ink } else { t.ink })
                    .truncate()
                    .min_w(0.0),
            )
            .child(
                icon(&icons::CLOSE, if mobile { 12.0 } else { 10.0 })
                    .color(t.ink_muted)
                    .group_color(t.ink)
                    .shrink_by(0.0),
            ),
        )
}

/// Unified UpNote-style dropdown menu for Views (`All Notes`, `Lists`, `Trash`) and `#tags`.
/// Mounted at the root and anchored cleanly under `btn-view-menu`.
pub fn tag_popover(s: &AppState, t: Palette, mobile: bool) -> El {
    let row_h = if mobile { TOUCH_TARGET } else { 34.0 };

    let mut list = col().w_full();
    let views = [
        ("filter-all", "All Notes", FilterMode::All, s.all_count),
        ("filter-lists", "Lists", FilterMode::Lists, s.lists_count),
        ("filter-trash", "Trash", FilterMode::Trash, s.trash_count),
    ];
    for (idx, (key, label, mode, count)) in views.into_iter().enumerate() {
        let active = s.filter_mode == mode && s.selected_tag.is_none();
        let kb_selected = !mobile && idx == s.tag_popover_selected;
        let mut right = row().gap(6.0).center_y().shrink_by(0.0);
        if active {
            right = right.child(
                el().size(5.0, 5.0)
                    .shrink_by(0.0)
                    .radius(radius::PILL)
                    .fill(t.accent_red),
            );
        }
        right = right.child(
            text(count.to_string())
                .font(ty::meta(mobile))
                .font_features([(*b"tnum", 1)])
                .color(if kb_selected { t.ink_muted } else { t.ink_subtle })
                .group_color(t.ink_muted)
                .shrink_by(0.0),
        );
        let mut item = row()
            .key(key)
            .label(label)
            .w_full()
            .h(row_h)
            .shrink_by(0.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(radius::MD)
            .continuous_corners()
            .fill(if kb_selected {
                t.surface_hover
            } else {
                Color::TRANSPARENT
            })
            .hover_group()
            .hover_fill(t.surface_hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut AppState| s.select_view_mode(mode))
            .children(kb_selected.then(|| selection_tick("tag-active-tick", 12.0, t)))
            .child(
                text(label)
                    .font(if active { ty::UI_MEDIUM } else { ty::UI })
                    .color(if active { t.ink } else { t.ink_muted })
                    .group_color(t.ink)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(right);
        if active {
            item = item.current(Current::True);
        }
        list = list.child(item);
    }

    if !s.filter_tags.is_empty() {
        let mut tags_hdr = row()
            .w_full()
            .h(if mobile { 36.0 } else { 28.0 })
            .shrink_by(0.0)
            .mt(4.0)
            .pt(4.0)
            .pl(10.0)
            .justify_between()
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
            .child(text("Tags").font(ty::group(mobile)).color(t.ink_subtle));
        if s.selected_tag.is_some() {
            tags_hdr = tags_hdr.child(ghost_button(
                "tag-popover-clear",
                "Clear",
                false,
                t,
                mobile,
                |s: &mut AppState| s.clear_tag_filter(),
            ));
        }
        list = list.child(tags_hdr);

        for (i, tc) in s.filter_tags.iter().enumerate() {
            let idx = 3 + i;
            let tag = tc.tag.clone();
            let active = s.selected_tag.as_deref() == Some(tag.as_str());
            let name = text(format!("#{tag}"))
                .font(ty::mono_field(mobile))
                .color(if active { t.accent_warm_ink } else { t.ink_muted })
                .group_color(if active { t.accent_warm_ink } else { t.ink })
                .truncate()
                .grow(1.0)
                .min_w(0.0);
            let kb_selected = !mobile && idx == s.tag_popover_selected;
            let mut right = row().gap(6.0).center_y().shrink_by(0.0);
            if active {
                right = right.child(
                    el().size(5.0, 5.0)
                        .shrink_by(0.0)
                        .radius(radius::PILL)
                        .fill(t.accent_red),
                );
            }
            right = right.child(
                text(tc.count.to_string())
                    .font(ty::meta(mobile))
                    .font_features([(*b"tnum", 1)])
                    .color(if kb_selected { t.ink_muted } else { t.ink_subtle })
                    .group_color(t.ink_muted)
                    .shrink_by(0.0),
            );
            let mut item = row()
                .key(format!("tag-pill-{tag}"))
                .label(if active {
                    format!("Clear #{tag} filter")
                } else {
                    format!("Filter by #{tag}")
                })
                .w_full()
                .h(row_h)
                .shrink_by(0.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .radius(radius::MD)
                .continuous_corners()
                .fill(if kb_selected {
                    t.surface_hover
                } else {
                    Color::TRANSPARENT
                })
                .hover_group()
                .hover_fill(t.surface_hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppState| s.toggle_tag_filter(&tag))
                .children(kb_selected.then(|| selection_tick("tag-active-tick", 12.0, t)))
                .child(name)
                .child(right);
            if active {
                item = item.current(Current::True);
            }
            list = list.child(item);
        }
    }

    // Anchored under `btn-view-menu` at Align::Start so on desktop it covers the note rows'
    // exact column (`sidebar_width - 24pt`) with zero exposed sliver at any resize width.
    let to_rows = if mobile { 0.0 } else { -(inset(false) - 8.0) };
    popover_surface(t)
        .key("tag-popover")
        .role("menu")
        .w(if mobile {
            264.0
        } else {
            (s.sidebar_width - 2.0 * gutter(false)).max(176.0)
        })
        .offset(to_rows, 0.0)
        .max_h(if mobile { 380.0 } else { 360.0 })
        .modal(true, |s: &mut AppState| s.tag_popover_open = false)
        .anchored_fit("btn-view-menu", Side::Bottom, Align::Start, space::S1)
        .child(
            list.scroll(ScrollSpec {
                stick_bottom: false,
            })
            .key("tag-popover-scroll")
            .scroll_margin(4.0)
            .scroll_edge_fade(20.0)
            .shrink()
            .min_h(0.0),
        )
}

fn note_list_scroll(s: &AppState, t: Palette, mobile: bool) -> El {
    let active_id = s.active_note.as_ref().map(|n| n.id.as_str());
    let in_trash = s.filter_mode == FilterMode::Trash;
    let searching = !s.search_query().is_empty();
    // Keep search results in relevance order, including pinned notes.
    let (pinned, regular): (Vec<&NoteSummary>, Vec<&NoteSummary>) =
        s.notes.iter().partition(|n| n.pinned && !in_trash && !searching);

    let mut list = col()
        .key("note-list-scroll")
        .role("list")
        .label("Notes")
        .focus_group()
        .no_focus_follows()
        .w_full()
        .px(if mobile { 0.0 } else { gutter(false) })
        .pt(if mobile { 4.0 } else { 6.0 })
        .pb(20.0)
        .gap(if mobile { 0.0 } else { 2.0 });

    if in_trash && s.trash_count > 0 {
        list = list.child(trash_header(s, t, mobile));
    }
    if s.notes.is_empty() {
        list = list.child(empty_state(s, t, mobile));
    }

    let now = s.clock_ms();
    let rows = |mut list: El, notes: &[&NoteSummary]| {
        for (i, note) in notes.iter().enumerate() {
            let selected = active_id == Some(note.id.as_str());
            let last = i + 1 == notes.len();
            list = list.child(note_row(note, s.search_hits.get(&note.id), selected, last, now, t, mobile));
        }
        list
    };
    if !pinned.is_empty() {
        list = rows(list.child(section_label("Pinned", t, mobile)), &pinned);
    }
    if !regular.is_empty() {
        if searching {
            let count = regular.len();
            let label = if count == 1 { "1 result".into() } else { format!("{count} results") };
            list = list.child(section_label(&label, t, mobile));
        } else if !pinned.is_empty() {
            // The second label marks the end of the pinned group. A lone section needs none.
            list = list.child(section_label("Recent", t, mobile).pt(16.0));
        }
        list = rows(list, &regular);
    }

    list.scroll(ScrollSpec {
        stick_bottom: false,
    })
    // Rows dissolve into the chrome above and below, where no line divides them.
    .scroll_edge_fade(20.0)
    .grow(1.0)
    .min_h(0.0)
}

/// Contextual copy for an empty list: what is missing, and where such notes come from.
fn empty_state(s: &AppState, t: Palette, mobile: bool) -> El {
    let query = s.search_query();
    let (title, hint) = if !query.is_empty() {
        (format!("No matches for '{query}'"), "Try another word or #tag")
    } else if let Some(tag) = &s.selected_tag {
        (
            format!("No {} tagged #{tag}", match s.filter_mode {
                FilterMode::Lists => "lists",
                _ => "notes",
            }),
            "Type #tag anywhere in a note to tag it",
        )
    } else {
        match s.filter_mode {
            FilterMode::Trash => ("Trash is empty".to_string(), "Deleted notes land here first"),
            FilterMode::Lists if mobile => ("No lists yet".to_string(), "Tap the checklist below to start one"),
            FilterMode::Lists => ("No lists yet".to_string(), "Press ⌘⇧L to start one"),
            FilterMode::All if mobile => ("No notes yet".to_string(), "Tap + to write a note"),
            FilterMode::All => ("No notes yet".to_string(), ""),
        }
    };
    // The palette draws its own copy of the action over this list.
    let action = if s.palette_open {
        None
    } else {
        crate::ui::empty_search_button(s, t, mobile)
    };
    col()
        .key("empty-state")
        .w_full()
        .px(gutter(mobile))
        .py(36.0)
        .items_center()
        .gap(4.0)
        .child(text(title).font(ty::SMALL_MEDIUM).color(t.ink_muted).max_w_full().truncate())
        .children((!hint.is_empty() && action.is_none()).then(|| text(hint).font(ty::SMALL).color(t.ink_subtle).max_w_full().wrap()))
        .children(action.map(|a| a.mt(8.0)))
}

/// How much is in Trash, with `Empty Trash`, which turns into an inline confirmation in place.
fn trash_header(s: &AppState, t: Palette, mobile: bool) -> El {
    let count = s.trash_count;
    let items = format!("{count} {}", if count == 1 { "item" } else { "items" });
    let mut header = row()
        .key("trash-header")
        .w_full()
        .h(if mobile { TOUCH_TARGET } else { 32.0 })
        .pl(if mobile { gutter(true) } else { inset(false) })
        .pr(if mobile { gutter(true) - 8.0 } else { 0.0 })
        .justify_between()
        .center_y();
    if s.confirm_empty_trash {
        header = header
            .child(
                text(format!("Empty {items}?"))
                    .font(ty::SMALL_MEDIUM)
                    .color(t.ink),
            )
            .child(
                row()
                    .gap(if mobile { 12.0 } else { 4.0 })
                    .center_y()
                    .child(danger_button(
                        "btn-purge-confirm",
                        "Confirm",
                        t,
                        mobile,
                        |s: &mut AppState| s.confirm_purge_all_trash(),
                    ).focus_group_item(false))
                    .child(ghost_button(
                        "btn-purge-cancel",
                        "Cancel",
                        false,
                        t,
                        mobile,
                        |s: &mut AppState| s.confirm_empty_trash = false,
                    ).focus_group_item(false)),
            );
    } else {
        header = header
            .child(
                text(items)
                    .font(ty::group(mobile))
                    .font_features([(*b"tnum", 1)])
                    .color(t.ink_subtle),
            )
            .child(ghost_button(
                "btn-purge-trash",
                "Empty Trash",
                true,
                t,
                mobile,
                |s: &mut AppState, tx: &mut rune::Tx| {
                    s.request_empty_trash();
                    tx.focus_when_shown("btn-purge-cancel", true);
                },
            ).focus_group_item(false));
    }
    header
}

fn section_label(label: &str, t: Palette, mobile: bool) -> El {
    el().px(if mobile { gutter(true) } else { inset(false) })
        .pt(8.0)
        .pb(if mobile { 2.0 } else { 4.0 })
        .child(text(label).font(ty::group(mobile)).color(t.ink_subtle))
}

/// A note's title for a row: without the trailing `#tags` its pills show.
pub fn resting_title(note: &NoteSummary) -> String {
    match note.title[..resting_text_len(&note.title, &note.tags)].trim() {
        "" => "Untitled".to_string(),
        title => title.to_string(),
    }
}

/// Two lines: title and age, then a preview, a list's progress, or the text a search matched.
/// The full second line stays available for distinguishing notes with similar names.
fn note_row(
    note: &NoteSummary,
    hit: Option<&SearchHit>,
    selected: bool,
    last: bool,
    now_ms: i64,
    t: Palette,
    mobile: bool,
) -> El {
    let id = note.id.clone();
    let title = resting_title(note);
    let age = format_relative_time(note.updated_at, now_ms);

    // Both the core and the editor omit the heading from the preview. Only a
    // search snippet can repeat it. Keep body words that start with the title.
    let snippet = hit
        .map(|h| h.snippet.trim())
        .filter(|s| !s.is_empty() && *s != title && *s != note.title.trim());
    let show_list_progress = snippet.is_none() && note.kind == "list" && note.todo_total > 0;
    let preview_text = if let Some(snippet) = snippet {
        snippet.to_string()
    } else if show_list_progress {
        format!("{} of {} done", note.todo_done, note.todo_total)
    } else {
        let preview = &note.preview[..resting_text_len(&note.preview, &note.tags)];
        match (preview.is_empty(), note.kind == "list") {
            (false, _) => preview.to_string(),
            (true, true) => "Empty list".to_string(),
            (true, false) => "Empty note".to_string(),
        }
    };
    let second = if show_list_progress {
        row()
            .w_full()
            .min_h(if mobile { 22.0 } else { 18.0 })
            .gap(8.0)
            .center_y()
            .child(
                text(preview_text)
                    .font(ty::preview(mobile))
                    .font_features([(*b"tnum", 1)])
                    .color(t.ink_muted)
                    .shrink_by(0.0),
            )
            .child(list_progress(note.todo_done, note.todo_total, t))
    } else {
        row()
            .w_full()
            .min_h(if mobile { 22.0 } else { 18.0 })
            .center_y()
            .child(
                text(preview_text)
                    .font(ty::preview(mobile))
                    .color(t.ink_muted)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
    };

    let card = el()
        .key(format!("note-item-{}", note.id))
        // After autosave a row can jump from the bottom to the top. Moving
        // overlapping hit targets can open the wrong note on a quick second tap.
        .frame_motion(rune::Anim::INSTANT)
        .label(format!("{title}, {age}"))
        .focusable(true)
        .focus_selected(selected)
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .press_on_return()
        .w_full()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| s.open_listed_note(&id, tx));
    let card = if selected { card.current(Current::True) } else { card };
    let top = row()
        .w_full()
        .gap(if mobile { 12.0 } else { 8.0 })
        .center_y()
        .child(
            text(title)
                .font(ty::row_title(mobile))
                .color(t.ink)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(age)
                .font(ty::meta(mobile))
                .font_features([(*b"tnum", 1)])
                .color(if selected && !mobile { t.ink_muted } else { t.ink_subtle })
                .shrink_by(0.0),
        );

    let mut lines = col()
        .w_full()
        .py(if mobile { 12.0 } else { 10.0 })
        .gap(if mobile { 4.0 } else { 3.0 })
        .child(top)
        .child(second);
    if mobile {
        if !last {
            lines = lines.border_sides([0.0, 0.0, 1.0, 0.0], t.border);
        }
        return card.px(gutter(true)).press_fill(t.surface).child(lines);
    }
    card.px(inset(false))
        .radius(radius::MD)
        .continuous_corners()
        .fill(if selected {
            t.surface_hover
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if selected { t.surface_hover } else { t.surface })
        .press_fill(t.surface_hover)
        .child(lines)
}

/// Where sync stands; opens its settings.
fn sync_button(s: &AppState, t: Palette, mobile: bool) -> El {
    let mut set_up = false;
    let label = match &s.sync_status {
        _ if s.is_temporary_session || s.save_error.is_some() => "Not saved",
        SyncStatus::Unconfigured => {
            set_up = true;
            "Set up sync"
        }
        SyncStatus::Syncing => "Syncing...",
        SyncStatus::Synced { last_sync_ms: 0, .. } => "Sync configured",
        SyncStatus::Synced { .. } => "Synced",
        SyncStatus::Offline { .. } => "Offline",
        // Unlike being offline, this won't pass by itself.
        SyncStatus::AuthError => "Sync error",
    };
    let h = if mobile { TOUCH_TARGET } else { 28.0 };
    let button = row()
        .key("footer-sync-btn")
        .label(format!("{label}. Sync settings"))
        .focusable(true)
        .press_on_return()
        .h(h)
        .min_w(h)
        .px(inset(mobile))
        .gap(space::S2)
        .center_y()
        .radius(radius::MD)
        .continuous_corners()
        .hover_group()
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState| s.open_sync_modal())
        .child(sync_dot(s, t))
        .child(
            text(label)
                .font(if mobile { ty::preview(true) } else { ty::SMALL })
                .color(t.ink_subtle)
                .group_color(t.ink),
        )
        .children(set_up.then(|| {
            icon(&icons::CHEVRON_RIGHT, 10.0)
                .color(t.ink_subtle)
                .group_color(t.ink)
                .shrink_by(0.0)
        }));
    if mobile {
        button
    } else {
        button.hover_fill(t.surface_hover)
    }
}

/// Shows the theme it switches to.
fn theme_button(t: Palette, mobile: bool) -> El {
    let (glyph, label) = if t.dark {
        (&icons::SUN, "Switch to light theme")
    } else {
        (&icons::MOON, "Switch to dark theme")
    };
    chrome_button(
        "footer-theme-btn",
        glyph,
        label,
        mobile,
        t,
        |s: &mut AppState| s.toggle_theme(),
    )
}

/// Quiet Geist update pill shown only when a verified update is ready to apply (macOS) or
/// available for 1-tap download (Android / non-bundle macOS). Hidden while idle.
fn update_banner(s: &AppState, t: Palette, mobile: bool) -> Option<El> {
    let (version, action_label) = match &s.update_status {
        UpdateStatus::ReadyToInstall { version, .. } => (version.as_str(), "Restart"),
        UpdateStatus::Available { version, .. } => (version.as_str(), "Download"),
        _ => return None,
    };
    let h = if mobile { TOUCH_TARGET } else { 30.0 };
    let banner = row()
        .key("sidebar-update-btn")
        .label(format!("{action_label} Blood Notes v{version}"))
        .w_full()
        .h(h)
        .px(if mobile { 14.0 } else { 10.0 })
        .shrink_by(0.0)
        .justify_between()
        .center_y()
        .radius(radius::MD)
        .continuous_corners()
        .fill(t.surface)
        .border(1.0, t.border)
        .hover_group()
        .hover_fill(t.surface_hover)
        .press_scale(0.98)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.apply_or_open_update(tx))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .min_w(0.0)
                .child(
                    el().size(5.0, 5.0)
                        .shrink_by(0.0)
                        .radius(radius::PILL)
                        .fill(t.accent_red),
                )
                .child(
                    text(format!("Update v{version}"))
                        .font(ty::SMALL_MEDIUM)
                        .color(t.ink)
                        .truncate(),
                ),
        )
        .child(
            text(action_label)
                .font(ty::SMALL)
                .color(t.ink_muted)
                .group_color(t.ink)
                .shrink_by(0.0),
        );
    Some(
        el().w_full()
            .px(gutter(mobile))
            .pb(if mobile { 8.0 } else { 4.0 })
            .shrink_by(0.0)
            .child(banner),
    )
}

fn desktop_footer(s: &AppState, t: Palette) -> El {
    row()
        .key("sidebar-footer")
        .w_full()
        .pl(gutter(false))
        .pr(10.0)
        .py(8.0)
        .shrink_by(0.0)
        .justify_between()
        .center_y()
        .child(sync_button(s, t, false))
        .child(theme_button(t, false))
}

/// Status on the left, and both ways to start something under the right thumb.
fn mobile_bottom_bar(s: &AppState, t: Palette) -> El {
    row()
        .key("mobile-bottom-bar")
        .w_full()
        .px(gutter(true))
        .py(10.0)
        .shrink_by(0.0)
        .justify_between()
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(sync_button(s, t, true))
                .child(theme_button(t, true)),
        )
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(chrome_button(
                    "btn-new-list",
                    &icons::LIST_PLUS,
                    "New list",
                    true,
                    t,
                    |s: &mut AppState, tx: &mut rune::Tx| s.create_new_note("list", Some(tx)),
                ))
                .child(
                    el().key("btn-new-note")
                        .label("New note")
                        .focusable(true)
                        .press_on_return()
                        .focus_ring(2.0, 2.0, t.accent_warm_ink)
                        .size(54.0, 54.0)
                        .center()
                        .radius(radius::PILL)
                        .fill(t.primary_bg)
                        .box_shadow(t.fab_contact_shadow())
                        .box_shadow(t.fab_shadow())
                        .press_scale(0.97)
                        .press_motion(press_down(), press_up())
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                            s.create_new_note("note", Some(tx))
                        })
                        .child(icon(&icons::PLUS, 22.0).color(t.primary_fg)),
                ),
        )
}
