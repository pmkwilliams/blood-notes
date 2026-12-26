use super::*;
use rune::TouchPhase;

fn tap(rt: &mut Rt, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("'{key}' is not on screen"));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.05);
    settle(rt);
}

#[test]
fn list_touch_undo_reverses_only_the_displayed_check() {
    let mut rt = real_app_with(
        state_with(&[("todo", "Oats", 0), ("todo", "Rice", 0)], "list"),
        MOBILE,
    );
    let id = blocks(&rt)[0].id.clone();
    let key = format!("todo-check-{id}");
    tap(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-undo-check").is_none());
    tap(&mut rt, "btn-overflow-menu");
    tap(&mut rt, &key);
    assert!(blocks(&rt)[0].checked);
    tap(&mut rt, "btn-overflow-menu");
    assert!(on_screen(&rt, "Undo check"));
    tap(&mut rt, "btn-undo-check");
    assert!(!blocks(&rt)[0].checked);
    assert!(!rt.state.overflow_open);
    finish_animations(&mut rt);
    assert_eq!(element(&rt, &key).label.as_deref(), Some("Oats"));
    tap(&mut rt, &key);
    assert!(blocks(&rt)[0].checked);
    if !rt.state.completed_expanded {
        tap(&mut rt, "btn-toggle-completed");
    }
    finish_animations(&mut rt);
    tap(&mut rt, &key);
    assert!(!blocks(&rt)[0].checked);
    tap(&mut rt, "btn-overflow-menu");
    assert!(on_screen(&rt, "Undo uncheck"));
    tap(&mut rt, "btn-undo-check");
    assert!(blocks(&rt)[0].checked);
    rt.update(|s, tx| s.create_new_note("list", Some(tx)));
    settle(&mut rt);
    tap(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-undo-check").is_none());
}

#[test]
fn list_touch_undo_never_falls_through_to_an_older_check() {
    let mut rt = real_app_with(
        state_with(&[("todo", "Oats", 0), ("todo", "Rice", 0)], "list"),
        MOBILE,
    );
    let ids = blocks(&rt).iter().map(|b| b.id.clone()).collect::<Vec<_>>();
    for id in &ids {
        tap(&mut rt, &format!("todo-check-{id}"));
    }
    tap(&mut rt, "btn-overflow-menu");
    rt.state.core.toggle_todo(&ids[1], Some(false)).unwrap();
    tap(&mut rt, "btn-undo-check");
    assert!(blocks(&rt)[0].checked);
    assert!(!blocks(&rt)[1].checked);
}

#[test]
fn inline_task_check_is_undone_from_more_until_something_else_changes() {
    let lines = [("h1", "Trip", 0), ("todo", "**Confirm** the flight", 0)];
    let mut rt = real_app_with(doc_state_with(&lines), MOBILE);
    rt.update(|s, _| s.mobile_pane = MobilePane::Editor);
    settle(&mut rt);
    let toggle = |rt: &mut Rt| {
        let at = rt.state.doc_edit.line_range(1).start;
        rt.update(|s, tx| assert!(s.toggle_doc_task(Some(at + 1), tx)));
        settle(rt);
        rt.update(|s, _| s.flush_pending_edits());
    };
    toggle(&mut rt);
    assert!(blocks(&rt)[1].checked);
    tap(&mut rt, "btn-overflow-menu");
    assert!(on_screen(&rt, "Undo check"));
    tap(&mut rt, "btn-undo-check");
    // The menu must not bring up the keyboard.
    assert_ne!(focused(&rt), "note-doc-input");
    rt.update(|s, _| s.flush_pending_edits());
    assert!(!blocks(&rt)[1].checked);
    assert_eq!(blocks(&rt)[1].content, "**Confirm** the flight");
    tap(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-undo-check").is_none());
    tap(&mut rt, "btn-overflow-menu");

    // Typing afterwards makes the check an older step, so the offer goes.
    toggle(&mut rt);
    rt.update(|s, tx| {
        let end = s.doc_edit.text.len();
        s.doc_edit.set_caret(end);
        s.doc_edit.insert(" tonight");
        s.on_doc_changed(tx);
    });
    settle(&mut rt);
    tap(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-undo-check").is_none());
}
