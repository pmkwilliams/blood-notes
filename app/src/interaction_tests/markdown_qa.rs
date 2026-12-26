//! Found by release QA for v0.1.15 in the note editor and its Markdown storage.

use super::*;
use crate::bridge::NoteDetail;
use crate::doc::{
    doc_edit_title, doc_edit_to_blocks, note_to_doc_edit, parse_inline_marks, pending_doc_to_edit,
    rich_doc_edit, serialize_inline_marks,
};
use rune::MarkRange;

fn stored_note(title: &str, blocks: &[(&str, &str)]) -> NoteDetail {
    NoteDetail {
        id: "n".into(),
        title: title.into(),
        kind: "note".into(),
        pinned: false,
        trashed: false,
        created_at: 0,
        updated_at: 0,
        hlc: String::new(),
        preview: String::new(),
        todo_done: 0,
        todo_total: 0,
        tags: Vec::new(),
        blocks: blocks
            .iter()
            .enumerate()
            .map(|(i, (kind, content))| BlockItem {
                id: format!("b{i}"),
                note_id: "n".into(),
                position: format!("a{i}"),
                block_type: kind.to_string(),
                content: content.to_string(),
                checked: false,
                indent: 0,
                deleted: false,
                hlc: String::new(),
                updated_at: 0,
                props_json: String::new(),
            })
            .collect(),
    }
}

fn headings(note: &NoteDetail) -> Vec<String> {
    let edit = note_to_doc_edit(note);
    edit.paragraphs()
        .into_iter()
        .filter(|p| p.block == Block::Heading(1))
        .map(|p| edit.text[p.range].to_string())
        .collect()
}

/// v0.1.14 recognises the first block as the note's headline only when the stored first
/// line, or its own reading of it, equals the note title. A headline with no formatting is
/// therefore stored exactly as the title.
#[test]
fn a_headline_with_literal_markup_is_stored_in_a_form_v0_1_14_still_matches() {
    for typed in ["2*3*4", "*word*", "run `make test` now", "__init__.py notes"] {
        let mut rt = doc_app(&[("h1", "")]);
        focus_doc(&mut rt, 0);
        type_text(&mut rt, typed);
        rt.update(|s, _| s.flush_pending_edits());
        let note = rt.state.active_note.as_ref().unwrap();
        assert_eq!(doc_lines(&rt), [typed]);
        assert_eq!(
            note.blocks[0].content, note.title,
            "v0.1.14 will show two headlines for a note titled {typed:?}"
        );
    }
}

/// Notes exactly as v0.1.14 left them after typing the headline, reopening and editing the
/// body once: the title is v0.1.14's reading of the first line.
#[test]
fn notes_last_saved_by_v0_1_14_open_with_one_headline() {
    for (title, first_line) in [
        ("rm *.o */.tmp", "rm *.o **/*.tmp"),
        (r"\not italic\", r"\*not italic\*"),
        (r"copy C:\src\.rs D:\out\.bak", r"copy C:\src\*.rs D:\out\*.bak"),
        (r"x \\ y \\z", r"x \\ y \\*z*"),
    ] {
        let note = stored_note(title, &[("h1", first_line), ("paragraph", "body")]);
        assert_eq!(headings(&note).len(), 1, "{first_line:?} opened as {:?}", headings(&note));
    }
}

/// A first line holding only inline-code whitespace has no visible text, so it is not the
/// headline.
#[test]
fn an_inline_code_space_on_the_first_line_does_not_duplicate_the_headline() {
    let edit = rich_doc_edit(
        " \nReal title",
        vec![MarkRange::new(0..1, Mark::Code)],
        vec![Block::Paragraph, Block::Paragraph],
    );
    let blocks = doc_edit_to_blocks(&edit);
    let reopened = pending_doc_to_edit(&doc_edit_title(&edit), &blocks);
    assert_eq!(reopened.text, edit.text);
}

/// Italic text straight after a tag that ends in `-` or `_`, inside bold.
#[test]
fn italic_after_a_tag_inside_bold_round_trips() {
    for (text, cut) in [("#work-x", 6), ("#snake_tag__é", 12)] {
        let marks = [
            MarkRange::new(0..text.len(), Mark::Bold),
            MarkRange::new(cut..text.len(), Mark::Italic),
        ];
        let md = serialize_inline_marks(text, 0, text.len(), &marks);
        let (plain, _) = parse_inline_marks(&md);
        assert_eq!(plain, text, "stored as {md:?}");
    }
}

fn two_code_blocks() -> Rt {
    let mut state = AppState::new_empty_for_test();
    let code = |lang: &str, text: &str| NewBlockInput {
        props_json: format!(r#"{{"lang":"{lang}"}}"#),
        ..NewBlockInput::typed("code", text)
    };
    let blocks = vec![
        NewBlockInput::typed("h1", "Code"),
        code("rust", "fn a() {}\nfn b() {}"),
        code("sql", "SELECT 1;\nSELECT 2;"),
    ];
    let note = state.core.create_note("", "note", Some(blocks), false).unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    real_app_with(state, DESKTOP)
}

fn code_blocks(rt: &Rt) -> Vec<(String, String)> {
    blocks(rt)
        .iter()
        .filter(|b| b.block_type == "code")
        .map(|b| (code_language(&b.props_json), b.content.clone()))
        .collect()
}

#[test]
fn editing_both_adjacent_code_blocks_before_one_save_keeps_them_apart() {
    let mut rt = two_code_blocks();
    let at = rt.state.doc_edit.text.find("fn a").unwrap();
    focus_doc(&mut rt, at);
    type_text(&mut rt, "pub ");
    let at = rt.state.doc_edit.text.find("SELECT 2").unwrap();
    focus_doc(&mut rt, at);
    type_text(&mut rt, "-- ");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(
        code_blocks(&rt),
        [
            ("rust".to_string(), "pub fn a() {}\nfn b() {}".to_string()),
            ("sql".to_string(), "SELECT 1;\n-- SELECT 2;".to_string()),
        ]
    );
}

/// Return at the end of the first code block continues that block, on screen and when saved.
#[test]
fn a_line_added_at_the_end_of_a_code_block_stays_in_that_block() {
    let mut rt = two_code_blocks();
    let at = rt.state.doc_edit.text.find("fn b() {}").unwrap() + "fn b() {}".len();
    focus_doc(&mut rt, at);
    press(&mut rt, Key::Enter);
    type_text(&mut rt, "fn c() {}");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(
        code_blocks(&rt),
        [
            ("rust".to_string(), "fn a() {}\nfn b() {}\nfn c() {}".to_string()),
            ("sql".to_string(), "SELECT 1;\nSELECT 2;".to_string()),
        ]
    );
}

/// The core accepts non-ASCII letters in tags, so escaping must too.
#[test]
fn escaping_leaves_non_ascii_tags_intact() {
    let text = "_a_ #café_";
    let md = serialize_inline_marks(text, 0, text.len(), &[]);
    assert!(md.ends_with("#café_"), "stored as {md:?}");
}

/// Typed backticks and tildes stay text, so code and strikethrough have shortcuts.
#[test]
fn code_and_strikethrough_have_shortcuts() {
    let mut rt = doc_app(&[("h1", "Title"), ("paragraph", "run make now gone")]);
    let select = |rt: &mut Rt, word: &str| {
        let at = rt.state.doc_edit.text.find(word).unwrap();
        focus_doc(rt, at);
        rt.update(|s, _| s.doc_edit.set_selection(at, at + word.len()));
        settle(rt);
    };
    select(&mut rt, "make");
    command(&mut rt, 'e', false);
    select(&mut rt, "gone");
    command(&mut rt, 'x', true);
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(blocks(&rt)[1].content, "run `make` now ~~gone~~");
    assert_eq!(doc_lines(&rt), ["Title", "run make now gone"]);
}

fn reopened(rt: &Rt) -> Vec<String> {
    let edit = note_to_doc_edit(rt.state.active_note.as_ref().unwrap());
    edit.text.split('\n').map(str::to_string).collect()
}

/// Found in review: `*word*` and `_word_` read as the same italics, so the save kept
/// the old spelling under the new title.
#[test]
fn changing_only_the_punctuation_of_a_literal_headline_is_saved() {
    let mut rt = doc_app(&[("h1", ""), ("paragraph", "Body")]);
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "*word*");
    rt.update(|s, _| s.flush_pending_edits());
    rt.update(|s, _| s.doc_edit.set_selection(0, 6));
    type_text(&mut rt, "_word_");
    rt.update(|s, _| s.flush_pending_edits());
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!((note.title.as_str(), note.blocks[0].content.as_str()), ("_word_", "_word_"));
    assert_eq!(reopened(&rt), ["_word_", "Body"]);
    assert!(note_to_doc_edit(note).marks().is_empty());
}

/// Found in review: an old-style separate title is kept when the first paragraph only
/// resembles it.
#[test]
fn a_separate_title_that_only_resembles_the_first_paragraph_is_kept() {
    for (title, first) in [
        ("foo_bar", "foobar"),
        (r"C:\temp", "C:temp"),
        ("Plan", "*Plan"),
        ("Plan_", "Plan"),
        ("my_plan", "myplan"),
        ("Plan", "Plan_"),
        ("__init__", "init"),
        ("2*3", "23"),
    ] {
        let note = stored_note(title, &[("paragraph", first), ("paragraph", "Body")]);
        let edit = note_to_doc_edit(&note);
        assert_eq!(edit.text, format!("{title}\n{first}\nBody"));
    }
}

/// Found in review: backtick, space, backtick typed as the headline is text, not an
/// empty code span.
#[test]
fn a_headline_typed_as_backticks_around_a_space_stays_as_typed() {
    let mut rt = doc_app(&[("h1", ""), ("paragraph", "Body")]);
    focus_doc(&mut rt, 0);
    type_text(&mut rt, "` `");
    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(rt.state.active_note.as_ref().unwrap().title, "` `");
    assert_eq!(reopened(&rt), ["` `", "Body"]);
}

/// An inline-code space, a soft break and then the title, all in the first block.
#[test]
fn a_title_after_a_soft_break_and_an_inline_code_space_is_not_duplicated() {
    let note = stored_note("Real title", &[("paragraph", "` `\nReal title"), ("paragraph", "Body")]);
    assert_eq!(note_to_doc_edit(&note).text, " \nReal title\nBody");
}

/// A note as v0.1.14 leaves it (the title is its reading of the headline), opened here
/// with one character typed at the end of the body.
fn body_edit(title: &str, headline: &str) -> Rt {
    let mut state = AppState::new_empty_for_test();
    let blocks = vec![NewBlockInput::typed("h1", headline), NewBlockInput::paragraph("body")];
    let note = state.core.create_note(title, "note", Some(blocks), false).unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    let mut rt = real_app_with(state, DESKTOP);
    let end = rt.state.doc_edit.text.len();
    focus_doc(&mut rt, end);
    type_text(&mut rt, "!");
    rt.update(|s, _| s.flush_pending_edits());
    rt
}

/// Found by QA against a real v0.1.14 build: typing in the body must leave such a
/// headline and its title exactly as v0.1.14 saved them, or v0.1.14 adds a second
/// headline on its next visit.
#[test]
fn a_body_edit_leaves_a_v0_1_14_headline_and_its_title_alone() {
    for (title, headline) in [
        (r"copy C:\src\.rs D:\out\.bak", r"copy C:\src\*.rs D:\out\*.bak"),
        (r"\not italic\", r"\*not italic\*"),
        ("rm *.o */.tmp", "rm *.o **/*.tmp"),
        (r"x \\ y \\z", r"x \\ y \\*z*"),
        ("234", "2*3*4"),
    ] {
        let rt = body_edit(title, headline);
        let note = rt.state.active_note.as_ref().unwrap();
        assert_eq!((note.title.as_str(), note.blocks[0].content.as_str()), (title, headline));
        assert_eq!(note.blocks[1].content, "body!");
    }
}

/// Emphasis that covers only a space is never written, so it is not formatting.
#[test]
fn a_headline_with_emphasis_on_a_space_only_is_stored_as_typed() {
    let edit = rich_doc_edit(
        "2*3*4 \nbody",
        vec![MarkRange::new(5..6, Mark::Italic)],
        vec![Block::Heading(1), Block::Paragraph],
    );
    assert_eq!(doc_edit_to_blocks(&edit)[0].content, "2*3*4 ");
}

#[test]
fn an_inline_code_space_then_a_soft_break_does_not_duplicate_the_headline() {
    let edit = rich_doc_edit(
        " \nReal title",
        vec![MarkRange::new(0..1, Mark::Code)],
        vec![Block::Paragraph, Block::Paragraph],
    )
    .with_soft_breaks(vec![1]);
    let reopened = pending_doc_to_edit(&doc_edit_title(&edit), &doc_edit_to_blocks(&edit));
    assert_eq!(reopened.text, edit.text);
}

/// Found in review: the headline is the first block that shows text, here the second.
#[test]
fn a_literal_headline_below_a_blank_code_span_saves_a_change_of_punctuation() {
    let mut state = AppState::new_empty_for_test();
    let blocks = vec![
        NewBlockInput::paragraph("` `"),
        NewBlockInput::typed("h1", "*word*"),
        NewBlockInput::paragraph("Body"),
    ];
    let note = state.core.create_note("*word*", "note", Some(blocks), false).unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    let mut rt = real_app_with(state, DESKTOP);
    assert_eq!(doc_lines(&rt), [" ", "*word*", "Body"]);
    let at = rt.state.doc_edit.text.find("*word*").unwrap();
    focus_doc(&mut rt, at);
    rt.update(|s, _| s.doc_edit.set_selection(at, at + 6));
    type_text(&mut rt, "_word_");
    rt.update(|s, _| s.flush_pending_edits());
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!((note.title.as_str(), note.blocks[1].content.as_str()), ("_word_", "_word_"));
    assert_eq!(reopened(&rt), [" ", "_word_", "Body"]);
}

/// Found in review: code is shown as stored, so `**Plan**` in a code block is not the
/// headline `Plan`.
#[test]
fn a_separate_title_above_a_code_block_is_kept() {
    let note = stored_note("Plan", &[("code", "**Plan**"), ("paragraph", "Body")]);
    assert_eq!(note_to_doc_edit(&note).text, "Plan\n**Plan**\nBody");
}

#[test]
fn a_pairing_link_opens_whatever_the_case_of_its_scheme() {
    let mut state = AppState::new_empty_for_test();
    state.handle_open_url("BloodNotes://PAIR?url=https%3A%2F%2Fone.example&token=abc#section");
    let pending = state.pending_pair.as_ref().expect("the link opened a review");
    assert_eq!((pending.server_url.as_str(), pending.auth_token.as_str()), ("https://one.example", "abc"));
}

/// Found in review: the same stored bytes show differently under different titles, so
/// neither the old bytes nor the old title may be kept when what is shown changed.
#[test]
fn replacing_a_literal_headline_with_its_formatted_look_alike_is_saved() {
    for (stored, typed) in [("**Plan**", "Plan"), ("*word*", "word"), (r"\*a\*", "*a*")] {
        let mut state = AppState::new_empty_for_test();
        let blocks = vec![NewBlockInput::typed("h1", stored), NewBlockInput::paragraph("Body")];
        let note = state.core.create_note(stored, "note", Some(blocks), false).unwrap();
        state.refresh_lists();
        state.select_note(&note.id);
        let mut rt = real_app_with(state, DESKTOP);
        assert_eq!(doc_lines(&rt), [stored, "Body"], "a headline equal to its title is shown as typed");
        focus_doc(&mut rt, 0);
        rt.update(|s, _| s.doc_edit.set_selection(0, stored.len()));
        type_text(&mut rt, typed);
        rt.update(|s, _| s.flush_pending_edits());
        let note = rt.state.active_note.as_ref().unwrap();
        assert_eq!((note.title.as_str(), note.blocks[0].content.as_str()), (typed, typed));
        assert_eq!(reopened(&rt), [typed, "Body"]);
    }
}

/// The reverse: italics stored as `2*3*4` under the title `234`, retyped as plain text.
#[test]
fn retyping_a_formatted_headline_as_the_same_characters_is_saved() {
    let mut state = AppState::new_empty_for_test();
    let blocks = vec![NewBlockInput::typed("h1", "2*3*4"), NewBlockInput::paragraph("Body")];
    let note = state.core.create_note("234", "note", Some(blocks), false).unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    let mut rt = real_app_with(state, DESKTOP);
    assert_eq!(doc_lines(&rt), ["234", "Body"]);
    focus_doc(&mut rt, 0);
    rt.update(|s, _| s.doc_edit.set_selection(0, 3));
    type_text(&mut rt, "2*3*4");
    rt.update(|s, _| s.flush_pending_edits());
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!((note.title.as_str(), note.blocks[0].content.as_str()), ("2*3*4", "2*3*4"));
    assert_eq!(reopened(&rt), ["2*3*4", "Body"]);
}

fn opened(title: &str, lines: &[(&str, &str)]) -> Rt {
    let mut state = AppState::new_empty_for_test();
    let blocks = lines.iter().map(|(k, t)| NewBlockInput::typed(*k, *t)).collect();
    let note = state.core.create_note(title, "note", Some(blocks), false).unwrap();
    state.refresh_lists();
    state.select_note(&note.id);
    real_app_with(state, DESKTOP)
}

fn reloaded(rt: &Rt) -> String {
    let id = rt.state.active_note.as_ref().unwrap().id.clone();
    note_to_doc_edit(&rt.state.core.get_note(&id).unwrap()).text.clone()
}

/// The headline is stored as typed. Once a new first line sits above it, it is an
/// ordinary line, and the same bytes would be read as Markdown.
#[test]
fn a_line_added_above_a_literal_first_line_keeps_its_text() {
    for kind in ["paragraph", "bullet", "quote"] {
        let mut rt = opened("2*3*4", &[(kind, "2*3*4"), ("paragraph", "body")]);
        assert_eq!(doc_lines(&rt), ["2*3*4", "body"]);
        focus_doc(&mut rt, 0);
        type_text(&mut rt, "New top");
        press(&mut rt, Key::Enter);
        rt.update(|s, _| s.flush_pending_edits());
        assert_eq!(doc_lines(&rt), ["New top", "2*3*4", "body"]);
        assert_eq!(reloaded(&rt), "New top\n2*3*4\nbody", "first line was a {kind}");
    }
}

/// When the first line is emptied, the line below becomes the headline. Like any other
/// unformatted headline it is then stored as typed, equal to the title, which is how
/// v0.1.14 recognises it.
#[test]
fn a_paragraph_under_an_emptied_headline_is_stored_as_typed() {
    let mut rt = opened("Top", &[("h1", "Top"), ("paragraph", r"\*word\*"), ("paragraph", "body")]);
    focus_doc(&mut rt, 0);
    rt.update(|s, _| s.doc_edit.set_selection(0, 3));
    press(&mut rt, Key::Backspace);
    rt.update(|s, _| s.flush_pending_edits());
    let note = rt.state.active_note.as_ref().unwrap();
    assert_eq!(doc_lines(&rt), ["", "*word*", "body"]);
    assert_eq!((note.title.as_str(), note.blocks[1].content.as_str()), ("*word*", "*word*"));
    assert_eq!(reloaded(&rt), "\n*word*\nbody");
}

#[test]
fn a_line_that_becomes_the_headline_by_deletion_is_stored_as_typed() {
    for kind in ["paragraph", "bullet"] {
        let mut rt = opened("Top", &[(kind, "Top"), (kind, r"2\*3\*4"), ("paragraph", "body")]);
        focus_doc(&mut rt, 0);
        rt.update(|s, _| s.doc_edit.set_selection(0, 4));
        press(&mut rt, Key::Backspace);
        rt.update(|s, _| s.flush_pending_edits());
        let note = rt.state.active_note.as_ref().unwrap();
        assert_eq!(doc_lines(&rt), ["2*3*4", "body"]);
        assert_eq!((note.title.as_str(), note.blocks[0].content.as_str()), ("2*3*4", "2*3*4"), "{kind}");
        assert_eq!(reloaded(&rt), "2*3*4\nbody", "{kind}");
    }
}
