use super::*;

#[test]
fn empty_search_creation_is_explicit_and_starts_in_the_body() {
    let mut rt = real_app("note-arch", DESKTOP);
    let before = rt.state.all_count;
    let cmd = Mods {
        cmd: true,
        ..Mods::NONE
    };
    command(&mut rt, 'k', false);
    type_text(&mut rt, "  Lisbon 🗺 ideas  ");
    assert!(rt.find("search-create").is_some());
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.all_count, before);
    assert!(rt.state.palette_open);
    press_mods(&mut rt, Key::Enter, cmd);
    assert_eq!(rt.state.all_count, before + 1);
    assert_eq!(doc_lines(&rt), ["Lisbon 🗺 ideas", ""]);
    assert_eq!(doc_blocks(&rt), [Block::Heading(1), Block::Paragraph]);
    let end = rt.state.doc_edit.text.len();
    assert_eq!(doc_caret(&rt), (end, end));
    assert_eq!(focused(&rt), "note-doc-input");
    type_text(&mut rt, "Train");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(contents(&rt), ["Lisbon 🗺 ideas", "Train"]);
    command(&mut rt, 'k', false);
    type_text(&mut rt, "Lisbon 🗺 ideas");
    assert!(rt.find("search-create").is_none());
}

#[test]
fn empty_search_in_lists_broadens_before_offering_to_create() {
    let mut rt = mobile_list();
    click(&mut rt, "btn-view-menu");
    click(&mut rt, "filter-lists");
    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "coffee");
    assert!(rt.find("search-create").is_none());
    click(&mut rt, "search-all");
    assert_eq!(rt.state.filter_mode, FilterMode::All);
    assert_eq!(rt.state.search_query(), "coffee");
    assert!(rt.find("note-item-note-coffee").is_some());
    assert_eq!(focused(&rt), "mobile-search-input");
    type_text(&mut rt, " in Tromsø");
    let before = rt.state.all_count;
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.all_count, before);
    click(&mut rt, "search-create");
    assert_eq!(rt.state.all_count, before + 1);
    assert_eq!(rt.state.search_query(), "");
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    assert_eq!(focused(&rt), "note-doc-input");
    assert_eq!(contents(&rt), ["coffee in Tromsø", ""]);
}

#[test]
fn empty_search_rechecks_for_arrivals_and_keeps_the_query_when_creation_fails() {
    let (mut rt, core) = failing_note(&["Original"]);
    rt.update(|s, tx| s.open_palette(Some(tx)));
    settle(&mut rt);
    type_text(&mut rt, "Krakow visit");
    *core.failing.lock().unwrap() = vec!["create_note"];
    click(&mut rt, "search-create");
    assert!(rt.state.palette_open);
    assert_eq!(rt.state.palette_edit.text, "Krakow visit");
    assert_eq!(rt.state.all_count, 1);
    core.failing.lock().unwrap().clear();
    type_text(&mut rt, " 2");
    core.create_note("Krakow visit 2", "note", None, false)
        .unwrap();
    click(&mut rt, "search-create");
    assert!(!rt.state.palette_entries.is_empty());
    assert_eq!(core.list_notes(&Default::default()).unwrap().len(), 2);
    rt.update(|s, _| {
        s.palette_edit = TextEdit::new("#nonexistent");
        s.on_palette_query_changed();
    });
    settle(&mut rt);
    assert!(rt.find("search-create").is_none());
    rt.update(|s, _| {
        s.set_filter_mode(FilterMode::Trash);
        s.palette_edit = TextEdit::new("Zebra parade");
        s.on_palette_query_changed();
    });
    settle(&mut rt);
    assert!(rt.find("search-create").is_none());
}

#[test]
fn a_note_created_from_a_search_keeps_the_query_as_typed() {
    let mut rt = real_app("note-arch", DESKTOP);
    let cmd = Mods {
        cmd: true,
        ..Mods::NONE
    };
    command(&mut rt, 'k', false);
    type_text(&mut rt, "*zebra* notes_");
    press_mods(&mut rt, Key::Enter, cmd);
    assert_eq!(doc_lines(&rt), ["*zebra* notes_", ""]);
    assert!(rt.state.doc_edit.marks().is_empty());
    type_text(&mut rt, "Stripes");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(contents(&rt), ["*zebra* notes_", "Stripes"]);
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "*zebra* notes_");
}
