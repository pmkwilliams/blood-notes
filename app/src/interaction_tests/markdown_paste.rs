use super::*;
use crate::doc::note_to_doc_edit;
use rune::{ClipboardContent, MarkRange};

#[test]
fn pasting_markdown_into_a_new_note_formats_saves_and_reloads_losslessly() {
    let mut rt = doc_app(&[("h1", "")]);
    focus_doc(&mut rt, 0);

    let md = concat!(
        "# Weekly Plan\n\n",
        "Focus on **shipping** *cleanly* with ~~hacks~~ and `cargo test` #release\n\n",
        "## Checklist\n\n",
        "- [ ] Review **PR**\n",
        "- [x] Tag release\n",
        "  - Announce in chat\n",
        "1. Build macOS\n",
        "2. Build Android\n\n",
        "> Keep it simple\n\n",
        "---\n\n",
        "```rust\n",
        "fn main() {\n",
        "    println!(\"**not bold**\");\n",
        "}\n",
        "```\n",
    );
    rt.paste(md);
    settle(&mut rt);

    assert_eq!(
        doc_lines(&rt),
        [
            "Weekly Plan",
            "Focus on shipping cleanly with hacks and cargo test #release",
            "Checklist",
            "[ ] Review PR",
            "[x] Tag release",
            "Announce in chat",
            "Build macOS",
            "Build Android",
            "Keep it simple",
            "",
            "fn main() {",
            "    println!(\"**not bold**\");",
            "}",
        ]
    );
    assert_eq!(
        doc_blocks(&rt),
        [
            Block::Heading(1),
            Block::Paragraph,
            Block::Heading(2),
            Block::Bullet(0),
            Block::Bullet(0),
            Block::Bullet(1),
            Block::Numbered(0),
            Block::Numbered(0),
            Block::Quote,
            Block::Rule,
            Block::Code,
            Block::Code,
            Block::Code,
        ]
    );

    // Save to Blood Core and verify stored blocks, tags, and reload parity.
    rt.update(|s, _| s.flush_pending_edits());
    let saved = rt.state.active_note.as_ref().unwrap().clone();
    assert_eq!(saved.title, "Weekly Plan");
    assert_eq!(saved.tags, ["release"]);
    assert_eq!(saved.blocks[0].block_type, "h1");
    assert_eq!(
        saved.blocks[1].content,
        "Focus on **shipping** *cleanly* with ~~hacks~~ and `cargo test` #release"
    );
    assert_eq!(saved.blocks[3].block_type, "todo");
    assert!(!saved.blocks[3].checked);
    assert_eq!(saved.blocks[3].content, "Review **PR**");
    assert_eq!(saved.blocks[4].block_type, "todo");
    assert!(saved.blocks[4].checked);
    assert_eq!(saved.blocks[5].block_type, "bullet");
    assert_eq!(saved.blocks[5].indent, 1);
    assert_eq!(saved.blocks[10].block_type, "code");
    assert_eq!(
        saved.blocks[10].content,
        "fn main() {\n    println!(\"**not bold**\");\n}"
    );

    let reloaded = note_to_doc_edit(&saved);
    assert_eq!(reloaded.text, rt.state.doc_edit.text);
    assert_eq!(reloaded.blocks(), rt.state.doc_edit.blocks());
    assert_eq!(reloaded.marks(), rt.state.doc_edit.marks());

    // Single undo takes the entire formatted paste back; redo restores it.
    undo(&mut rt);
    assert_eq!(doc_lines(&rt), [""]);
    assert_eq!(doc_blocks(&rt), [Block::Heading(1)]);
    assert!(rt.state.doc_edit.marks().is_empty());

    redo(&mut rt);
    assert_eq!(doc_blocks(&rt), reloaded.blocks());
    assert_eq!(rt.state.doc_edit.marks(), reloaded.marks());
}

#[test]
fn copy_markdown_then_paste_into_new_note_round_trips() {
    let mut rt = doc_app(&[
        ("h1", "Notes"),
        ("paragraph", "With **bold** and `code`"),
        ("h2", "List"),
        ("todo", "Task **one**"),
        ("bullet", "Sub-item"),
        ("quote", "Wise words"),
        ("divider", ""),
        ("code", "let x = 1;\nlet y = 2;"),
    ]);
    rt.update(|s, tx| {
        s.export_active_markdown(tx);
    });
    settle(&mut rt);
    let copied = rt
        .take_copy_request()
        .expect("Copy Markdown wrote to clipboard")
        .to_string();

    // Open a brand new empty note and paste the copied Markdown.
    let mut target = doc_app(&[("h1", "")]);
    focus_doc(&mut target, 0);
    target.paste(copied);
    settle(&mut target);

    assert_eq!(target.state.doc_edit.text, rt.state.doc_edit.text);
    assert_eq!(target.state.doc_edit.blocks(), rt.state.doc_edit.blocks());
    assert_eq!(target.state.doc_edit.marks(), rt.state.doc_edit.marks());
}

#[test]
fn replacing_selection_with_formatted_same_text_marks_and_saves() {
    let mut rt = doc_app(&[("h1", "Title"), ("paragraph", "hello")]);
    let start = rt.state.doc_edit.text.find("hello").unwrap();
    focus_doc(&mut rt, start);
    rt.update(|s, _| s.doc_edit.set_selection(start, start + 5));
    settle(&mut rt);

    rt.paste("**hello**");
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Title", "hello"]);
    assert_eq!(
        rt.state.doc_edit.marks(),
        &[MarkRange::new(start..start + 5, Mark::Bold)]
    );

    rt.update(|s, _| s.flush_pending_edits());
    assert_eq!(blocks(&rt)[1].content, "**hello**");

    undo(&mut rt);
    assert!(rt.state.doc_edit.marks().is_empty());
}

#[test]
fn rich_html_paste_keeps_html_while_vscode_color_only_html_formats_markdown() {
    // 1. Genuine rich HTML from a browser/editor is handled by Rune's HTML paste.
    let mut rt = doc_app(&[("paragraph", "")]);
    focus_doc(&mut rt, 0);
    rt.paste_content(
        ClipboardContent::new("Hello world").with_html("<p><b>Hello</b> <i>world</i></p>"),
    );
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Hello world"]);
    assert_eq!(
        rt.state.doc_edit.marks(),
        &[
            MarkRange::new(0..5, Mark::Bold),
            MarkRange::new(6..11, Mark::Italic),
        ]
    );

    // 2. VS Code color-only HTML (no kept marks/blocks) falls through to Markdown formatting.
    let mut rt = doc_app(&[("h1", "")]);
    focus_doc(&mut rt, 0);
    let vscode_html = concat!(
        r#"<meta charset='utf-8'><div style="color:#d4d4d4;white-space:pre;">"#,
        r#"<div><span style="color:#569cd6"># Heading</span></div>"#,
        r#"<div><span style="color:#ce9178">**bold**</span></div></div>"#,
    );
    rt.paste_content(
        ClipboardContent::new("# Heading\n\n**bold**").with_html(vscode_html),
    );
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Heading", "bold"]);
    assert_eq!(doc_blocks(&rt), [Block::Heading(1), Block::Paragraph]);
    assert_eq!(
        rt.state.doc_edit.marks(),
        &[MarkRange::new(8..12, Mark::Bold)]
    );
}

#[test]
fn pasting_explicit_blocks_into_empty_new_note_and_midline_behaves_cleanly() {
    // Empty new note (H1) accepts an explicit H2 or bullet list as its first block.
    let mut rt = doc_app(&[("h1", "")]);
    focus_doc(&mut rt, 0);
    rt.paste("## Section\n- One\n- Two");
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Section", "One", "Two"]);
    assert_eq!(
        doc_blocks(&rt),
        [Block::Heading(2), Block::Bullet(0), Block::Bullet(0)]
    );

    // Pasting a multi-line list after existing text starts the list on the next line.
    let mut rt = doc_app(&[("paragraph", "Plan:")]);
    focus_doc(&mut rt, 5);
    rt.paste("- First\n- Second");
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Plan:", "First", "Second"]);
    assert_eq!(
        doc_blocks(&rt),
        [Block::Paragraph, Block::Bullet(0), Block::Bullet(0)]
    );

    // Pasting Markdown into a code block stays completely verbatim.
    let mut rt = doc_app(&[("code", "fn a() {}")]);
    focus_doc(&mut rt, 9);
    rt.paste("\n# Not heading\n**not bold**");
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["fn a() {}", "# Not heading", "**not bold**"]);
    assert_eq!(doc_blocks(&rt), [Block::Code, Block::Code, Block::Code]);
    assert!(rt.state.doc_edit.marks().is_empty());
}

#[test]
fn shift_cmd_v_pastes_html_and_markdown_as_plain_text_and_round_trips() {
    let board = rune::clipboard::memory();
    let mut rt = doc_app(&[("paragraph", "")]);
    rt.use_clipboard(&board);
    focus_doc(&mut rt, 0);

    // 1. Rich HTML payload pastes strictly as plain text with zero marks.
    board.set_content(
        ClipboardContent::new("Hello world").with_html("<p><b>Hello</b> <i>world</i></p>"),
    );
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Hello world"]);
    assert_eq!(doc_blocks(&rt), [Block::Paragraph]);
    assert!(rt.state.doc_edit.marks().is_empty());

    // Single undo reverts the plain-text paste; redo restores it.
    undo(&mut rt);
    assert_eq!(doc_lines(&rt), [""]);
    redo(&mut rt);
    assert_eq!(doc_lines(&rt), ["Hello world"]);
    assert!(rt.state.doc_edit.marks().is_empty());

    // 2. Markdown payload pastes literally (no heading, bold, list, or divider conversion)
    //    and survives save + reload losslessly.
    rt.update(|s, _| s.doc_edit.set_selection(0, s.doc_edit.text.len()));
    settle(&mut rt);
    let md = "# Heading\n\n**bold** *italic* `code`\n- [ ] task\n---";
    board.set_content(ClipboardContent::new(md));
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert_eq!(
        doc_lines(&rt),
        ["# Heading", "", "**bold** *italic* `code`", "- [ ] task", "---"]
    );
    assert_eq!(
        doc_blocks(&rt),
        [
            Block::Paragraph,
            Block::Paragraph,
            Block::Paragraph,
            Block::Paragraph,
            Block::Paragraph,
        ]
    );
    assert!(rt.state.doc_edit.marks().is_empty());

    rt.update(|s, _| s.flush_pending_edits());
    let saved = rt.state.active_note.as_ref().unwrap().clone();
    let reloaded = note_to_doc_edit(&saved);
    assert_eq!(reloaded.text, rt.state.doc_edit.text);
    assert_eq!(reloaded.blocks(), rt.state.doc_edit.blocks());
    assert!(reloaded.marks().is_empty());

    // 3. HTML-only clipboard (no plain-text form) extracts plain text with zero marks.
    rt.update(|s, _| s.doc_edit.set_selection(0, s.doc_edit.text.len()));
    settle(&mut rt);
    board.set_content(
        ClipboardContent::new("").with_html("<h1>Title</h1><p><b>Bold</b> <i>text</i></p>"),
    );
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Title", "Bold text"]);
    assert_eq!(doc_blocks(&rt), [Block::Paragraph, Block::Paragraph]);
    assert!(rt.state.doc_edit.marks().is_empty());

    // 4. Empty clipboard is a no-op and preserves any active selection.
    rt.update(|s, _| s.doc_edit.set_selection(0, 5));
    settle(&mut rt);
    board.set_content(ClipboardContent::default());
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Title", "Bold text"]);
    assert_eq!(rt.state.doc_edit.range(), (0, 5));
}

#[test]
fn right_click_context_menu_offers_paste_plain_text_after_paste_and_works() {
    let board = rune::clipboard::memory();
    let mut rt = doc_app(&[("paragraph", "hello world")]);
    rt.use_clipboard(&board);
    focus_doc(&mut rt, 0);
    rt.update(|s, _| s.doc_edit.set_selection(6, 11));
    settle(&mut rt);

    // Right-click opens the field context menu with Paste Plain Text directly after Paste.
    let (x, y) = rt.find("note-doc-input").expect("note-doc-input mounted");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);

    let menu = rt
        .popup_menu()
        .expect("right-clicking note-doc-input opens context menu")
        .clone();
    let items: Vec<(&str, &str)> = menu
        .entries()
        .iter()
        .filter_map(|e| match e {
            rune::PopupEntry::Item(i) => Some((i.id(), i.title())),
            _ => None,
        })
        .collect();
    let paste_idx = items
        .iter()
        .position(|(id, _)| *id == "paste")
        .expect("menu contains built-in paste");
    assert_eq!(
        items.get(paste_idx + 1),
        Some(&("paste-plain-text", "Paste Plain Text")),
        "Paste Plain Text must appear right after Paste: {items:?}"
    );
    let plain_item = menu.find("paste-plain-text").unwrap();
    assert!(plain_item.is_enabled());
    assert_eq!(
        plain_item.key_equivalent_shortcut().cloned(),
        "mod+shift+v".parse::<rune::Shortcut>().ok()
    );

    // Picking Paste Plain Text pastes rich HTML + Markdown verbatim with zero formatting.
    board.set_content(
        ClipboardContent::new("**earth**").with_html("<p><b>earth</b></p>"),
    );
    assert!(rt.resolve_popup(Some("paste-plain-text")).is_ok());
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["hello **earth**"]);
    assert!(rt.state.doc_edit.marks().is_empty());

    // Normal Paste from the context menu still formats rich HTML as before.
    rt.update(|s, _| s.doc_edit.set_selection(0, s.doc_edit.text.len()));
    settle(&mut rt);
    board.set_content(
        ClipboardContent::new("Bold").with_html("<p><b>Bold</b></p>"),
    );
    rt.key(KeyEvent::from(Key::ContextMenu));
    settle(&mut rt);
    assert!(rt.resolve_popup(Some("paste")).is_ok());
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Bold"]);
    assert_eq!(
        rt.state.doc_edit.marks(),
        &[MarkRange::new(0..4, Mark::Bold)]
    );

    // Right-clicking an unfocused note document focuses it and pastes plain text matching the
    // destination style (ignoring both HTML <i> and Markdown *...* from the clipboard).
    rt.update(|_, tx| tx.blur());
    settle(&mut rt);
    assert!(!rt.state.doc_focused);
    board.set_content(
        ClipboardContent::new(" *plain*").with_html("<p><i> plain</i></p>"),
    );
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(rt.resolve_popup(Some("paste-plain-text")).is_ok());
    settle(&mut rt);
    assert_eq!(doc_lines(&rt), ["Bold *plain*"]);
    assert_eq!(
        rt.state.doc_edit.marks(),
        &[MarkRange::new(0..12, Mark::Bold)]
    );
}

#[test]
fn shift_cmd_v_dismisses_slash_menu_and_works_in_other_text_fields_and_ignores_stale_focus() {
    let board = rune::clipboard::memory();
    let mut rt = doc_app(&[("paragraph", "")]);
    rt.use_clipboard(&board);
    focus_doc(&mut rt, 0);

    // 1. Slash menu dismisses cleanly on Shift+Cmd+V plain paste.
    type_text(&mut rt, "/he");
    assert!(rt.state.slash_menu.is_some());
    board.set_content(ClipboardContent::new("**raw**"));
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert!(rt.state.slash_menu.is_none());
    assert_eq!(doc_lines(&rt), ["/he**raw**"]);
    assert!(rt.state.doc_edit.marks().is_empty());

    // 2. Shift+Cmd+V inside Find pastes plain text into the Find field, not the document.
    command(&mut rt, 'f', false);
    settle(&mut rt);
    board.set_content(
        ClipboardContent::new("needle").with_html("<b>needle</b>"),
    );
    command(&mut rt, 'v', true);
    settle(&mut rt);
    assert_eq!(rt.state.find.edit.text, "needle");
    assert_eq!(doc_lines(&rt), ["/he**raw**"]);

    // 3. A delayed clipboard read after focus moves away does not mutate the document.
    let mut async_rt = doc_app(&[("paragraph", "keep")]);
    focus_doc(&mut async_rt, 4);
    command(&mut async_rt, 'v', true);
    settle(&mut async_rt);
    let reads = async_rt.take_clipboard_read_requests();
    assert_eq!(reads.len(), 1);
    command(&mut async_rt, 'f', false); // moves focus to find-input before read completes
    settle(&mut async_rt);
    assert!(async_rt.complete_clipboard_read(reads[0].id, ClipboardContent::new("stale")));
    settle(&mut async_rt);
    assert_eq!(doc_lines(&async_rt), ["keep"]);
}
