use super::*;

#[test]
fn trash_is_a_destination_and_deleted_notes_require_a_deliberate_choice() {
    let mut rt = doc_app(&[("h1", "Ideas")]);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    command(&mut rt, 'k', false);
    type_text(&mut rt, "trash");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.filter_mode, FilterMode::Trash);
    assert!(!rt.state.core.get_note(&id).unwrap().trashed);
    command(&mut rt, '1', false);
    command(&mut rt, 'k', false);
    type_text(&mut rt, "move to trash");
    press(&mut rt, Key::Enter);
    rt.repeat_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::NONE,
    });
    settle(&mut rt);
    assert!(rt.state.palette_open);
    assert!(!rt.state.core.get_note(&id).unwrap().trashed);
    press(&mut rt, Key::Enter);
    assert!(rt.state.core.get_note(&id).unwrap().trashed);
}

#[test]
fn resizing_to_a_hidden_editor_rejects_stale_palette_actions() {
    let mut rt = real_app_with(AppState::new_demo(), DESKTOP);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    command(&mut rt, 'k', false);
    type_text(&mut rt, "move to trash");
    let command = rt.state.palette_entries.first().unwrap().clone();
    rt.set_viewport(MOBILE, 2.0);
    settle(&mut rt);
    assert!(rt.state.palette_entries.is_empty());
    rt.update(|s, tx| s.execute_palette_entry(command, tx));
    assert!(!rt.state.core.get_note(&id).unwrap().trashed);
    assert!(rt.state.palette_open);
    rt.set_viewport(DESKTOP, 2.0);
    settle(&mut rt);
    assert_eq!(rt.state.palette_entries.len(), 1);
}

#[test]
fn mobile_starts_in_the_library_and_hides_commands_for_the_closed_editor() {
    let mut rt = real_app_with(AppState::new_demo(), MOBILE);
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    assert!(rt.find("btn-mobile-search-toggle").is_some());
    command(&mut rt, 'k', false);
    let commands = rt
        .state
        .palette_entries
        .iter()
        .filter_map(|entry| match entry {
            PaletteEntry::Command { id, .. } => Some(*id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!commands.contains(&"trash"));
    assert!(!commands.contains(&"toggle_kind"));
    assert!(!commands.contains(&"toggle_pin"));
    assert!(!commands.contains(&"copy_markdown"));
    assert!(commands.contains(&"new_note"));
}

#[test]
fn search_ranks_a_title_above_a_pinned_body_and_enter_follows_the_rows() {
    let core = Arc::new(InMemoryCore::new_empty());
    let title = core.create_note("Zanzibar", "note", None, false).unwrap();
    let pinned = core
        .create_note(
            "Holiday",
            "note",
            Some(vec![NewBlockInput::paragraph("Flying to Zanzibar")]),
            true,
        )
        .unwrap();
    let mut rt = real_app_with(AppState::with_core(core, true), MOBILE);
    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "zanzi");
    assert_eq!(rt.state.notes[0].id, title.id);
    let y = |id: &str| element(&rt, &format!("note-item-{id}")).rect[1];
    assert!(y(&title.id) < y(&pinned.id));
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, title.id);
    assert!(focused(&rt).is_empty());
}

#[test]
fn lists_tag_counts_and_keyboard_navigation_have_the_same_scope() {
    let core = Arc::new(InMemoryCore::new_empty());
    core.create_note("Draft #shared #private", "note", None, false)
        .unwrap();
    let list = core
        .create_note("Supplies #shared", "list", None, false)
        .unwrap();
    let mut rt = real_app_with(AppState::with_core(core, true), DESKTOP);
    command(&mut rt, '2', false);
    click(&mut rt, "btn-view-menu");
    assert_eq!(rt.state.filter_tags.len(), 1);
    assert_eq!(rt.state.filter_tags[0].tag, "shared");
    assert_eq!(rt.state.filter_tags[0].count, 1);
    assert!(rt.find("tag-pill-private").is_none());
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected_tag.as_deref(), Some("shared"));
    assert_eq!(rt.state.notes.len(), 1);
    assert_eq!(rt.state.notes[0].id, list.id);
    assert!(on_screen(&rt, "Lists · #shared"));
    command(&mut rt, '1', false);
    assert!(rt.state.selected_tag.is_none());
    assert_eq!(rt.state.notes.len(), 2);
}

#[test]
fn changing_library_views_clears_a_hidden_mobile_query() {
    let mut rt = real_app_with(AppState::new_demo(), MOBILE);
    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "doesnotexist");
    assert!(rt.state.notes.is_empty());
    click(&mut rt, "btn-view-menu");
    click(&mut rt, "filter-lists");
    assert!(!rt.state.mobile_search_visible());
    assert_eq!(rt.state.notes.len(), rt.state.lists_count);
    assert!(!rt.state.notes.is_empty());
    assert!(rt.state.notes.iter().all(|note| note.kind == "list"));
}

#[test]
fn empty_state_actions_respect_the_selected_view() {
    let mut rt = real_app_with(AppState::new_empty_for_test(), DESKTOP);
    assert!(rt.find("empty-new-note").is_some());
    command(&mut rt, '3', false);
    assert!(rt.find("empty-new-note").is_none());
    click(&mut rt, "empty-go-all");
    assert_eq!(rt.state.filter_mode, FilterMode::All);
    command(&mut rt, '2', false);
    assert!(rt.find("empty-new-note").is_none());
    click(&mut rt, "empty-new-list");
    assert!(rt.state.active_is_list());
    assert_eq!(focused(&rt), "note-title-input");
}

#[test]
fn arrows_browse_the_library_without_trashing_or_opening_the_wrong_note() {
    let mut rt = real_app("note-arch", DESKTOP);
    let original = rt.state.active_note.as_ref().unwrap().id.clone();
    rt.update(|_, tx| tx.focus("note-item-note-arch", true));
    settle(&mut rt);
    press(&mut rt, Key::End);
    let target = rt.state.notes.last().unwrap().id.clone();
    assert_ne!(target, original);
    assert_eq!(focused(&rt), format!("note-item-{target}"));
    press_mods(
        &mut rt,
        Key::Backspace,
        Mods {
            cmd: true,
            ..Mods::NONE
        },
    );
    assert!(!rt.state.core.get_note(&original).unwrap().trashed);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, original);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, target);
    press(&mut rt, Key::Up);
    assert_ne!(focused(&rt), format!("note-item-{target}"));
    press(&mut rt, Key::Tab);
    assert!(!focused(&rt).starts_with("note-item-"));
}

#[test]
fn a_keyboard_user_can_check_a_row_and_toggle_completed() {
    let mut rt = real_app_with(state_with(&[("todo", "Tea", 0)], "list"), DESKTOP);
    let id = blocks(&rt)[0].id.clone();
    rt.update(|_, tx| tx.focus(&format!("todo-check-{id}"), true));
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert!(blocks(&rt)[0].checked);
    rt.update(|_, tx| tx.focus("btn-toggle-completed", true));
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert!(!rt.state.completed_expanded);
    press(&mut rt, Key::Enter);
    assert!(rt.state.completed_expanded);
}

#[test]
fn keyboard_trash_actions_default_to_cancel_and_return_restores() {
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, '3', false);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    for (trigger, cancel) in [
        ("btn-purge-trash", "btn-purge-cancel"),
        ("btn-purge-note", "btn-purge-note-cancel"),
    ] {
        for _ in 0..24 {
            if focused(&rt) == trigger {
                break;
            }
            press(&mut rt, Key::Tab);
        }
        assert_eq!(focused(&rt), trigger);
        press(&mut rt, Key::Enter);
        assert_eq!(focused(&rt), cancel);
        press(&mut rt, Key::Enter);
        assert!(rt.find(cancel).is_none());
        assert!(rt.state.core.get_note(&id).unwrap().trashed);
    }

    rt.update(|_, tx| tx.focus("btn-restore-note", true));
    settle(&mut rt);
    press(&mut rt, Key::Enter);
    assert!(!rt.state.core.get_note(&id).unwrap().trashed);
}

#[test]
fn permanent_delete_does_not_report_success_for_a_note_restored_elsewhere() {
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, '3', false);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    click(&mut rt, "btn-purge-note");
    rt.state
        .core
        .update_note_meta(&id, None, None, Some(false), None)
        .unwrap();
    click(&mut rt, "btn-purge-note-confirm");
    assert!(!rt.state.core.get_note(&id).unwrap().trashed);
    assert!(
        rt.state
            .toast
            .as_ref()
            .unwrap()
            .message
            .contains("no longer in Trash")
    );
    assert!(!rt.state.notes.iter().any(|n| n.id == id));
}

#[test]
fn empty_trash_never_deletes_notes_outside_the_confirmation() {
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, '3', false);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    click(&mut rt, "btn-purge-trash");
    // Same visible count, but an entirely different item.
    let core = rt.state.core.clone();
    core.update_note_meta(&id, None, None, Some(false), None)
        .unwrap();
    core.update_note_meta("note-arch", None, None, Some(true), None)
        .unwrap();
    click(&mut rt, "btn-purge-confirm");
    assert!(core.get_note("note-arch").unwrap().trashed);
    assert!(!core.get_note(&id).unwrap().trashed);
    assert!(!rt.state.confirm_empty_trash);
    click(&mut rt, "btn-purge-trash");
    core.update_note_meta(&id, None, None, Some(true), None)
        .unwrap();
    rt.update(|s, _| s.refresh_lists());
    assert!(!rt.state.confirm_empty_trash);
    assert_eq!(rt.state.trash_count, 2);
}

#[test]
fn find_yields_the_mobile_dock_to_quick_add() {
    let mut rt = real_app_with(state_with(&[], "list"), (340.0, 680.0));
    command(&mut rt, 'f', false);
    click(&mut rt, "list-empty");
    assert_eq!(focused(&rt), "quick-add-input");
    command(&mut rt, 'f', false);
    click(&mut rt, "note-title-input");
    press(&mut rt, Key::Enter);
    assert_eq!(focused(&rt), "quick-add-input");
    assert!(rt.find("find-bar").is_none());
}

#[test]
fn deeply_indented_list_text_and_controls_fit_beside_a_wide_sidebar() {
    let mut s = state_with(&[("todo", "Text here", 3)], "list");
    s.sidebar_width = crate::theme::SIDEBAR_MAX_WIDTH;
    let mut rt = real_app_with(s, (720.0, 540.0));
    let id = focus_block(&mut rt, 0, 1);
    finish_animations(&mut rt);
    let input = element(&rt, &block_input_key(&id)).rect;
    assert!(input[2] >= 100.0, "input {input:?}");
    let delete = element(&rt, &format!("todo-del-{id}")).rect;
    assert!(
        delete[0] + delete[2] <= 720.0,
        "delete control at {delete:?}"
    );
    assert!(
        delete[1] >= input[1] + input[3],
        "input {input:?}, delete {delete:?}"
    );
    click(&mut rt, &format!("todo-outdent-{id}"));
    assert_eq!(blocks(&rt)[0].indent, 2);
}

#[test]
fn compact_desktop_sync_keeps_disconnect_and_discard_above_the_footer() {
    let mut rt = real_app("note-arch", (720.0, 540.0));
    rt.update(|s, _| {
        s.open_sync_modal();
        s.sync_url_edit = TextEdit::new("https://different.example");
    });
    finish_animations(&mut rt);
    let scroll = element(&rt, "sync-modal-scroll").rect;
    for action in ["btn-sync-disconnect", "btn-sync-discard"] {
        let [_, y, _, h] = element(&rt, action).rect;
        assert!(y >= scroll[1] && y + h <= scroll[1] + scroll[3], "{action}");
    }
}

#[test]
fn footer_never_reports_synced_over_a_failed_local_save() {
    let (mut rt, core) = failing_note(&["Test"]);
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_doc(&mut rt, 4);
    type_text(&mut rt, "!");
    rt.update(|s, _| {
        s.flush_pending_edits();
        s.sync_status = SyncStatus::Synced {
            last_sync_ms: 123,
            server_seq: 42,
        };
    });
    settle(&mut rt);
    assert!(on_screen(&rt, "Not saved"));
    assert!(!on_screen(&rt, "Synced"));
}
