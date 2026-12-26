//! Found by release QA for v0.1.15: where focus lands after list actions, and narrow headers.
use super::*;
use rune::TouchPhase;

const PHONE: (f32, f32) = (390.0, 844.0);
const LONG: &str = "Supercalifragilisticexpialidocious_https://example.com/a/very/long/unbroken/path/that/never/ends/and/keeps/going";

fn tap(rt: &mut Rt, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("'{key}' is not on screen"));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.05);
    settle(rt);
}

fn phone_list() -> (Rt, Vec<String>) {
    let state = state_with(&[("todo", "Oats", 0), ("todo", "Rice", 0), ("todo", "Tea", 0)], "list");
    let mut rt = real_app_with(state, PHONE);
    rt.update(|s, _| s.mobile_pane = MobilePane::Editor);
    settle(&mut rt);
    let ids = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    (rt, ids)
}

fn in_text_field(rt: &Rt) -> bool {
    let f = focused(rt);
    f.contains("input")
        || rt.state.focused_block_id.is_some()
        || rt.state.title_focused
        || rt.state.doc_focused
}

/// A tap on a list action must not leave the caret in a text field: on a phone that
/// raises the keyboard and swaps the dock to the item-editing controls.
#[test]
fn phone_taps_on_list_actions_do_not_focus_a_text_field() {
    let mut failures = Vec::new();

    let (mut rt, ids) = phone_list();
    tap(&mut rt, &format!("todo-check-{}", ids[0]));
    finish_animations(&mut rt);
    tap(&mut rt, "btn-uncheck-all");
    finish_animations(&mut rt);
    if in_text_field(&rt) {
        failures.push(format!(
            "Uncheck all -> focus {:?}, editing {:?}",
            focused(&rt),
            rt.state.focused_block_id
        ));
    }
    type_text(&mut rt, "ZZ");
    rt.update(|s, _| s.flush_pending_edits());
    if contents(&rt) != ["Oats", "Rice", "Tea"] {
        failures.push(format!("typing after Uncheck all edited an item: {:?}", contents(&rt)));
    }

    let (mut rt, ids) = phone_list();
    tap(&mut rt, &format!("todo-check-{}", ids[0]));
    finish_animations(&mut rt);
    tap(&mut rt, "btn-clear-completed");
    finish_animations(&mut rt);
    if in_text_field(&rt) {
        failures.push(format!(
            "Clear -> focus {:?}, editing {:?}",
            focused(&rt),
            rt.state.focused_block_id
        ));
    }

    let (mut rt, ids) = phone_list();
    let key = format!("todo-check-{}", ids[2]);
    tap(&mut rt, &key);
    finish_animations(&mut rt);
    tap(&mut rt, &key);
    finish_animations(&mut rt);
    if in_text_field(&rt) {
        failures.push(format!("unchecking the only completed item -> focus {:?}", focused(&rt)));
    }

    // The first check in a one-item list.
    let state = state_with(&[("todo", "Only", 0)], "list");
    let mut rt = real_app_with(state, PHONE);
    rt.update(|s, _| s.mobile_pane = MobilePane::Editor);
    settle(&mut rt);
    let key = format!("todo-check-{}", blocks(&rt)[0].id);
    tap(&mut rt, &key);
    finish_animations(&mut rt);
    if in_text_field(&rt) {
        failures.push(format!("checking the only item -> focus {:?}", focused(&rt)));
    }

    // An item directly above a plain text row.
    let state = state_with(&[("todo", "Oats", 0), ("paragraph", "A note", 0)], "list");
    let mut rt = real_app_with(state, PHONE);
    rt.update(|s, _| s.mobile_pane = MobilePane::Editor);
    settle(&mut rt);
    let key = format!("todo-check-{}", blocks(&rt)[0].id);
    tap(&mut rt, &key);
    finish_animations(&mut rt);
    if in_text_field(&rt) {
        failures.push(format!("checking an item above a text row -> focus {:?}", focused(&rt)));
    }

    for (note, what) in [("list-market", "list"), ("note-arch", "note")] {
        let mut s = AppState::new_demo();
        s.select_note(note);
        s.trash_active();
        s.toast = None;
        s.set_filter_mode(FilterMode::Trash);
        let mut rt = real_app_with(s, PHONE);
        tap(&mut rt, &format!("note-item-{note}"));
        finish_animations(&mut rt);
        tap(&mut rt, "btn-restore-note");
        finish_animations(&mut rt);
        if in_text_field(&rt) {
            failures.push(format!("Restore ({what}) -> focus {:?}", focused(&rt)));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_desktop_click_on_a_list_action_does_not_move_the_caret_into_an_item() {
    let state = state_with(&[("todo", "Oats", 0), ("todo", "Rice", 0), ("todo", "Tea", 0)], "list");
    let mut rt = real_app_with(state, DESKTOP);
    let id = blocks(&rt)[0].id.clone();
    click(&mut rt, &format!("todo-check-{id}"));
    finish_animations(&mut rt);
    click(&mut rt, "btn-uncheck-all");
    finish_animations(&mut rt);
    assert_eq!(rt.state.focused_block_id, None, "focus is {:?}", focused(&rt));

    let mut s = AppState::new_demo();
    s.select_note("list-market");
    s.trash_active();
    s.toast = None;
    s.set_filter_mode(FilterMode::Trash);
    let mut rt = real_app_with(s, DESKTOP);
    click(&mut rt, "note-item-list-market");
    finish_animations(&mut rt);
    click(&mut rt, "btn-restore-note");
    finish_animations(&mut rt);
    assert!(!in_text_field(&rt), "focus is {:?}", focused(&rt));
}

/// The phone header keeps Search and the tag's clear button on screen, in a narrow macOS
/// window (titlebar inset) and with a long tag.
#[test]
fn the_phone_header_keeps_search_on_screen_under_a_tag_filter() {
    let mut failures = Vec::new();
    for (width, inset, tag, lists) in [
        (360.0, true, "groceries", true),
        (390.0, true, "groceries", true),
        (360.0, false, "groceries", true),
        (390.0, false, "a-long-tag-name-for-a-project", false),
        (390.0, false, "a-long-tag-name-for-a-project", true),
    ] {
        let mut s = AppState::new_demo();
        s.core
            .create_note("Trip #a-long-tag-name-for-a-project", "list", None, false)
            .unwrap();
        s.refresh_lists();
        if lists {
            s.set_filter_mode(FilterMode::Lists);
        }
        s.toggle_tag_filter(tag);
        s.mobile_pane = MobilePane::List;
        let mut rt = real_app_with(s, (width, 700.0));
        if !inset {
            rt.set_titlebar_inset(0.0);
        }
        finish_animations(&mut rt);
        for key in ["btn-mobile-search-toggle", "active-tag-chip"] {
            let [x, _, w, _] = element(&rt, key).rect;
            if x + w > width + 0.5 {
                failures.push(format!(
                    "{width}pt wide, titlebar inset {inset}, lists {lists}, #{tag}: {key} spans {x:.0}..{:.0}",
                    x + w
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A long unbroken string (a URL) in a list title or item wraps instead of running off
/// the right edge.
#[test]
fn long_unbroken_list_text_wraps() {
    let state = state_with(&[("todo", LONG, 0), ("todo", "Rice", 0)], "list");
    let mut rt = real_app_with(state, PHONE);
    rt.update(|s, _| {
        s.mobile_pane = MobilePane::Editor;
        s.title_edit = TextEdit::new(LONG);
    });
    finish_animations(&mut rt);
    let wide: Vec<_> = rt
        .overflow_warnings()
        .into_iter()
        .filter(|w| w.message.contains("unbreakable"))
        .map(|w| w.message)
        .collect();
    assert!(wide.is_empty(), "{wide:#?}");
}
