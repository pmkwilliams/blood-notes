//! Single-document rich-text bridge between Rune's `TextEdit::rich()` and Blood Core.
//!
//! Notes (`kind == "note"`) edit inside ONE continuous rich-text buffer — `⌘A`, drag-selection,
//! copy/paste, backspace, and undo/redo span the whole document with no block boundaries. Under
//! the hood, each paragraph syncs losslessly to Blood Core's SQLite block store so HLC sync,
//! full-text search, `#tag` extraction, and MCP remain 100% compatible.

use crate::bridge::{
    AtomicBlockPlan, BlockGuard, BlockItem, CoreClient, NewBlockInput, NoteDetail,
    UpsertBlockParams, block_to_upsert_params,
};
use rune::{Block, Mark, MarkRange, TextEdit};

/// Builds a single continuous rich `TextEdit` from a Blood `NoteDetail`.
pub fn note_to_doc_edit(note: &NoteDetail) -> TextEdit {
    let mut lines: Vec<String> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    let mut marks: Vec<MarkRange> = Vec::new();
    let mut byte_offset: usize = 0;

    let push_line = |text: String,
                     blk: Block,
                     line_marks: Vec<MarkRange>,
                     lines: &mut Vec<String>,
                     blocks: &mut Vec<Block>,
                     marks: &mut Vec<MarkRange>,
                     byte_offset: &mut usize| {
        if !lines.is_empty() {
            *byte_offset += 1; // '\n'
        }
        for mut m in line_marks {
            m.start += *byte_offset;
            m.end += *byte_offset;
            marks.push(m);
        }
        *byte_offset += text.len();
        lines.push(text);
        blocks.push(blk);
    };

    // Preserve a legacy v0.1.0 separate title if it isn't already the first non-empty block.
    if !note.title.trim().is_empty() {
        let first_matches = note
            .blocks
            .iter()
            .find(|b| b.block_type != "divider" && !b.content.trim().is_empty())
            .is_some_and(|b| {
                let first_line = b.content.lines().next().unwrap_or("").trim();
                let (plain, _) = parse_inline_marks(first_line);
                plain.trim() == note.title.trim() || first_line == note.title.trim()
            });
        if !first_matches {
            let (plain, m) = parse_inline_marks(note.title.trim());
            push_line(
                plain,
                Block::Heading(1),
                m,
                &mut lines,
                &mut blocks,
                &mut marks,
                &mut byte_offset,
            );
        }
    }

    for b in &note.blocks {
        match b.block_type.as_str() {
            "divider" => {
                push_line(
                    String::new(),
                    Block::Rule,
                    Vec::new(),
                    &mut lines,
                    &mut blocks,
                    &mut marks,
                    &mut byte_offset,
                );
            }
            "code" => {
                for code_line in b.content.split('\n') {
                    push_line(
                        code_line.to_string(),
                        Block::Code,
                        Vec::new(),
                        &mut lines,
                        &mut blocks,
                        &mut marks,
                        &mut byte_offset,
                    );
                }
            }
            "todo" => {
                let prefix = if b.checked { "[x] " } else { "[ ] " };
                let (plain, mut m) = parse_inline_marks(&b.content);
                for mr in &mut m {
                    mr.start += prefix.len();
                    mr.end += prefix.len();
                }
                let lvl = b.indent.clamp(0, 3) as u8;
                push_line(
                    format!("{prefix}{plain}"),
                    Block::Bullet(lvl),
                    m,
                    &mut lines,
                    &mut blocks,
                    &mut marks,
                    &mut byte_offset,
                );
            }
            kind => {
                let blk = match kind {
                    "h1" => Block::Heading(1),
                    "h2" => Block::Heading(2),
                    "h3" => Block::Heading(3),
                    "bullet" => Block::Bullet(b.indent.clamp(0, 3) as u8),
                    "numbered" => Block::Numbered(b.indent.clamp(0, 3) as u8),
                    "quote" => Block::Quote,
                    _ => Block::Paragraph,
                };
                for sub in b.content.split('\n') {
                    let (plain, m) = parse_inline_marks(sub);
                    push_line(
                        plain,
                        blk,
                        m,
                        &mut lines,
                        &mut blocks,
                        &mut marks,
                        &mut byte_offset,
                    );
                }
            }
        }
    }

    if lines.is_empty() {
        // Brand-new or empty note: line 1 starts as an automatic Headline (`H1`).
        return TextEdit::from_parts("", Vec::new(), vec![Block::Heading(1)]).rich();
    }

    let full_text = lines.join("\n");
    TextEdit::from_parts(full_text, marks, blocks).rich()
}

/// Converts the single rich `TextEdit` document back into Blood `NewBlockInput` rows, merging
/// contiguous `Block::Code` lines into a single `"code"` block and serializing inline marks.
pub fn doc_edit_to_blocks(edit: &TextEdit) -> Vec<NewBlockInput> {
    let paragraphs = edit.paragraphs();
    let marks = edit.marks();
    let mut out: Vec<NewBlockInput> = Vec::new();
    let mut i = 0;

    while i < paragraphs.len() {
        let p = &paragraphs[i];
        match p.block {
            Block::Code => {
                let mut code_lines = Vec::new();
                while i < paragraphs.len() && paragraphs[i].block == Block::Code {
                    let r = &paragraphs[i].range;
                    code_lines.push(&edit.text[r.start..r.end]);
                    i += 1;
                }
                out.push(NewBlockInput::typed("code", code_lines.join("\n")));
                continue;
            }
            Block::Rule => {
                out.push(NewBlockInput::typed("divider", ""));
            }
            Block::Heading(lvl) => {
                let bt = match lvl {
                    1 => "h1",
                    2 => "h2",
                    _ => "h3",
                };
                let content = serialize_inline_marks(&edit.text, p.range.start, p.range.end, marks);
                out.push(NewBlockInput::typed(bt, content));
            }
            Block::Quote => {
                let content = serialize_inline_marks(&edit.text, p.range.start, p.range.end, marks);
                out.push(NewBlockInput::typed("quote", content));
            }
            Block::Bullet(lvl) => {
                let raw = serialize_inline_marks(&edit.text, p.range.start, p.range.end, marks);
                if let Some(rest) = raw.strip_prefix("[x] ").or_else(|| raw.strip_prefix("[X] ")) {
                    out.push(NewBlockInput {
                        block_type: "todo".to_string(),
                        content: rest.to_string(),
                        checked: true,
                        indent: lvl as i64,
                        props_json: String::new(),
                    });
                } else if let Some(rest) = raw.strip_prefix("[ ] ") {
                    out.push(NewBlockInput {
                        block_type: "todo".to_string(),
                        content: rest.to_string(),
                        checked: false,
                        indent: lvl as i64,
                        props_json: String::new(),
                    });
                } else {
                    out.push(NewBlockInput {
                        block_type: "bullet".to_string(),
                        content: raw,
                        checked: false,
                        indent: lvl as i64,
                        props_json: String::new(),
                    });
                }
            }
            Block::Numbered(lvl) => {
                let content = serialize_inline_marks(&edit.text, p.range.start, p.range.end, marks);
                out.push(NewBlockInput {
                    block_type: "numbered".to_string(),
                    content,
                    checked: false,
                    indent: lvl as i64,
                    props_json: String::new(),
                });
            }
            Block::Paragraph => {
                let content = serialize_inline_marks(&edit.text, p.range.start, p.range.end, marks);
                out.push(NewBlockInput::paragraph(content));
            }
        }
        i += 1;
    }

    out
}

/// Derives the note's plain-text sidebar title from the first non-empty editable line.
pub fn doc_edit_title(edit: &TextEdit) -> String {
    for p in edit.paragraphs() {
        if p.block == Block::Rule {
            continue;
        }
        let line = edit.text[p.range.start..p.range.end].trim();
        if !line.is_empty() {
            return line.to_string();
        }
    }
    String::new()
}

/// Derives the note's sidebar preview from the first non-empty line after the title line.
pub fn doc_edit_preview(edit: &TextEdit) -> String {
    let mut saw_title = false;
    for p in edit.paragraphs() {
        if p.block == Block::Rule {
            continue;
        }
        let line = edit.text[p.range.start..p.range.end].trim();
        if line.is_empty() {
            continue;
        }
        if !saw_title {
            saw_title = true;
            continue;
        }
        return line.chars().take(120).collect();
    }
    String::new()
}

/// Exports the current rich document cleanly to Markdown (used for Copy Markdown when unsaved
/// or detached).
pub fn doc_edit_to_markdown(edit: &TextEdit) -> String {
    let blocks = doc_edit_to_blocks(edit);
    let mut out = Vec::new();
    let mut num = 0usize;
    for b in &blocks {
        if b.block_type != "numbered" {
            num = 0;
        }
        let pad = "  ".repeat(b.indent.clamp(0, 3) as usize);
        match b.block_type.as_str() {
            "h1" => out.push(format!("# {}", b.content)),
            "h2" => out.push(format!("## {}", b.content)),
            "h3" => out.push(format!("### {}", b.content)),
            "todo" => {
                let mark = if b.checked { "x" } else { " " };
                out.push(format!("{pad}- [{mark}] {}", b.content));
            }
            "bullet" => out.push(format!("{pad}- {}", b.content)),
            "numbered" => {
                num += 1;
                out.push(format!("{pad}{num}. {}", b.content));
            }
            "quote" => out.push(format!("> {}", b.content)),
            "code" => out.push(format!("```\n{}\n```", b.content)),
            "divider" => out.push("---".to_string()),
            _ => out.push(b.content.clone()),
        }
    }
    out.join("\n")
}

/// Detects a live Markdown block prefix at the start of a line inside `TextEdit::rich()`.
/// Returns `(prefix_byte_len, target_block)`.
pub fn detect_doc_markdown_shortcut(line: &str) -> Option<(usize, Block)> {
    if line.starts_with("### ") {
        Some((4, Block::Heading(3)))
    } else if line.starts_with("## ") {
        Some((3, Block::Heading(2)))
    } else if line.starts_with("# ") {
        Some((2, Block::Heading(1)))
    } else if line.starts_with("- ") || line.starts_with("* ") {
        Some((2, Block::Bullet(0)))
    } else if line.starts_with("1. ") {
        Some((3, Block::Numbered(0)))
    } else if line.starts_with("> ") {
        Some((2, Block::Quote))
    } else if line == "---" {
        Some((3, Block::Rule))
    } else if line == "```" {
        Some((3, Block::Code))
    } else {
        None
    }
}

/// Atomically persists the edited single-document blocks to Blood Core inside one SQLite
/// transaction, guarded against concurrent remote/MCP edits on the same note.
///
/// Returns:
/// - `Ok(Some(detail))` when saved cleanly (or nothing changed).
/// - `Ok(None)` when another device modified a block before our save landed (caller reloads).
/// - `Err(msg)` on transient I/O failure (caller retains unsaved edits for Retry).
pub fn sync_doc_to_core(
    core: &dyn CoreClient,
    note_id: &str,
    base_blocks: &[BlockItem],
    target: &[NewBlockInput],
    new_title: &str,
    base_title: &str,
) -> Result<Option<NoteDetail>, String> {
    let mut guards = Vec::with_capacity(base_blocks.len());
    for b in base_blocks {
        guards.push(BlockGuard::MatchesHlc {
            id: b.id.clone(),
            hlc: b.hlc.clone(),
        });
    }

    let mut upserts = Vec::new();
    let mut deletes = Vec::new();
    let shared = base_blocks.len().min(target.len());

    for idx in 0..shared {
        let old = &base_blocks[idx];
        let want = &target[idx];
        let same = old.block_type == want.block_type
            && old.content == want.content
            && old.checked == want.checked
            && old.indent == want.indent;
        if !same {
            upserts.push(block_to_upsert_params(&BlockItem {
                block_type: want.block_type.clone(),
                content: want.content.clone(),
                checked: want.checked,
                indent: want.indent,
                props_json: if old.block_type == want.block_type {
                    old.props_json.clone()
                } else {
                    want.props_json.clone()
                },
                ..old.clone()
            }));
        }
    }

    for want in target.iter().skip(shared) {
        upserts.push(UpsertBlockParams {
            note_id: note_id.to_string(),
            id: None,
            position: None,
            block_type: want.block_type.clone(),
            content: want.content.clone(),
            checked: Some(want.checked),
            indent: Some(want.indent),
            props_json: (!want.props_json.is_empty()).then(|| want.props_json.clone()),
        });
    }

    for old in base_blocks.iter().skip(shared) {
        deletes.push(old.id.clone());
    }

    if !upserts.is_empty() || !deletes.is_empty() {
        let plan = AtomicBlockPlan {
            note_id: note_id.to_string(),
            guards,
            upserts,
            deletes,
            baseline_merge: None,
        };
        if core.apply_atomic_block_plan(&plan)?.is_none() {
            return Ok(None);
        }
    }

    if new_title != base_title {
        core.update_note_meta(note_id, Some(new_title), None, None, None)?;
    }

    Ok(Some(core.get_note(note_id)?))
}

/// Parses inline Markdown (`**bold**`, `*italic*`, `~~strike~~`, `` `code` ``) into plain text
/// and byte-offset `MarkRange`s relative to the line start.
pub fn parse_inline_marks(src: &str) -> (String, Vec<MarkRange>) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut marks = Vec::new();
    let mut i = 0;

    while i < len {
        // Inline code: `...`
        if bytes[i] == b'`'
            && let Some(rel_end) = src[i + 1..].find('`')
            && rel_end > 0
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let start = out.len();
            out.push_str(inner);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Code));
            i += rel_end + 2;
            continue;
        }
        // Bold: **...**
        if i + 1 < len
            && bytes[i] == b'*'
            && bytes[i + 1] == b'*'
            && let Some(rel_end) = src[i + 2..].find("**")
            && rel_end > 0
        {
            let inner = &src[i + 2..i + 2 + rel_end];
            let start = out.len();
            out.push_str(inner);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Bold));
            i += rel_end + 4;
            continue;
        }
        // Strike: ~~...~~
        if i + 1 < len
            && bytes[i] == b'~'
            && bytes[i + 1] == b'~'
            && let Some(rel_end) = src[i + 2..].find("~~")
            && rel_end > 0
        {
            let inner = &src[i + 2..i + 2 + rel_end];
            let start = out.len();
            out.push_str(inner);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Strike));
            i += rel_end + 4;
            continue;
        }
        // Italic: *...* (single asterisk, not followed by whitespace or another asterisk)
        if bytes[i] == b'*'
            && i + 1 < len
            && bytes[i + 1] != b'*'
            && !bytes[i + 1].is_ascii_whitespace()
            && let Some(rel_end) = src[i + 1..].find('*')
            && rel_end > 0
            && !src[i + 1..i + 1 + rel_end].ends_with(char::is_whitespace)
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let start = out.len();
            out.push_str(inner);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Italic));
            i += rel_end + 2;
            continue;
        }

        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, marks)
}

/// Serializes inline marks overlapping `[line_start, line_end)` back into Markdown markers.
pub fn serialize_inline_marks(
    full_text: &str,
    line_start: usize,
    line_end: usize,
    marks: &[MarkRange],
) -> String {
    if line_start >= line_end {
        return String::new();
    }
    let relevant: Vec<(usize, usize, &Mark)> = marks
        .iter()
        .filter_map(|m| {
            let s = m.start.max(line_start);
            let e = m.end.min(line_end);
            (s < e
                && matches!(
                    m.mark,
                    Mark::Bold | Mark::Italic | Mark::Strike | Mark::Code
                ))
            .then_some((s, e, &m.mark))
        })
        .collect();
    if relevant.is_empty() {
        return full_text[line_start..line_end].to_string();
    }

    // Collect boundary points so overlapping marks emit cleanly per segment.
    let mut cuts = vec![line_start, line_end];
    for &(s, e, _) in &relevant {
        cuts.push(s);
        cuts.push(e);
    }
    cuts.sort_unstable();
    cuts.dedup();

    let mut out = String::with_capacity(line_end - line_start + relevant.len() * 4);
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let seg = &full_text[a..b];
        let has = |kind: Mark| relevant.iter().any(|&(s, e, m)| s <= a && e >= b && m == &kind);
        let code = has(Mark::Code);
        let bold = !code && has(Mark::Bold);
        let italic = !code && has(Mark::Italic);
        let strike = !code && has(Mark::Strike);

        if code {
            out.push('`');
        }
        if bold {
            out.push_str("**");
        }
        if italic {
            out.push('*');
        }
        if strike {
            out.push_str("~~");
        }
        out.push_str(seg);
        if strike {
            out.push_str("~~");
        }
        if italic {
            out.push('*');
        }
        if bold {
            out.push_str("**");
        }
        if code {
            out.push('`');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::InMemoryCore;

    #[test]
    fn inline_marks_round_trip_cleanly() {
        let src = "Hello **bold** and *italic* and ~~gone~~ and `code` with #blood_tag";
        let (plain, marks) = parse_inline_marks(src);
        assert_eq!(plain, "Hello bold and italic and gone and code with #blood_tag");
        assert_eq!(marks.len(), 4);
        let back = serialize_inline_marks(&plain, 0, plain.len(), &marks);
        assert_eq!(back, src);
    }

    #[test]
    fn note_round_trips_through_single_doc_edit_losslessly() {
        let core = InMemoryCore::new_empty();
        let detail = core
            .create_note(
                "My Headline",
                "note",
                Some(vec![
                    NewBlockInput::typed("h1", "My Headline"),
                    NewBlockInput::paragraph("Intro with **bold** text"),
                    NewBlockInput::typed("h2", "Section"),
                    NewBlockInput {
                        block_type: "bullet".into(),
                        content: "Item one".into(),
                        checked: false,
                        indent: 0,
                        props_json: String::new(),
                    },
                    NewBlockInput {
                        block_type: "bullet".into(),
                        content: "Nested item".into(),
                        checked: false,
                        indent: 1,
                        props_json: String::new(),
                    },
                    NewBlockInput::typed("quote", "Calm quote"),
                    NewBlockInput::typed("divider", ""),
                    NewBlockInput::typed("code", "let x = 1;\nlet y = 2;"),
                ]),
                false,
            )
            .unwrap();

        let edit = note_to_doc_edit(&detail);
        assert_eq!(doc_edit_title(&edit), "My Headline");
        assert_eq!(doc_edit_preview(&edit), "Intro with bold text");
        assert_eq!(edit.blocks()[0], Block::Heading(1));
        assert_eq!(edit.blocks()[1], Block::Paragraph);
        assert_eq!(edit.blocks()[2], Block::Heading(2));
        assert_eq!(edit.blocks()[3], Block::Bullet(0));
        assert_eq!(edit.blocks()[4], Block::Bullet(1));
        assert_eq!(edit.blocks()[5], Block::Quote);
        assert_eq!(edit.blocks()[6], Block::Rule);
        assert_eq!(edit.blocks()[7], Block::Code);
        assert_eq!(edit.blocks()[8], Block::Code);

        let back = doc_edit_to_blocks(&edit);
        assert_eq!(back.len(), 8);
        assert_eq!(back[0].block_type, "h1");
        assert_eq!(back[1].content, "Intro with **bold** text");
        assert_eq!(back[4].indent, 1);
        assert_eq!(back[6].block_type, "divider");
        assert_eq!(back[7].block_type, "code");
        assert_eq!(back[7].content, "let x = 1;\nlet y = 2;");
    }
}
