use super::*;

pub(super) fn assert_visible_match(rt: &Rt) {
    let (x, y) = rt.find("find-current").expect("a keyed highlight");
    let [left, top, width, height] = element(rt, &scroll_key(rt)).rect;
    assert!((left..left + width).contains(&x), "x = {x}");
    assert!(
        (top..top + height).contains(&y),
        "match at {y} outside {top}..{}",
        top + height
    );
}

fn count(rt: &Rt, expected: &str) {
    assert_eq!(element(rt, "find-count").text.as_deref(), Some(expected));
}

#[test]
fn selected_text_starts_at_its_match_and_escape_resumes_editing() {
    let mut rt = doc_app(&[("paragraph", "café or CAFÉ?")]);
    let end = rt.state.doc_edit.text.len() - 1;
    focus_doc(&mut rt, end);
    rt.update(|s, _| s.doc_edit.set_selection(end, end - "CAFÉ".len()));
    command(&mut rt, 'f', false);
    assert_eq!(rt.state.find.edit.text, "CAFÉ");
    count(&rt, "2 / 2");
    press(&mut rt, Key::Escape);
    assert_eq!(focused(&rt), "note-doc-input");
    type_text(&mut rt, "tea");
    assert_eq!(doc_lines(&rt), ["café or tea?"]);

    let mut rt = real_app_with(state_with(&[("todo", "Buy tea", 0)], "list"), DESKTOP);
    let id = focus_block(&mut rt, 0, 7);
    rt.update(|s, _| s.block_edits.get_mut(&id).unwrap().set_selection(4, 7));
    command(&mut rt, 'f', false);
    assert_eq!(rt.state.find.edit.text, "tea");
    count(&rt, "1 / 1");
    click(&mut rt, "find-close");
    assert_eq!(focused(&rt), block_input_key(&id));
}

#[test]
fn find_wraps_in_both_directions_and_tracks_live_text() {
    let mut rt = doc_app(&[("paragraph", "İstanbul 🫖 CAFÉ"), ("paragraph", "café")]);
    focus_doc(&mut rt, 0);
    command(&mut rt, 'f', false);
    assert_eq!(focused(&rt), "find-input");
    type_text(&mut rt, "café");
    count(&rt, "1 / 2");
    assert_visible_match(&rt);
    let first = rt.find("find-current").unwrap().1;
    press_mods(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::NONE
        },
    );
    count(&rt, "2 / 2");
    assert!(rt.find("find-current").unwrap().1 > first);
    press(&mut rt, Key::Enter);
    count(&rt, "1 / 2");
    click(&mut rt, "find-next");
    count(&rt, "2 / 2");
    rt.update(|s, _| s.doc_edit = TextEdit::new("Café"));
    settle(&mut rt);
    count(&rt, "1 / 1");
    assert_visible_match(&rt);
    type_text(&mut rt, "x");
    count(&rt, "No matches");
    assert!(rt.find("find-current").is_none());
    press(&mut rt, Key::Escape);
    assert!(rt.find("find-bar").is_none());
    assert_ne!(focused(&rt), "find-input");
}

#[test]
fn find_in_list_includes_title_open_and_completed_above_keyboard() {
    let mut state = state_with(
        &[("todo", "test food", 0), ("todo", "test drink", 0)],
        "list",
    );
    let id = state.active_note.as_ref().unwrap().blocks[0].id.clone();
    state.toggle_todo(&id);
    state.completed_expanded = false;
    let mut rt = real_app_with(state, (340.0, 700.0));
    click_overflow(&mut rt, "btn-find");
    rt.set_keyboard_inset(290.0);
    finish_animations(&mut rt);
    assert_eq!(focused(&rt), "find-input");
    type_text(&mut rt, "test");
    count(&rt, "1 / 3");
    assert_visible_match(&rt);
    assert!(!rt.state.completed_expanded);
    assert_eq!(small_targets(&rt), Vec::<String>::new());
    for key in ["find-input", "find-next", "find-prev", "find-close"] {
        let [x, y, w, h] = element(&rt, key).rect;
        assert!(x >= 0.0 && x + w <= 340.1 && y + h <= 410.1, "{key}");
    }
    click(&mut rt, "find-prev");
    finish_animations(&mut rt);
    count(&rt, "3 / 3");
    assert!(rt.state.completed_expanded);
    assert_visible_match(&rt);
    assert_eq!(focused(&rt), "find-input");
    click(&mut rt, "find-prev");
    finish_animations(&mut rt);
    count(&rt, "2 / 3");
    assert_visible_match(&rt);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    settle(&mut rt);
    assert!(!rt.state.find.open);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    assert_ne!(focused(&rt), "find-input");
}

#[test]
fn palette_targets_the_matching_block_past_legacy_title_and_multiline_code() {
    let mut state = AppState::new_empty_for_test();
    let code = NewBlockInput {
        block_type: "code".into(),
        ..NewBlockInput::paragraph("example\n".repeat(75))
    };
    let blocks = vec![code, NewBlockInput::paragraph("🙂 **NEEDLE** here")];
    let detail = state
        .core
        .create_note("Needle guide", "note", Some(blocks), false)
        .unwrap();
    state.refresh_lists();
    let mut rt = real_app_with(state, DESKTOP);
    command(&mut rt, 'k', false);
    type_text(&mut rt, "needle");
    press(&mut rt, Key::Enter);
    finish_animations(&mut rt);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, detail.id);
    assert_eq!(focused(&rt), "note-doc-input");
    let at = rt.state.doc_edit.text.find("NEEDLE").unwrap();
    assert_eq!(doc_caret(&rt), (at, at));
    assert_visible_match(&rt);
    assert!(offset(&rt, &scroll_key(&rt)).abs() > 300.0);
    assert!(rt.find("find-bar").is_none());
    command(&mut rt, 'f', false);
    count(&rt, "2 / 2");
    click(&mut rt, "find-close");
    assert!(rt.find("find-current").is_none());
}

#[test]
fn shortcut_only_opens_in_a_visible_editor() {
    let mut rt = real_app("note-arch", MOBILE);
    click(&mut rt, "mobile-back-btn");
    command(&mut rt, 'f', false);
    assert!(!rt.state.find.open);
    command(&mut rt, 'k', false);
    command(&mut rt, 'f', false);
    assert_eq!(focused(&rt), "palette-input");
}

#[test]
fn mobile_return_navigates_without_inserting_a_newline() {
    let mut rt = real_app_with(
        doc_state_with(&[("paragraph", "café then CAFÉ", 0)]),
        MOBILE,
    );
    click_overflow(&mut rt, "btn-find");
    rt.ime(rune::Ime::Commit("café".to_owned()));
    settle(&mut rt);
    count(&rt, "1 / 2");
    // A literal line break is filtered as text. Android's IME_ACTION_SEARCH
    // maps to Key::Enter, which navigates without dismissing the keyboard.
    rt.ime(rune::Ime::Commit("\n".to_owned()));
    settle(&mut rt);
    assert_eq!(rt.state.find.edit.text, "café");
    count(&rt, "1 / 2");
    press(&mut rt, Key::Enter);
    count(&rt, "2 / 2");
    assert_eq!(focused(&rt), "find-input");
    click(&mut rt, "find-close");
    assert_eq!(focused(&rt), "");
}

#[test]
fn palette_opens_a_list_item_with_the_keyboard_only_on_desktop() {
    for size in [MOBILE, DESKTOP] {
        let state = state_with(&[("todo", "İstanbul 🙂 oranges", 0)], "list");
        let mut rt = real_app_with(state, size);
        let id = blocks(&rt)[0].id.clone();
        command(&mut rt, 'k', false);
        type_text(&mut rt, "oranges");
        press(&mut rt, Key::Enter);
        finish_animations(&mut rt);
        assert_visible_match(&rt);
        if size == MOBILE {
            assert_eq!(focused(&rt), "");
        } else {
            assert_eq!(focused(&rt), block_input_key(&id));
            let start = "İstanbul 🙂 ".len();
            assert_eq!(caret(&rt, &id), (start, start));
        }
    }
}

#[test]
fn search_inside_code_uses_the_block_id_and_drops_a_stale_highlight() {
    let mut rt = note_with(
        &[
            ("paragraph", "first needle"),
            ("code", "one\n\nlet needle = true;\n"),
            ("code", "another\nneedle"),
        ],
        "note",
    );
    let id = blocks(&rt)[1].id.clone();
    rt.update(|s, tx| {
        let start = s.mark_search_hit(&id, "needle", tx);
        assert!(s.doc_edit.text[start..].starts_with("needle = true"));
    });
    settle(&mut rt);
    assert_visible_match(&rt);
    rt.update(|s, _| s.doc_edit = TextEdit::new("✨"));
    settle(&mut rt);
    assert!(rt.find("find-current").is_none());
}
