//! Two windows on one database share the recovery file. Found by release QA for v0.1.15.
use super::*;

fn path(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bn-shared-{label}-{}-{}",
        std::process::id(),
        crate::bridge::now_ms()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("notes.db.recovery.json")
}

fn file(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn drafts(rt: &Rt) -> Vec<String> {
    rt.state.recovery.drafts.iter().map(|d| d.markdown()).collect()
}

/// One core, one recovery file. A opens `a`, B opens `b`.
/// Returns the ids `[note, list A, list B]`.
fn two_windows(
    label: &str,
    a: usize,
    b: usize,
) -> (Rt, Rt, Arc<FailingCore>, std::path::PathBuf, [String; 3]) {
    let core = Arc::new(FailingCore {
        inner: InMemoryCore::new_empty(),
        failing: Mutex::default(),
    });
    let item = |t: &str| NewBlockInput {
        block_type: "todo".into(),
        ..NewBlockInput::paragraph(t)
    };
    let ids = [
        core.create_note("", "note", Some(vec![NewBlockInput::paragraph("Hello")]), false)
            .unwrap()
            .id,
        core.create_note("List A", "list", Some(vec![item("Bread")]), false).unwrap().id,
        core.create_note("List B", "list", Some(vec![item("Milk")]), false).unwrap().id,
    ];
    let path = path(label);
    let open = |id: &str| {
        let mut state = AppState::with_core(core.clone(), true);
        state.attach_recovery(path.clone());
        state.select_note(id);
        state.mobile_pane = MobilePane::Editor;
        runtime(state, DESKTOP)
    };
    let (wa, wb) = (open(&ids[a]), open(&ids[b]));
    (wa, wb, core, path, ids)
}

/// Types "!" after the first word, has another device rewrite that paragraph, then saves.
fn conflict(rt: &mut Rt) {
    focus_doc(rt, 5);
    type_text(rt, "!");
    let mut params = crate::bridge::block_to_upsert_params(&blocks(rt)[0]);
    params.content = "Other".into();
    rt.state.core.upsert_block(&params).unwrap();
    rt.update(|s, _| s.flush_pending_edits());
    settle(rt);
}

#[test]
fn a_second_window_never_replaces_newer_quick_add_text_with_its_stale_copy() {
    let (mut a, mut b, core, path, [_, list_a, list_b]) = two_windows("quick", 1, 2);
    click(&mut a, "quick-add-input");
    type_text(&mut a, "Tea");
    a.update(|s, _| s.checkpoint_drafts());
    click(&mut b, "quick-add-input");
    type_text(&mut b, "Jam");
    b.update(|s, _| s.checkpoint_drafts());
    type_text(&mut a, " and honey");
    for rt in [&mut a, &mut b] {
        rt.update(|s, tx| assert_eq!(s.request_quit(tx), rune::QuitResponse::Quit));
        rt.update(|s, _| s.finish_session());
    }
    let mut next = AppState::with_core(core, true);
    next.attach_recovery(path.clone());
    next.select_note(&list_b);
    assert_eq!(next.quick_add_edit.text, "Jam");
    next.select_note(&list_a);
    assert_eq!(next.quick_add_edit.text, "Tea and honey", "{}", file(&path));
}

#[test]
fn a_second_window_never_brings_back_quick_add_text_that_was_already_added() {
    let (mut a, mut b, core, path, [_, list_a, _]) = two_windows("quick-added", 1, 2);
    click(&mut a, "quick-add-input");
    type_text(&mut a, "Tea");
    a.update(|s, _| s.checkpoint_drafts());
    click(&mut b, "quick-add-input");
    type_text(&mut b, "Jam");
    b.update(|s, _| s.checkpoint_drafts());
    press(&mut a, Key::Enter);
    assert_eq!(core.inner.get_note(&list_a).unwrap().blocks.len(), 2, "Tea was added");
    type_text(&mut b, "!");
    b.update(|s, _| s.checkpoint_drafts());
    assert!(file(&path)["quick_add"].get(&list_a).is_none(), "{}", file(&path));
}

/// While a save fails in one window, its unsaved text is in the file in case of a crash.
/// Another window must keep it there without taking it for a draft of its own.
#[test]
fn a_failed_save_in_one_window_leaves_no_drafts_of_saved_text_in_either() {
    let (mut a, mut b, core, path, [note, _, _]) = two_windows("ghost", 0, 2);
    *core.failing.lock().unwrap() = vec!["upsert_block", "update_note_meta"];
    focus_doc(&mut a, 5);
    click(&mut b, "quick-add-input");
    for typed in [" w", "o", "r", "l", "d"] {
        type_text(&mut a, typed);
        a.update(|s, _| s.flush_pending_edits());
        type_text(&mut b, "x");
        b.update(|s, _| s.checkpoint_drafts());
    }
    // A window opened now leaves that text to the window that still has it.
    let mut next = AppState::with_core(core.clone(), true);
    next.attach_recovery(path.clone());
    assert!(next.recovery.drafts.is_empty(), "{:?}", next.recovery.drafts);
    next.checkpoint_drafts();
    assert_eq!(file(&path)["unsaved"].as_object().unwrap().len(), 1, "{}", file(&path));
    drop(next);

    core.failing.lock().unwrap().clear();
    a.update(|s, _| s.retry_save());
    assert!(!a.state.has_unsaved_edits());
    assert_eq!(core.inner.get_note(&note).unwrap().blocks[0].content, "Hello world");
    b.update(|s, _| s.checkpoint_drafts());
    a.update(|s, _| s.checkpoint_drafts());
    assert_eq!((drafts(&a), drafts(&b)), (vec![], vec![]));
    assert!(file(&path)["drafts"].as_array().unwrap().is_empty(), "{}", file(&path));
}

#[test]
fn fields_from_a_newer_version_survive_a_rewrite() {
    let (mut rt, _core) = failing_note(&["First", "Second"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let path = path("future");
    let newer = serde_json::json!({
        "version": 2, "attachments": {"a": "b"}, "quick_add": {},
        "drafts": [{"source": id, "kind": "note", "title": "Old", "created_at": 1234,
                    "blocks": [{"block_type": "paragraph", "content": "Kept", "color": "red"}]}]
    });
    std::fs::write(&path, newer.to_string()).unwrap();
    rt.update(|s, _| s.attach_recovery(path.clone()));
    assert_eq!(drafts(&rt), ["Kept"]);
    conflict(&mut rt);
    let after = file(&path);
    assert_eq!(after["drafts"].as_array().unwrap().len(), 2);
    assert_eq!(after["attachments"], newer["attachments"], "{after}");
    assert_eq!(after["version"], 2, "{after}");
    assert_eq!(after["drafts"][0]["created_at"], 1234, "{after}");
}

#[test]
fn a_file_that_becomes_unreadable_while_running_is_left_alone() {
    let (mut rt, _core) = failing_note(&["First", "Second"]);
    let path = path("mid-session");
    rt.update(|s, _| s.attach_recovery(path.clone()));
    let foreign =
        br#"{"version":3,"entries":[{"text":"a draft in a format this version cannot read"}]}"#;
    std::fs::write(&path, foreign).unwrap();
    conflict(&mut rt);
    assert_eq!(drafts(&rt), ["First!\nSecond"]);
    assert!(rt.state.recovery.unreadable);
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()),
        String::from_utf8_lossy(foreign)
    );
}

/// Headings are already bold, so the editor drops the mark. The stored markers stay
/// until the heading itself is edited.
#[test]
fn an_edit_elsewhere_keeps_bold_markers_in_an_untouched_heading() {
    for kind in ["h1", "h2"] {
        let mut rt = doc_note(&[(kind, "Trip **plan**"), ("paragraph", "Body")]);
        let end = rt.state.doc_edit.text.len();
        focus_doc(&mut rt, end);
        type_text(&mut rt, "!");
        rt.update(|s, _| s.flush_pending_edits());
        assert_eq!(blocks(&rt)[1].content, "Body!");
        assert_eq!(blocks(&rt)[0].content, "Trip **plan**", "{kind}");
    }
}

/// Found in review: a window opened while another still holds unsaved text must not
/// take that text over, or discarding the draft there would delete the only backup.
#[test]
fn text_a_window_could_not_save_is_offered_once_that_window_is_gone() {
    let (mut a, mut b, core, path, _) = two_windows("left-behind", 0, 2);
    *core.failing.lock().unwrap() = vec!["upsert_block", "update_note_meta"];
    focus_doc(&mut a, 5);
    type_text(&mut a, " world");
    a.update(|s, _| s.flush_pending_edits());
    b.update(|s, _| s.checkpoint_drafts());
    assert_eq!(file(&path)["unsaved"].as_object().unwrap().len(), 1, "{}", file(&path));

    // The first window is closed without saving, or dies.
    drop(a);
    let mut next = AppState::with_core(core, true);
    next.attach_recovery(path.clone());
    let offered: Vec<_> = next.recovery.drafts.iter().map(|d| d.markdown()).collect();
    assert_eq!(offered, ["Hello world"]);
    next.checkpoint_drafts();
    assert!(file(&path).get("unsaved").is_none(), "{}", file(&path));
    assert_eq!(file(&path)["drafts"].as_array().unwrap().len(), 1);
}

/// Found in review: the second window looks at the file before it types, and its own
/// text then replaced the first window's without keeping it.
#[test]
fn a_window_that_looked_before_typing_still_keeps_the_other_windows_item() {
    let (mut a, mut b, core, path, [_, list, _]) = two_windows("same-list", 1, 1);
    click(&mut a, "quick-add-input");
    type_text(&mut a, "Tea");
    a.update(|s, _| s.checkpoint_drafts());
    b.update(|s, _| s.checkpoint_drafts());
    click(&mut b, "quick-add-input");
    type_text(&mut b, "Jam");
    b.update(|s, _| s.checkpoint_drafts());
    a.update(|s, _| s.checkpoint_drafts());
    for rt in [&mut a, &mut b] {
        rt.update(|s, tx| assert_eq!(s.request_quit(tx), rune::QuitResponse::Quit));
        rt.update(|s, _| s.finish_session());
    }
    drop((a, b));
    let mut next = AppState::with_core(core, true);
    next.attach_recovery(path.clone());
    next.select_note(&list);
    let kept = format!(
        "{}\n{}",
        next.quick_add_edit.text,
        next.recovery.drafts.iter().map(|d| d.markdown()).collect::<Vec<_>>().join("\n")
    );
    assert!(kept.contains("Tea") && kept.contains("Jam"), "{kept:?} {}", file(&path));
}

#[test]
fn a_file_holding_only_a_newer_versions_data_is_not_deleted() {
    let (mut rt, _core) = failing_note(&["First"]);
    let path = path("future-only");
    std::fs::write(&path, r#"{"drafts":[],"quick_add":{"gone":"Tea"},"attachments":{"a":1}}"#).unwrap();
    rt.update(|s, _| s.attach_recovery(path.clone()));
    rt.update(|s, _| {
        s.quick_add_drafts.clear();
        s.recovery.drafts.clear();
        s.checkpoint_drafts();
    });
    assert!(path.exists(), "the file was deleted with a newer version's data in it");
    assert_eq!(file(&path)["attachments"]["a"], 1, "{}", file(&path));
    assert!(file(&path)["quick_add"].as_object().unwrap().is_empty());
    assert!(file(&path)["drafts"].as_array().unwrap().is_empty());
}

#[test]
fn a_file_that_cannot_be_read_at_all_is_left_alone() {
    let (mut rt, _core) = failing_note(&["First"]);
    let path = path("no-read");
    std::fs::write(&path, r#"{"drafts":[],"quick_add":{"gone":"Tea"}}"#).unwrap();
    rt.update(|s, _| s.attach_recovery(path.clone()));
    // Reading a folder fails, and not because nothing is there.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    rt.update(|s, _| {
        s.quick_add_drafts.clear();
        s.checkpoint_drafts();
    });
    assert!(rt.state.recovery.unreadable);
    assert!(path.is_dir());
}

/// Found in review: a failed write must not count as this window's last checkpoint, or
/// the retry sees nothing to write and the file keeps the older text.
#[cfg(unix)]
#[test]
fn a_retry_after_a_failed_write_still_writes_what_changed() {
    use std::os::unix::fs::PermissionsExt;
    let (mut a, _b, _core, path, [_, list, _]) = two_windows("retry", 1, 2);
    click(&mut a, "quick-add-input");
    type_text(&mut a, "Tea");
    a.update(|s, _| s.checkpoint_drafts());
    assert_eq!(file(&path)["quick_add"][&list], "Tea");

    let dir = path.parent().unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    type_text(&mut a, " and jam");
    a.update(|s, _| s.checkpoint_drafts());
    let failed = a.state.recovery.write_failed;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(failed, "the write should have failed in a read-only folder");

    a.update(|s, _| s.retry_draft_file());
    assert!(!a.state.recovery.write_failed);
    assert_eq!(file(&path)["quick_add"][&list], "Tea and jam");
}
