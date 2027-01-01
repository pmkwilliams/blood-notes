use super::*;
use rune::{Ime, TouchPhase};

fn touch_for(rt: &mut Rt, x: f32, y: f32, seconds: f64) {
    let start = rt.clock();
    rt.touch(1, TouchPhase::Started, x, y, start);
    // A real tap spans frames. Sending down and up together masks menu capture.
    rt.frame(seconds);
    rt.touch(1, TouchPhase::Ended, x, y, start + seconds);
    settle(rt);
}

fn mobile_word_selection() -> Rt {
    let mut rt = runtime(doc_state_with(&[("paragraph", "Drink tea", 0)]), MOBILE);
    rt.core_mut().host.text_menus = true;
    focus_doc(&mut rt, "Drink ".len());
    let [x, y, _, h] = rt.input_caret("note-doc-input").unwrap();
    touch_for(&mut rt, x + 4.0, y + h / 2.0, 0.6);
    assert_eq!(rt.state.doc_edit.selected(), "tea");
    // Android takes the menu, then hides it on edit without a menu pick.
    assert!(rt.core_mut().take_text_menu().is_some());
    rt
}

#[test]
fn mobile_selection_delete_allows_the_next_tap_to_move_the_caret() {
    let mut rt = mobile_word_selection();
    press(&mut rt, Key::Backspace);
    assert_eq!(rt.state.doc_edit.text, "Drink ");
    let end = "Drink ".len();
    assert_eq!(doc_caret(&rt), (end, end));

    let [left, _, _, _] = element(&rt, "note-doc-input").rect;
    let [_, y, _, h] = rt.input_caret("note-doc-input").unwrap();
    touch_for(&mut rt, left + 1.0, y + h / 2.0, 0.05);
    assert_eq!(doc_caret(&rt), (0, 0));
    rt.ime(Ime::Commit("✓ ".into()));
    settle(&mut rt);
    assert_eq!(rt.state.doc_edit.text, "✓ Drink ");
}

#[test]
fn mobile_selection_replacement_keeps_done_tappable_and_saves_the_word() {
    let word = "café";
    let end = word.len();
    // A soft keyboard may still be composing the replacement when Done is tapped.
    for input in [
        Ime::Commit(word.into()),
        Ime::Preedit(word.into(), Some((end, end)), vec![]),
    ] {
        let mut rt = mobile_word_selection();
        rt.ime(input);
        settle(&mut rt);

        let (x, y) = rt.find("btn-mob-hide-kb").unwrap();
        touch_for(&mut rt, x, y, 0.05);
        assert!(!rt.state.doc_focused);
        assert!(rt.popup_menu().is_none());
        assert!(rt.state.doc_edit.preedit().is_none());
        assert_eq!(rt.state.doc_edit.text, "Drink café");
        let id = &rt.state.active_note.as_ref().unwrap().id;
        assert_eq!(
            rt.state.core.get_note(id).unwrap().blocks[0].content,
            "Drink café"
        );
    }
}

#[test]
fn slash_only_targets_the_original_line_and_unmatched_paths_take_enter() {
    let mut rt = doc_note(&[("paragraph", "/home/path"), ("paragraph", "")]);
    let start = rt.state.doc_edit.line_range(1).start;
    focus_doc(&mut rt, start);
    type_text(&mut rt, "/h2");
    assert!(rt.state.slash_menu.is_some());

    // A normal selection change dismisses the menu before the next key.
    press(&mut rt, Key::Left);
    assert!(rt.state.slash_menu.is_none());
    press(&mut rt, Key::Backspace);
    type_text(&mut rt, "h");
    assert!(rt.state.slash_menu.is_none(), "caret inside a query");
    press(&mut rt, Key::Right);
    press(&mut rt, Key::Backspace);
    assert!(rt.state.slash_menu.is_some());

    // Moving the caret and dispatching on the same turn bypasses selection notifications.
    rt.update(|s, tx| {
        s.doc_edit.set_caret("/home/path".len());
        s.apply_doc_slash_command("h2", tx);
    });
    assert_eq!(doc_lines(&rt), ["/home/path", "/h"]);
    assert_eq!(doc_blocks(&rt), [Block::Paragraph, Block::Paragraph]);

    let mut rt = doc_note(&[("paragraph", "")]);
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "/home/path");
    assert!(rt.state.slash_menu.is_none());
    press(&mut rt, Key::Enter);
    assert_eq!(doc_lines(&rt), ["/home/path", ""]);
}

#[test]
fn same_query_elsewhere_does_not_authorize_a_stale_command() {
    let mut rt = doc_note(&[("paragraph", "/h2"), ("paragraph", "")]);
    focus_doc(&mut rt, 4);
    type_text(&mut rt, "/h2");
    rt.update(|s, _| s.doc_edit.set_caret(3));
    press(&mut rt, Key::Enter);
    assert_eq!(doc_lines(&rt), ["/h2", "", "/h2"]);
    assert_eq!(doc_blocks(&rt), [Block::Paragraph; 3]);
}

#[test]
fn undo_restores_command_and_caret_without_retriggering() {
    for (prefix, block, text) in [
        ("## ", Block::Heading(2), ""),
        ("/h2", Block::Heading(2), ""),
        ("[] ", Block::Bullet(0), "[ ] "),
        ("/todo", Block::Bullet(0), "[ ] "),
    ] {
        let mut rt = doc_app(&[("paragraph", "")]);
        focus_doc(&mut rt, 0);
        type_text(&mut rt, prefix);
        if prefix.starts_with('/') {
            press(&mut rt, Key::Enter);
        }
        assert_eq!(doc_blocks(&rt), [block], "{prefix}");
        assert_eq!(doc_lines(&rt), [text]);
        undo(&mut rt);
        assert_eq!(doc_lines(&rt), [prefix]);
        assert_eq!(doc_blocks(&rt), [Block::Paragraph]);
        assert_eq!(doc_caret(&rt), (prefix.len(), prefix.len()));
        assert!(rt.state.slash_menu.is_none());
        redo(&mut rt);
        assert_eq!(doc_lines(&rt), [text]);
        assert_eq!(doc_blocks(&rt), [block]);
    }
}

#[test]
fn task_shortcut_on_a_soft_continuation_toggles_the_whole_item() {
    let mut rt = doc_app(&[("todo", "Plan\nBring map"), ("paragraph", "Later")]);
    let at = rt.state.doc_edit.line_range(1).end;
    focus_doc(&mut rt, at);
    press_mods(
        &mut rt,
        Key::Enter,
        Mods {
            cmd: true,
            ..Mods::NONE
        },
    );
    assert_eq!(doc_lines(&rt), ["[x] Plan", "Bring map", "Later"]);
    assert_eq!(doc_caret(&rt), (at, at));
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(blocks(&rt).len(), 2);
    assert_eq!(blocks(&rt)[0].content, "Plan\nBring map");
    assert!(blocks(&rt)[0].checked);
}

#[test]
fn task_keyboard_and_marker_preserve_rich_selection_and_storage() {
    let mut rt = doc_app(&[("todo", "**café**"), ("paragraph", "Later")]);
    focus_doc(&mut rt, 0);
    let [x, y, _, h] = rt.input_caret("note-doc-input").unwrap();
    let end = rt.state.doc_edit.line_range(0).end;
    rt.update(|s, _| s.doc_edit.set_selection(end, 4));
    settle(&mut rt);
    press_mods(
        &mut rt,
        Key::Enter,
        Mods {
            cmd: true,
            ..Mods::NONE
        },
    );
    assert_eq!(doc_lines(&rt), ["[x] café", "Later"]);
    assert_eq!(rt.state.doc_edit.anchor, end);
    assert_eq!(rt.state.doc_edit.focus, 4);
    assert!(rt.state.doc_edit.has_mark(&Mark::Bold));
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(blocks(&rt)[0].block_type, "todo");
    assert!(blocks(&rt)[0].checked);
    assert_eq!(blocks(&rt)[0].content, "**café**");

    rt.pointer_down(x + 2.0, y + h / 2.0);
    rt.pointer_up(x + 2.0, y + h / 2.0);
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["[ ] café", "Later"]);
    assert_eq!(rt.state.doc_edit.anchor, end);
    assert_eq!(rt.state.doc_edit.focus, 4);
    undo(&mut rt);
    assert_eq!(doc_lines(&rt), ["[x] café", "Later"]);
    assert_eq!(rt.state.doc_edit.selected(), "café");
}

#[test]
fn mobile_task_conversion_keeps_formatted_text_selection_and_undo() {
    let mut rt = doc_note(&[("paragraph", "**Buy**"), ("paragraph", "milk")]);
    rt.set_viewport(MOBILE, 2.0);
    settle(&mut rt);
    focus_doc(&mut rt, 0);
    rt.update(|s, _| s.doc_edit.set_selection(8, 0));
    settle(&mut rt);
    click(&mut rt, "btn-mob-slash");
    click(&mut rt, "slash-opt-todo");
    assert_eq!(doc_lines(&rt), ["[ ] Buy", "[ ] milk"]);
    assert_eq!(rt.state.doc_edit.anchor, 16);
    assert_eq!(rt.state.doc_edit.focus, 4);
    assert_eq!(
        crate::doc::doc_edit_to_blocks(&rt.state.doc_edit)[0].content,
        "**Buy**"
    );
    click(&mut rt, "btn-mob-undo");
    assert_eq!(doc_lines(&rt), ["Buy", "milk"]);
    assert_eq!(doc_caret(&rt), (0, 8));
    click(&mut rt, "btn-mob-redo");
    assert_eq!(doc_lines(&rt), ["[ ] Buy", "[ ] milk"]);
}

#[test]
fn narrow_mobile_list_dock_keeps_done_and_full_size_targets() {
    let mut rt = doc_note(&[("paragraph", "")]);
    for width in [320.0, 360.0, 390.0] {
        rt.set_viewport((width, 800.0), 2.0);
        settle(&mut rt);
        focus_doc(&mut rt, 0);
        if width == 320.0 {
            type_text(&mut rt, "[] ");
            click(&mut rt, "btn-mob-undo");
            assert_eq!(doc_lines(&rt), ["[] "]);
            assert_eq!(doc_blocks(&rt), [Block::Paragraph]);
            click(&mut rt, "btn-mob-redo");
        }
        let mut right = 0.0;
        for key in [
            "slash", "bold", "outdent", "indent", "undo", "redo", "hide-kb",
        ] {
            let [x, _, w, h] = element(&rt, &format!("btn-mob-{key}")).rect;
            assert!(x >= right && w >= 44.0 && h >= 44.0, "{key} at {width}");
            right = x + w;
        }
        assert!(right <= width, "Done extends to {right} at {width}");
        click(&mut rt, "btn-mob-hide-kb");
        assert!(!rt.state.doc_focused);
    }
}

#[test]
fn mobile_marker_tap_toggles_only_the_task_without_moving_the_caret() {
    let mut rt = doc_note(&[("todo", "Milk"), ("paragraph", "[ ] Plain")]);
    rt.set_viewport((360.0, 800.0), 2.0);
    settle(&mut rt);
    focus_doc(&mut rt, 0);
    let [x, y, _, h] = rt.input_caret("note-doc-input").unwrap();
    let end = rt.state.doc_edit.text.len();
    focus_doc(&mut rt, end);
    rt.touch(1, rune::TouchPhase::Started, x + 2.0, y + h / 2.0, 0.0);
    rt.touch(1, rune::TouchPhase::Ended, x + 2.0, y + h / 2.0, 0.05);
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["[x] Milk", "[ ] Plain"]);
    assert_eq!(doc_caret(&rt), (end, end));
    click(&mut rt, "btn-mob-undo");
    assert_eq!(doc_lines(&rt), ["[ ] Milk", "[ ] Plain"]);
}

#[test]
fn paste_and_code_keep_literal_commands() {
    for value in ["[] ", "/todo", "/h2"] {
        let mut rt = doc_note(&[("paragraph", "")]);
        focus_doc(&mut rt, 0);
        rt.paste(value);
        settle(&mut rt);
        assert!(rt.state.slash_menu.is_none());
        assert_eq!(doc_lines(&rt), [value]);
        assert_eq!(doc_blocks(&rt), [Block::Paragraph]);

        let mut rt = doc_note(&[("code", "")]);
        focus_doc(&mut rt, 0);
        type_text(&mut rt, value);
        assert!(rt.state.slash_menu.is_none());
        assert_eq!(doc_lines(&rt), [value]);
        assert_eq!(doc_blocks(&rt), [Block::Code]);
    }
}

#[test]
fn escape_suppresses_only_the_dismissed_line() {
    let mut rt = doc_note(&[("paragraph", ""), ("paragraph", "")]);
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "/");
    press(&mut rt, Key::Escape);
    type_text(&mut rt, "h");
    assert!(rt.state.slash_menu.is_none());
    focus_doc(&mut rt, 3);
    type_text(&mut rt, "/h2");
    press(&mut rt, Key::Enter);
    assert_eq!(doc_lines(&rt), ["/h", ""]);
    assert_eq!(doc_blocks(&rt), [Block::Paragraph, Block::Heading(2)]);
}
