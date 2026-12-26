use super::*;
use rune::{Ime, TouchPhase};

fn tap(rt: &mut Rt, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.05);
    settle(rt);
}

fn compose(rt: &mut Rt, word: &str) {
    let end = word.len();
    rt.ime(Ime::Preedit(word.into(), Some((end, end)), vec![]));
    settle(rt);
}

fn commit(rt: &mut Rt, text: &str) {
    rt.ime(Ime::Commit(text.into()));
    settle(rt);
}

#[test]
fn add_includes_the_composing_word_and_keeps_the_keyboard() {
    for size in [MOBILE, DESKTOP] {
        let mut rt = runtime(state_with(&[], "list"), size);
        click(&mut rt, "quick-add-input");
        for (prefix, word) in [("", "紅茶"), ("Buy ", "café")] {
            type_text(&mut rt, prefix);
            compose(&mut rt, word);
            if size == MOBILE {
                tap(&mut rt, "btn-quick-add");
            } else {
                click(&mut rt, "btn-quick-add");
            }
            assert_eq!(focused(&rt), "quick-add-input");
            assert!(rt.state.quick_add_edit.preedit().is_none());
            assert!(rt.state.quick_add_edit.text.is_empty());
        }
        compose(&mut rt, "Hi");
        commit(&mut rt, "Honey");
        press(&mut rt, Key::Enter);
        assert_eq!(contents(&rt), ["紅茶", "Buy café", "Honey"]);
    }
}

#[test]
fn ime_return_moves_from_title_and_submits_quick_add_once() {
    let mut rt = runtime(state_with(&[], "list"), MOBILE);
    click(&mut rt, "note-title-input");
    command(&mut rt, 'a', false);
    commit(&mut rt, "Shopping ");
    compose(&mut rt, "list");
    commit(&mut rt, "\n");
    assert_eq!(focused(&rt), "quick-add-input");
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!(
        rt.state.core.get_note(&note.id).unwrap().title,
        "Shopping list"
    );
    commit(&mut rt, "- 5 degrees");
    commit(&mut rt, "\n");
    commit(&mut rt, "\n");
    assert_eq!(rt.state.quick_add_edit.text, "");
    commit(&mut rt, "Fresh ");
    compose(&mut rt, "pêches");
    commit(&mut rt, "\n");
    assert_eq!(contents(&rt), ["- 5 degrees", "Fresh pêches"]);
    assert_eq!(focused(&rt), "quick-add-input");
}

#[test]
fn checked_paste_opens_completed_and_reveals_its_last_row() {
    for size in [MOBILE, DESKTOP] {
        let (mut state, list, _) = long_done_list();
        state.refresh_lists();
        state.select_note(&list);
        state.completed_expanded = false;
        let mut rt = runtime(state, size);
        click(&mut rt, "quick-add-input");
        rt.paste("- [x] Tea\n  - [x] Coffee\n");
        finish_animations(&mut rt);
        let last = blocks(&rt).last().unwrap();
        assert_eq!(
            (last.content.as_str(), last.checked, last.indent),
            ("Coffee", true, 1)
        );
        assert!(rt.state.completed_expanded);
        assert_in_view(&rt, &format!("todo-completed-row-{}", last.id));
        assert_eq!(focused(&rt), "quick-add-input");
    }
}

#[test]
fn touching_item_controls_preserves_the_editing_caret() {
    let mut rt = demo("list-market", (320.0, 700.0));
    let id = focus_block(&mut rt, 1, 1);
    for (action, index, indent) in [
        ("indent", 1, 1),
        ("up", 0, 1),
        ("outdent", 0, 0),
        ("down", 1, 0),
    ] {
        tap(&mut rt, &format!("todo-{action}-{id}"));
        assert_eq!(blocks(&rt)[index].id, id);
        assert_eq!(blocks(&rt)[index].indent, indent);
        assert_eq!(focused(&rt), block_input_key(&id));
        assert_eq!(caret(&rt, &id), (1, 1));
    }
}

#[test]
fn checklist_controls_fit_narrow_screens() {
    for width in [320.0, 360.0, 375.0, 390.0] {
        let rt = demo("list-market", (width, 800.0));
        let toggle = element(&rt, "btn-toggle-completed").rect;
        let uncheck = element(&rt, "btn-uncheck-all").rect;
        let clear = element(&rt, "btn-clear-completed").rect;
        let add = element(&rt, "btn-quick-add").rect;
        for [x, _, w, h] in [toggle, uncheck, clear, add] {
            assert!(
                x >= 0.0 && x + w <= width && w >= 44.0 && h >= 44.0,
                "at {width}: {x} {w} {h}"
            );
        }
        assert_eq!(uncheck[1], clear[1]);
        assert!(uncheck[0] + uncheck[2] + 11.5 <= clear[0]);
        assert!(toggle[0] + toggle[2] <= uncheck[0] || toggle[1] + toggle[3] <= uncheck[1]);
        let caption = rt
            .elements()
            .into_iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Completed ("))
            })
            .unwrap();
        assert!(
            caption.rect[0] + caption.rect[2] <= toggle[0] + toggle[2] + 0.5,
            "at {width}: {:?} in {toggle:?}",
            caption.rect
        );
        let todos = blocks(&rt).iter().filter(|b| b.block_type == "todo");
        let done = todos.clone().filter(|b| b.checked).count();
        assert!(on_screen(&rt, &format!("{done} of {} done", todos.count())));
        for block in blocks(&rt).iter().filter(|b| b.block_type == "todo") {
            let check = element(&rt, &format!("todo-check-{}", block.id));
            assert!(check.label.unwrap().contains(&block.content));
        }
    }
}

#[test]
fn empty_list_and_empty_add_both_focus_quick_add() {
    for size in [(320.0, 700.0), DESKTOP] {
        let mut rt = runtime(state_with(&[], "list"), size);
        assert!(on_screen(&rt, "No items yet"));
        click(&mut rt, "list-empty");
        assert_eq!(focused(&rt), "quick-add-input");
        click(&mut rt, "note-title-input");
        click(&mut rt, "btn-quick-add");
        assert_eq!(focused(&rt), "quick-add-input");
        assert!(blocks(&rt).is_empty());
        commit(&mut rt, "Tea\n  - [x] Coffee\n");
        assert_eq!(contents(&rt), ["Tea", "Coffee"]);
        assert!(blocks(&rt)[1].checked);
        assert_eq!(blocks(&rt)[1].indent, 1);
        assert!(!on_screen(&rt, "No items yet"));
    }
}

#[test]
fn ime_return_preserves_a_selection_and_add_replaces_it_with_preedit() {
    let mut rt = runtime(state_with(&[], "list"), MOBILE);
    click(&mut rt, "note-title-input");
    command(&mut rt, 'a', false);
    commit(&mut rt, "\n");
    assert_eq!(rt.state.title_edit.text, "Test");
    assert_eq!(focused(&rt), "quick-add-input");
    commit(&mut rt, "Buy old tea");
    rt.update(|s, _| s.quick_add_edit.set_selection(4, 7));
    settle(&mut rt);
    compose(&mut rt, "green");
    tap(&mut rt, "btn-quick-add");
    assert_eq!(contents(&rt), ["Buy green tea"]);
}
