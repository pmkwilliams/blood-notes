//! Drives the real view headlessly: keyboard flow, menus, Trash and touch targets.

use crate::bridge::{BlockItem, CoreClient, InMemoryCore, NewBlockInput};
use crate::state::{
    AppState, FilterMode, MobilePane, PaletteEntry, SLASH_COMMANDS, TOAST_SECS, UNDO_TOAST_SECS,
    block_input_key, code_language, resting_text_len,
};
use crate::sync_worker::SyncStatus;
use crate::theme::{Palette, SIDEBAR_WIDTH};
use crate::{build_app, build_app_spec, view};
use rune::{
    BackGestureEvent, Color, ElementInfo, Env, Key, KeyEvent, Mods, Runtime, TextEdit,
};
use std::sync::{Arc, Mutex};

type Rt = Runtime<AppState>;

const FRAME: f64 = 1.0 / 60.0;
const DESKTOP: (f32, f32) = (1280.0, 800.0);
const MOBILE: (f32, f32) = (412.0, 915.0);

fn runtime(state: AppState, size: (f32, f32)) -> Rt {
    let mut rt = Runtime::new(state, view, size, Env::new(true, 2.0));
    settle(&mut rt);
    rt
}

/// The app exactly as `start` builds it, with its window-level key and Back hooks.
fn real_app(note: &str, size: (f32, f32)) -> Rt {
    let mut state = AppState::new_demo();
    state.select_note(note);
    real_app_with(state, size)
}

fn real_app_with(state: AppState, size: (f32, f32)) -> Rt {
    let app = build_app(build_app_spec()).with_state(state);
    let mut rt = app.headless_runtime(size, Env::new(true, 2.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Rt) {
    for _ in 0..4 {
        rt.frame(FRAME as _);
    }
}

/// Two seconds of frames: past hover fades and the keyboard slide.
fn finish_animations(rt: &mut Rt) {
    for _ in 0..30 {
        settle(rt);
    }
}

fn demo(note: &str, size: (f32, f32)) -> Rt {
    let mut state = AppState::new_demo();
    state.select_note(note);
    state.mobile_pane = MobilePane::Editor;
    runtime(state, size)
}

fn click(rt: &mut Rt, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("'{key}' is not on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn click_overflow(rt: &mut Rt, key: &str) {
    click(rt, "btn-overflow-menu");
    click(rt, key);
}

fn press_mods(rt: &mut Rt, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

fn press(rt: &mut Rt, key: Key) {
    press_mods(rt, key, Mods::NONE);
}

fn type_text(rt: &mut Rt, text: &str) {
    for ch in text.chars() {
        press(rt, Key::Text(ch.to_string()));
    }
}

fn blocks(rt: &Rt) -> &[BlockItem] {
    &rt.state.active_note.as_ref().expect("a note is open").blocks
}

fn contents(rt: &Rt) -> Vec<String> {
    blocks(rt).iter().map(|b| b.content.clone()).collect()
}

/// Focuses block `index` with the caret at byte `caret`.
fn focus_block(rt: &mut Rt, index: usize, caret: usize) -> String {
    let id = blocks(rt)[index].id.clone();
    rt.update(|s, tx| {
        s.block_edits.get_mut(&id).unwrap().set_caret(caret);
        tx.focus(block_input_key(&id), false);
    });
    settle(rt);
    assert_eq!(focused(rt), block_input_key(&id));
    id
}

fn focused(rt: &Rt) -> String {
    rt.presented_focus_key().unwrap_or_default().to_string()
}

fn caret(rt: &Rt, id: &str) -> (usize, usize) {
    rt.state.block_edits[id].range()
}

fn element(rt: &Rt, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("'{key}' is not mounted"))
}

fn on_screen(rt: &Rt, text: &str) -> bool {
    rt.elements().iter().any(|e| !e.exiting && e.text.as_deref() == Some(text))
}

fn command(rt: &mut Rt, ch: char, shift: bool) {
    let mods = Mods {
        cmd: true,
        shift,
        ..Mods::NONE
    };
    press_mods(rt, Key::Command(ch), mods);
}

/// A note holding `lines` as `(type, text)` blocks.
fn note_with(lines: &[(&str, &str)], kind: &str) -> Rt {
    let lines: Vec<_> = lines.iter().map(|&(kind, text)| (kind, text, 0)).collect();
    indented_note(&lines, kind)
}

/// `note_with`, with an indent for each block.
fn indented_note(lines: &[(&str, &str, i64)], kind: &str) -> Rt {
    runtime(state_with(lines, kind), DESKTOP)
}

fn state_with(lines: &[(&str, &str, i64)], kind: &str) -> AppState {
    let mut state = AppState::new_empty_for_test();
    let blocks = lines
        .iter()
        .map(|(kind, text, indent)| crate::bridge::NewBlockInput {
            block_type: kind.to_string(),
            content: text.to_string(),
            checked: false,
            indent: *indent,
            props_json: String::new(),
        })
        .collect();
    let note = state
        .core
        .create_note("Test", kind, Some(blocks), false)
        .unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    state
}

fn entry_name(entry: &PaletteEntry) -> String {
    match entry {
        PaletteEntry::Note(n) => n.note.id.clone(),
        PaletteEntry::Tag(t) => format!("#{}", t.tag),
        PaletteEntry::Command { id, .. } => id.to_string(),
    }
}

// --- Command palette ---------------------------------------------------------------------

#[test]
fn palette_rows_arrows_clicks_and_enter_share_one_list() {
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, tx| s.open_palette(Some(tx)));
    settle(&mut rt);

    // One mounted row per entry, and none beyond.
    let count = rt.state.palette_entries.len();
    let rows = rt
        .elements()
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("palette-row-")))
        .count();
    assert_eq!(rows, count);

    // Arrows walk that list, wrapping, and keep the active row inside the viewport.
    for step in 1..=count {
        press(&mut rt, Key::Down);
        assert_eq!(rt.state.palette_index, step % count);
        let row = element(&rt, &format!("palette-row-{}", rt.state.palette_index)).rect;
        let view = element(&rt, "palette-scroll").rect;
        assert!(
            row[1] >= view[1] - 0.5 && row[1] + row[3] <= view[1] + view[3] + 0.5,
            "row {} at {row:?} is outside {view:?}",
            rt.state.palette_index
        );
    }

    // Enter opens exactly the highlighted entry; so does a click at the same index.
    type_text(&mut rt, "clock");
    let target = entry_name(&rt.state.palette_entries[rt.state.palette_index]);
    assert_eq!(target, "note-sync");
    press(&mut rt, Key::Enter);
    assert!(!rt.state.palette_open);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, target);

    rt.update(|s, tx| s.open_palette(Some(tx)));
    settle(&mut rt);
    let second = entry_name(&rt.state.palette_entries[1]);
    click(&mut rt, "palette-row-1");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, second);
}

#[test]
fn palette_finds_notes_the_sidebar_filter_hides_but_never_trash() {
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, tx| {
        s.toggle_tag_filter("coffee");
        s.open_palette(Some(tx));
        s.palette_edit = TextEdit::new("market");
        s.on_palette_query_changed();
    });
    let names: Vec<_> = rt.state.palette_entries.iter().map(entry_name).collect();
    assert!(names.contains(&"list-market".to_string()), "{names:?}");
    rt.update(|s, _| {
        s.palette_edit = TextEdit::new("Migration Scratchpad");
        s.on_palette_query_changed();
    });
    assert!(rt.state.palette_entries.is_empty());
}

#[test]
fn an_empty_palette_query_shows_notes_tags_and_every_command() {
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, 'k', false);
    let count = |rt: &Rt| {
        let mut n = [0; 3];
        for entry in &rt.state.palette_entries {
            match entry {
                PaletteEntry::Note(_) => n[0] += 1,
                PaletteEntry::Tag(_) => n[1] += 1,
                PaletteEntry::Command { .. } => n[2] += 1,
            }
        }
        n
    };
    assert_eq!(count(&rt), [4, 3, 13]);
    let scroll = element(&rt, "palette-scroll").rect;
    // Notes, tags and the first commands fit; the arrow keys scroll to the rest.
    for i in 0..11 {
        let row = element(&rt, &format!("palette-row-{i}")).rect;
        assert!(row[1] >= scroll[1] && row[1] + row[3] <= scroll[1] + scroll[3], "row {i}");
    }

    // Typing searches every tag, not just the top three.
    let last = rt.state.tags.last().unwrap().tag.clone();
    assert!(rt.state.tags.len() > 3);
    type_text(&mut rt, &format!("#{last}"));
    let names: Vec<_> = rt.state.palette_entries.iter().map(entry_name).collect();
    assert!(names.contains(&format!("#{last}")), "{names:?}");
}

#[test]
fn shortcuts_close_open_modals_and_accept_either_case() {
    for (ch, shift, kind) in [('n', false, "note"), ('N', false, "note"), ('l', true, "list"), ('L', true, "list")] {
        let mut rt = real_app("note-arch", DESKTOP);
        let before = rt.state.notes.len();
        rt.update(|s, tx| s.open_palette(Some(tx)));
        settle(&mut rt);
        command(&mut rt, ch, shift);
        assert!(!rt.state.palette_open);
        assert_eq!(rt.state.active_note.as_ref().unwrap().kind, kind);
        let expected_focus = if kind == "note" {
            block_input_key(&blocks(&rt)[0].id)
        } else {
            "note-title-input".to_string()
        };
        assert_eq!(focused(&rt), expected_focus);

        rt.update(|s, _| s.open_sync_modal());
        settle(&mut rt);
        command(&mut rt, ch, shift);
        assert!(!rt.state.sync_modal_open);
        // The blank one is reused, not joined by another.
        assert_eq!(rt.state.notes.len(), before + 1);
    }
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, 'D', true);
    assert!(!rt.state.is_dark());
    command(&mut rt, 'K', false);
    assert!(rt.state.palette_open);
}

// --- Block editing -----------------------------------------------------------------------

#[test]
fn enter_splits_text_at_the_caret_and_continues_lists() {
    let mut rt = note_with(&[("paragraph", "Hello world"), ("bullet", "Milk")], "note");
    let first = focus_block(&mut rt, 0, 5);
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["Hello", " world", "Milk"]);
    let second = blocks(&rt)[1].id.clone();
    assert_eq!(blocks(&rt)[0].id, first);
    assert_eq!(focused(&rt), block_input_key(&second));
    assert_eq!(caret(&rt, &second), (0, 0));

    // A bullet continues as a bullet; Enter on the empty one ends the list.
    focus_block(&mut rt, 2, 4);
    press(&mut rt, Key::Enter);
    assert_eq!(blocks(&rt)[3].block_type, "bullet");
    press(&mut rt, Key::Enter);
    assert_eq!(blocks(&rt).len(), 4);
    assert_eq!(blocks(&rt)[3].block_type, "paragraph");
}

#[test]
fn backspace_merges_at_the_join_and_removes_empty_blocks() {
    let mut rt = note_with(
        &[("paragraph", "Hello "), ("paragraph", "world"), ("paragraph", "")],
        "note",
    );
    let first = blocks(&rt)[0].id.clone();
    focus_block(&mut rt, 2, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["Hello ", "world"]);

    focus_block(&mut rt, 1, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["Hello world"]);
    assert_eq!(focused(&rt), block_input_key(&first));
    assert_eq!(caret(&rt, &first), (6, 6));

    // Away from the start it is an ordinary delete, and typing continues at the join.
    press(&mut rt, Key::Backspace);
    type_text(&mut rt, "_");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(contents(&rt), ["Hello_world"]);
}

#[test]
fn arrows_walk_every_line_before_leaving_a_block() {
    let mut rt = note_with(
        &[("paragraph", "top"), ("code", "one\ntwo\nthree"), ("paragraph", "end")],
        "note",
    );
    let code = block_input_key(&blocks(&rt)[1].id);
    let end = block_input_key(&blocks(&rt)[2].id);
    focus_block(&mut rt, 0, 0);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), code);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), code);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), end);

    // Soft-wrapped paragraphs count too.
    let long = "wrap ".repeat(60);
    let mut rt = note_with(&[("paragraph", long.trim()), ("paragraph", "end")], "note");
    let first = block_input_key(&blocks(&rt)[0].id);
    focus_block(&mut rt, 0, 0);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), first);

    // Up from the first line in a unified note stays on Block 0 (no separate title box).
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Up);
    assert_eq!(focused(&rt), first);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), first);
}

#[test]
fn indent_at_the_limit_keeps_unsaved_typing() {
    let mut rt = note_with(&[("todo", "Buy")], "note");
    let id = focus_block(&mut rt, 0, 3);
    type_text(&mut rt, " milk");
    press_mods(
        &mut rt,
        Key::Tab,
        Mods {
            shift: true,
            ..Mods::NONE
        },
    );
    rt.update(|s, _| s.flush_pending_edits());
    let note_id = rt.state.active_note.as_ref().unwrap().id.clone();
    let saved = rt.state.core.get_note(&note_id).unwrap();
    assert_eq!(saved.blocks[0].content, "Buy milk");
    press(&mut rt, Key::Tab);
    assert_eq!(blocks(&rt)[0].indent, 1);
    assert_eq!(focused(&rt), block_input_key(&id));
}

#[test]
fn tab_in_code_types_two_spaces_and_copy_copies() {
    let mut rt = note_with(&[("code", "fn main() {}")], "note");
    let id = focus_block(&mut rt, 0, 0);
    press(&mut rt, Key::Tab);
    assert_eq!(rt.state.block_edits[&id].text, "  fn main() {}");
    assert_eq!(caret(&rt, &id), (2, 2));
    assert_eq!(blocks(&rt)[0].indent, 0);
    click(&mut rt, &format!("btn-copy-code-{id}"));
    assert!(rt.take_copy_request().is_some());
    assert_eq!(
        rt.state.copied_code_block.as_ref().map(|(bid, _)| bid.as_str()),
        Some(id.as_str())
    );
    assert!(
        rt.state.toast.is_none(),
        "inline Copied state should not emit a redundant floating toast"
    );

    assert_eq!(code_language(r#"{"lang":"Rust"}"#), "rust");
    assert_eq!(code_language(""), "code");
}

#[test]
fn new_notes_and_lists_start_in_an_empty_title() {
    let mut rt = runtime(AppState::new_empty_for_test(), DESKTOP);
    click(&mut rt, "btn-new-note");
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "");
    assert_eq!(blocks(&rt)[0].block_type, "h1");
    assert_eq!(focused(&rt), block_input_key(&blocks(&rt)[0].id));
    press(&mut rt, Key::Enter);
    assert_eq!(blocks(&rt)[1].block_type, "paragraph");
    assert_eq!(focused(&rt), block_input_key(&blocks(&rt)[1].id));

    click(&mut rt, "btn-new-list");
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "");
    assert_eq!(focused(&rt), "note-title-input");
    press(&mut rt, Key::Enter);
    assert_eq!(focused(&rt), "quick-add-input");
}

#[test]
fn return_in_code_adds_a_line() {
    for kind in ["note", "list"] {
        let mut rt = note_with(&[("code", "onetwo"), ("paragraph", "after")], kind);
        let id = focus_block(&mut rt, 0, 3);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.block_edits[&id].text, "one\ntwo", "{kind}");
        assert_eq!(caret(&rt, &id), (4, 4));
        type_text(&mut rt, "x");
        rt.update(|s, _| s.flush_pending_edits());
        assert_eq!(contents(&rt), ["one\nxtwo", "after"], "{kind}");
        assert_eq!(focused(&rt), block_input_key(&id));
    }
}

#[test]
fn backspace_outdents_then_unformats_then_merges() {
    let mut rt = indented_note(&[("paragraph", "Top", 0), ("bullet", "Milk", 2)], "note");
    let id = focus_block(&mut rt, 1, 0);
    let shape = |rt: &Rt| (blocks(rt)[1].block_type.clone(), blocks(rt)[1].indent);
    for step in [("bullet", 1), ("bullet", 0), ("paragraph", 0)] {
        press(&mut rt, Key::Backspace);
        assert_eq!(shape(&rt), (step.0.to_string(), step.1));
        assert_eq!(contents(&rt), ["Top", "Milk"]);
        assert_eq!((focused(&rt), caret(&rt, &id)), (block_input_key(&id), (0, 0)));
    }
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["TopMilk"]);

    for kind in ["h1", "h2", "h3", "numbered", "todo", "quote", "code"] {
        let mut rt = note_with(&[("paragraph", "Top"), (kind, "text")], "note");
        focus_block(&mut rt, 1, 0);
        press(&mut rt, Key::Backspace);
        assert_eq!(blocks(&rt)[1].block_type, "paragraph", "{kind}");
        assert_eq!(contents(&rt), ["Top", "text"]);
    }

    // In a list an item is the plain form: it outdents, then merges, and never stops being one.
    let mut rt = indented_note(&[("todo", "Oat ", 0), ("todo", "milk", 1)], "list");
    focus_block(&mut rt, 1, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!((blocks(&rt)[1].block_type.as_str(), blocks(&rt)[1].indent), ("todo", 0));
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["Oat milk"]);
}

#[test]
fn numbered_lists_count_per_indent() {
    let rt = indented_note(
        &[
            ("numbered", "a", 0),
            ("numbered", "a.a", 1),
            ("numbered", "a.b", 1),
            ("numbered", "b", 0),
            ("numbered", "b.a", 1),
            ("bullet", "b.-", 1),
            ("numbered", "c", 0),
            ("paragraph", "break", 0),
            ("numbered", "d", 0),
        ],
        "note",
    );
    let mut markers: Vec<(f32, String)> = rt
        .elements()
        .into_iter()
        .filter_map(|e| Some((e.rect[1], e.text?)))
        .filter(|(_, t)| t.len() == 2 && t.ends_with('.'))
        .collect();
    markers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let markers: Vec<_> = markers.into_iter().map(|(_, t)| t).collect();
    assert_eq!(markers, ["1.", "1.", "2.", "2.", "1.", "3.", "1."]);
}

// --- Slash menu --------------------------------------------------------------------------

#[test]
fn slash_menu_floats_scrolls_and_dismisses() {
    let mut rt = note_with(&[("paragraph", ""), ("paragraph", "below")], "note");
    let id = focus_block(&mut rt, 0, 0);
    let below = format!("block-row-{}", blocks(&rt)[1].id);
    let before = element(&rt, &below).rect;
    type_text(&mut rt, "/");
    let menu = element(&rt, "slash-menu").rect;
    let field = element(&rt, &block_input_key(&id)).rect;
    assert!(menu[1] >= field[1] + field[3], "opens under the line");
    // Every block type fits without scrolling.
    let scroll = element(&rt, "slash-scroll").rect;
    for cmd in SLASH_COMMANDS {
        let row = element(&rt, &format!("slash-opt-{}", cmd.block_type)).rect;
        assert!(
            row[1] >= scroll[1] && row[1] + row[3] <= scroll[1] + scroll[3] + 0.5,
            "{} is cut off",
            cmd.block_type
        );
    }
    assert_eq!(element(&rt, &below).rect, before, "the page doesn't move");

    // Up wraps to the last command.
    press(&mut rt, Key::Up);
    let last = SLASH_COMMANDS.last().unwrap().block_type;
    let row = element(&rt, &format!("slash-opt-{last}")).rect;
    let menu = element(&rt, "slash-menu").rect;
    assert_eq!(row[3], 32.0);
    assert!(row[1] >= menu[1] && row[1] + row[3] <= menu[1] + menu[3]);

    // Escape keeps the text and stays dismissed while typing on.
    press(&mut rt, Key::Escape);
    assert!(rt.state.slash_menu.is_none());
    type_text(&mut rt, "h");
    assert!(rt.state.slash_menu.is_none());
    assert_eq!(rt.state.block_edits[&id].text, "/h");

    // Clicking elsewhere closes it too.
    press(&mut rt, Key::Backspace);
    press(&mut rt, Key::Backspace);
    type_text(&mut rt, "/");
    assert!(rt.state.slash_menu.is_some());
    click(&mut rt, "btn-toggle-pin");
    assert!(rt.state.slash_menu.is_none());
}

#[test]
fn slash_menu_flips_above_near_the_bottom() {
    let mut lines = vec![("paragraph", "line"); 17];
    lines.push(("paragraph", ""));
    let mut rt = note_with(&lines, "note");
    let id = focus_block(&mut rt, 17, 0);
    type_text(&mut rt, "/");
    let menu = element(&rt, "slash-menu").rect;
    let field = element(&rt, &block_input_key(&id)).rect;
    assert!(field[1] > 480.0, "the line sits low enough to matter: {field:?}");
    assert!(menu[1] + menu[3] <= field[1], "{menu:?} should be above {field:?}");
    assert!(menu[1] >= 0.0);
}

// --- List mode ---------------------------------------------------------------------------

#[test]
fn list_keyboard_flow() {
    let mut rt = note_with(&[("todo", "Milk"), ("todo", "Eggs")], "list");
    let milk = focus_block(&mut rt, 0, 4);
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), block_input_key(&blocks(&rt)[1].id));
    press(&mut rt, Key::Up);
    assert_eq!(focused(&rt), block_input_key(&milk));

    // Enter adds an item; Backspace on it goes back; Enter on an empty one exits.
    press(&mut rt, Key::End);
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["Milk", "", "Eggs"]);
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["Milk", "Eggs"]);
    assert_eq!(focused(&rt), block_input_key(&milk));
    assert_eq!(caret(&rt, &milk), (4, 4));
    press(&mut rt, Key::Enter);
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["Milk", "Eggs"]);
    assert_eq!(focused(&rt), "quick-add-input");
    press(&mut rt, Key::Down);
    assert_eq!(focused(&rt), block_input_key(&milk));
}

#[test]
fn to_list_keeps_every_block_on_screen() {
    let mut rt = demo("note-arch", DESKTOP);
    click_overflow(&mut rt, "btn-convert-kind");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");
    let shown: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
    for blk in blocks(&rt) {
        let row = if blk.checked { "todo-completed-row" } else { "todo-row" };
        let key = format!("{row}-{}", blk.id);
        assert!(shown.contains(&key), "{} is missing", blk.block_type);
    }
}

#[test]
fn row_controls_show_on_hover_or_focus_without_moving_text() {
    let mut rt = demo("list-market", DESKTOP);
    let id = blocks(&rt)[1].id.clone();
    let del = format!("todo-del-{id}");
    let input = block_input_key(&id);
    let rest = element(&rt, &input).rect;
    assert_eq!(element(&rt, &del).opacity, 0.0);
    assert_eq!(element(&rt, &del).label.as_deref(), Some("Delete item"));

    let (x, y) = rt.find(&input).unwrap();
    rt.pointer_move(x, y);
    finish_animations(&mut rt);
    assert_eq!(element(&rt, &del).opacity, 1.0);
    assert_eq!(element(&rt, &input).rect, rest);

    focus_block(&mut rt, 1, 0);
    rt.pointer_move(5.0, 5.0);
    finish_animations(&mut rt);
    assert_eq!(element(&rt, &del).opacity, 1.0);
    assert_eq!(element(&rt, &input).rect, rest);
    click(&mut rt, &format!("todo-down-{id}"));
    assert_eq!(blocks(&rt)[2].id, id);
}

#[test]
fn trailing_tags_hide_at_rest_only() {
    let tags = ["home".to_string(), "blood".to_string()];
    assert_eq!(resting_text_len("Water (case) #blood #home", &tags), 12);
    assert_eq!(resting_text_len("See #home first", &tags), 15);
    assert_eq!(resting_text_len("Tagged #other", &tags), 13);
    assert_eq!(resting_text_len("#home", &tags), 5);
}

#[test]
fn clear_completed_can_be_undone() {
    let mut rt = demo("list-market", DESKTOP);
    let done = blocks(&rt).iter().find(|b| b.checked).unwrap().id.clone();
    rt.update(|s, _| s.indent_block(&done, 2));
    settle(&mut rt);
    let shape = |rt: &Rt| -> Vec<_> {
        blocks(rt)
            .iter()
            .map(|b| (b.id.clone(), b.content.clone(), b.position.clone(), b.checked, b.indent))
            .collect()
    };
    let before = shape(&rt);
    click(&mut rt, "btn-clear-completed");
    assert!(blocks(&rt).iter().all(|b| !b.checked));
    assert_eq!(blocks(&rt).len(), before.len() - 4);
    click(&mut rt, "btn-toast-undo");
    assert_eq!(shape(&rt), before);
    assert!(rt.state.toast.is_none());

    // Undo from another note brings the list back up with its items.
    click(&mut rt, "btn-clear-completed");
    click(&mut rt, "note-item-note-coffee");
    click(&mut rt, "btn-toast-undo");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "list-market");
    assert_eq!(shape(&rt), before);
}

#[test]
fn completed_chevron_is_centered_on_the_checkboxes() {
    for size in [DESKTOP, MOBILE] {
        let rt = demo("list-market", size);
        let middle = |r: [f32; 4]| r[0] + r[2] / 2.0;
        let done = blocks(&rt).iter().find(|b| b.checked && b.indent == 0).unwrap();
        let check = element(&rt, &format!("todo-check-{}", done.id)).rect;
        let slot = element(&rt, "completed-chevron");
        let icon = rt
            .elements()
            .into_iter()
            .find(|e| e.role == "icon" && e.path.starts_with(&slot.path))
            .expect("a vector chevron")
            .rect;
        assert!((middle(icon) - middle(check)).abs() < 0.6, "{icon:?} {check:?}");
    }
}

// --- Trash -------------------------------------------------------------------------------

#[test]
fn trash_offers_undo_then_the_toast_expires() {
    let mut rt = demo("note-arch", DESKTOP);
    click_overflow(&mut rt, "btn-trash-note");
    assert_ne!(rt.state.active_note.as_ref().unwrap().id, "note-arch");
    assert!(rt.state.core.get_note("note-arch").unwrap().trashed);
    click(&mut rt, "btn-toast-undo");
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!((note.id.as_str(), note.trashed, note.pinned), ("note-arch", false, true));
    assert!(rt.state.toast.is_none());

    click_overflow(&mut rt, "btn-trash-note");
    rt.update(|s, tx| {
        s.poll_frame(10.0, tx);
        assert!(s.toast.is_some());
        s.poll_frame(10.0 + UNDO_TOAST_SECS - 0.1, tx);
        assert!(s.toast.is_some());
        assert!(s.poll_frame(10.0 + UNDO_TOAST_SECS, tx));
        assert!(s.toast.is_none());

        // One with nothing to undo leaves sooner.
        s.show_toast("Copied");
        s.poll_frame(20.0, tx);
        assert!(s.poll_frame(20.0 + TOAST_SECS, tx));
        assert!(s.toast.is_none());
    });
}

#[test]
fn empty_trash_confirms_with_the_true_count() {
    let mut rt = demo("note-coffee", DESKTOP);
    click_overflow(&mut rt, "btn-trash-note");
    rt.update(|s, _| {
        s.set_filter_mode(FilterMode::Trash);
        // A search that hides one of the two trashed notes must not change the count.
        s.mobile_search_edit = TextEdit::new("Migration");
        s.refresh_lists();
    });
    settle(&mut rt);
    assert_eq!(rt.state.trash_count, 2);

    rt.update(|s, _| s.confirm_purge_all_trash());
    assert_eq!(rt.state.trash_count, 2, "nothing happens without the first step");
    click(&mut rt, "btn-purge-trash");
    let shown: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(shown.iter().any(|t| t == "Empty 2 items?"), "{shown:?}");
    click(&mut rt, "btn-purge-cancel");
    assert_eq!(rt.state.trash_count, 2);
    click(&mut rt, "btn-purge-trash");
    click(&mut rt, "btn-purge-confirm");
    assert_eq!(rt.state.trash_count, 0);
}

#[test]
fn trashed_notes_are_read_only_until_restored() {
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, _| {
        s.trash_active();
        s.set_filter_mode(FilterMode::Trash);
        s.select_note("note-arch");
    });
    settle(&mut rt);
    let before = contents(&rt);
    let first = blocks(&rt)[0].id.clone();
    for gone in ["btn-toggle-pin", "btn-convert-kind", "btn-trash-note", "btn-add-block"] {
        assert!(rt.find(gone).is_none(), "{gone} should be gone");
    }
    click(&mut rt, &block_input_key(&first));
    type_text(&mut rt, "x/");
    press(&mut rt, Key::Enter);
    press(&mut rt, Key::Backspace);
    let todo = blocks(&rt)
        .iter()
        .find(|b| b.block_type == "todo" && !b.checked)
        .unwrap()
        .id
        .clone();
    click(&mut rt, &format!("inline-todo-check-{todo}"));
    rt.update(|s, _| {
        s.toggle_pin_active();
        s.flush_pending_edits();
    });
    assert_eq!(contents(&rt), before);
    assert!(!blocks(&rt).iter().find(|b| b.id == todo).unwrap().checked);
    // Its pin can't be changed here, and comes back with it.
    assert!(rt.state.active_note.as_ref().unwrap().pinned);
    assert!(rt.state.slash_menu.is_none());

    // Deleting for good takes two presses; Restore brings it back.
    click(&mut rt, "btn-purge-note");
    assert!(rt.state.core.get_note("note-arch").is_ok());
    click(&mut rt, "btn-purge-note-cancel");
    click(&mut rt, "btn-restore-note");
    let restored = rt.state.active_note.as_ref().unwrap();
    assert!(!restored.trashed && restored.pinned);
    assert_eq!(rt.state.filter_mode, FilterMode::All);
}

// --- Filters -----------------------------------------------------------------------------

/// Opens the `#` popover and presses `tag` in it.
fn pick_tag(rt: &mut Rt, tag: &str) {
    click(rt, "btn-tag-filter");
    click(rt, &format!("tag-pill-{tag}"));
}

fn mobile_list() -> Rt {
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, _| s.mobile_pane = MobilePane::List);
    settle(&mut rt);
    rt
}

#[test]
fn the_tag_popover_lists_every_tag_and_dismisses() {
    for size in [DESKTOP, MOBILE] {
        let mut rt = if size == MOBILE { mobile_list() } else { demo("note-arch", size) };
        assert!(rt.find("tag-popover").is_none());
        click(&mut rt, "btn-tag-filter");
        let popover = element(&rt, "tag-popover").rect;
        let trigger = element(&rt, "btn-tag-filter").rect;
        assert!(popover[1] >= trigger[1] + trigger[3], "opens below `#`");
        assert!(popover[0] >= 0.0 && popover[0] + popover[2] <= size.0);
        if size == DESKTOP {
            assert!(
                popover[0] + popover[2] <= SIDEBAR_WIDTH,
                "tag popover must stay inside the sidebar rail: {popover:?}"
            );
        }
        assert_eq!(popover[2], 248.0);
        assert!(popover[3] <= 300.0);
        assert!(on_screen(&rt, "Filter by tag"));
        assert!(rt.find("tag-popover-clear").is_none(), "nothing to clear yet");
        let mounted: Vec<_> = rt.elements().into_iter().filter_map(|e| e.key).collect();
        for tc in &rt.state.tags {
            assert!(mounted.contains(&format!("tag-pill-{}", tc.tag)), "#{}", tc.tag);
        }

        // Escape, the trigger, and a press anywhere outside all close it, and nothing else.
        press(&mut rt, Key::Escape);
        assert!(!rt.state.tag_popover_open && rt.find("tag-popover").is_none());
        click(&mut rt, "btn-tag-filter");
        click(&mut rt, "btn-tag-filter");
        assert!(!rt.state.tag_popover_open);
        click(&mut rt, "btn-tag-filter");
        let (x, y) = (size.0 / 2.0, size.1 - 100.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        assert!(!rt.state.tag_popover_open);
        assert_eq!(rt.state.selected_tag, None);

        // So does anything that takes over the window.
        click(&mut rt, "btn-tag-filter");
        rt.update(|s, tx| s.open_palette(Some(tx)));
        settle(&mut rt);
        assert!(rt.find("tag-popover").is_none());
        assert!(rt.duplicate_keys().is_empty());
    }
}

#[test]
fn an_active_tag_shows_one_chip_that_clears_it() {
    for size in [DESKTOP, MOBILE] {
        let mut rt = if size == MOBILE { mobile_list() } else { demo("note-arch", size) };
        let all = rt.state.notes.len();
        let list_top = element(&rt, "note-list-scroll").rect[1];
        assert!(rt.find("active-filters").is_none(), "no chips at rest");

        pick_tag(&mut rt, "coffee");
        assert!(!rt.state.tag_popover_open, "picking closes the popover");
        assert_eq!(rt.state.notes.len(), 1);
        let chip = element(&rt, "active-tag-chip").rect;
        let strip = element(&rt, "filter-strip").rect;
        assert!(chip[1] >= strip[1] + strip[3], "{chip:?} sits under {strip:?}");
        click(&mut rt, "active-tag-chip");
        assert_eq!(rt.state.selected_tag, None);
        assert_eq!(rt.state.notes.len(), all);
        assert!(rt.find("active-tag-chip").is_none());
        finish_animations(&mut rt);
        assert_eq!(element(&rt, "note-list-scroll").rect[1], list_top);

        // `Clear` in the popover does the same.
        pick_tag(&mut rt, "coffee");
        click(&mut rt, "btn-tag-filter");
        click(&mut rt, "tag-popover-clear");
        assert!(rt.state.selected_tag.is_none() && !rt.state.tag_popover_open);
    }
}

#[test]
fn the_tag_filter_hides_where_it_cannot_apply() {
    let mut rt = demo("note-arch", DESKTOP);
    click(&mut rt, "filter-trash");
    assert!(rt.find("btn-tag-filter").is_none());
    click(&mut rt, "filter-all");
    assert!(rt.find("btn-tag-filter").is_some());
    let rt = runtime(AppState::new_empty_for_test(), DESKTOP);
    assert!(rt.find("btn-tag-filter").is_none(), "no tags yet");
}

#[test]
fn collapsing_the_sidebar_and_back() {
    let mut rt = real_app("note-arch", DESKTOP);
    click(&mut rt, "btn-tag-filter");
    command(&mut rt, '\\', false);
    assert!(!rt.state.sidebar_open && !rt.state.tag_popover_open);
    click(&mut rt, "sidebar-open-btn");
    assert!(rt.state.sidebar_open);
    click(&mut rt, "sidebar-collapse-btn");
    assert!(rt.find("sidebar-rail").is_none());
}

/// At rest the desktop chrome is two rows, and every icon says what it does.
#[test]
fn desktop_chrome_is_two_rows_of_named_icons() {
    let rt = demo("note-arch", DESKTOP);
    let rail = element(&rt, "sidebar-rail").rect;
    let list = element(&rt, "note-list-scroll").rect;
    assert_eq!(list[1] - rail[1], 82.0);
    for (key, label) in [
        ("sidebar-search-trigger", "Search notes (⌘K)"),
        ("btn-new-note", "New note (⌘N)"),
        ("btn-new-list", "New list (⌘⇧L)"),
        ("sidebar-collapse-btn", "Hide sidebar (⌘\\)"),
        ("btn-tag-filter", "Filter by tag"),
        ("footer-theme-btn", "Switch to light theme"),
    ] {
        let button = element(&rt, key);
        assert_eq!(button.label.as_deref(), Some(label));
        assert_eq!(button.rect[2..], [28.0, 28.0], "{key}");
    }
    // Every row is the same two lines tall, tags or not.
    let heights: Vec<f32> = rt
        .elements()
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("note-item-")))
        .map(|e| e.rect[3])
        .collect();
    assert!(heights.len() >= 4 && heights.iter().all(|h| *h == heights[0]), "{heights:?}");
}

#[test]
fn mobile_search_toggles_focuses_and_clears() {
    let mut rt = mobile_list();
    let all = rt.state.notes.len();
    assert!(rt.find("mobile-search-input").is_none(), "put away at rest");
    click(&mut rt, "btn-mobile-search-toggle");
    assert_eq!(focused(&rt), "mobile-search-input");
    click(&mut rt, "btn-mobile-search-toggle");
    assert!(rt.find("mobile-search-input").is_none());

    // A typed query survives the icon and a visit to a note; only `×` or Back drops it.
    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "espresso");
    assert!(rt.state.notes.len() < all);
    click(&mut rt, "btn-mobile-search-toggle");
    assert_eq!(rt.state.search_query(), "espresso");
    assert_eq!(focused(&rt), "mobile-search-input");
    click(&mut rt, "note-item-note-coffee");
    click(&mut rt, "mobile-back-btn");
    assert!(rt.find("mobile-search-input").is_some());
    click(&mut rt, "mobile-search-clear");
    assert_eq!(rt.state.notes.len(), all);
    assert!(rt.find("mobile-search-input").is_none());

    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "espresso");
    rt.update(|s, _| assert!(s.go_back()));
    settle(&mut rt);
    assert_eq!(rt.state.notes.len(), all);
    assert!(rt.find("mobile-search-input").is_none());
    rt.update(|s, _| assert!(!s.go_back()));
}

#[test]
fn a_tag_filter_clears_with_its_last_note() {
    let mut rt = demo("note-coffee", DESKTOP);
    pick_tag(&mut rt, "coffee");
    assert_eq!(rt.state.notes.len(), 1);
    click_overflow(&mut rt, "btn-trash-note");
    assert_eq!(rt.state.selected_tag, None);
    assert!(rt.state.notes.len() > 1);
    assert!(rt.find("empty-state").is_none());

    // All and Lists share the tag; Trash drops it.
    pick_tag(&mut rt, "blood");
    click(&mut rt, "filter-lists");
    assert_eq!(rt.state.selected_tag.as_deref(), Some("blood"));
    click(&mut rt, "filter-all");
    assert_eq!(rt.state.selected_tag.as_deref(), Some("blood"));
    click(&mut rt, "filter-trash");
    assert_eq!(rt.state.selected_tag, None);
}

#[test]
fn a_mobile_search_stays_visible_and_clearable_on_desktop() {
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, _| s.mobile_pane = MobilePane::List);
    settle(&mut rt);
    let all = rt.state.notes.len();
    click(&mut rt, "btn-mobile-search-toggle");
    type_text(&mut rt, "espresso");
    assert!(rt.state.notes.len() < all);
    assert!(rt.find("sidebar-search-pill").is_none());

    rt.set_viewport(DESKTOP, 2.0);
    settle(&mut rt);
    assert!(on_screen(&rt, "\"espresso\""));
    click(&mut rt, "sidebar-search-pill");
    assert_eq!(rt.state.notes.len(), all);
    assert!(rt.find("sidebar-search-pill").is_none());
}

// --- Mobile ------------------------------------------------------------------------------

/// Every pressable control on screen that is smaller than 44x44.
fn small_targets(rt: &Rt) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && matches!(e.role, "button" | "checkbox" | "tab" | "menuitem"))
        // The list hidden behind the editor has no size and can't be pressed.
        .filter(|e| e.rect[2] > 0.0 || e.rect[3] > 0.0)
        .filter(|e| e.rect[2] < 43.9 || e.rect[3] < 43.9)
        .map(|e| format!("{:?} {:?}", e.key, e.rect))
        .collect()
}

#[test]
fn every_mobile_control_is_at_least_44pt() {
    let mut rt = demo("list-market", MOBILE);
    rt.update(|s, _| s.completed_expanded = true);
    settle(&mut rt);
    let buttons = rt.elements().iter().filter(|e| e.role == "button").count();
    assert!(buttons > 5, "roles are inferred: {buttons}");
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "list");

    focus_block(&mut rt, 1, 0);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "focused item");
    click(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-export-md").is_some() && rt.find("btn-convert-kind").is_some());
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "overflow menu");
    press(&mut rt, Key::Escape);
    assert!(!rt.state.overflow_open);

    rt.update(|s, _| s.select_note("note-arch"));
    settle(&mut rt);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "note");
    rt.update(|s, _| s.open_sync_modal());
    settle(&mut rt);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "sync");
    rt.update(|s, tx| {
        s.close_sync_modal();
        s.open_palette(Some(tx));
    });
    settle(&mut rt);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "palette");
    rt.update(|s, _| {
        s.close_palette();
        s.trash_active();
        s.set_filter_mode(FilterMode::Trash);
        s.request_empty_trash();
        s.mobile_pane = MobilePane::List;
    });
    settle(&mut rt);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "trash");
    rt.update(|s, _| s.set_filter_mode(FilterMode::All));
    settle(&mut rt);
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "sidebar");

    // The redesigned list, with everything it can show at once.
    let keys = |rt: &Rt| -> Vec<String> {
        rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.key).collect()
    };
    pick_tag(&mut rt, "blood");
    click(&mut rt, "btn-mobile-search-toggle");
    for key in [
        "btn-mobile-search-toggle",
        "mobile-search-clear",
        "filter-all",
        "filter-lists",
        "filter-trash",
        "btn-tag-filter",
        "active-tag-chip",
        "footer-sync-btn",
        "footer-theme-btn",
        "btn-new-list",
        "btn-new-note",
    ] {
        let rect = element(&rt, key).rect;
        assert!(rect[2] >= 43.9 && rect[3] >= 43.9, "{key} {rect:?}");
    }
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "filtered sidebar");
    let rows: Vec<_> = keys(&rt).into_iter().filter(|k| k.starts_with("note-item-")).collect();
    assert!(!rows.is_empty());
    for key in rows {
        assert!(element(&rt, &key).rect[3] >= 44.0, "{key}");
    }
    click(&mut rt, "btn-tag-filter");
    let rows: Vec<_> = keys(&rt)
        .into_iter()
        .filter(|k| k.starts_with("tag-pill-") || k == "tag-popover-clear")
        .collect();
    assert_eq!(rows.len(), rt.state.tags.len() + 1);
    for key in rows {
        let rect = element(&rt, &key).rect;
        assert!(rect[2] >= 43.9 && rect[3] >= 43.9, "{key} {rect:?}");
    }
    assert_eq!(small_targets(&rt), Vec::<String>::new(), "tag popover");
}

#[test]
fn mobile_quick_add_docks_above_the_keyboard_and_keeps_focus() {
    let mut rt = demo("list-market", MOBILE);
    click(&mut rt, "quick-add-input");
    rt.set_keyboard_inset(300.0);
    finish_animations(&mut rt);
    let dock = element(&rt, "quick-add-dock").rect;
    assert!((dock[1] + dock[3] - (MOBILE.1 - 300.0)).abs() < 1.0, "{dock:?}");
    type_text(&mut rt, "Rice");
    click(&mut rt, "btn-quick-add");
    assert_eq!(focused(&rt), "quick-add-input");
    type_text(&mut rt, "Beans");
    press(&mut rt, Key::Enter);
    assert_eq!(focused(&rt), "quick-add-input");
    let added = contents(&rt);
    assert_eq!(added[added.len() - 2..], ["Rice", "Beans"]);
}

#[test]
fn mobile_item_controls_work_while_editing() {
    let mut rt = demo("list-market", MOBILE);
    let id = focus_block(&mut rt, 1, 0);
    click(&mut rt, &format!("todo-indent-{id}"));
    assert_eq!(blocks(&rt)[1].indent, 1);
    assert_eq!(focused(&rt), block_input_key(&id));
    click(&mut rt, &format!("todo-up-{id}"));
    assert_eq!(blocks(&rt)[0].id, id);
    click(&mut rt, &format!("todo-del-{id}"));
    assert!(blocks(&rt).iter().all(|b| b.id != id));
}

#[test]
fn trashing_on_mobile_returns_to_the_list() {
    let mut rt = demo("list-market", MOBILE);
    click_overflow(&mut rt, "btn-trash-note");
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    assert!(rt.find("btn-toast-undo").is_some());
}

#[test]
fn back_closes_overlays_then_leaves_the_editor() {
    let mut rt = demo("note-arch", MOBILE);
    let escape = |rt: &mut Rt| {
        rt.update(|s, tx| {
            let ev = KeyEvent {
                key: Key::Escape,
                mods: Mods::NONE,
            };
            assert!(crate::handle_global_key(s, &ev, tx));
        })
    };
    rt.update(|s, tx| s.open_palette(Some(tx)));
    settle(&mut rt);
    press(&mut rt, Key::Escape);
    assert!(!rt.state.palette_open);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    click(&mut rt, "btn-overflow-menu");
    press(&mut rt, Key::Escape);
    assert!(!rt.state.overflow_open);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);

    // Typing that hasn't been saved yet is.
    focus_block(&mut rt, 0, 0);
    type_text(&mut rt, "Hi ");
    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    let saved = rt.state.core.get_note("note-arch").unwrap();
    assert!(saved.blocks[0].content.starts_with("Hi "));

    // An empty-trash confirmation counts as an overlay; after it, Back belongs to the system.
    rt.update(|s, _| {
        s.set_filter_mode(FilterMode::Trash);
        s.request_empty_trash();
    });
    assert!(rt.state.confirm_empty_trash);
    escape(&mut rt);
    assert!(!rt.state.confirm_empty_trash);
    let mut handled = true;
    rt.update(|s, _| handled = s.go_back());
    assert!(!handled);

    // The desktop layout has no list to go back to.
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, _| handled = s.go_back());
    assert!(!handled);
}

#[test]
fn android_back_gesture_drives_the_real_app() {
    let mut rt = real_app("note-arch", MOBILE);
    rt.update(|s, _| s.open_sync_modal());
    settle(&mut rt);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    assert!(!rt.state.sync_modal_open);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    assert!(!rt.back_gesture(BackGestureEvent::Cancelled));
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    assert!(!rt.back_gesture(BackGestureEvent::Committed));
}

#[test]
fn mobile_text_is_readable_at_arms_length() {
    let small = |rt: &Rt| -> Vec<_> {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| Some((e.text?, e.text_style?.size)))
            .filter(|(_, size)| *size < 12.0)
            .collect()
    };
    for note in ["list-market", "note-arch"] {
        let mut rt = demo(note, MOBILE);
        assert_eq!(small(&rt), [], "{note}");
        for block in blocks(&rt).iter().filter(|b| matches!(b.block_type.as_str(), "todo" | "paragraph")) {
            let done = note == "list-market" && block.checked;
            if !done {
                let field = element(&rt, &block_input_key(&block.id));
                assert_eq!(field.text_style.unwrap().size, 18.0);
            }
        }
        rt.update(|s, _| s.mobile_pane = MobilePane::List);
        settle(&mut rt);
        assert_eq!(small(&rt), [], "sidebar");
        rt.update(|s, _| s.open_palette(None));
        settle(&mut rt);
        assert_eq!(small(&rt), [], "palette");
        rt.update(|s, _| s.open_sync_modal());
        settle(&mut rt);
        assert_eq!(small(&rt), [], "sync");
    }
}

#[test]
fn completed_actions_have_room_between_them_on_mobile() {
    let rt = demo("list-market", MOBILE);
    let (uncheck, clear) = (element(&rt, "btn-uncheck-all").rect, element(&rt, "btn-clear-completed").rect);
    assert!((clear[0] - (uncheck[0] + uncheck[2]) - 12.0).abs() < 0.6, "{uncheck:?} {clear:?}");
    assert!(on_screen(&rt, "Clear"));
}

// --- Layout, sync and tokens -------------------------------------------------------------

#[test]
fn headers_and_titles_line_up() {
    let mut rt = demo("note-arch", DESKTOP);
    let (side, bar) = (element(&rt, "sidebar-header").rect, element(&rt, "editor-toolbar").rect);
    assert_eq!((side[1], side[3]), (bar[1], bar[3]));
    assert_eq!(bar[3], 46.0);
    for size in [DESKTOP, MOBILE] {
        let first_top = |id: &str| {
            let rt = demo(id, size);
            let key = if rt.state.active_is_list() {
                "note-title-input".to_string()
            } else {
                block_input_key(&blocks(&rt)[0].id)
            };
            element(&rt, &key).rect[..2].to_vec()
        };
        assert_eq!(first_top("list-release"), first_top("note-coffee"));
    }
    assert!(rt.duplicate_keys().is_empty());
    rt.update(|s, _| s.select_note("list-market"));
    settle(&mut rt);
    assert!(rt.duplicate_keys().is_empty());
}

#[test]
fn pairing_uri_stays_masked_and_needs_both_fields() {
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, _| {
        s.open_sync_modal();
        s.sync_url_edit = TextEdit::new("https://sync.example.com");
        s.sync_token_edit = TextEdit::new("");
    });
    settle(&mut rt);
    assert!(element(&rt, "btn-copy-pairing-uri").disabled);
    click(&mut rt, "btn-copy-pairing-uri");
    assert!(rt.take_copy_request().is_none());

    rt.update(|s, _| s.sync_token_edit = TextEdit::new("secret-token"));
    settle(&mut rt);
    let leaks = |rt: &Rt| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains("secret-token")))
    };
    assert!(!leaks(&rt));
    click(&mut rt, "btn-copy-pairing-uri");
    assert!(rt.take_copy_request().is_some());
    click(&mut rt, "btn-reveal-token");
    assert!(leaks(&rt));
}

#[test]
fn sync_modal_fits_above_the_keyboard() {
    let mut rt = demo("note-arch", MOBILE);
    rt.set_keyboard_inset(420.0);
    rt.update(|s, _| s.open_sync_modal());
    finish_animations(&mut rt);
    let dialog = element(&rt, "sync-modal-dialog").rect;
    assert!(dialog[1] >= 0.0 && dialog[1] + dialog[3] <= MOBILE.1 - 420.0, "{dialog:?}");
    let save = element(&rt, "btn-sync-save").rect;
    assert!(save[1] + save[3] <= dialog[1] + dialog[3]);
}

#[test]
fn sync_form_errors_outlive_worker_updates() {
    let core = Arc::new(crate::bridge::InMemoryCore::new_empty());
    let mut rt = runtime(AppState::with_core_opts(core, true, true), DESKTOP);
    rt.update(|s, _| s.open_sync_modal());
    settle(&mut rt);
    let footer = element(&rt, "btn-sync-now").rect;
    click(&mut rt, "btn-sync-now");
    let error = "Enter a server URL and bearer token first";
    assert_eq!(rt.state.sync_form_error.as_deref(), Some(error));
    assert!(rt.state.toast.is_none(), "nothing was saved");
    assert_eq!(element(&rt, "btn-sync-now").rect, footer, "nothing moves");

    // The worker's status replaces the modal's status line, never the form error.
    rt.update(|s, tx| {
        s.sync_status = SyncStatus::Syncing;
        assert!(s.poll_frame(1.0, tx));
        assert_ne!(s.sync_status, SyncStatus::Syncing);
    });
    settle(&mut rt);
    assert!(on_screen(&rt, error));

    // Editing a field clears it, and so does closing.
    click(&mut rt, "sync-url-input");
    type_text(&mut rt, "h");
    assert_eq!(rt.state.sync_form_error, None);
    click(&mut rt, "btn-apply-pairing-uri");
    assert!(rt.state.sync_form_error.is_some());
    press(&mut rt, Key::Escape);
    rt.update(|s, _| s.open_sync_modal());
    assert_eq!(rt.state.sync_form_error, None);
}

#[test]
fn theme_follows_the_system_until_picked_then_persists() {
    let dir = std::env::temp_dir().join(format!("blood-notes-prefs-{}", std::process::id()));
    let path = dir.join("prefs.json");
    let launch = |system_dark: bool| {
        let mut state = AppState::new_empty_for_test();
        state.attach_prefs(&path);
        let mut rt = Runtime::new(state, view, DESKTOP, Env::new(system_dark, 1.0));
        settle(&mut rt);
        rt
    };
    assert!(launch(true).state.is_dark());
    let mut rt = launch(false);
    assert!(!rt.state.is_dark());
    rt.set_system_dark(true);
    settle(&mut rt);
    assert!(rt.state.is_dark());
    assert!(!path.exists(), "only a choice is saved");
    click(&mut rt, "footer-theme-btn");
    assert!(!rt.state.is_dark());
    assert!(!launch(true).state.is_dark(), "the choice beats the system");
    let _ = std::fs::remove_dir_all(dir);
}

/// Composites translucent `top` over opaque `bottom` in sRGB like the renderer.
fn composite(top: Color, bottom: Color) -> Color {
    let encode = |v: f32| {
        if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    };
    let decode = |v: f32| {
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let mix = |t: f32, b: f32| decode(encode(t) * top.a + encode(b) * (1.0 - top.a));
    Color {
        r: mix(top.r, bottom.r),
        g: mix(top.g, bottom.g),
        b: mix(top.b, bottom.b),
        a: 1.0,
    }
}

/// WCAG contrast of `top` drawn over an opaque `bottom`, blended in sRGB like the renderer.
fn contrast(top: Color, bottom: Color) -> f32 {
    let blended = composite(top, bottom);
    let luminance = |c: Color| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    let x = luminance(blended);
    let y = luminance(bottom);
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[test]
fn tokens_meet_contrast_minimums() {
    let light = Palette::light();
    for (bg, least) in [(light.surface_hover, 5.0), (light.surface, 5.5), (light.canvas, 6.0)] {
        assert!(contrast(light.ink_subtle, bg) >= least);
    }
    for t in [Palette::light(), Palette::dark()] {
        assert!(contrast(t.checkbox_border, t.canvas) >= 3.0, "dark: {}", t.dark);
        for bg in [t.canvas, t.sidebar, t.modal_bg, t.surface] {
            assert!(contrast(t.ink_subtle, bg) >= 4.5, "dark: {}", t.dark);
            let destructive_bg = composite(t.accent_red_soft, bg);
            assert!(
                contrast(t.destructive_hover_text, destructive_bg) >= 4.5,
                "destructive hover contrast failed for dark: {}",
                t.dark
            );
        }
        assert!(contrast(t.ink_muted, t.surface_hover) >= 4.5, "dark: {}", t.dark);
        assert!(contrast(t.error_text, t.modal_bg) >= 4.5, "dark: {}", t.dark);
    }
}

#[test]
fn selecting_offscreen_tag_reveals_sidebar_and_its_chip() {
    // Desktop: collapse sidebar, pick `#home` via palette -> sidebar opens and `#home` chip shows
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, _| s.sidebar_open = false);
    settle(&mut rt);
    rt.update(|s, tx| {
        s.open_palette(Some(tx));
        s.palette_edit = TextEdit::new("home");
        s.on_palette_query_changed();
    });
    settle(&mut rt);
    let home_entry = rt
        .state
        .palette_entries
        .iter()
        .find(|e| matches!(e, PaletteEntry::Tag(t) if t.tag == "home"))
        .cloned()
        .expect("#home tag entry in palette");
    rt.update(|s, tx| s.execute_palette_entry(home_entry, tx));
    settle(&mut rt);
    assert!(rt.state.sidebar_open, "selecting tag must reveal collapsed desktop sidebar");
    assert_eq!(rt.state.selected_tag.as_deref(), Some("home"));
    let chip = element(&rt, "active-tag-chip").rect;
    assert!(on_screen(&rt, "#home"));
    assert!(chip[0] >= 0.0 && chip[0] + chip[2] <= SIDEBAR_WIDTH, "desktop #home chip off-screen: {chip:?}");

    // Mobile: tapping `#home` inside an open note opens the list with its `#home` chip
    let mut mrt = demo("list-market", MOBILE);
    mrt.update(|s, _| s.filter_by_note_tag("home"));
    settle(&mut mrt);
    assert_eq!(mrt.state.mobile_pane, MobilePane::List);
    let chip = element(&mrt, "active-tag-chip").rect;
    assert!(chip[0] >= 0.0 && chip[0] + chip[2] <= MOBILE.0 - 20.0, "mobile #home chip clipped: {chip:?}");
}

#[test]
fn to_list_and_uncheck_all_offer_full_undo() {
    let mut rt = demo("note-arch", DESKTOP);
    let orig_types: Vec<(String, String)> = blocks(&rt)
        .iter()
        .map(|b| (b.id.clone(), b.block_type.clone()))
        .collect();
    click_overflow(&mut rt, "btn-convert-kind");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");
    assert!(rt.find("btn-toast-undo").is_some(), "To List should offer Undo");
    click(&mut rt, "btn-toast-undo");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "note");
    let restored_types: Vec<(String, String)> = blocks(&rt)
        .iter()
        .map(|b| (b.id.clone(), b.block_type.clone()))
        .collect();
    assert_eq!(restored_types, orig_types, "Undo must restore original block types");

    // Uncheck all also offers Undo
    let mut lrt = demo("list-market", DESKTOP);
    let before_done = lrt.state.active_note.as_ref().unwrap().todo_done;
    assert!(before_done > 0);
    click(&mut lrt, "btn-uncheck-all");
    assert_eq!(lrt.state.active_note.as_ref().unwrap().todo_done, 0);
    assert!(lrt.find("btn-toast-undo").is_some(), "Uncheck all should offer Undo");
    click(&mut lrt, "btn-toast-undo");
    assert_eq!(lrt.state.active_note.as_ref().unwrap().todo_done, before_done);
}

#[test]
fn to_list_undo_preserves_subsequent_edits() {
    let mut rt = demo("note-arch", DESKTOP);
    let para_id = blocks(&rt)
        .iter()
        .find(|b| b.block_type == "paragraph")
        .unwrap()
        .id
        .clone();
    click_overflow(&mut rt, "btn-convert-kind");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");
    rt.update(|s, tx| {
        s.block_edits
            .insert(para_id.clone(), TextEdit::new("Edited after conversion"));
        s.on_block_changed(&para_id, tx);
    });
    settle(&mut rt);
    click(&mut rt, "btn-toast-undo");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "note");
    let restored = blocks(&rt).iter().find(|b| b.id == para_id).unwrap().clone();
    assert_eq!(restored.block_type, "paragraph");
    assert_eq!(restored.content, "Edited after conversion");
}

#[test]
fn backspace_merge_does_not_show_delete_toast() {
    let mut rt = demo("note-arch", DESKTOP);
    let paras: Vec<String> = blocks(&rt)
        .iter()
        .filter(|b| b.block_type == "paragraph")
        .map(|b| b.id.clone())
        .collect();
    assert!(paras.len() >= 2);
    // Focus second paragraph at offset 0 and press Backspace to merge upward
    let second_id = paras[1].clone();
    rt.update(|s, tx| {
        s.focused_block_id = Some(second_id.clone());
        if let Some(ed) = s.block_edits.get_mut(&second_id) {
            ed.set_caret(0);
        }
        s.on_block_backspace(&second_id, tx);
    });
    settle(&mut rt);
    assert!(
        rt.state.toast.is_none(),
        "merging blocks on Backspace must not show an Item removed toast"
    );
}

#[test]
fn mobile_undo_toast_clears_editing_dock() {
    let mut rt = demo("list-market", MOBILE);
    let open_ids: Vec<String> = blocks(&rt)
        .iter()
        .filter(|b| b.block_type == "todo" && !b.checked)
        .map(|b| b.id.clone())
        .collect();
    assert!(open_ids.len() >= 2);
    // Delete item 0 -> shows Undo toast, then focus item 1 -> opens mobile editing dock
    rt.update(|s, _| s.delete_block_by_id(&open_ids[0]));
    settle(&mut rt);
    assert!(rt.find("btn-toast-undo").is_some());
    rt.update(|s, _| s.on_block_focus(&open_ids[1], true));
    settle(&mut rt);
    let toast = element(&rt, "btn-toast-undo").rect;
    let dock_ctrl = element(&rt, &format!("todo-del-{}", open_ids[1])).rect;
    assert!(
        toast[1] + toast[3] <= dock_ctrl[1],
        "mobile Undo toast ({toast:?}) must not overlap mobile editing dock ({dock_ctrl:?})"
    );
}

// --- Text height -------------------------------------------------------------------------

fn sentences(count: usize) -> String {
    vec!["The quick brown fox jumps over the lazy dog again."; count].join(" ")
}

#[test]
fn long_text_grows_without_a_cap_and_only_the_page_scrolls() {
    let long = sentences(60);
    for kind in ["note", "list"] {
        let block = if kind == "list" { "todo" } else { "paragraph" };
        let mut rt = note_with(&[(block, &long)], kind);
        rt.update(|s, tx| {
            s.title_edit = TextEdit::new(sentences(12));
            s.on_title_changed(tx);
        });
        settle(&mut rt);
        let id = blocks(&rt)[0].id.clone();
        let text = element(&rt, &block_input_key(&id)).rect[3];
        assert!(text > 20.0 * 22.5, "{kind} text is {text}pt tall");
        if kind == "list" {
            let title = element(&rt, "note-title-input").rect[3];
            assert!(title > 4.0 * 30.0, "{kind} title is {title}pt tall");
        }

        // The auto-growing field used to sit in a viewport of its own, keyed `scroll`.
        assert!(rt.find("scroll").is_none(), "{kind} has a nested scroller");
        assert!(rt.scroll_max_f64(&scroll_key(&rt)).unwrap().1 > 0.0, "{kind} page scrolls");
    }
}

fn scroll_key(rt: &Rt) -> String {
    let note = rt.state.active_note.as_ref().unwrap();
    let view = if note.kind == "list" { "todo-list" } else { "editor" };
    format!("{view}-scroll-{}-{}", note.id, rt.state.opened)
}

fn offset(rt: &Rt, key: &str) -> f64 {
    rt.scroll_offset_f64(key).map_or(0.0, |(_, y)| y)
}

/// Turns the wheel over the middle of `key`.
fn wheel(rt: &mut Rt, key: &str, dy: f32) {
    let r = element(rt, key).rect;
    rt.wheel(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0, dy);
    finish_animations(rt);
}

#[test]
fn every_note_opens_at_its_top() {
    let mut rt = note_with(&[("paragraph", &sentences(90))], "note");
    let first = rt.state.active_note.as_ref().unwrap().id.clone();
    let second = rt.state.core.create_note(
        "Other",
        "note",
        Some(vec![NewBlockInput::paragraph(sentences(90))]),
        false,
    );
    let second = second.unwrap().id;
    let key = scroll_key(&rt);
    wheel(&mut rt, &key, -900.0);
    let moved = offset(&rt, &key).abs();
    assert!(moved > 300.0, "scrolled {moved}");

    rt.update(|s, _| s.select_note(&second));
    settle(&mut rt);
    assert_eq!(offset(&rt, &scroll_key(&rt)), 0.0);
    rt.update(|s, _| s.select_note(&first));
    settle(&mut rt);
    assert_eq!(offset(&rt, &scroll_key(&rt)), 0.0);
}

#[test]
fn back_returns_to_the_same_place_in_a_long_mobile_list() {
    let state = AppState::new_empty_for_test();
    for i in 0..40 {
        let line = vec![NewBlockInput::paragraph("text")];
        state.core.create_note(&format!("Note {i}"), "note", Some(line), false).unwrap();
    }
    let mut rt = runtime(state, MOBILE);
    rt.update(|s, _| {
        s.refresh_lists();
        s.mobile_pane = MobilePane::List;
    });
    settle(&mut rt);
    wheel(&mut rt, "note-list-scroll", -1200.0);
    let before = offset(&rt, "note-list-scroll");
    assert!(before.abs() > 300.0, "{before}");

    let view = element(&rt, "note-list-scroll").rect;
    let row = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key.as_deref().is_some_and(|k| k.starts_with("note-item-"))
                && e.rect[1] > view[1] + view[3] / 2.0
        })
        .and_then(|e| e.key)
        .unwrap();
    click(&mut rt, &row);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    assert!(element(&rt, "editor-pane").rect[3] > 400.0);
    click(&mut rt, "mobile-back-btn");
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    finish_animations(&mut rt);
    assert_eq!(offset(&rt, "note-list-scroll"), before);
}

// --- Pairing -----------------------------------------------------------------------------

const LINK: &str = "bloodnotes://pair?url=https%3A%2F%2Fnew.example.com%3A8443&token=new-token";

#[test]
fn a_pairing_link_changes_nothing_until_it_is_confirmed() {
    let mut rt = demo("note-arch", DESKTOP);
    rt.update(|s, _| s.handle_open_url(LINK));
    settle(&mut rt);
    let current = rt.state.sync_config.server_url.clone();
    let host = current.trim_start_matches("https://").to_string();
    let (saved, status) = (rt.state.core.sync_get_config().unwrap(), rt.state.sync_status.clone());
    assert!(rt.state.sync_modal_open);
    assert!(!host.is_empty());
    assert_eq!(
        element(&rt, "pair-confirm-prompt").text.unwrap(),
        format!("Replace {host} with new.example.com:8443?")
    );
    assert!(rt.find("btn-sync-now").is_none());
    assert_eq!(saved.server_url, current);

    // Neither Cancel, Escape nor another link agrees.
    click(&mut rt, "btn-pair-cancel");
    assert!(!rt.state.sync_modal_open);
    rt.update(|s, _| {
        s.handle_open_url(LINK);
        s.handle_open_url(LINK);
        s.go_back();
    });
    settle(&mut rt);
    assert!(rt.state.pending_pair.is_none());
    assert_eq!(rt.state.core.sync_get_config().unwrap(), saved);
    assert_eq!(rt.state.sync_status, status);

    rt.update(|s, _| s.handle_open_url(LINK));
    settle(&mut rt);
    click(&mut rt, "btn-pair-confirm");
    let saved = rt.state.core.sync_get_config().unwrap();
    assert_eq!(saved.server_url, "https://new.example.com:8443");
    assert_eq!(saved.auth_token, "new-token");

    // A bad link says so and saves nothing.
    rt.update(|s, _| s.handle_open_url("bloodnotes://pair?url=ftp://bad&token=x"));
    settle(&mut rt);
    assert!(rt.find("sync-form-error").is_some() && rt.find("btn-pair-confirm").is_none());
    assert_eq!(rt.state.core.sync_get_config().unwrap(), saved);
}

#[test]
fn a_pairing_prompt_names_the_real_host() {
    let mut state = AppState::new_empty_for_test();
    let prompt = |state: &mut AppState, url: &str| {
        state.handle_open_url(&crate::sync_worker::format_pairing_uri(url, "t"));
        state.pending_pair_prompt().unwrap()
    };
    assert_eq!(
        prompt(&mut state, "https://a.example/path"),
        ("Pair with a.example?".to_string(), "Pair")
    );
    // What comes before an `@` is only a user name.
    assert_eq!(
        prompt(&mut state, "https://sync.good.com@evil.example/").0,
        "Pair with evil.example?"
    );
    state.confirm_pending_pair();
    assert_eq!(
        prompt(&mut state, "https://evil.example/"),
        ("Replace the saved token for evil.example?".to_string(), "Replace")
    );
}

#[test]
fn save_and_sync_now_use_a_pasted_pairing_uri_and_enter_saves() {
    for button in ["btn-sync-save", "btn-sync-now"] {
        let mut rt = runtime(AppState::new_empty_for_test(), DESKTOP);
        rt.update(|s, _| s.open_sync_modal());
        settle(&mut rt);
        click(&mut rt, "sync-pair-input");
        rt.paste(LINK);
        settle(&mut rt);
        click(&mut rt, button);
        let saved = rt.state.core.sync_get_config().unwrap();
        assert_eq!(saved.server_url, "https://new.example.com:8443", "{button}");
        assert_eq!(saved.auth_token, "new-token", "{button}");
        assert_eq!(rt.state.sync_form_error, None, "{button}");
    }
    for field in ["sync-url-input", "sync-token-input"] {
        let mut rt = runtime(AppState::new_empty_for_test(), DESKTOP);
        rt.update(|s, _| {
            s.open_sync_modal();
            s.sync_url_edit = TextEdit::new("https://typed.example.com");
            s.sync_token_edit = TextEdit::new("typed");
        });
        settle(&mut rt);
        click(&mut rt, field);
        assert_eq!(focused(&rt), field);
        press(&mut rt, Key::Enter);
        let saved = rt.state.core.sync_get_config().unwrap();
        assert_eq!(saved.server_url, "https://typed.example.com", "{field}");
    }
}

// --- Temporary sessions and failed writes ------------------------------------------------

#[test]
fn a_temporary_session_is_empty_says_so_and_never_claims_to_sync() {
    // What startup does when the core can't open.
    let startup = crate::bridge::open_core_at(None, "/nonexistent/notes.db");
    assert!(startup.is_temporary && !startup.is_demo);
    assert!(startup.core.list_notes(&Default::default()).unwrap().is_empty());

    let mut rt = runtime(AppState::new_temporary(), DESKTOP);
    let bar = "Temporary session · Changes won't be saved";
    assert!(rt.state.notes.is_empty());
    assert!(on_screen(&rt, bar));
    assert!(rt.find("btn-temporary-copy").is_none(), "nothing to copy yet");
    rt.update(|s, tx| s.create_new_note("note", Some(tx)));
    settle(&mut rt);
    type_text(&mut rt, "Keep me");
    for _ in 0..3 {
        press(&mut rt, Key::Escape);
    }
    assert!(on_screen(&rt, bar), "it can't be dismissed");
    click(&mut rt, "btn-temporary-copy");
    assert!(rt.take_copy_request().unwrap().contains("Keep me"));

    // No way of asking to sync gets as far as "Synced".
    rt.update(|s, _| {
        s.handle_open_url(LINK);
        assert!(s.pending_pair.is_none());
        s.sync_pair_edit = TextEdit::new(LINK);
        s.trigger_sync_now();
        s.save_sync_config();
        s.apply_pasted_pairing_uri();
        s.sync_pair_edit = TextEdit::new("");
        s.sync_url_edit = TextEdit::new("https://sync.example.com");
        s.sync_token_edit = TextEdit::new("token");
        s.trigger_sync_now();
        assert!(s.sync_form_error.is_some());
    });
    settle(&mut rt);
    assert_eq!(rt.state.sync_status, SyncStatus::Unconfigured);
    assert_eq!(rt.state.core.sync_get_config().unwrap().server_url, "");
    rt.update(|s, _| s.sync_status = SyncStatus::Synced { last_sync_ms: 1, server_seq: 1 });
    settle(&mut rt);
    let shown: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(!shown.iter().any(|t| t.starts_with("Synced")), "{shown:?}");
    assert!(on_screen(&rt, "Not saved"));
}

/// An in-memory core whose named operations fail.
struct FailingCore {
    inner: InMemoryCore,
    failing: Mutex<Vec<&'static str>>,
}

impl CoreClient for FailingCore {
    fn backend_name(&self) -> &'static str {
        "failing"
    }

    fn call_raw(&self, req: &str) -> Result<String, String> {
        let op: serde_json::Value = serde_json::from_str(req).unwrap();
        if self.failing.lock().unwrap().iter().any(|f| op["op"] == *f) {
            return Err("disk full".to_string());
        }
        self.inner.call_raw(req)
    }
}

/// A note of `lines` on a core that can be told to fail.
fn failing_note(lines: &[&str]) -> (Rt, Arc<FailingCore>) {
    let core = Arc::new(FailingCore {
        inner: InMemoryCore::new_empty(),
        failing: Mutex::default(),
    });
    let lines = lines.iter().map(|l| NewBlockInput::paragraph(*l)).collect();
    core.create_note("Test", "note", Some(lines), false).unwrap();
    let state = AppState::with_core(core.clone(), true);
    (runtime(state, DESKTOP), core)
}

fn stored(core: &FailingCore, rt: &Rt) -> Vec<String> {
    let id = &rt.state.active_note.as_ref().unwrap().id;
    let note = core.inner.get_note(id).unwrap();
    note.blocks.into_iter().map(|b| b.content).collect()
}

#[test]
fn unsaved_text_is_kept_shown_and_saved_once_the_core_recovers() {
    let (mut rt, core) = failing_note(&["Hello"]);
    *core.failing.lock().unwrap() = vec!["upsert_block", "update_note_meta"];
    focus_block(&mut rt, 0, 5);
    type_text(&mut rt, " world");
    rt.update(|s, _| s.flush_pending_edits());
    finish_animations(&mut rt);
    assert_eq!(rt.state.save_error.as_deref(), Some("disk full"));
    assert!(rt.find("save-error-bar").is_some());
    assert_eq!(stored(&core, &rt), ["Hello"]);

    // Another note and back: the unsaved edit is still there. So is a copy of it.
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let other = core.inner.create_note("Other", "note", None, false).unwrap().id;
    rt.update(|s, tx| {
        s.select_note(&other);
        s.select_note(&id);
        s.export_active_markdown(tx);
    });
    settle(&mut rt);
    assert_eq!(contents(&rt), ["Hello world"]);
    let copied = rt.take_copy_request().unwrap();
    assert!(copied.contains("Hello world"), "{copied:?}");

    core.failing.lock().unwrap().clear();
    click(&mut rt, "btn-save-retry");
    assert_eq!(rt.state.save_error, None);
    assert!(rt.find("save-error-bar").is_none());
    assert_eq!(stored(&core, &rt), ["Hello world"]);
    assert_eq!(core.inner.get_note(&id).unwrap().title, "Hello world");
}

#[test]
fn a_failed_split_or_merge_never_drops_text() {
    // Whichever write fails, both the screen and the core still have every word once.
    for op in ["upsert_block", "delete_block"] {
        let (mut rt, core) = failing_note(&["One two", "three"]);
        let before = ["One two", "three"];
        *core.failing.lock().unwrap() = vec![op];
        focus_block(&mut rt, 1, 0);
        press(&mut rt, Key::Backspace);
        assert_eq!(contents(&rt).concat(), before.concat(), "{op} merge");
        if op == "upsert_block" {
            focus_block(&mut rt, 0, 3);
            press(&mut rt, Key::Enter);
            assert_eq!(contents(&rt), before, "{op} split");
            assert!(rt.state.toast.is_some());
        }
        assert_eq!(stored(&core, &rt).concat(), before.concat(), "{op}");
    }

    // Text that isn't saved yet doesn't move between blocks either.
    let (mut rt, core) = failing_note(&["One", "two"]);
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_block(&mut rt, 0, 3);
    type_text(&mut rt, "!");
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["One!", "two"]);
    core.failing.lock().unwrap().clear();
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["One!", "", "two"]);
    assert_eq!(stored(&core, &rt), ["One!", "", "two"]);
}

// --- Dividers and the soft keyboard ------------------------------------------------------

#[test]
fn backspace_right_after_making_a_divider_deletes_it() {
    for typed in ["---", "/Divider"] {
        let mut rt = note_with(&[("paragraph", "Above"), ("paragraph", "")], "note");
        focus_block(&mut rt, 1, 0);
        type_text(&mut rt, typed);
        if typed.starts_with('/') {
            press(&mut rt, Key::Enter);
        }
        assert_eq!(blocks(&rt)[1].block_type, "divider", "{typed}");
        assert_eq!(blocks(&rt).len(), 3);
        let line = focused(&rt);
        press(&mut rt, Key::Backspace);
        let types: Vec<_> = blocks(&rt).iter().map(|b| b.block_type.as_str()).collect();
        assert_eq!(types, ["paragraph", "paragraph"], "{typed}");
        assert_eq!(focused(&rt), line);
    }
}

#[test]
fn a_tap_on_a_mobile_divider_shows_its_delete_button() {
    for kind in ["note", "list"] {
        let mut rt = note_with(&[("paragraph", "Above"), ("divider", ""), ("todo", "Below")], kind);
        rt.set_viewport(MOBILE, 2.0);
        settle(&mut rt);
        let id = blocks(&rt)[1].id.clone();
        let row = if kind == "list" { format!("todo-row-{id}") } else { format!("block-row-{id}") };
        let delete = format!("divider-del-{id}");
        assert!(rt.find(&delete).is_none());
        click(&mut rt, &row);
        let rect = element(&rt, &delete).rect;
        assert!(rect[2] >= 44.0 && rect[3] >= 44.0, "{rect:?}");
        click(&mut rt, &row);
        assert!(rt.find(&delete).is_none(), "a second tap hides it");
        click(&mut rt, &row);
        click(&mut rt, &delete);
        assert_eq!(contents(&rt), ["Above", "Below"], "{kind}");
    }
}

#[test]
fn the_slash_menu_flips_above_its_line_over_a_soft_keyboard() {
    for simulated in [false, true] {
        let mut lines = vec![("paragraph", "Line"); 11];
        lines[10].1 = "";
        let mut rt = note_with(&lines, "note");
        rt.set_viewport(MOBILE, 2.0);
        let last = focus_block(&mut rt, 10, 0);
        type_text(&mut rt, "/");
        finish_animations(&mut rt);
        let line = element(&rt, &block_input_key(&last)).rect;
        let menu = element(&rt, "slash-menu").rect;
        assert!(menu[1] >= line[1] + line[3], "below the line with room there: {menu:?}");

        if simulated {
            rt.update(|s, _| s.simulated_keyboard_inset = 330.0);
        } else {
            rt.set_keyboard_inset(330.0);
        }
        finish_animations(&mut rt);
        let line = element(&rt, &block_input_key(&last)).rect;
        let menu = element(&rt, "slash-menu").rect;
        assert!(menu[1] + menu[3] <= line[1] + 0.5, "above it: {menu:?} {line:?}");
        assert!(menu[1] >= 0.0 && menu[1] + menu[3] <= MOBILE.1 - 330.0, "{menu:?}");
    }
}

// --- Pasting lines -----------------------------------------------------------------------

#[test]
fn pasted_lines_become_items_in_quick_add() {
    for size in [DESKTOP, MOBILE] {
        let mut rt = note_with(&[("todo", "First")], "list");
        rt.set_viewport(size, 2.0);
        settle(&mut rt);
        click(&mut rt, "quick-add-input");
        rt.paste("- Milk\n\n  - [ ] Eggs  \r\n• Bread\n");
        settle(&mut rt);
        assert_eq!(contents(&rt), ["First", "Milk", "Eggs", "Bread"]);
        assert_eq!(rt.state.quick_add_edit.text, "");
        assert_eq!(focused(&rt), "quick-add-input");
    }
    // One line keeps what it says, and Add splits lines too.
    let mut rt = note_with(&[], "list");
    rt.update(|s, tx| {
        s.quick_add_edit = TextEdit::new("- 5 degrees");
        s.add_quick_todo(tx);
        s.quick_add_edit = TextEdit::new("one\n \ntwo");
        s.add_quick_todo(tx);
    });
    assert_eq!(contents(&rt), ["- 5 degrees", "one", "two"]);
}

#[test]
fn pasted_lines_become_blocks_in_a_note() {
    let mut rt = note_with(&[("paragraph", ""), ("paragraph", "After")], "note");
    focus_block(&mut rt, 0, 0);
    rt.paste("# Title\n## Part\n### Small\n- bullet\n1. first\n[] open\n[x] done\n> said\n---\nplain");
    settle(&mut rt);
    let got: Vec<_> = blocks(&rt)
        .iter()
        .map(|b| (b.block_type.as_str(), b.content.as_str(), b.checked))
        .collect();
    assert_eq!(
        got,
        [
            ("h1", "Title", false),
            ("h2", "Part", false),
            ("h3", "Small", false),
            ("bullet", "bullet", false),
            ("numbered", "first", false),
            ("todo", "open", false),
            ("todo", "done", true),
            ("quote", "said", false),
            ("divider", "", false),
            ("paragraph", "plain", false),
            ("paragraph", "After", false),
        ]
    );
    let last = blocks(&rt)[9].id.clone();
    assert_eq!(focused(&rt), block_input_key(&last));
    assert_eq!(caret(&rt, &last), (5, 5));
    // One step takes the whole paste back.
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["", "After"]);

    // In the middle of a heading: the first line joins it, the rest of it follows the last.
    let mut rt = note_with(&[("h1", "Big news")], "note");
    focus_block(&mut rt, 0, 4);
    rt.paste("bad\nand good ");
    settle(&mut rt);
    let got: Vec<_> = blocks(&rt).iter().map(|b| (b.block_type.as_str(), b.content.as_str())).collect();
    assert_eq!(got, [("h1", "Big bad"), ("paragraph", "and good news")]);

    // Lists make items of plain lines; code keeps its lines, as does a typed line break.
    let mut rt = note_with(&[("todo", "a")], "list");
    focus_block(&mut rt, 0, 1);
    rt.paste("b\nc\n- d");
    settle(&mut rt);
    assert_eq!(contents(&rt), ["ab", "c", "d"]);
    assert!(blocks(&rt).iter().all(|b| b.block_type == "todo"));
    let mut rt = note_with(&[("code", "x"), ("paragraph", "p")], "note");
    focus_block(&mut rt, 0, 1);
    rt.paste("\n# y");
    settle(&mut rt);
    focus_block(&mut rt, 1, 1);
    press_mods(&mut rt, Key::Enter, Mods { shift: true, ..Mods::NONE });
    type_text(&mut rt, "q");
    assert_eq!(contents(&rt), ["x\n# y", "p\nq"]);
}

// --- Undo --------------------------------------------------------------------------------

#[test]
fn undo_goes_back_step_by_step_whatever_the_toasts_said() {
    let lines = [("todo", "a", 0), ("todo", "b", 0), ("todo", "c", 0)];
    let mut rt = real_app_with(state_with(&lines, "list"), DESKTOP);
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    rt.update(|s, tx| {
        s.delete_block_by_id(&ids[0]);
        s.delete_block_by_id(&ids[1]);
        s.export_active_markdown(tx);
    });
    settle(&mut rt);
    assert_eq!(contents(&rt), ["c"]);
    assert!(rt.state.toast.as_ref().unwrap().undo.is_none(), "only information");
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["b", "c"]);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["a", "b", "c"]);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["a", "b", "c"], "nothing left");

    // The toast's own button takes its step off the stack, so `⌘Z` can't run it twice.
    rt.update(|s, _| {
        s.delete_block_by_id(&ids[0]);
        s.delete_block_by_id(&ids[1]);
    });
    settle(&mut rt);
    click(&mut rt, "btn-toast-undo");
    assert_eq!(contents(&rt), ["b", "c"]);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["a", "b", "c"]);
    assert!(rt.state.undo_stack.is_empty());

    for _ in 0..crate::state::MAX_UNDO_STEPS + 5 {
        rt.update(|s, _| {
            s.delete_block_by_id(&ids[0]);
            s.toast = None;
            let undo = s.undo_stack.last().cloned();
            assert!(undo.is_some());
            s.core.toggle_todo(&ids[0], None).ok();
            s.core
                .upsert_block(&crate::bridge::UpsertBlockParams {
                    note_id: s.active_note.as_ref().unwrap().id.clone(),
                    id: Some(ids[0].clone()),
                    position: None,
                    block_type: "todo".into(),
                    content: "a".into(),
                    checked: None,
                    indent: None,
                    props_json: None,
                })
                .unwrap();
            s.reload_active_note_preserve_edits();
        });
    }
    assert_eq!(rt.state.undo_stack.len(), crate::state::MAX_UNDO_STEPS);
}

#[test]
fn undo_takes_back_typing_first_then_the_split_and_the_trash() {
    let mut rt = real_app("note-coffee", DESKTOP);
    rt.update(|s, _| s.trash_active());
    settle(&mut rt);
    rt.update(|s, _| s.select_note("note-arch"));
    settle(&mut rt);
    let before = contents(&rt);
    focus_block(&mut rt, 0, 4);
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "x");
    assert_eq!(contents(&rt).len(), before.len() + 1);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt).len(), before.len() + 1, "only the typing");
    assert!(!contents(&rt)[1].starts_with('x'));
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), before);
    let first = blocks(&rt)[0].id.clone();
    assert_eq!(caret(&rt, &first), (4, 4));
    command(&mut rt, 'z', false);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-coffee");
    assert!(!rt.state.active_note.as_ref().unwrap().trashed);
}

#[test]
fn undo_reverses_a_merge_and_a_markdown_shortcut() {
    let mut rt = note_with(&[("paragraph", "One"), ("paragraph", "two")], "note");
    focus_block(&mut rt, 1, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["Onetwo"]);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["One", "two"]);

    let mut rt = note_with(&[("paragraph", "")], "note");
    focus_block(&mut rt, 0, 0);
    type_text(&mut rt, "# ");
    assert_eq!(blocks(&rt)[0].block_type, "h1");
    command(&mut rt, 'z', false);
    assert_eq!((blocks(&rt)[0].block_type.as_str(), contents(&rt)[0].as_str()), ("paragraph", "#"));
}

// --- Filters and what is open ------------------------------------------------------------

#[test]
fn a_tag_filter_never_leaves_an_unlisted_note_open() {
    let listed = |rt: &Rt| {
        let open = &rt.state.active_note.as_ref().unwrap().id;
        rt.state.notes.iter().any(|n| n.id == *open)
    };
    let mut rt = demo("note-arch", DESKTOP);
    pick_tag(&mut rt, "coffee");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-coffee");
    assert!(listed(&rt));

    // From Trash, a tag in the palette opens a live note.
    rt.update(|s, tx| {
        s.set_filter_mode(FilterMode::Trash);
        assert!(s.active_note.as_ref().unwrap().trashed);
        let tag = s.tags.iter().find(|t| t.tag == "blood").unwrap().clone();
        s.execute_palette_entry(PaletteEntry::Tag(tag), tx);
    });
    settle(&mut rt);
    assert!(listed(&rt) && !rt.state.active_note.as_ref().unwrap().trashed);

    // The counts offered are the current tab's.
    click(&mut rt, "filter-lists");
    assert_eq!(rt.state.selected_tag.as_deref(), Some("blood"));
    let shown = rt.state.notes.len() as i64;
    let count = |rt: &Rt| rt.state.filter_tags.iter().find(|t| t.tag == "blood").map(|t| t.count);
    assert_eq!(count(&rt), Some(shown));
    click(&mut rt, "filter-all");
    assert_eq!(count(&rt), Some(rt.state.notes.len() as i64));
    assert!(count(&rt) > Some(shown));
}

#[test]
fn android_back_clears_the_tag_before_leaving() {
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, _| s.filter_by_note_tag("coffee"));
    settle(&mut rt);
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    let filtered = rt.state.notes.len();
    rt.update(|s, _| assert!(s.go_back()));
    assert_eq!(rt.state.selected_tag, None);
    assert!(rt.state.notes.len() > filtered);
    assert_eq!(rt.state.mobile_pane, MobilePane::List);
    rt.update(|s, _| assert!(!s.go_back(), "now Back leaves the app"));
}

#[test]
fn blank_notes_are_reused_and_cleaned_up() {
    let mut rt = real_app("note-arch", DESKTOP);
    let all = rt.state.core.list_notes(&Default::default()).unwrap().len();
    let count = |rt: &Rt| rt.state.core.list_notes(&Default::default()).unwrap().len();
    command(&mut rt, 'n', false);
    let blank = rt.state.active_note.as_ref().unwrap().id.clone();
    command(&mut rt, 'n', false);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, blank);
    assert_eq!(
        (count(&rt), focused(&rt).as_str()),
        (all + 1, block_input_key(&blocks(&rt)[0].id).as_str())
    );

    // A list instead: the blank note goes. Leaving that untouched, so does the list.
    command(&mut rt, 'l', true);
    assert_eq!(count(&rt), all + 1);
    assert!(rt.state.core.get_note(&blank).is_err());
    click(&mut rt, "note-item-note-arch");
    assert_eq!(count(&rt), all);
    let trash = crate::bridge::ListNotesParams { trashed: Some(true), ..Default::default() };
    let trashed: Vec<_> = rt.state.core.list_notes(&trash).unwrap();
    assert_eq!(trashed.len(), 1, "only what the demo had there: {trashed:?}");

    // Anything typed keeps it.
    command(&mut rt, 'n', false);
    type_text(&mut rt, "Plan");
    click(&mut rt, "note-item-note-arch");
    assert_eq!(count(&rt), all + 1);

    // On mobile, Back leaves a blank one.
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, tx| s.create_new_note("note", Some(tx)));
    settle(&mut rt);
    click(&mut rt, "mobile-back-btn");
    assert_eq!(count(&rt), all);
}

#[test]
fn each_list_keeps_its_own_quick_add_draft() {
    let mut rt = real_app("list-market", DESKTOP);
    click(&mut rt, "quick-add-input");
    type_text(&mut rt, "Olives");
    click(&mut rt, "note-item-list-release");
    assert_eq!(rt.state.quick_add_edit.text, "");
    click(&mut rt, "quick-add-input");
    type_text(&mut rt, "Tag it");
    click(&mut rt, "note-item-list-market");
    assert_eq!(rt.state.quick_add_edit.text, "Olives");
    press(&mut rt, Key::Escape);
    click(&mut rt, "quick-add-input");
    press(&mut rt, Key::Enter);
    assert!(contents(&rt).contains(&"Olives".to_string()));
    click(&mut rt, "note-item-list-release");
    assert_eq!(rt.state.quick_add_edit.text, "Tag it");
    click(&mut rt, "note-item-list-market");
    assert_eq!(rt.state.quick_add_edit.text, "", "added, so no longer a draft");
}

// --- Keyboard ----------------------------------------------------------------------------

#[test]
fn the_palette_finds_lists_shows_the_match_and_opens_it_there() {
    let mut rt = real_app("note-arch", DESKTOP);
    for query in ["new list", "shopping"] {
        command(&mut rt, 'k', false);
        type_text(&mut rt, query);
        let found = rt.state.palette_entries.iter().any(|e| {
            matches!(e, PaletteEntry::Command { id: "new_list", label: "New List", .. })
        });
        assert!(found, "{query}");
        press(&mut rt, Key::Escape);
    }

    // A word deep in a long paragraph.
    let text = format!("{} The zanzibar route. {}", sentences(6), sentences(3));
    let lines = vec![NewBlockInput::paragraph("Intro"), NewBlockInput::paragraph(text.clone())];
    let note = rt.state.core.create_note("Trip", "note", Some(lines), false).unwrap();
    command(&mut rt, 'k', false);
    type_text(&mut rt, "Zanzibar");
    let snippet = element(&rt, "palette-snippet-0").text.unwrap();
    assert!(snippet.starts_with('…') && snippet.contains("The zanzibar route."), "{snippet}");
    let at = snippet.find("zanzibar").unwrap();
    assert!(at < 40, "the match is near the start: {snippet}");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, note.id);
    let block = &note.blocks[1].id;
    assert_eq!(focused(&rt), block_input_key(block));
    let start = text.find("zanzibar").unwrap();
    assert_eq!(caret(&rt, block), (start, start));

    // A title match has nothing to quote and opens at the start of the text.
    command(&mut rt, 'k', false);
    type_text(&mut rt, "Trip");
    assert_eq!(entry_name(&rt.state.palette_entries[0]), note.id);
    assert!(rt.find("palette-snippet-0").is_none());
    press(&mut rt, Key::Enter);
    assert_eq!(focused(&rt), block_input_key(&note.blocks[0].id));
}

#[test]
fn palette_commands_do_what_they_say() {
    let mut rt = real_app("note-arch", DESKTOP);
    let run = |rt: &mut Rt, label: &str| {
        command(rt, 'k', false);
        type_text(rt, label);
        let at = rt.state.palette_entries.iter().position(
            |e| matches!(e, PaletteEntry::Command { label: l, .. } if *l == label),
        );
        let at = at.unwrap_or_else(|| panic!("no command {label}"));
        click(rt, &format!("palette-row-{at}"));
        assert!(!rt.state.palette_open);
    };
    run(&mut rt, "Unpin Note");
    assert!(!rt.state.active_note.as_ref().unwrap().pinned);
    run(&mut rt, "Pin Note");
    assert!(rt.state.active_note.as_ref().unwrap().pinned);
    run(&mut rt, "Convert to List");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");
    run(&mut rt, "Convert to Note");
    assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "note");
    run(&mut rt, "Copy Markdown");
    assert!(rt.take_copy_request().is_some());
    run(&mut rt, "Toggle Sidebar");
    assert!(!rt.state.sidebar_open);
    run(&mut rt, "Go to Lists");
    assert!(rt.state.sidebar_open);
    assert_eq!(rt.state.filter_mode, FilterMode::Lists);
    run(&mut rt, "Go to Trash");
    assert_eq!(rt.state.filter_mode, FilterMode::Trash);
    run(&mut rt, "Go to All Notes");
    assert_eq!(rt.state.filter_mode, FilterMode::All);
    run(&mut rt, "Use System Theme");
    assert!(rt.state.follow_system_theme);
    let open = rt.state.active_note.as_ref().unwrap().id.clone();
    run(&mut rt, "Move to Trash");
    assert!(rt.state.core.get_note(&open).unwrap().trashed);
}

#[test]
fn shortcuts_walk_filter_check_and_trash() {
    let cmd = Mods { cmd: true, ..Mods::NONE };
    let walk = Mods { cmd: true, alt: true, ..Mods::NONE };
    let mut rt = real_app("note-arch", DESKTOP);
    let open = |rt: &Rt| rt.state.active_note.as_ref().unwrap().id.clone();
    let order: Vec<_> = rt.state.notes.iter().map(|n| n.id.clone()).collect();
    let at = order.iter().position(|id| *id == open(&rt)).unwrap();
    for id in &order[at + 1..] {
        press_mods(&mut rt, Key::Down, walk);
        assert_eq!(open(&rt), *id);
    }
    press_mods(&mut rt, Key::Down, walk);
    assert_eq!(open(&rt), *order.last().unwrap(), "stops at the end");
    press_mods(&mut rt, Key::Up, walk);
    assert_eq!(open(&rt), order[order.len() - 2]);

    for (ch, mode) in [('2', FilterMode::Lists), ('3', FilterMode::Trash), ('1', FilterMode::All)] {
        command(&mut rt, ch, false);
        assert_eq!(rt.state.filter_mode, mode);
    }

    // `⌘Enter` checks the to-do being edited, in a note and in a list.
    for kind in ["note", "list"] {
        let id = {
            let item = |c: &str| NewBlockInput { block_type: "todo".into(), ..NewBlockInput::paragraph(c) };
            let lines = vec![item("a"), item("b")];
            rt.state.core.create_note("Todo", kind, Some(lines), false).unwrap().id
        };
        rt.update(|s, _| {
            s.refresh_lists();
            s.select_note(&id);
        });
        settle(&mut rt);
        let first = focus_block(&mut rt, 0, 1);
        press_mods(&mut rt, Key::Enter, cmd);
        assert_eq!(contents(&rt), ["a", "b"], "{kind}: no new line");
        assert!(blocks(&rt).iter().find(|b| b.id == first).unwrap().checked, "{kind}");
        if kind == "note" {
            press_mods(&mut rt, Key::Enter, cmd);
            assert!(!blocks(&rt)[0].checked);
        } else {
            let next = blocks(&rt).iter().find(|b| !b.checked).unwrap().id.clone();
            assert_eq!(focused(&rt), block_input_key(&next), "on to the next open item");
        }

        // `⌘Backspace` belongs to the text while typing, and to the note otherwise.
        press_mods(&mut rt, Key::Backspace, cmd);
        assert_eq!(open(&rt), id);
        rt.update(|_, tx| tx.blur());
        settle(&mut rt);
        press_mods(&mut rt, Key::Backspace, cmd);
        assert!(rt.state.core.get_note(&id).unwrap().trashed, "{kind}");
        command(&mut rt, 'z', false);
        assert!(!rt.state.core.get_note(&id).unwrap().trashed, "{kind}");
    }
}

#[test]
fn arrows_and_enter_pick_a_tag() {
    let mut rt = real_app("note-arch", DESKTOP);
    click(&mut rt, "btn-tag-filter");
    assert_eq!(rt.state.tag_popover_selected, 0);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Up);
    let tag = rt.state.filter_tags[1].tag.clone();
    let fill = |rt: &Rt, i: usize| {
        element(rt, &format!("tag-pill-{}", rt.state.filter_tags[i].tag)).fill
    };
    finish_animations(&mut rt);
    assert_ne!(fill(&rt, 1), fill(&rt, 2), "the row Enter would press stands out");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected_tag, Some(tag));
    assert!(!rt.state.tag_popover_open);
    // It opens on the tag in use; Up from the first wraps to the last.
    click(&mut rt, "btn-tag-filter");
    assert_eq!(rt.state.tag_popover_selected, 1);
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Up);
    assert_eq!(rt.state.tag_popover_selected, rt.state.filter_tags.len() - 1);
}

#[test]
fn enter_in_mobile_search_opens_the_top_match() {
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, _| s.mobile_pane = MobilePane::List);
    settle(&mut rt);
    click(&mut rt, "btn-mobile-search-toggle");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.mobile_pane, MobilePane::List, "nothing searched for yet");
    type_text(&mut rt, "espresso");
    let top = rt
        .elements()
        .into_iter()
        .filter_map(|e| Some((e.rect[1], e.key?.strip_prefix("note-item-")?.to_string())))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, top.unwrap().1, "the first row");
}

// --- Toolbar, footer and canvas ----------------------------------------------------------

#[test]
fn a_hidden_sidebar_leaves_search_and_new_note_behind() {
    let mut rt = real_app("note-arch", DESKTOP);
    assert!(rt.find("toolbar-search-btn").is_none());
    command(&mut rt, '\\', false);
    click(&mut rt, "toolbar-search-btn");
    assert!(rt.state.palette_open);
    press(&mut rt, Key::Escape);
    click(&mut rt, "toolbar-new-note-btn");
    assert_eq!(focused(&rt), block_input_key(&blocks(&rt)[0].id));
    assert_eq!(blocks(&rt)[0].block_type, "h1");
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "");
}

#[test]
fn the_footer_tells_setup_offline_and_rejected_apart() {
    let mut rt = demo("note-arch", DESKTOP);
    for (status, label) in [
        (SyncStatus::Unconfigured, "Set up sync"),
        (SyncStatus::Offline { reason: "timeout".into() }, "Offline"),
        (SyncStatus::AuthError, "Sync error"),
        (SyncStatus::Synced { last_sync_ms: 1, server_seq: 1 }, "Synced"),
    ] {
        rt.update(|s, _| s.sync_status = status);
        settle(&mut rt);
        assert!(on_screen(&rt, label), "{label}");
    }
}

#[test]
fn a_trashed_note_can_still_be_copied_on_mobile() {
    let mut rt = demo("note-arch", MOBILE);
    rt.update(|s, _| {
        s.trash_active();
        s.set_filter_mode(FilterMode::Trash);
        s.select_note("note-arch");
    });
    settle(&mut rt);
    click(&mut rt, "btn-overflow-menu");
    assert!(rt.find("btn-convert-kind").is_none() && rt.find("btn-trash-note").is_none());
    click(&mut rt, "btn-export-md");
    assert!(rt.take_copy_request().is_some());

    // Its two actions are apart enough not to be mixed up.
    let (restore, delete) = (element(&rt, "btn-restore-note").rect, element(&rt, "btn-purge-note").rect);
    assert!(delete[0] - (restore[0] + restore[2]) >= 12.0);
}

#[test]
fn the_empty_page_below_the_text_takes_the_caret() {
    let mut rt = note_with(&[("paragraph", "Only line")], "note");
    let tail = element(&rt, "canvas-tail").rect;
    assert!(tail[3] > 200.0, "{tail:?}");
    click(&mut rt, "canvas-tail");
    assert_eq!(contents(&rt), ["Only line", ""]);
    assert_eq!(focused(&rt), block_input_key(&blocks(&rt)[1].id));
    click(&mut rt, "canvas-tail");
    assert_eq!(contents(&rt), ["Only line", ""], "the empty line is already the place");
}

#[test]
fn mobile_notes_have_indent_controls_while_an_item_is_edited() {
    let mut rt = note_with(&[("paragraph", "Text"), ("bullet", "Item")], "note");
    rt.set_viewport(MOBILE, 2.0);
    let p_id = focus_block(&mut rt, 0, 0);
    // Formatting dock stays available on prose blocks, without indent arrows.
    assert!(rt.find("note-edit-dock").is_some());
    assert!(rt.find(&format!("todo-indent-{p_id}")).is_none());
    let id = focus_block(&mut rt, 1, 0);
    rt.set_keyboard_inset(300.0);
    finish_animations(&mut rt);
    let dock = element(&rt, "note-edit-dock").rect;
    assert!(dock[1] + dock[3] <= MOBILE.1 - 300.0 + 0.5, "{dock:?}");
    click(&mut rt, &format!("todo-indent-{id}"));
    assert_eq!(blocks(&rt)[1].indent, 1);
    assert_eq!(focused(&rt), block_input_key(&id), "typing goes on");
    click(&mut rt, &format!("todo-outdent-{id}"));
    assert_eq!(blocks(&rt)[1].indent, 0);
}

#[test]
fn titles_hide_their_tags_at_rest_and_survive_clear() {
    let mut rt = note_with(&[("todo", "Milk")], "list");
    rt.update(|s, tx| {
        s.title_edit = TextEdit::new("Groceries #home");
        s.on_title_changed(tx);
        s.flush_pending_edits();
        let id = s.active_note.as_ref().unwrap().blocks[0].id.clone();
        s.toggle_todo(&id);
        s.clear_completed();
    });
    settle(&mut rt);
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!((note.title.as_str(), note.tags.as_slice()), ("Groceries #home", &["home".to_string()][..]));
    let row = |rt: &Rt| on_screen(rt, "Groceries");
    assert!(row(&rt), "the sidebar row is clean");
    assert!(!rt.state.title_focused);
    click(&mut rt, "note-title-input");
    assert!(rt.state.title_focused);
    press(&mut rt, Key::End);
    type_text(&mut rt, "!");
    assert_eq!(rt.state.title_edit.text, "Groceries #home!", "editing reaches the whole title");
}

// --- One indent for Note and List ----------------------------------------------------------

#[test]
fn converting_a_note_never_moves_nested_text_sideways() {
    for (size, step) in [(DESKTOP, 30.0), (MOBILE, 38.0)] {
        assert_eq!(crate::editor::marker_width(size == MOBILE), step);
        let cb = if size == MOBILE { 22.0 } else { 18.0 };
        for kind in ["todo", "bullet", "numbered"] {
            let lines = [(kind, "Zero", 0), (kind, "One", 1), (kind, "Two", 2), (kind, "Three", 3)];
            let mut state = state_with(&lines, "note");
            state.mobile_pane = MobilePane::Editor;
            let mut rt = runtime(state, size);
            let lefts = |rt: &Rt| -> Vec<f32> {
                let left = |b: &BlockItem| element(rt, &block_input_key(&b.id)).rect[0];
                blocks(rt).iter().map(left).collect()
            };
            let in_note = lefts(&rt);
            for pair in in_note.windows(2) {
                assert!((pair[1] - pair[0] - step).abs() < 0.01, "{kind}: {in_note:?}");
            }
            // A nested checkbox starts right under its parent's text.
            if kind == "todo" {
                let id = &blocks(&rt)[1].id;
                let hit = element(&rt, &format!("inline-todo-check-{id}")).rect;
                let square = hit[0] + (hit[2] - cb) / 2.0;
                assert!((square - in_note[0]).abs() < 0.01, "{square} {in_note:?}");
            }
            rt.update(|s, _| s.toggle_kind_active());
            finish_animations(&mut rt);
            assert_eq!(rt.state.active_note.as_ref().unwrap().kind, "list");
            let in_list = lefts(&rt);
            for (note, list) in in_note.iter().zip(&in_list) {
                assert!((note - list).abs() < 0.01, "{kind}: {in_note:?} {in_list:?}");
            }
        }
    }
}

#[test]
fn the_tag_popover_covers_the_selected_row_behind_it() {
    let mut rt = demo("note-arch", DESKTOP);
    click(&mut rt, "btn-tag-filter");
    finish_animations(&mut rt);
    let popover = element(&rt, "tag-popover").rect;
    let row = element(&rt, "note-item-note-arch").rect;
    assert_eq!((popover[0], popover[2]), (row[0], row[2]), "{popover:?} {row:?}");
    // It takes presses where it is drawn, right up to that edge.
    let tag = element(&rt, &format!("tag-pill-{}", rt.state.filter_tags[0].tag)).rect;
    rt.pointer_down(tag[0] + tag[2] - 1.0, tag[1] + 5.0);
    rt.pointer_up(tag[0] + tag[2] - 1.0, tag[1] + 5.0);
    settle(&mut rt);
    assert_eq!(rt.state.selected_tag, Some(rt.state.filter_tags[0].tag.clone()));
}

// --- Undo and redo of everything -----------------------------------------------------------

/// What `⌘Z` has to bring back: the kind, and every block's text, type, check, indent and place.
fn shape(rt: &Rt) -> (String, Vec<(String, String, String, bool, i64)>) {
    let line = |b: &BlockItem| {
        (b.id.clone(), b.content.clone(), b.block_type.clone(), b.checked, b.indent)
    };
    let note = rt.state.active_note.as_ref().unwrap();
    (note.kind.clone(), note.blocks.iter().map(line).collect())
}

/// Runs `act` on a list of three, then checks `⌘Z` and `⌘⇧Z` go back and forth over it.
fn check_undo_redo(what: &str, act: impl Fn(&mut Rt, &[String])) {
    let lines = [("todo", "a", 0), ("todo", "b", 1), ("todo", "c", 0)];
    let mut rt = real_app_with(state_with(&lines, "list"), DESKTOP);
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    let before = shape(&rt);
    act(&mut rt, &ids);
    settle(&mut rt);
    let after = shape(&rt);
    assert_ne!(before, after, "{what}");
    assert_eq!(rt.state.undo_stack.len(), 1, "{what} is one step");
    for _ in 0..2 {
        command(&mut rt, 'z', false);
        assert_eq!(shape(&rt), before, "undo {what}");
        command(&mut rt, 'z', true);
        assert_eq!(shape(&rt), after, "redo {what}");
    }
    command(&mut rt, 'z', true);
    assert_eq!(shape(&rt), after, "{what}: nothing more to redo");
}

#[test]
fn every_list_change_can_be_undone_and_redone() {
    check_undo_redo("check", |rt, ids| click(rt, &format!("todo-check-{}", ids[0])));
    check_undo_redo("indent", |rt, ids| rt.update(|s, _| s.indent_block(&ids[0], 1)));
    check_undo_redo("outdent", |rt, ids| rt.update(|s, _| s.indent_block(&ids[1], -1)));
    check_undo_redo("move down", |rt, ids| rt.update(|s, _| s.reorder_todo_delta(&ids[0], 1)));
    check_undo_redo("move up", |rt, ids| rt.update(|s, _| s.reorder_todo_delta(&ids[2], -1)));
    check_undo_redo("delete", |rt, ids| rt.update(|s, _| s.delete_block_by_id(&ids[1])));
    check_undo_redo("to note", |rt, _| click_overflow(rt, "btn-convert-kind"));
    check_undo_redo("quick-add", |rt, _| {
        rt.update(|s, tx| {
            s.quick_add_edit = TextEdit::new("Milk");
            s.add_quick_todo(tx);
        })
    });
    check_undo_redo("pasted lines", |rt, _| {
        click(rt, "quick-add-input");
        rt.paste("- Milk\n- Eggs\n- Bread");
        settle(rt);
        assert_eq!(contents(rt), ["a", "b", "c", "Milk", "Eggs", "Bread"]);
    });
    check_undo_redo("split", |rt, _| {
        focus_block(rt, 0, 0);
        press(rt, Key::Enter);
    });
}

#[test]
fn bulk_changes_and_note_edits_redo_too() {
    // Uncheck all and Clear, one after the other.
    let mut rt = real_app("list-market", DESKTOP);
    let before = shape(&rt);
    click(&mut rt, "btn-uncheck-all");
    let unchecked = shape(&rt);
    command(&mut rt, 'z', false);
    assert_eq!(shape(&rt), before);
    command(&mut rt, 'z', true);
    assert_eq!(shape(&rt), unchecked);
    command(&mut rt, 'z', false);
    click(&mut rt, "btn-clear-completed");
    let cleared = shape(&rt);
    assert!(rt.state.redo_stack.is_empty(), "something new leaves nothing to redo");
    command(&mut rt, 'z', false);
    assert_eq!(shape(&rt), before);
    command(&mut rt, 'z', true);
    assert_eq!(shape(&rt), cleared);

    // To List, with the types it changed.
    let mut rt = real_app("note-arch", DESKTOP);
    let before = shape(&rt);
    click_overflow(&mut rt, "btn-convert-kind");
    let list = shape(&rt);
    command(&mut rt, 'z', false);
    assert_eq!(shape(&rt), before);
    command(&mut rt, 'z', true);
    assert_eq!(shape(&rt), list);

    // A split in the middle, a merge and a paste.
    let mut rt = real_app_with(
        state_with(&[("paragraph", "One two", 0), ("paragraph", "three", 0)], "note"),
        DESKTOP,
    );
    let start = shape(&rt);
    focus_block(&mut rt, 0, 3);
    press(&mut rt, Key::Enter);
    let split = shape(&rt);
    focus_block(&mut rt, 2, 0);
    press(&mut rt, Key::Backspace);
    let merged = shape(&rt);
    assert_eq!(contents(&rt), ["One", " twothree"]);
    rt.paste("x\ny");
    settle(&mut rt);
    let pasted = shape(&rt);
    assert_eq!(contents(&rt), ["One", " twox", "ythree"]);
    for state in [&merged, &split, &start] {
        command(&mut rt, 'z', false);
        assert_eq!(shape(&rt), *state);
    }
    for state in [&split, &merged, &pasted] {
        command(&mut rt, 'z', true);
        assert_eq!(shape(&rt), *state);
    }

    // Trash, whose redo leaves the note's `Undo` toast up as the first time did.
    let mut rt = real_app("note-arch", DESKTOP);
    rt.update(|s, _| s.trash_active());
    command(&mut rt, 'z', false);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, "note-arch");
    command(&mut rt, 'z', true);
    assert!(rt.state.core.get_note("note-arch").unwrap().trashed);
    click(&mut rt, "btn-toast-undo");
    assert!(!rt.state.core.get_note("note-arch").unwrap().trashed);
}

#[test]
fn undo_stays_in_the_open_note() {
    let mut rt = real_app("note-arch", DESKTOP);
    let arch = shape(&rt);
    focus_block(&mut rt, 0, 4);
    press(&mut rt, Key::Enter);
    let split = shape(&rt);
    click(&mut rt, "note-item-list-market");
    let market = shape(&rt);
    for shift in [false, true] {
        command(&mut rt, 'z', shift);
        assert_eq!(rt.state.active_note.as_ref().unwrap().id, "list-market");
        assert_eq!(shape(&rt), market);
    }

    // This note's own step goes, not the newer one of another note.
    let open = blocks(&rt).iter().find(|b| !b.checked).unwrap().id.clone();
    click(&mut rt, &format!("todo-check-{open}"));
    click(&mut rt, "note-item-note-arch");
    assert_eq!(shape(&rt), split);
    command(&mut rt, 'z', false);
    assert_eq!(shape(&rt), arch);
    // Nor does a redo reach into another note.
    click(&mut rt, "note-item-list-market");
    command(&mut rt, 'z', true);
    assert_ne!(shape(&rt), market, "still checked");
    command(&mut rt, 'z', false);
    assert_eq!(shape(&rt), market);
}

#[test]
fn undo_takes_typing_and_steps_in_the_order_they_happened() {
    let lines = [("todo", "a", 0), ("todo", "b", 0)];
    let mut rt = real_app_with(state_with(&lines, "list"), DESKTOP);
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    focus_block(&mut rt, 0, 1);
    type_text(&mut rt, "xy");
    // The press keeps the caret in row A.
    let (x, y) = rt.find(&block_input_key(&ids[1])).unwrap();
    rt.pointer_move(x, y);
    finish_animations(&mut rt);
    click(&mut rt, &format!("todo-del-{}", ids[1]));
    assert_eq!(focused(&rt), block_input_key(&ids[0]));
    assert_eq!(contents(&rt), ["axy"]);
    type_text(&mut rt, "z");
    assert_eq!(contents(&rt), ["axyz"]);

    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["axy"], "only what was typed after the delete");
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["axy", "b"], "then the delete");
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["a", "b"], "then the first typing");
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["a", "b"]);

    // Redo ends up in the same place.
    for _ in 0..3 {
        command(&mut rt, 'z', true);
    }
    assert_eq!(contents(&rt), ["axyz"]);

    // Typing is something new too.
    command(&mut rt, 'z', false);
    command(&mut rt, 'z', false);
    assert!(!rt.state.redo_stack.is_empty());
    type_text(&mut rt, "!");
    assert!(rt.state.redo_stack.is_empty());
}

#[test]
fn undo_keeps_a_limited_number_of_steps_and_toasts_do_not_count() {
    let mut rt = real_app_with(state_with(&[("todo", "a", 0)], "list"), DESKTOP);
    let id = blocks(&rt)[0].id.clone();
    for _ in 0..crate::state::MAX_UNDO_STEPS + 10 {
        rt.update(|s, _| {
            s.toggle_todo(&id);
            s.show_toast("Copied");
        });
    }
    assert_eq!(rt.state.undo_stack.len(), crate::state::MAX_UNDO_STEPS);
    let mut undone = 0;
    rt.update(|s, tx| {
        while s.undo_last(tx) {
            undone += 1;
        }
    });
    assert_eq!(undone, crate::state::MAX_UNDO_STEPS);
}

// --- One history for typing and everything else ---------------------------------------------

fn undo(rt: &mut Rt) {
    command(rt, 'z', false);
}

fn redo(rt: &mut Rt) {
    command(rt, 'z', true);
}

/// Long enough for typing to be saved, which must not split it into steps.
fn wait_for_save(rt: &mut Rt) {
    std::thread::sleep(std::time::Duration::from_millis(crate::state::EDIT_DEBOUNCE_MS + 20));
    rt.update(|s, tx| {
        s.poll_frame(1.0, tx);
        assert!(!s.has_unsaved_edits());
    });
    settle(rt);
}

/// What the core has, which every undo and redo has to reach.
fn in_core(rt: &Rt) -> Vec<String> {
    let id = &rt.state.active_note.as_ref().unwrap().id;
    rt.state.core.get_note(id).unwrap().blocks.into_iter().map(|b| b.content).collect()
}

fn app_with(lines: &[(&str, &str)], kind: &str) -> Rt {
    let lines: Vec<_> = lines.iter().map(|&(kind, text)| (kind, text, 0)).collect();
    real_app_with(state_with(&lines, kind), DESKTOP)
}

#[test]
fn split_type_undo_twice_redo_twice_keeps_typed_text() {
    let mut rt = app_with(&[("paragraph", "One two")], "note");
    let first = focus_block(&mut rt, 0, 3);
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "x");
    let second = blocks(&rt)[1].id.clone();
    assert_eq!(contents(&rt), ["One", "x two"]);

    for _ in 0..2 {
        undo(&mut rt);
        assert_eq!(contents(&rt), ["One", " two"]);
        assert_eq!((focused(&rt), caret(&rt, &second)), (block_input_key(&second), (0, 0)));
        undo(&mut rt);
        assert_eq!(contents(&rt), ["One two"]);
        assert_eq!((focused(&rt), caret(&rt, &first)), (block_input_key(&first), (3, 3)));
        assert_eq!(in_core(&rt), ["One two"]);
        redo(&mut rt);
        assert_eq!(contents(&rt), ["One", " two"]);
        redo(&mut rt);
        assert_eq!(contents(&rt), ["One", "x two"]);
        assert_eq!((focused(&rt), caret(&rt, &second)), (block_input_key(&second), (1, 1)));
        assert_eq!(in_core(&rt), ["One", "x two"]);
        assert_eq!(blocks(&rt)[1].id, second);
    }
}

#[test]
fn mixed_typing_and_delete_redo_replays_in_exact_order() {
    let mut rt = app_with(&[("todo", "a"), ("todo", "b")], "list");
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    focus_block(&mut rt, 0, 1);
    type_text(&mut rt, "1");
    let (x, y) = rt.find(&block_input_key(&ids[1])).unwrap();
    rt.pointer_move(x, y);
    finish_animations(&mut rt);
    click(&mut rt, &format!("todo-del-{}", ids[1]));
    assert_eq!(focused(&rt), block_input_key(&ids[0]), "the caret never left A");
    type_text(&mut rt, "2");

    let steps: [&[&str]; 4] = [&["a", "b"], &["a1", "b"], &["a1"], &["a12"]];
    assert_eq!(contents(&rt), steps[3]);
    for _ in 0..2 {
        for step in steps[..3].iter().rev() {
            undo(&mut rt);
            assert_eq!(contents(&rt), *step);
        }
        for step in &steps[1..] {
            redo(&mut rt);
            assert_eq!(contents(&rt), *step);
            assert_eq!(in_core(&rt), *step);
        }
    }
    redo(&mut rt);
    assert_eq!(contents(&rt), steps[3], "nothing more to redo");
}

#[test]
fn undo_after_moving_caret_to_another_paragraph_undoes_typing() {
    let mut rt = app_with(&[("paragraph", "One"), ("paragraph", "Two")], "note");
    let first = focus_block(&mut rt, 0, 3);
    type_text(&mut rt, "!!");
    press(&mut rt, Key::Down);
    let second = blocks(&rt)[1].id.clone();
    assert_eq!(focused(&rt), block_input_key(&second));
    undo(&mut rt);
    assert_eq!(contents(&rt), ["One", "Two"]);
    assert_eq!((focused(&rt), caret(&rt, &first)), (block_input_key(&first), (3, 3)));
    redo(&mut rt);
    assert_eq!(contents(&rt), ["One!!", "Two"]);
    assert_eq!(caret(&rt, &first), (5, 5));

    // Typing in one paragraph after another goes back in turn, and from no field at all.
    focus_block(&mut rt, 1, 3);
    type_text(&mut rt, "?");
    rt.update(|_, tx| tx.blur());
    settle(&mut rt);
    undo(&mut rt);
    assert_eq!(contents(&rt), ["One!!", "Two"]);
    assert_eq!(focused(&rt), block_input_key(&second));
    undo(&mut rt);
    assert_eq!(contents(&rt), ["One", "Two"]);
}

#[test]
fn undo_after_check_type_and_click_other_item_undoes_typing_first() {
    let mut rt = app_with(&[("todo", "a"), ("todo", "b"), ("todo", "c")], "list");
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    let checked = |rt: &Rt| blocks(rt).iter().find(|b| b.id == ids[2]).unwrap().checked;
    click(&mut rt, &format!("todo-check-{}", ids[2]));
    focus_block(&mut rt, 0, 1);
    type_text(&mut rt, "x");
    click(&mut rt, &block_input_key(&ids[1]));
    assert_eq!(focused(&rt), block_input_key(&ids[1]));
    undo(&mut rt);
    assert_eq!(contents(&rt), ["a", "b", "c"]);
    assert!(checked(&rt), "the older check stays");
    undo(&mut rt);
    assert!(!checked(&rt));
    redo(&mut rt);
    assert!(checked(&rt));
    assert_eq!(contents(&rt)[0], "a");
    redo(&mut rt);
    assert_eq!(contents(&rt)[0], "ax");
}

#[test]
fn undo_after_check_type_and_split_walks_back_split_then_typing_then_check() {
    for pause in [false, true] {
        let mut rt = app_with(&[("todo", "Say "), ("paragraph", "end")], "note");
        let id = blocks(&rt)[0].id.clone();
        click(&mut rt, &format!("inline-todo-check-{id}"));
        assert!(blocks(&rt)[0].checked);
        focus_block(&mut rt, 0, 4);
        type_text(&mut rt, "hello");
        if pause {
            wait_for_save(&mut rt);
        }
        type_text(&mut rt, "world");
        for _ in 0..5 {
            press(&mut rt, Key::Left);
        }
        press(&mut rt, Key::Enter);
        assert_eq!(contents(&rt), ["Say hello", "world", "end"]);

        undo(&mut rt);
        assert_eq!(contents(&rt), ["Say helloworld", "end"]);
        undo(&mut rt);
        assert_eq!(contents(&rt), ["Say ", "end"]);
        assert!(blocks(&rt)[0].checked);
        undo(&mut rt);
        assert!(!blocks(&rt)[0].checked);
        assert_eq!(contents(&rt), ["Say ", "end"]);
        for _ in 0..3 {
            redo(&mut rt);
        }
        assert_eq!(contents(&rt), ["Say hello", "world", "end"]);
        assert!(blocks(&rt)[0].checked);
    }
}

#[test]
fn undo_after_toggle_type_and_visiting_another_note_undoes_typing_first() {
    let mut rt = app_with(&[("todo", "Task"), ("paragraph", "Text")], "note");
    let note = rt.state.active_note.as_ref().unwrap().id.clone();
    let other = rt.state.core.create_note("Other", "note", None, false).unwrap().id;
    rt.update(|s, _| s.refresh_lists());
    settle(&mut rt);
    let todo = blocks(&rt)[0].id.clone();
    click(&mut rt, &format!("inline-todo-check-{todo}"));
    focus_block(&mut rt, 1, 4);
    type_text(&mut rt, "ed");
    click(&mut rt, &format!("note-item-{other}"));
    undo(&mut rt);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, other, "not this note's to undo");
    click(&mut rt, &format!("note-item-{note}"));
    assert_eq!(contents(&rt), ["Task", "Texted"]);
    undo(&mut rt);
    assert_eq!(contents(&rt), ["Task", "Text"]);
    assert!(blocks(&rt)[0].checked, "the older check stays");
    undo(&mut rt);
    assert!(!blocks(&rt)[0].checked);
}

#[test]
fn the_title_shares_the_notes_history() {
    let mut rt = app_with(&[("todo", "Body")], "list");
    click(&mut rt, "note-title-input");
    press(&mut rt, Key::End);
    type_text(&mut rt, "ing");
    focus_block(&mut rt, 0, 0);
    type_text(&mut rt, "My ");
    let title = |rt: &Rt| {
        let note = rt.state.active_note.as_ref().unwrap();
        let saved = rt.state.core.get_note(&note.id).unwrap().title;
        assert_eq!((&saved, &rt.state.title_edit.text), (&note.title, &note.title));
        saved
    };
    undo(&mut rt);
    assert_eq!((title(&rt).as_str(), contents(&rt)[0].as_str()), ("Testing", "Body"));
    undo(&mut rt);
    assert_eq!(title(&rt), "Test");
    assert_eq!((focused(&rt).as_str(), rt.state.title_edit.range()), ("note-title-input", (4, 4)));
    undo(&mut rt);
    assert_eq!(title(&rt), "Test", "the field has nothing of its own to undo");
    redo(&mut rt);
    assert_eq!(title(&rt), "Testing");
    // Ctrl+Y redoes wherever text fields do it.
    if cfg!(not(target_os = "macos")) {
        command(&mut rt, 'y', false);
        assert_eq!(contents(&rt), ["My Body"]);
    }
}

#[test]
fn corrections_are_steps_not_letters() {
    let mut rt = app_with(&[("paragraph", "")], "note");
    let id = focus_block(&mut rt, 0, 0);
    type_text(&mut rt, "héllo");
    press(&mut rt, Key::Backspace);
    press(&mut rt, Key::Backspace);
    type_text(&mut rt, "p");
    assert_eq!(contents(&rt), ["hélp"]);
    undo(&mut rt);
    assert_eq!(contents(&rt), ["héllo"]);
    assert_eq!(caret(&rt, &id), (6, 6));
    undo(&mut rt);
    assert_eq!(contents(&rt), [""]);
    undo(&mut rt);
    assert_eq!(contents(&rt), [""]);
    redo(&mut rt);
    redo(&mut rt);
    assert_eq!(contents(&rt), ["hélp"]);

    // More corrections than a text field counts are still a step each.
    for _ in 0..TextEdit::MAX_HISTORY_STEPS + 5 {
        type_text(&mut rt, "ab");
        press(&mut rt, Key::Backspace);
    }
    let long = contents(&rt)[0].clone();
    type_text(&mut rt, "z");
    undo(&mut rt);
    undo(&mut rt);
    assert!(long.len() - contents(&rt)[0].len() <= 2);
}

#[test]
fn text_erased_before_its_line_went_comes_back() {
    // An item emptied, then removed by Enter.
    let mut rt = app_with(&[("todo", "Hi"), ("todo", "b")], "list");
    focus_block(&mut rt, 0, 2);
    press(&mut rt, Key::Backspace);
    press(&mut rt, Key::Backspace);
    press(&mut rt, Key::Enter);
    assert_eq!(contents(&rt), ["b"]);
    undo(&mut rt);
    undo(&mut rt);
    assert_eq!(contents(&rt), ["Hi", "b"]);
    redo(&mut rt);
    redo(&mut rt);
    assert_eq!(contents(&rt), ["b"]);

    // A line typed over with a slash command, slowly.
    let mut rt = app_with(&[("paragraph", "Hi")], "note");
    focus_block(&mut rt, 0, 2);
    press(&mut rt, Key::Backspace);
    press(&mut rt, Key::Backspace);
    type_text(&mut rt, "/h");
    rt.update(|s, _| s.flush_pending_edits());
    type_text(&mut rt, "1");
    press(&mut rt, Key::Enter);
    assert_eq!((blocks(&rt)[0].block_type.as_str(), contents(&rt)[0].as_str()), ("h1", ""));
    undo(&mut rt);
    assert_eq!((blocks(&rt)[0].block_type.as_str(), contents(&rt)[0].as_str()), ("paragraph", ""));
    undo(&mut rt);
    assert_eq!(contents(&rt), ["Hi"]);
    redo(&mut rt);
    redo(&mut rt);
    assert_eq!((blocks(&rt)[0].block_type.as_str(), contents(&rt)[0].as_str()), ("h1", ""));
}

#[test]
fn undo_never_overwrites_text_from_another_device() {
    let mut rt = app_with(&[("todo", "a"), ("todo", "b")], "list");
    let ids: Vec<_> = blocks(&rt).iter().map(|b| b.id.clone()).collect();
    click(&mut rt, &format!("todo-check-{}", ids[1]));
    focus_block(&mut rt, 0, 1);
    type_text(&mut rt, "x");
    wait_for_save(&mut rt);
    let theirs = BlockItem { content: "theirs".into(), ..blocks(&rt)[0].clone() };
    rt.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: theirs.note_id,
            id: Some(theirs.id),
            position: Some(theirs.position),
            block_type: theirs.block_type,
            content: theirs.content,
            checked: Some(false),
            indent: None,
            props_json: None,
        })
        .unwrap();
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    settle(&mut rt);
    undo(&mut rt);
    assert_eq!(in_core(&rt), ["theirs", "b"]);
    assert!(blocks(&rt).iter().all(|b| !b.checked), "on to the step before");
}

#[test]
fn other_fields_keep_their_own_undo() {
    let mut rt = app_with(&[("todo", "a")], "list");
    let id = blocks(&rt)[0].id.clone();
    focus_block(&mut rt, 0, 1);
    type_text(&mut rt, "x");

    // The palette's field undoes itself and leaves the note alone.
    command(&mut rt, 'k', false);
    type_text(&mut rt, "no");
    undo(&mut rt);
    assert_eq!(rt.state.palette_edit.text, "");
    undo(&mut rt);
    assert_eq!(contents(&rt), ["ax"]);
    redo(&mut rt);
    assert_eq!(rt.state.palette_edit.text, "no");
    press(&mut rt, Key::Escape);

    // Quick-add takes turns with the note: its draft, then what was done before it.
    click(&mut rt, "quick-add-input");
    type_text(&mut rt, "Mi");
    undo(&mut rt);
    assert_eq!((rt.state.quick_add_edit.text.as_str(), contents(&rt)[0].as_str()), ("", "ax"));
    redo(&mut rt);
    assert_eq!(rt.state.quick_add_edit.text, "Mi");
    click(&mut rt, &format!("todo-check-{id}"));
    undo(&mut rt);
    assert!(!blocks(&rt)[0].checked);
    assert_eq!(rt.state.quick_add_edit.text, "Mi");
}

#[test]
fn a_note_typed_in_and_blanked_again_still_goes_away() {
    let mut rt = real_app("note-arch", DESKTOP);
    command(&mut rt, 'n', false);
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    type_text(&mut rt, "x");
    press(&mut rt, Key::Backspace);
    click(&mut rt, "note-item-note-coffee");
    assert!(rt.state.core.get_note(&id).is_err());
    assert!(rt.state.undo_stack.iter().all(|s| s.undo.note_id() != id));
}

// --- A note deleted on another device ------------------------------------------------------

/// Trashes and purges the open note behind the app's back, as a sync would, then says so.
fn purge_elsewhere(rt: &mut Rt) -> String {
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    let core = Arc::clone(&rt.state.core);
    core.update_note_meta(&id, None, None, Some(true), None).unwrap();
    core.purge_trash(Some(&id)).unwrap();
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    settle(rt);
    id
}

/// A note with every kind of thing to lose, open with unsaved typing in its title and text.
fn unsaved_note(size: (f32, f32)) -> Rt {
    let mut state = state_with(&[("paragraph", "Hello", 0), ("todo", "Nested", 2)], "note");
    let id = state.active_note.as_ref().unwrap().id.clone();
    let code = NewBlockInput {
        block_type: "code".into(),
        props_json: r#"{"lang":"rust"}"#.into(),
        ..NewBlockInput::paragraph("fn main() {}")
    };
    state.core.create_note("Other", "note", Some(vec![code.clone()]), false).unwrap();
    state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: id,
            id: None,
            position: None,
            block_type: code.block_type,
            content: code.content,
            checked: None,
            indent: None,
            props_json: Some(code.props_json),
        })
        .unwrap();
    state.reload_active_note_preserve_edits();
    state.mobile_pane = MobilePane::Editor;
    let mut rt = real_app_with(state, size);
    rt.update(|s, tx| {
        s.title_edit = TextEdit::new("Test edited");
        s.on_title_changed(tx);
        let first = s.active_note.as_ref().unwrap().blocks[0].id.clone();
        s.block_edits.insert(first.clone(), TextEdit::new("Hello world"));
        s.on_block_changed(&first, tx);
    });
    rt
}

fn assert_whole(rt: &Rt, id: &str) {
    let note = rt.state.core.get_note(id).unwrap();
    assert_eq!((note.title.as_str(), note.trashed), ("Test edited", false));
    let got: Vec<_> = note
        .blocks
        .iter()
        .map(|b| (b.block_type.as_str(), b.content.as_str(), b.indent, b.props_json.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("paragraph", "Hello world", 0, ""),
            ("todo", "Nested", 2, ""),
            ("code", "fn main() {}", 0, r#"{"lang":"rust"}"#),
        ]
    );
}

#[test]
fn a_note_deleted_elsewhere_keeps_its_text_until_it_is_copied() {
    for size in [DESKTOP, MOBILE] {
        let mut rt = unsaved_note(size);
        let gone = purge_elsewhere(&mut rt);
        // Long enough for every retry to have run.
        rt.update(|s, tx| {
            s.flush_pending_edits();
            s.poll_frame(100.0, tx);
        });
        finish_animations(&mut rt);
        assert!(rt.state.detached_deleted_note);
        assert!(on_screen(&rt, "Deleted on another device"));
        assert!(rt.find("trash-banner").is_none() && rt.find("save-error-bar").is_none());
        assert_eq!(contents(&rt)[0], "Hello world");
        assert_eq!(rt.state.title_edit.text, "Test edited");
        for key in ["btn-deleted-restore", "btn-deleted-copy", "btn-deleted-dismiss"] {
            let rect = element(&rt, key).rect;
            assert!(rect[0] >= 0.0 && rect[0] + rect[2] <= size.0, "{key} {rect:?}");
        }
        if size == MOBILE {
            assert_eq!(small_targets(&rt), Vec::<String>::new());
        }

        click(&mut rt, "btn-deleted-copy");
        let copied = rt.take_copy_request().unwrap();
        for text in ["Hello world", "```rust"] {
            assert!(copied.contains(text), "{text}");
        }

        click(&mut rt, "btn-deleted-restore");
        assert!(!rt.state.detached_deleted_note && rt.find("deleted-banner").is_none());
        let copy = rt.state.active_note.as_ref().unwrap().id.clone();
        assert_ne!(copy, gone);
        assert_whole(&rt, &copy);
        assert!(rt.state.notes.iter().any(|n| n.id == copy));
        assert!(rt.state.active_is_editable() && !rt.state.has_unsaved_edits());
        assert!(rt.state.core.get_note(&gone).is_err(), "deleted is deleted");
    }
}

#[test]
fn leaving_a_deleted_note_never_loses_unsaved_text() {
    // Dismiss is the one way to let it go.
    let mut rt = unsaved_note(DESKTOP);
    let count = |rt: &Rt| rt.state.core.list_notes(&Default::default()).unwrap().len();
    purge_elsewhere(&mut rt);
    click(&mut rt, "btn-deleted-dismiss");
    assert!(!rt.state.detached_deleted_note);
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "Other");
    assert_eq!(count(&rt), 1);

    // Opening another note, or quitting, saves a copy.
    let copy_of = |rt: &Rt| {
        let notes = rt.state.core.list_notes(&Default::default()).unwrap();
        notes.into_iter().find(|n| n.title == "Test edited").unwrap().id
    };
    let mut rt = unsaved_note(DESKTOP);
    purge_elsewhere(&mut rt);
    let other = rt.state.notes[0].id.clone();
    click(&mut rt, &format!("note-item-{other}"));
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, other);
    assert_whole(&rt, &copy_of(&rt));
    let mut rt = unsaved_note(DESKTOP);
    purge_elsewhere(&mut rt);
    rt.update(|s, _| s.finish_session());
    assert_whole(&rt, &copy_of(&rt));

    // With nothing unsaved, deleted means deleted.
    let mut rt = note_with(&[("paragraph", "Saved")], "note");
    rt.state.core.create_note("Other", "note", None, false).unwrap();
    purge_elsewhere(&mut rt);
    assert!(rt.find("deleted-banner").is_some());
    let other = rt.state.notes[0].id.clone();
    click(&mut rt, &format!("note-item-{other}"));
    assert_eq!(count(&rt), 1);
}

// --- Blank notes with something to undo ----------------------------------------------------

#[test]
fn a_list_blanked_by_clear_survives_leaving_until_undo_can_not_help() {
    let mut rt = real_app("note-arch", DESKTOP);
    let start = |rt: &mut Rt| {
        command(rt, 'l', true);
        rt.update(|s, tx| {
            s.quick_add_edit = TextEdit::new("Milk");
            s.add_quick_todo(tx);
            let id = s.active_note.as_ref().unwrap().blocks[0].id.clone();
            s.toggle_todo(&id);
            s.clear_completed();
        });
        settle(rt);
        assert!(contents(rt).is_empty());
        rt.state.active_note.as_ref().unwrap().id.clone()
    };
    let list = start(&mut rt);
    click(&mut rt, "note-item-note-coffee");
    assert!(rt.state.core.get_note(&list).is_ok());
    click(&mut rt, "btn-toast-undo");
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, list);
    assert_eq!(contents(&rt), ["Milk"]);

    // With the toast gone, `⌘Z` still works once the list is open again.
    rt.update(|s, _| {
        s.clear_completed();
        s.toast = None;
        s.select_note("note-coffee");
        s.select_note(&list);
    });
    settle(&mut rt);
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["Milk"]);

    // Quitting ends the history, so a blank list has no reason to stay.
    let list = start(&mut rt);
    rt.update(|s, _| {
        s.select_note("note-coffee");
        s.finish_session();
    });
    assert!(rt.state.core.get_note(&list).is_err());
}

// --- Going to a match ----------------------------------------------------------------------

/// A list of 60, all done, whose last item is the only one that says `zanzibar`.
fn long_done_list() -> (AppState, String, String) {
    let state = AppState::new_empty_for_test();
    let item = |i: usize| NewBlockInput {
        block_type: "todo".into(),
        checked: true,
        ..NewBlockInput::paragraph(if i == 59 { "Fly to zanzibar".into() } else { format!("Item {i}") })
    };
    let note = state.core.create_note("Trips", "list", Some((0..60).map(item).collect()), false);
    let note = note.unwrap();
    let last = note.blocks[59].id.clone();
    (state, note.id, last)
}

fn assert_in_view(rt: &Rt, key: &str) {
    let row = element(rt, key).rect;
    let view = element(rt, &scroll_key(rt)).rect;
    assert!(
        row[1] >= view[1] && row[1] + row[3] <= view[1] + view[3] + 0.5,
        "{key} at {row:?} is outside {view:?}"
    );
}

#[test]
fn the_palette_scrolls_to_a_completed_item() {
    let (mut state, list, last) = long_done_list();
    state.completed_expanded = false;
    state.refresh_lists();
    let mut rt = real_app_with(state, DESKTOP);
    command(&mut rt, 'k', false);
    type_text(&mut rt, "zanzibar");
    press(&mut rt, Key::Enter);
    finish_animations(&mut rt);
    assert_eq!(rt.state.active_note.as_ref().unwrap().id, list);
    assert!(rt.state.completed_expanded);
    assert!(offset(&rt, &scroll_key(&rt)).abs() > 300.0);
    assert_in_view(&rt, &format!("todo-completed-row-{last}"));
}

#[test]
fn mobile_search_quotes_the_match_and_goes_to_it_without_a_keyboard() {
    let (mut state, list, last) = long_done_list();
    state.completed_expanded = false;
    let mut lines = vec![NewBlockInput::paragraph("Filler"); 60];
    lines[50] = NewBlockInput::paragraph("The quokka lives here");
    let long = state.core.create_note("Animals", "note", Some(lines), false).unwrap();
    state.refresh_lists();
    let mut rt = real_app_with(state, MOBILE);
    rt.update(|s, _| s.return_to_list());
    settle(&mut rt);
    assert!(on_screen(&rt, "60 of 60 done"));
    click(&mut rt, "btn-mobile-search-toggle");

    let quokka = format!("block-row-{}", long.blocks[50].id);
    let zanzibar = format!("todo-completed-row-{last}");
    for (query, quote, note, row) in [
        ("quokka", "The quokka lives here", &long.id, &quokka),
        ("zanzibar", "Fly to zanzibar", &list, &zanzibar),
    ] {
        // Tapped, then opened with Enter.
        for enter in [false, true] {
            rt.update(|s, tx| {
                s.mobile_search_edit = TextEdit::new("");
                tx.focus("mobile-search-input", false);
            });
            settle(&mut rt);
            type_text(&mut rt, query);
            assert!(on_screen(&rt, quote), "{query}");
            if enter {
                press(&mut rt, Key::Enter);
            } else {
                click(&mut rt, &format!("note-item-{note}"));
            }
            finish_animations(&mut rt);
            assert_eq!(rt.state.mobile_pane, MobilePane::Editor);
            assert_eq!(rt.state.active_note.as_ref().unwrap().id, *note);
            assert_in_view(&rt, row);
            assert_eq!(focused(&rt), "", "no field has the keyboard up");
            click(&mut rt, "mobile-back-btn");
        }
    }
    // Without a search, rows say what they always did.
    click(&mut rt, "mobile-search-clear");
    assert!(on_screen(&rt, "60 of 60 done") && !on_screen(&rt, "Fly to zanzibar"));
}

#[test]
fn a_pasted_code_fence_keeps_its_language() {
    let mut rt = note_with(&[("paragraph", ""), ("paragraph", "After")], "note");
    focus_block(&mut rt, 0, 0);
    rt.paste("```rust\nfn main() {}\n```\nDone");
    settle(&mut rt);
    let got: Vec<_> = blocks(&rt).iter().map(|b| (b.block_type.as_str(), b.content.as_str())).collect();
    assert_eq!(got, [("code", "fn main() {}"), ("paragraph", "Done"), ("paragraph", "After")]);
    assert_eq!(code_language(&blocks(&rt)[0].props_json), "rust");
    assert!(on_screen(&rt, "rust"));
}

/// The server says the token is wrong: one try, then quiet until something could change that.
#[test]
fn a_rejected_token_is_not_tried_again_by_itself() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&tries);
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let (mut request, mut chunk) = (Vec::new(), [0; 4096]);
            while let Ok(n @ 1..) = stream.read(&mut chunk) {
                request.extend_from_slice(&chunk[..n]);
            }
            if request.starts_with(b"POST /api/sync") {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let core = Arc::new(InMemoryCore::new_empty());
    core.sync_patch_config(Some(&url), Some("wrong"), None, None).unwrap();
    let worker = crate::sync_worker::SyncWorker::spawn(core.clone());
    let wait_for = |count: usize| {
        let start = Instant::now();
        while tries.load(Ordering::SeqCst) < count || worker.status() != SyncStatus::AuthError {
            assert!(start.elapsed() < Duration::from_secs(10), "no try number {count}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for(1);
    // Longer than the first two retries used to take, with an edit in between.
    let start = Instant::now();
    worker.notify_local_change();
    while start.elapsed() < Duration::from_millis(3300) {
        assert_eq!(worker.status(), SyncStatus::AuthError, "no flicker");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(tries.load(Ordering::SeqCst), 1);
    worker.trigger_sync_now();
    wait_for(2);
    worker.notify_config_changed();
    wait_for(3);
}

#[test]
fn code_block_cmd_enter_exit_is_undoable_and_redoable() {
    // Include a trailing paragraph ("after") to verify caret never leaks into it on Undo or Redo.
    let mut rt = note_with(&[("code", "one"), ("paragraph", "after")], "note");
    let code_id = blocks(&rt)[0].id.clone();
    click(&mut rt, &block_input_key(&code_id));
    rt.update(|s, tx| {
        if let Some(ed) = s.block_edits.get_mut(&code_id) {
            ed.set_caret(3);
        }
        s.insert_paragraph_after(&code_id, tx);
    });
    settle(&mut rt);
    assert_eq!(blocks(&rt).len(), 3);
    assert_eq!(blocks(&rt)[1].block_type, "paragraph");

    // ⌘Z removes the inserted paragraph and returns caret to the end of the code block ("one").
    command(&mut rt, 'z', false);
    assert_eq!(blocks(&rt).len(), 2);
    type_text(&mut rt, "Q");
    assert_eq!(blocks(&rt)[0].content, "oneQ");
    assert_eq!(blocks(&rt)[1].content, "after");

    // Undo "Q", then ⌘⇧Z restores the inserted paragraph and puts caret inside it (not in "after").
    command(&mut rt, 'z', false);
    assert_eq!(blocks(&rt)[0].content, "one");
    // Re-exit with ⌘Enter, undo, redo, and type into the restored paragraph.
    rt.update(|s, tx| s.insert_paragraph_after(&code_id, tx));
    settle(&mut rt);
    command(&mut rt, 'z', false);
    assert_eq!(blocks(&rt).len(), 2);
    command(&mut rt, 'z', true);
    assert_eq!(blocks(&rt).len(), 3);
    type_text(&mut rt, "R");
    assert_eq!(blocks(&rt)[0].content, "one");
    assert_eq!(blocks(&rt)[1].content, "R");
    assert_eq!(blocks(&rt)[2].content, "after");
}

#[test]
fn undo_never_overwrites_remote_edit_awaiting_ui_refresh() {
    // Case 1: Remote edit arrives after local flush, before UI reload.
    let mut rt = note_with(&[("paragraph", "start")], "note");
    let block = blocks(&rt)[0].clone();
    click(&mut rt, &block_input_key(&block.id));
    type_text(&mut rt, " local");
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    assert_eq!(blocks(&rt)[0].content, "start local");

    rt.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: block.note_id.clone(),
            id: Some(block.id.clone()),
            position: Some(block.position.clone()),
            block_type: block.block_type.clone(),
            content: "remote winner".to_string(),
            checked: Some(block.checked),
            indent: Some(block.indent),
            props_json: Some(block.props_json.clone()),
        })
        .unwrap();

    command(&mut rt, 'z', false);
    let live = rt.state.core.get_note(&block.note_id).unwrap();
    assert_eq!(live.blocks[0].content, "remote winner");
    assert_eq!(blocks(&rt)[0].content, "remote winner");

    // Case 2: Remote edit arrives DURING the 140ms local debounce window (NO local flush yet!).
    let mut rt2 = note_with(&[("paragraph", "start")], "note");
    let b2 = blocks(&rt2)[0].clone();
    click(&mut rt2, &block_input_key(&b2.id));
    type_text(&mut rt2, " debounced");
    assert!(
        rt2.state.has_unsaved_edits(),
        "edit should still be in the debounce window"
    );
    rt2.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: b2.note_id.clone(),
            id: Some(b2.id.clone()),
            position: Some(b2.position.clone()),
            block_type: b2.block_type.clone(),
            content: "remote during debounce".to_string(),
            checked: Some(b2.checked),
            indent: Some(b2.indent),
            props_json: Some(b2.props_json.clone()),
        })
        .unwrap();

    command(&mut rt2, 'z', false);
    let live2 = rt2.state.core.get_note(&b2.note_id).unwrap();
    assert_eq!(live2.blocks[0].content, "remote during debounce");
    assert_eq!(blocks(&rt2)[0].content, "remote during debounce");

    // Case 3: Remote edit arrives during debounce AND a background sync refresh runs before ⌘Z.
    let mut rt3 = note_with(&[("paragraph", "start")], "note");
    let b3 = blocks(&rt3)[0].clone();
    click(&mut rt3, &block_input_key(&b3.id));
    type_text(&mut rt3, " debounced");
    rt3.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: b3.note_id.clone(),
            id: Some(b3.id.clone()),
            position: Some(b3.position.clone()),
            block_type: b3.block_type.clone(),
            content: "remote synced during debounce".to_string(),
            checked: Some(b3.checked),
            indent: Some(b3.indent),
            props_json: Some(b3.props_json.clone()),
        })
        .unwrap();
    rt3.update(|s, _| s.reload_active_note_preserve_edits());
    settle(&mut rt3);

    command(&mut rt3, 'z', false);
    let live3 = rt3.state.core.get_note(&b3.note_id).unwrap();
    assert_eq!(live3.blocks[0].content, "remote synced during debounce");
    assert_eq!(blocks(&rt3)[0].content, "remote synced during debounce");
}

#[test]
fn blank_line_removal_preserves_earlier_indent_and_check_undo() {
    let mut rt = note_with(
        &[("todo", "alpha"), ("todo", "beta"), ("todo", "gamma")],
        "list",
    );
    let beta_id = blocks(&rt)[1].id.clone();
    let gamma_id = blocks(&rt)[2].id.clone();

    // 1. Check gamma
    rt.update(|s, _| s.toggle_todo(&gamma_id));
    settle(&mut rt);
    // 2. Indent beta
    rt.update(|s, _| s.indent_block(&beta_id, 1));
    settle(&mut rt);
    // 3. Caret at start of beta -> press Enter to open blank line above
    click(&mut rt, &block_input_key(&beta_id));
    rt.update(|s, tx| {
        if let Some(ed) = s.block_edits.get_mut(&beta_id) {
            ed.set_caret(0);
        }
        s.on_block_enter(&beta_id, tx);
    });
    settle(&mut rt);
    // 4. Blank line is above (original beta_id) -> remove it via empty Enter
    rt.update(|s, tx| s.on_block_enter(&beta_id, tx));
    settle(&mut rt);
    // 5. Press ⌘Z once: must NOT uncheck gamma!
    command(&mut rt, 'z', false);
    let gamma = blocks(&rt).iter().find(|b| b.id == gamma_id).unwrap().clone();
    assert!(gamma.checked, "gamma must remain checked after one ⌘Z");
}

#[test]
fn inserted_paragraph_undo_and_redo_never_destroy_remote_text() {
    // Undo case: Device A exits code block with ⌘Enter; remote edits the new paragraph; ⌘Z must not delete it.
    let mut rt = note_with(&[("code", "one"), ("paragraph", "after")], "note");
    let code_id = blocks(&rt)[0].id.clone();
    click(&mut rt, &block_input_key(&code_id));
    rt.update(|s, tx| s.insert_paragraph_after(&code_id, tx));
    settle(&mut rt);
    let inserted = blocks(&rt)[1].clone();
    assert_eq!(inserted.content, "");

    rt.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: inserted.note_id.clone(),
            id: Some(inserted.id.clone()),
            position: Some(inserted.position.clone()),
            block_type: inserted.block_type.clone(),
            content: "remote".to_string(),
            checked: Some(inserted.checked),
            indent: Some(inserted.indent),
            props_json: Some(inserted.props_json.clone()),
        })
        .unwrap();

    command(&mut rt, 'z', false);
    let live = rt.state.core.get_note(&inserted.note_id).unwrap();
    assert_eq!(live.blocks.len(), 3);
    assert_eq!(live.blocks[1].content, "remote");
    assert_eq!(blocks(&rt)[1].content, "remote");

    // Redo case: Device A undoes ⌘Enter; remote restores the paragraph with content; ⌘⇧Z must not overwrite it.
    let mut rt2 = note_with(&[("code", "one"), ("paragraph", "after")], "note");
    let code_id2 = blocks(&rt2)[0].id.clone();
    click(&mut rt2, &block_input_key(&code_id2));
    rt2.update(|s, tx| s.insert_paragraph_after(&code_id2, tx));
    settle(&mut rt2);
    let inserted2 = blocks(&rt2)[1].clone();
    command(&mut rt2, 'z', false);
    assert_eq!(blocks(&rt2).len(), 2);

    rt2.state
        .core
        .upsert_block(&crate::bridge::UpsertBlockParams {
            note_id: inserted2.note_id.clone(),
            id: Some(inserted2.id.clone()),
            position: Some(inserted2.position.clone()),
            block_type: "paragraph".to_string(),
            content: "remote restored".to_string(),
            checked: Some(false),
            indent: Some(0),
            props_json: Some(String::new()),
        })
        .unwrap();

    command(&mut rt2, 'z', true);
    let live2 = rt2.state.core.get_note(&inserted2.note_id).unwrap();
    assert_eq!(live2.blocks.len(), 3);
    assert_eq!(live2.blocks[1].content, "remote restored");
    assert_eq!(blocks(&rt2)[1].content, "remote restored");
}

#[test]
fn remote_delete_and_trash_clear_stale_pending_writes() {
    // Case A: Remotely deleted block during debounce — reload, undo, and flush must never resurrect it.
    let mut rt = note_with(&[("paragraph", "keep"), ("paragraph", "doomed")], "note");
    let note_id = rt.state.active_note.as_ref().unwrap().id.clone();
    let doomed_id = blocks(&rt)[1].id.clone();
    click(&mut rt, &block_input_key(&doomed_id));
    type_text(&mut rt, " local");
    assert!(rt.state.has_unsaved_edits());

    rt.state.core.delete_block(&doomed_id).unwrap();
    rt.update(|s, _| s.reload_active_note_preserve_edits());
    settle(&mut rt);
    assert!(!rt.state.has_unsaved_edits(), "reload must prune deleted pending block");
    command(&mut rt, 'z', false);
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    let live = rt.state.core.get_note(&note_id).unwrap();
    assert_eq!(live.blocks.len(), 1);
    assert_eq!(live.blocks[0].content, "keep");

    // Case A2: Same remote deletion WITHOUT reload before flush — atomic flush must not resurrect it.
    let mut rt_no_reload = note_with(&[("paragraph", "keep"), ("paragraph", "doomed")], "note");
    let note_id2 = rt_no_reload.state.active_note.as_ref().unwrap().id.clone();
    let doomed_id2 = blocks(&rt_no_reload)[1].id.clone();
    click(&mut rt_no_reload, &block_input_key(&doomed_id2));
    type_text(&mut rt_no_reload, " local");
    rt_no_reload.state.core.delete_block(&doomed_id2).unwrap();
    rt_no_reload.update(|s, _| s.flush_pending_edits());
    settle(&mut rt_no_reload);
    let live2 = rt_no_reload.state.core.get_note(&note_id2).unwrap();
    assert_eq!(live2.blocks.len(), 1);
    assert!(!rt_no_reload.state.has_unsaved_edits());

    // Case B: Remotely renamed + trashed list during debounce — undo + flush must never overwrite Trash.
    let mut rt3 = note_with(&[("todo", "body")], "list");
    let note_id3 = rt3.state.active_note.as_ref().unwrap().id.clone();
    click(&mut rt3, "note-title-input");
    type_text(&mut rt3, "Q");
    assert!(rt3.state.has_unsaved_edits());

    rt3.state
        .core
        .update_note_meta(&note_id3, Some("remote"), None, Some(true), None)
        .unwrap();
    command(&mut rt3, 'z', false);
    rt3.update(|s, _| s.flush_pending_edits());
    settle(&mut rt3);
    let live3 = rt3.state.core.get_note(&note_id3).unwrap();
    assert!(live3.trashed);
    assert_eq!(live3.title, "remote");
    assert!(!rt3.state.has_unsaved_edits());
}

#[test]
fn failed_core_read_keeps_text_undo_step() {
    let (mut rt, core) = failing_note(&["Hello"]);
    focus_block(&mut rt, 0, 5);
    type_text(&mut rt, " world");
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    assert_eq!(contents(&rt), ["Hello world"]);

    *core.failing.lock().unwrap() = vec!["get_note"];
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["Hello world"]);
    assert!(
        rt.state.toast.as_ref().is_some_and(|t| t.message.contains("Couldn't undo")),
        "read error should surface instead of silently dropping the step"
    );

    core.failing.lock().unwrap().clear();
    command(&mut rt, 'z', false);
    assert_eq!(contents(&rt), ["Hello"]);
}

#[test]
fn backspace_empty_line_never_discards_failed_save_on_previous_block() {
    let (mut rt, core) = failing_note(&["One", ""]);
    *core.failing.lock().unwrap() = vec!["upsert_block"];
    focus_block(&mut rt, 0, 3);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.flush_pending_edits());
    settle(&mut rt);
    assert_eq!(rt.state.save_error.as_deref(), Some("disk full"));
    assert!(rt.state.has_unsaved_edits());

    focus_block(&mut rt, 1, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!(contents(&rt), ["One!"]);
    assert!(
        rt.state.has_unsaved_edits(),
        "unsaved text on previous block must stay pending when only the empty block was deleted"
    );

    core.failing.lock().unwrap().clear();
    click(&mut rt, "btn-save-retry");
    assert_eq!(stored(&core, &rt), ["One!"]);
}

#[test]
fn copying_code_shows_inline_copied_confirmation_and_resets() {
    let mut rt = demo("note-arch", DESKTOP);
    let code_id = blocks(&rt)
        .iter()
        .find(|b| b.block_type == "code")
        .expect("demo note has a code block")
        .id
        .clone();
    click(&mut rt, &format!("btn-copy-code-{code_id}"));
    assert_eq!(
        rt.state.copied_code_block.as_ref().map(|(id, _)| id.as_str()),
        Some(code_id.as_str())
    );
    assert!(on_screen(&rt, "Copied"), "inline Copied state should render on the code card");

    // Advances past the 1.4s inline feedback window and clears cleanly.
    rt.update(|s, tx| {
        s.poll_frame(10.0, tx);
        assert!(s.copied_code_block.is_some());
        s.poll_frame(10.0 + crate::state::CODE_COPY_SECS - 0.1, tx);
        assert!(s.copied_code_block.is_some());
        assert!(s.poll_frame(10.0 + crate::state::CODE_COPY_SECS, tx));
        assert!(s.copied_code_block.is_none());
    });
    settle(&mut rt);
    assert!(on_screen(&rt, "Copy"));
}

#[test]
fn completing_every_list_item_shows_calm_all_done_state() {
    let mut rt = demo("list-market", DESKTOP);
    assert!(rt.find("list-all-done").is_none());
    let open_ids: Vec<String> = blocks(&rt)
        .iter()
        .filter(|b| b.block_type == "todo" && !b.checked)
        .map(|b| b.id.clone())
        .collect();
    assert!(!open_ids.is_empty());
    for id in &open_ids {
        click(&mut rt, &format!("todo-check-{id}"));
    }
    assert!(
        rt.find("list-all-done").is_some(),
        "completing every item should mount the calm All done state"
    );
    assert!(on_screen(&rt, "All done"));

    // Unchecking an item returns to the normal open list.
    if !rt.state.completed_expanded {
        click(&mut rt, "btn-toggle-completed");
    }
    click(&mut rt, &format!("todo-check-{}", open_ids[0]));
    assert!(rt.find("list-all-done").is_none());
}

#[test]
fn unified_headline_starts_as_h1_returns_to_body_and_unformats() {
    let mut rt = runtime(AppState::new_empty_for_test(), MOBILE);
    click(&mut rt, "btn-new-note");
    let b0 = blocks(&rt)[0].id.clone();
    assert_eq!(blocks(&rt)[0].block_type, "h1");
    assert_eq!(focused(&rt), block_input_key(&b0));

    type_text(&mut rt, "First line headline");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "First line headline");

    // Return automatically switches to a body paragraph.
    press(&mut rt, Key::Enter);
    assert_eq!(blocks(&rt).len(), 2);
    assert_eq!(blocks(&rt)[1].block_type, "paragraph");
    type_text(&mut rt, "Body text");

    // Headline is not special: tapping `H` on the mobile bar removes its formatting cleanly.
    focus_block(&mut rt, 0, 0);
    click(&mut rt, "btn-mob-heading");
    assert_eq!(blocks(&rt)[0].block_type, "paragraph");
    assert_eq!(contents(&rt)[0], "First line headline");
    click(&mut rt, "btn-mob-heading");
    assert_eq!(blocks(&rt)[0].block_type, "h1");

    // Backspace at caret 0 also removes heading formatting without deleting text.
    focus_block(&mut rt, 0, 0);
    press(&mut rt, Key::Backspace);
    assert_eq!(blocks(&rt)[0].block_type, "paragraph");
    assert_eq!(contents(&rt)[0], "First line headline");

    // Tapping `/` on the mobile bar opens the slash menu without erasing text.
    click(&mut rt, "btn-mob-slash");
    assert!(rt.state.slash_menu.is_some());
    rt.update(|_, tx| tx.scroll_into_view("slash-opt-quote"));
    settle(&mut rt);
    click(&mut rt, "slash-opt-quote");
    assert_eq!(blocks(&rt)[0].block_type, "quote");
    assert_eq!(contents(&rt)[0], "First line headline");
}
