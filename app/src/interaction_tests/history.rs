use super::*;

#[test]
fn reselecting_an_open_note_keeps_selection_and_undo_ahead_of_trash() {
    let mut rt = real_app("note-coffee", DESKTOP);
    rt.update(|s, _| {
        s.trash_active();
        s.select_note("note-arch");
    });
    settle(&mut rt);
    let before = rt.state.doc_edit.text.clone();
    let opened = rt.state.opened;
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "Hi");
    rt.update(|s, _| s.doc_edit.set_selection(2, 0));
    click(&mut rt, "note-item-note-arch");
    assert_eq!(rt.state.opened, opened);
    assert_eq!((rt.state.doc_edit.anchor, rt.state.doc_edit.focus), (2, 0));
    undo(&mut rt);
    assert_eq!(rt.state.doc_edit.text, before);
    assert!(rt.state.core.get_note("note-coffee").unwrap().trashed);
    redo(&mut rt);
    assert_eq!(rt.state.doc_edit.text, format!("Hi{before}"));
}

#[test]
fn reselecting_a_list_keeps_quick_add_history() {
    let mut rt = real_app("list-market", DESKTOP);
    click(&mut rt, "quick-add-input");
    type_text(&mut rt, "Olives");
    click(&mut rt, "note-item-list-market");
    click(&mut rt, "quick-add-input");
    undo(&mut rt);
    assert_eq!(rt.state.quick_add_edit.text, "");
    redo(&mut rt);
    assert_eq!(rt.state.quick_add_edit.text, "Olives");
}

#[test]
fn returning_to_an_edited_note_opens_at_the_top_and_restores_both_stacks() {
    let mut rt = real_app("note-arch", DESKTOP);
    let before = rt.state.doc_edit.text.clone();
    focus_doc(&mut rt, before.len());
    type_text(&mut rt, "!");
    click(&mut rt, "note-item-note-coffee");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-coffee");
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "My ");
    assert!(rt.state.doc_edit.text.starts_with("My "));
    click(&mut rt, "note-item-note-arch");
    assert_eq!(doc_caret(&rt), (0, 0));
    assert_eq!(offset(&rt, &scroll_key(&rt)), 0.0);
    undo(&mut rt);
    assert_eq!(rt.state.doc_edit.text, before);
    // Click again immediately, even when autosave just reordered the rows.
    click(&mut rt, "note-item-note-coffee");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-coffee");
    assert!(rt.state.doc_edit.text.starts_with("My "));
    click(&mut rt, "note-item-note-arch");
    redo(&mut rt);
    assert_eq!(rt.state.doc_edit.text, format!("{before}!"));
}

#[test]
fn closing_and_reopening_preserves_history_but_reselecting_a_changed_note_drops_it() {
    let mut s = doc_state_with(&[("h1", "Title", 0), ("paragraph", "Body", 0)]);
    let id = s.active_note.as_ref().unwrap().id.clone();
    s.doc_edit.insert("My ");
    s.set_filter_mode(FilterMode::Lists);
    assert!(s.active_note.is_none());
    s.set_filter_mode(FilterMode::All);
    assert!(s.doc_edit.history_len().0 > 0);
    let mut block = crate::bridge::block_to_upsert_params(&s.core.get_note(&id).unwrap().blocks[1]);
    block.content = "Remote".into();
    s.core.upsert_block(&block).unwrap();
    s.select_note(&id);
    assert!(s.doc_edit.text.ends_with("\nRemote"));
    assert_eq!(s.doc_edit.history_len(), (0, 0));
}

#[test]
fn saved_history_requires_the_same_document_revision_and_kind() {
    let mut s = doc_state_with(&[("h1", "Title", 0), ("paragraph", "Body", 0)]);
    let id = s.active_note.as_ref().unwrap().id.clone();
    let other = s.core.create_note("Other", "note", None, false).unwrap().id;
    s.doc_edit.set_caret(0);
    s.doc_edit.insert("My ");
    s.select_note(&other);
    let mut block = crate::bridge::block_to_upsert_params(&s.core.get_note(&id).unwrap().blocks[1]);
    block.content = "Remote".into();
    s.core.upsert_block(&block).unwrap();
    s.select_note(&id);
    assert_eq!(s.doc_edit.text, "My Title\nRemote");
    assert_eq!(s.doc_edit.history_len(), (0, 0));

    s.doc_edit.insert("New ");
    s.select_note(&other);
    s.core
        .update_note_meta(&id, None, None, None, Some("list"))
        .unwrap();
    s.select_note(&id);
    assert!(s.active_is_list());
    assert_eq!(s.doc_edit.history_len(), (0, 0));
}

#[test]
fn restoring_from_trash_does_not_restore_old_editor_history() {
    let mut rt = real_app("note-arch", DESKTOP);
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "New ");
    rt.update(|s, _| {
        s.trash_active();
        s.undo_toast();
    });
    assert!(rt.state.doc_edit.text.starts_with("New "));
    assert_eq!(rt.state.doc_edit.history_len(), (0, 0));
}

#[test]
fn recent_editors_evict_the_least_recently_used_history() {
    let mut s = AppState::new_empty_for_test();
    let ids: Vec<_> = (0..crate::state::MAX_RECENT_DOCS + 2)
        .map(|_| s.core.create_note("Note", "note", None, false).unwrap().id)
        .collect();
    for id in &ids[..ids.len() - 1] {
        s.select_note(id);
        s.doc_edit.insert("Edited ");
    }
    s.select_note(&ids[0]);
    assert!(s.doc_edit.history_len().0 > 0);
    s.select_note(ids.last().unwrap());
    assert_eq!(s.doc_edit.history_len(), (0, 0));
    s.select_note(&ids[1]);
    assert_eq!(s.doc_edit.history_len(), (0, 0));
    s.select_note(&ids[0]);
    assert!(s.doc_edit.history_len().0 > 0);
}

#[test]
fn mobile_list_does_not_undo_or_redo_the_hidden_editor() {
    let mut rt = real_app("list-market", MOBILE);
    let before = shape(&rt);
    let open = blocks(&rt).iter().find(|b| !b.checked).unwrap().id.clone();
    click(&mut rt, &format!("todo-check-{open}"));
    let checked = shape(&rt);
    assert_ne!(before, checked);
    click(&mut rt, "mobile-back-btn");
    undo(&mut rt);
    assert_eq!(shape(&rt), checked);
    click(&mut rt, "note-item-list-market");
    undo(&mut rt);
    assert_eq!(shape(&rt), before);
    click(&mut rt, "mobile-back-btn");
    redo(&mut rt);
    assert_eq!(shape(&rt), before);
}
