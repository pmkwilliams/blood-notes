use super::*;

fn remote_text(rt: &Rt, index: usize, text: &str) {
    let mut params = crate::bridge::block_to_upsert_params(&blocks(rt)[index]);
    params.content = text.into();
    rt.state.core.upsert_block(&params).unwrap();
}

#[test]
fn trash_and_conversion_wait_for_a_failed_document_save() {
    let (mut rt, core) = failing_note(&["Hello"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_doc(&mut rt, 5);
    type_text(&mut rt, "!");
    rt.update(|s, _| {
        s.trash_active();
        s.toggle_kind_active();
    });
    let stored = core.get_note(&id).unwrap();
    assert!(!stored.trashed);
    assert_eq!(stored.kind, "note");
    assert_eq!(rt.state.doc_edit.text, "Hello!");
    assert!(rt.state.has_unsaved_edits());
    core.failing.lock().unwrap().clear();
    rt.update(|s, _| {
        s.retry_save();
        s.trash_active();
        assert!(s.core.get_note(&id).unwrap().trashed);
        s.undo_toast();
    });
    assert_eq!(rt.state.doc_edit.text, "Hello!");
    assert_eq!(core.get_note(&id).unwrap().blocks[0].content, "Hello!");
    assert!(!rt.state.has_unsaved_edits());
}

#[test]
fn title_failure_rolls_back_the_document_and_retry_keeps_the_draft() {
    let (mut rt, core) = failing_note(&["Hello", "Body"]);
    *core.failing.lock().unwrap() = vec!["update_note_meta"];
    focus_doc(&mut rt, 5);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(stored(&core, &rt), ["Hello", "Body"]);
    assert_eq!(rt.state.save_error.as_deref(), Some("disk full"));
    assert_eq!(doc_lines(&rt), ["Hello!", "Body"]);
    core.failing.lock().unwrap().clear();
    rt.update(|s, _| s.retry_save());
    assert_eq!(stored(&core, &rt), ["Hello!", "Body"]);
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "Hello!");
    assert!(!rt.state.has_unsaved_edits());
}

#[test]
fn independent_paragraph_edits_merge_and_keep_block_identity() {
    let mut rt = doc_note(&[
        ("h1", "Hello"),
        ("paragraph", "Here"),
        ("paragraph", "There"),
    ]);
    let ids = blocks(&rt).iter().map(|b| b.id.clone()).collect::<Vec<_>>();
    focus_doc(&mut rt, 5);
    type_text(&mut rt, "!");
    remote_text(&rt, 1, "Over here");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(doc_lines(&rt), ["Hello!", "Over here", "There"]);
    assert_eq!(doc_caret(&rt), (6, 6));
    focus_doc(&mut rt, 6);
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "new");
    remote_text(&rt, 2, "Over there");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(doc_lines(&rt), ["Hello!", "new", "Over here", "Over there"]);
    assert_eq!(blocks(&rt)[2].id, ids[1]);
    assert_eq!(blocks(&rt)[3].id, ids[2]);
    assert!(rt.state.toast.is_none());
}

#[test]
fn editing_one_paragraph_keeps_legacy_paths_markdown_and_adjacent_code_rows() {
    let path = r"**Build** C:\src\_private";
    let mut rt = doc_note(&[
        ("h1", "Build notes"),
        ("paragraph", path),
        ("paragraph", "_legacy italic_"),
        ("code", "first"),
        ("code", "second"),
        ("paragraph", "Here"),
    ]);
    let mut code = crate::bridge::block_to_upsert_params(&blocks(&rt)[3]);
    code.props_json = Some(r#"{"lang":"rust"}"#.into());
    rt.state.core.upsert_block(&code).unwrap();
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    let original = blocks(&rt)[..5].to_vec();
    assert_eq!(doc_lines(&rt)[1], r"Build C:\src\_private");
    let end = rt.state.doc_edit.text.len();
    focus_doc(&mut rt, end);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(&blocks(&rt)[..5], &original);
    assert_eq!(blocks(&rt)[5].content, "Here!");
    let note = rt.state.active_note.as_ref().unwrap();
    let fresh = crate::doc::note_to_doc_edit(&rt.state.core.get_note(&note.id).unwrap());
    assert_eq!(fresh.text, rt.state.doc_edit.text);
    rt.update(|s, tx| s.export_active_markdown(tx));
    let md = rt.take_copy_request().unwrap();
    assert!(md.contains("```rust\nfirst\n```\n```\nsecond\n```"));
}

#[test]
fn remote_edits_above_the_caret_keep_a_backwards_selection_on_the_same_text() {
    let mut rt = doc_note(&[("h1", "Note"), ("paragraph", "Hi"), ("paragraph", "Café")]);
    let at = rt.state.doc_edit.text.len();
    focus_doc(&mut rt, at);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.doc_edit.set_selection(at + 1, at - 2));
    remote_text(&rt, 1, "Bonjour 🌍");
    rt.update(|s, _| s.flush_pending_edits());
    for next in ["こんにちは", "😀", "😀😃😄"] {
        let edit = &rt.state.doc_edit;
        assert!(edit.anchor > edit.focus);
        assert_eq!(&edit.text[edit.focus..edit.anchor], "é!");
        remote_text(&rt, 1, next);
        rt.update(|s, _| s.reload_active_note_preserve_edits());
    }
    type_text(&mut rt, "e");
    assert_eq!(doc_lines(&rt), ["Note", "😀😃😄", "Cafe"]);
}

#[test]
fn bolding_an_entire_inline_task_keeps_it_checkable() {
    let mut rt = doc_app(&[("todo", "Read")]);
    focus_doc(&mut rt, 4);
    command(&mut rt, 'a', false);
    command(&mut rt, 'b', false);
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(blocks(&rt)[0].block_type, "todo");
    assert_eq!(blocks(&rt)[0].content, "**Read**");
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "Read");
}

fn recovery_path(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "blood-notes-ui-{label}-{}-{}.json",
        std::process::id(),
        crate::bridge::now_ms()
    ))
}

#[test]
fn same_paragraph_conflict_keeps_a_private_draft_until_explicit_restore() {
    let (mut rt, core) = failing_note(&["First", "Second"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let path = recovery_path("conflict");
    rt.update(|s, _| s.attach_recovery(path.clone()));
    focus_doc(&mut rt, 5);
    type_text(&mut rt, "!");
    remote_text(&rt, 0, "Other");
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Other", "Second"]);
    assert_eq!(rt.state.notes.len(), 1);
    assert!(!rt.state.has_unsaved_edits());
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(rt);
    let mut state = AppState::with_core(core.clone(), true);
    state.attach_recovery(path.clone());
    let mut rt = real_app_with(state, (320.0, 620.0));
    click(&mut rt, "btn-review-draft");
    assert_eq!(
        element(&rt, "draft-preview").text.as_deref(),
        Some("First!\nSecond")
    );
    click(&mut rt, "btn-draft-discard");
    click(&mut rt, "btn-draft-cancel");
    click(&mut rt, "btn-draft-close");
    assert!(path.exists());
    click(&mut rt, "btn-review-draft");
    *core.failing.lock().unwrap() = vec!["create_note"];
    click(&mut rt, "btn-draft-restore");
    assert!(path.exists());
    core.failing.lock().unwrap().clear();
    click(&mut rt, "btn-draft-restore");
    assert!(!path.exists());
    assert_eq!(doc_lines(&rt), ["First!", "Second"]);
    assert_eq!(rt.state.notes.len(), 2);
    assert_ne!(rt.state.active_note.as_ref().unwrap().id, id);
    assert_eq!(core.get_note(&id).unwrap().blocks[0].content, "Other");
}

#[test]
fn draft_actions_can_be_reached_above_a_tall_mobile_keyboard() {
    let mut rt = real_app_with(doc_state_with(&[("h1", "Note", 0)]), (320.0, 640.0));
    focus_doc(&mut rt, 4);
    type_text(&mut rt, "!");
    remote_text(&rt, 0, "Other");
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    click(&mut rt, "btn-review-draft");
    rt.set_keyboard_inset(510.0);
    finish_animations(&mut rt);
    let dialog = element(&rt, "draft-dialog").rect;
    assert!(
        dialog[1] >= 0.0 && dialog[1] + dialog[3] <= 130.0,
        "{dialog:?}"
    );
    wheel(&mut rt, "draft-scroll-0", -1000.0);
    let button = element(&rt, "btn-draft-restore").rect;
    assert!(
        button[1] >= dialog[1] && button[1] + button[3] <= 130.0,
        "{button:?}"
    );
    click(&mut rt, "btn-draft-restore");
    assert_eq!(doc_lines(&rt), ["Note!"]);
}

#[test]
fn quit_and_update_wait_for_unsaved_edits_and_relaunch_can_recover() {
    let (mut rt, core) = failing_note(&["First"]);
    let path = recovery_path("quit");
    rt.update(|s, _| s.attach_recovery(path.clone()));
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_doc(&mut rt, 5);
    type_text(&mut rt, "!");
    rt.update(|s, tx| {
        assert_eq!(s.request_quit(tx), rune::QuitResponse::Defer);
    });
    settle(&mut rt);
    assert!(rt.find("draft-dialog").is_some());
    click(&mut rt, "btn-draft-close");
    rt.update(|s, tx| {
        s.update_status = crate::updater::UpdateStatus::ReadyToInstall {
            version: "999".into(),
            staged_app: "/missing".into(),
        };
        s.apply_or_open_update(tx);
        assert!(
            s.toast
                .as_ref()
                .unwrap()
                .message
                .contains("before restarting")
        );
        s.finish_session();
        // The process would end here, and its hold on the unsaved text with it.
        s.recovery.end_session();
    });
    let mut state = AppState::with_core(core.clone(), true);
    state.attach_recovery(path.clone());
    assert_eq!(state.recovery.drafts[0].markdown(), "First!");
    core.failing.lock().unwrap().clear();
    rt.update(|s, tx| {
        s.retry_save();
        assert_eq!(s.request_quit(tx), rune::QuitResponse::Quit);
    });
    assert_eq!(stored(&core, &rt), ["First!"]);
    assert!(!path.exists());
}

#[test]
fn remote_trash_or_item_removal_offers_local_list_edits_for_review() {
    for trash in [true, false] {
        let (mut rt, core) = failing_list(&["Milk"]);
        let id = rt.state.active_note.as_ref().unwrap().id.clone();
        let item = focus_block(&mut rt, 0, 4);
        type_text(&mut rt, "!");
        if trash {
            core.update_note_meta(&id, None, None, Some(true), None)
                .unwrap();
        } else {
            core.delete_block(&item).unwrap();
        }
        rt.update(|s, _| s.reload_active_note_preserve_edits());
        settle(&mut rt);
        assert_eq!(rt.state.recovery.drafts.len(), 1);
        assert!(
            rt.state.recovery.drafts[0]
                .markdown()
                .contains("- [ ] Milk!")
        );
        assert!(!rt.state.has_unsaved_edits());
        let (x, y) = rt.find("btn-review-draft").unwrap();
        let picked = rt.element_at(x, y);
        click(&mut rt, "btn-review-draft");
        assert!(
            rt.state.recovery.open(),
            "review press failed, hit {picked:?}"
        );
        click(&mut rt, "btn-draft-discard");
        click(&mut rt, "btn-draft-discard-confirm");
        assert!(rt.state.recovery.drafts.is_empty());
    }
}

#[test]
fn a_failed_save_can_be_copied_after_navigating_to_a_different_note() {
    let (mut rt, core) = failing_note(&["Important"]);
    let other = core.create_note("Elsewhere", "note", None, false).unwrap();
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_doc(&mut rt, 9);
    type_text(&mut rt, " work");
    rt.update(|s, _| {
        s.select_note(&other.id);
        s.set_sidebar_open(false);
    });
    finish_animations(&mut rt);
    click(&mut rt, "btn-copy-unsaved");
    assert_eq!(&*rt.take_copy_request().unwrap(), "Important work");
    assert!(rt.state.has_unsaved_edits());
}

#[test]
fn a_list_removed_while_the_app_is_closed_keeps_unsubmitted_items_for_review() {
    let (mut rt, core) = failing_list(&["Bread"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let path = recovery_path("missing-list");
    rt.update(|s, _| {
        s.attach_recovery(path.clone());
        s.quick_add_edit = TextEdit::new("Eggs\n- [x] Tea");
        s.checkpoint_drafts();
    });
    drop(rt);
    core.update_note_meta(&id, None, None, Some(true), None)
        .unwrap();
    core.purge_trash(Some(&id)).unwrap();
    let mut s = AppState::with_core(core, true);
    s.attach_recovery(path.clone());
    assert_eq!(s.recovery.drafts.len(), 1);
    assert!(
        s.recovery.drafts[0]
            .markdown()
            .contains("- [ ] Eggs\n- [x] Tea")
    );
    let mut rt = real_app_with(s, (320.0, 620.0));
    click(&mut rt, "btn-review-draft");
    click(&mut rt, "btn-draft-discard");
    assert_eq!(focused(&rt), "btn-draft-cancel");
    press(&mut rt, Key::Enter);
    assert!(path.exists());
    click(&mut rt, "btn-draft-restore");
    assert_eq!(blocks(&rt)[0].content, "Eggs");
    assert!(blocks(&rt)[1].checked);
    assert!(!path.exists());
}

#[test]
fn remote_trash_before_add_cannot_take_a_quick_add_submission() {
    for input in ["Milk", "- [x] Tea\n  - Coffee"] {
        let (mut rt, core) = failing_list(&["Bread"]);
        let id = rt.state.active_note.as_ref().unwrap().id.clone();
        rt.update(|s, _| s.quick_add_edit = TextEdit::new(input));
        core.update_note_meta(&id, None, None, Some(true), None)
            .unwrap();
        rt.update(|s, tx| s.add_quick_todo(tx));
        assert_eq!(stored(&core, &rt), ["Bread"]);
        assert!(rt.state.active_note.as_ref().unwrap().trashed);
        let draft = rt.state.recovery.drafts[0].markdown();
        assert!(draft.contains(if input == "Milk" {
            "- [ ] Milk"
        } else {
            "- [x] Tea\n  - [ ] Coffee"
        }));
    }
}

#[test]
fn unreadable_drafts_cannot_replace_quick_add_or_silently_allow_quit() {
    let (mut rt, core) = failing_list(&["Bread"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let path = recovery_path("unreadable");
    std::fs::write(&path, "broken").unwrap();
    rt.update(|s, _| s.attach_recovery(path.clone()));
    click(&mut rt, "quick-add-input");
    type_text(&mut rt, "Milk");
    rt.update(|s, tx| assert_eq!(s.request_quit(tx), rune::QuitResponse::Defer));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
    let previous = serde_json::json!({"drafts": [], "quick_add": {id: "Old draft"}});
    std::fs::write(&path, previous.to_string()).unwrap();
    rt.update(|s, _| {
        s.recovery.close();
        s.retry_draft_file();
    });
    let mut restored = AppState::with_core(core.clone(), true);
    restored.attach_recovery(path.clone());
    assert_eq!(restored.quick_add_edit.text, "Milk");
    assert_eq!(restored.recovery.drafts.len(), 1);
    assert!(restored.recovery.drafts[0].markdown().contains("Old draft"));
    assert_eq!(rt.state.quick_add_edit.text, "Milk");
    rt.update(|s, tx| s.add_quick_todo(tx));
    assert_eq!(stored(&core, &rt), ["Bread", "Milk"]);
    let data = std::fs::read_to_string(&path).unwrap();
    assert!(data.contains("Old draft") && !data.contains("Milk"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn remote_conversion_preserves_unflushed_list_edits_in_review() {
    for edit_title in [true, false] {
        let (mut rt, core) = failing_list(&["Bread", "Milk"]);
        let id = rt.state.active_note.as_ref().unwrap().id.clone();
        if edit_title {
            click(&mut rt, "note-title-input");
        } else {
            focus_block(&mut rt, 0, 5);
        }
        type_text(&mut rt, "extra");
        let converted = core
            .update_note_meta(&id, None, None, None, Some("note"))
            .unwrap();
        rt.update(|s, _| s.flush_pending_edits());
        assert_eq!(core.get_note(&id).unwrap().title, converted.title);
        assert_eq!(stored(&core, &rt), ["Bread", "Milk"]);
        assert!(!rt.state.active_is_list());
        assert!(rt.state.doc_edit.text.contains("Milk"));
        assert!(rt.state.recovery.drafts[0].markdown().contains("extra"));
    }
}

#[test]
fn pinning_during_a_remote_conversion_refreshes_the_editor_before_typing() {
    let (mut rt, core) = failing_list(&["Bread", "Milk"]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    core.update_note_meta(&id, None, None, None, Some("note"))
        .unwrap();
    rt.update(|s, _| s.toggle_pin_active());
    settle(&mut rt);
    assert!(!rt.state.active_is_list());
    assert!(rt.state.doc_edit.text.contains("Bread"));
    let end = rt.state.doc_edit.text.len();
    focus_doc(&mut rt, end);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.flush_pending_edits());
    assert!(stored(&core, &rt).ends_with(&["Bread".into(), "Milk!".into()]));
}

#[test]
fn temporary_sessions_warn_before_quit_and_can_copy_the_whole_library() {
    let mut rt = real_app_with(AppState::new_temporary(), DESKTOP);
    rt.update(|s, tx| assert_eq!(s.request_quit(tx), rune::QuitResponse::Quit));
    command(&mut rt, 'n', false);
    type_text(&mut rt, "Meeting notes");
    command(&mut rt, 'l', true);
    type_text(&mut rt, "Groceries");
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "Fruit");
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "More milk");
    rt.update(|s, tx| assert_eq!(s.request_quit(tx), rune::QuitResponse::Defer));
    settle(&mut rt);
    assert_eq!(focused(&rt), "btn-keep-session");
    click(&mut rt, "btn-copy-session");
    let text = rt.take_copy_request().unwrap();
    for wanted in ["Meeting notes", "Groceries", "- [ ] Fruit", "More milk"] {
        assert!(text.contains(wanted), "{text:?}");
    }
    click(&mut rt, "btn-keep-session");
    assert!(rt.find("draft-dialog").is_none());
    assert_eq!(rt.state.quick_add_edit.text, "More milk");
}

#[test]
fn quit_and_restart_offer_a_return_to_unsaved_setup_without_writing_credentials() {
    let path = recovery_path("settings");
    let mut rt = real_app("note-arch", MOBILE);
    rt.update(|s, tx| {
        s.attach_recovery(path.clone());
        s.open_sync_modal();
        s.sync_token_edit = TextEdit::new("unsaved-token").secure();
        s.close_sync_modal();
        assert_eq!(s.request_quit(tx), rune::QuitResponse::Defer);
    });
    settle(&mut rt);
    assert_eq!(focused(&rt), "btn-return-to-sync");
    assert!(!path.exists());
    press(&mut rt, Key::Enter);
    assert!(rt.state.sync_modal_open);
    assert_eq!(rt.state.sync_token_edit.text, "unsaved-token");
    rt.update(|s, tx| {
        s.close_sync_modal();
        s.update_status = crate::updater::UpdateStatus::ReadyToInstall {
            version: "999".into(),
            staged_app: "/missing".into(),
        };
        s.apply_or_open_update(tx);
    });
    settle(&mut rt);
    assert!(on_screen(&rt, "Discard and restart"));
    click(&mut rt, "btn-return-to-sync");
    assert_eq!(rt.state.sync_token_edit.text, "unsaved-token");
    assert!(!path.exists());
}

#[test]
fn list_conflicts_preserve_pending_typing_and_the_complete_paste() {
    for paste in [false, true] {
        let (mut rt, core) = failing_list(&["Bread"]);
        let path = recovery_path(if paste { "paste" } else { "indent" });
        rt.update(|s, _| s.attach_recovery(path.clone()));
        let block_id = focus_block(&mut rt, 0, 5);
        type_text(&mut rt, "!");
        remote_text(&rt, 0, "Other device");
        if paste {
            rt.paste(" Milk\nEggs");
        } else {
            rt.update(|s, _| s.indent_block(&block_id, 1));
        }
        settle(&mut rt);
        assert_eq!(stored(&core, &rt), ["Other device"]);
        let mut state = AppState::with_core(core, true);
        state.attach_recovery(path.clone());
        assert_eq!(state.recovery.drafts.len(), 1);
        let local = state.recovery.drafts[0].markdown();
        assert!(
            local.contains(if paste { "Bread! Milk\nEggs" } else { "Bread!" }),
            "{local}"
        );
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn editing_inside_adjacent_code_blocks_keeps_both_blocks_and_their_languages() {
    let mut rt = doc_note(&[
        ("h1", "Build"),
        ("code", "fn a() {}\nfn b() {}"),
        ("code", "SELECT 1;"),
        ("paragraph", "End"),
    ]);
    for (index, lang) in [(1, "rust"), (2, "sql")] {
        let mut code = crate::bridge::block_to_upsert_params(&blocks(&rt)[index]);
        code.props_json = Some(format!(r#"{{"lang":"{lang}"}}"#));
        rt.state.core.upsert_block(&code).unwrap();
    }
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    let at = rt.state.doc_edit.text.find("fn a").unwrap() + 4;
    focus_doc(&mut rt, at);
    type_text(&mut rt, "a");
    rt.update(|s, _| s.flush_pending_edits());
    let saved = blocks(&rt);
    assert_eq!(saved.iter().map(|b| b.id.clone()).collect::<Vec<_>>(), ids);
    assert_eq!(saved[1].content, "fn aa() {}\nfn b() {}");
    assert!(saved[1].props_json.contains("rust"), "{}", saved[1].props_json);
    assert_eq!(saved[2].content, "SELECT 1;");
    assert!(saved[2].props_json.contains("sql"), "{}", saved[2].props_json);
    assert!(rt.state.recovery.drafts.is_empty());
}

#[test]
fn deleting_one_of_two_identical_paragraphs_never_combines_with_a_remote_delete() {
    let mut rt = doc_note(&[
        ("h1", "Packing"),
        ("paragraph", "Socks"),
        ("paragraph", "Socks"),
        ("paragraph", "Hat"),
    ]);
    let twins: Vec<_> = blocks(&rt)[1..3].iter().map(|b| b.id.clone()).collect();
    // This device removes one of the two lines.
    let line = rt.state.doc_edit.line_range(1);
    rt.update(|s, tx| {
        s.doc_edit.set_selection(line.start, line.end + 1);
        s.doc_edit.insert("");
        s.on_doc_changed(tx);
    });
    assert_eq!(doc_lines(&rt), ["Packing", "Socks", "Hat"]);
    // Another device removes the other before this save lands.
    rt.state.core.delete_block(&twins[0]).unwrap();
    rt.update(|s, _| s.flush_pending_edits());
    let left: Vec<_> = blocks(&rt).iter().map(|b| b.content.clone()).collect();
    assert_eq!(left, ["Packing", "Socks", "Hat"], "one line has to survive");
    assert_eq!(blocks(&rt)[1].id, twins[1]);
    assert_eq!(rt.state.recovery.drafts.len(), 1);
}

#[test]
fn a_second_window_does_not_overwrite_the_first_windows_drafts() {
    let path = recovery_path("two-windows");
    let (mut first, _) = failing_note(&["First"]);
    let (mut second, _) = failing_list(&["Milk"]);
    first.update(|s, _| s.attach_recovery(path.clone()));
    second.update(|s, _| s.attach_recovery(path.clone()));

    // The first window sets a conflicting edit aside.
    focus_doc(&mut first, 5);
    type_text(&mut first, "!");
    remote_text(&first, 0, "Other");
    first.update(|s, _| s.flush_pending_edits());
    assert_eq!(first.state.recovery.drafts.len(), 1);
    let kept = first.state.recovery.drafts[0].markdown();

    // The second window, which never saw that draft, saves an unfinished item.
    click(&mut second, "quick-add-input");
    type_text(&mut second, "Bread");
    second.update(|s, _| s.checkpoint_drafts());
    let seen: Vec<_> = second.state.recovery.drafts.iter().map(|d| d.markdown()).collect();
    assert_eq!(seen, [kept.clone()]);

    // Both are in the file the next launch reads.
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["drafts"].as_array().unwrap().len(), 1, "{file}");
    assert_eq!(file["drafts"][0]["blocks"][0]["content"], "First!");
    let items: Vec<_> = file["quick_add"].as_object().unwrap().values().collect();
    assert_eq!(items, ["Bread"]);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_kept_twin_inside_a_larger_edit_never_combines_with_a_remote_delete() {
    let mut rt = doc_note(&[
        ("h1", "Packing"),
        ("paragraph", "Shirt"),
        ("paragraph", "Socks"),
        ("paragraph", "Socks"),
        ("paragraph", "Hat"),
    ]);
    let twins: Vec<_> = blocks(&rt)[2..4].iter().map(|b| b.id.clone()).collect();
    // This device rewrites the lines around the pair and one of the pair, and drops the last.
    for (line, text) in [(4, None), (3, Some("Scarf")), (1, Some("Coat"))] {
        let range = rt.state.doc_edit.line_range(line);
        rt.update(|s, tx| {
            match text {
                Some(text) => {
                    s.doc_edit.set_selection(range.start, range.end);
                    s.doc_edit.insert(text);
                }
                None => {
                    s.doc_edit.set_selection(range.start - 1, range.end);
                    s.doc_edit.insert("");
                }
            }
            s.on_doc_changed(tx);
        });
    }
    assert_eq!(doc_lines(&rt), ["Packing", "Coat", "Socks", "Scarf"]);
    // Another device removes the one this device kept before the save lands.
    rt.state.core.delete_block(&twins[0]).unwrap();
    rt.update(|s, _| s.flush_pending_edits());
    let left: Vec<_> = blocks(&rt).iter().map(|b| b.content.clone()).collect();
    assert!(left.contains(&"Socks".to_string()), "one line has to survive: {left:?}");
    assert_eq!(rt.state.recovery.drafts.len(), 1);
}

#[test]
fn rewriting_a_line_in_each_adjacent_code_block_keeps_both_blocks_and_languages() {
    let mut rt = doc_note(&[
        ("h1", "Build"),
        ("code", "let a = 1;"),
        ("code", "SELECT 1;"),
        ("paragraph", "End"),
    ]);
    for (index, lang) in [(1, "rust"), (2, "sql")] {
        let mut code = crate::bridge::block_to_upsert_params(&blocks(&rt)[index]);
        code.props_json = Some(format!(r#"{{"lang":"{lang}"}}"#));
        rt.state.core.upsert_block(&code).unwrap();
    }
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    // Both lines change before the save, so neither block keeps a line it was saved with.
    for (line, text) in [(2, "SELECT 2;"), (1, "let b = 2;")] {
        let range = rt.state.doc_edit.line_range(line);
        rt.update(|s, tx| {
            s.doc_edit.set_selection(range.start, range.end);
            s.doc_edit.insert(text);
            s.on_doc_changed(tx);
        });
    }
    rt.update(|s, _| s.flush_pending_edits());
    let saved = blocks(&rt);
    assert_eq!(saved.iter().map(|b| b.id.clone()).collect::<Vec<_>>(), ids);
    assert_eq!(saved[1].content, "let b = 2;");
    assert!(saved[1].props_json.contains("rust"), "{}", saved[1].props_json);
    assert_eq!(saved[2].content, "SELECT 2;");
    assert!(saved[2].props_json.contains("sql"), "{}", saved[2].props_json);
    assert!(rt.state.recovery.drafts.is_empty());
}

fn saved_quick_add(path: &std::path::Path) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut items: Vec<String> = file["quick_add"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    items.sort();
    items
}

#[test]
fn a_window_that_typed_nothing_keeps_another_windows_unfinished_item() {
    let path = recovery_path("quiet-window");
    let mut first = demo("list-market", DESKTOP);
    let mut second = demo("list-market", DESKTOP);
    first.update(|s, _| s.attach_recovery(path.clone()));
    second.update(|s, _| s.attach_recovery(path.clone()));

    click(&mut first, "quick-add-input");
    type_text(&mut first, "Buy medicine");
    first.update(|s, _| s.checkpoint_drafts());
    assert_eq!(saved_quick_add(&path), ["Buy medicine"]);

    // The second window has the same list open with an empty field, and quits.
    second.update(|s, tx| {
        assert!(s.can_end_session(tx));
        s.finish_session();
    });
    assert_eq!(saved_quick_add(&path), ["Buy medicine"]);
    assert_eq!(second.state.quick_add_edit.text, "");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_window_on_another_note_keeps_a_newer_unfinished_item() {
    let path = recovery_path("stale-window");
    let mut seed = demo("list-market", DESKTOP);
    seed.update(|s, _| s.attach_recovery(path.clone()));
    click(&mut seed, "quick-add-input");
    type_text(&mut seed, "Rice");
    seed.update(|s, _| s.select_note("list-release"));
    settle(&mut seed);
    click(&mut seed, "quick-add-input");
    type_text(&mut seed, "Tag");
    seed.update(|s, _| s.checkpoint_drafts());
    assert_eq!(saved_quick_add(&path), ["Rice", "Tag"]);

    let mut elsewhere = demo("note-arch", DESKTOP);
    let mut list = demo("list-market", DESKTOP);
    elsewhere.update(|s, _| s.attach_recovery(path.clone()));
    list.update(|s, _| s.attach_recovery(path.clone()));
    assert_eq!(list.state.quick_add_edit.text, "Rice");
    click(&mut list, "quick-add-input");
    list.update(|s, _| s.quick_add_edit.set_caret(4));
    type_text(&mut list, " and beans");
    list.update(|s, _| s.checkpoint_drafts());

    // The other window loaded "Rice" at launch and never touched it.
    elsewhere.update(|s, tx| s.save_before_leaving(tx));
    assert_eq!(saved_quick_add(&path), ["Rice and beans", "Tag"]);
    assert_eq!(
        elsewhere.state.quick_add_drafts.get("list-market").map(String::as_str),
        Some("Rice and beans")
    );

    // Once the item is added there, it is gone here too.
    press(&mut list, Key::Enter);
    list.update(|s, _| s.checkpoint_drafts());
    elsewhere.update(|s, _| s.checkpoint_drafts());
    assert_eq!(saved_quick_add(&path), ["Tag"]);
    assert!(!elsewhere.state.quick_add_drafts.contains_key("list-market"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn two_windows_typing_different_items_into_one_list_keep_both() {
    let path = recovery_path("both-typed");
    let mut first = demo("list-market", DESKTOP);
    let mut second = demo("list-market", DESKTOP);
    first.update(|s, _| s.attach_recovery(path.clone()));
    second.update(|s, _| s.attach_recovery(path.clone()));
    click(&mut first, "quick-add-input");
    type_text(&mut first, "Milk");
    first.update(|s, _| s.checkpoint_drafts());
    click(&mut second, "quick-add-input");
    type_text(&mut second, "Eggs");
    second.update(|s, _| s.checkpoint_drafts());

    assert_eq!(saved_quick_add(&path), ["Eggs"]);
    assert_eq!(second.state.quick_add_edit.text, "Eggs");
    let kept: Vec<_> = second.state.recovery.drafts.iter().map(|d| d.markdown()).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].contains("Milk"), "{kept:?}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_headline_with_literal_markdown_characters_is_stored_as_typed() {
    let mut rt = doc_note(&[("h1", "Plan"), ("paragraph", "Body")]);
    let range = rt.state.doc_edit.line_range(0);
    rt.update(|s, tx| {
        s.doc_edit.set_selection(range.start, range.end);
        s.doc_edit.insert("*word* and ~/config");
        s.on_doc_changed(tx);
        s.flush_pending_edits();
    });
    let note = rt.state.active_note.clone().unwrap();
    // v0.1.14 on another device takes the first block for the title only when the two
    // are equal. Otherwise it adds a second headline and saves it.
    assert_eq!(note.title, "*word* and ~/config");
    assert_eq!(note.blocks[0].content, note.title);
    let reopened = crate::doc::note_to_doc_edit(&note);
    assert_eq!(reopened.text, "*word* and ~/config\nBody");
    assert!(reopened.marks().is_empty(), "{:?}", reopened.marks());
    // Copied out of the app, the same headline is escaped like any other line.
    rt.update(|s, tx| s.export_active_markdown(tx));
    let copied = rt.take_copy_request().unwrap();
    assert!(copied.contains("# \\*word\\* and ~/config\nBody"));

    // The body still escapes, and an edit there leaves the headline alone.
    let end = rt.state.doc_edit.text.len();
    rt.update(|s, tx| {
        s.doc_edit.set_caret(end);
        s.doc_edit.insert(" *lit*");
        s.on_doc_changed(tx);
        s.flush_pending_edits();
    });
    assert_eq!(contents(&rt), ["*word* and ~/config", r"Body \*lit\*"]);
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "*word* and ~/config");
    assert_eq!(doc_lines(&rt), ["*word* and ~/config", "Body *lit*"]);
}
