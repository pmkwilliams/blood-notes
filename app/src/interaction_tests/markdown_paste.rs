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
