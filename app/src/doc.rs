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

/// Builds a `TextEdit::rich()` configured with the exact marks and block kinds that Blood
/// Notes' Markdown storage persists losslessly (preventing phantom marks like Underline or H4–H6
/// from appearing on HTML paste or `⌘U` and then vanishing on reload).
pub fn rich_doc_edit(text: impl Into<String>, marks: Vec<MarkRange>, blocks: Vec<Block>) -> TextEdit {
    TextEdit::from_parts(text, marks, blocks)
        .rich()
        .allow_marks([Mark::Bold, Mark::Italic, Mark::Strike, Mark::Code])
        .allow_blocks([
            Block::Heading(1),
            Block::Heading(2),
            Block::Heading(3),
            Block::Bullet(0),
            Block::Numbered(0),
            Block::Quote,
            Block::Code,
            Block::Rule,
        ])
}

/// An empty single-document Note starting with an automatic Headline (`H1`) on line 1.
pub fn empty_doc_edit() -> TextEdit {
    rich_doc_edit("", Vec::new(), vec![Block::Heading(1)])
}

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
        let title_trimmed = note.title.trim();
        let first_matches = note
            .blocks
            .iter()
            .find(|b| b.block_type != "divider" && !b.content.trim().is_empty())
            .is_some_and(|b| {
                let first_line = b.content.lines().next().unwrap_or("").trim();
                let (plain, _) = parse_inline_marks(first_line);
                let plain_t = plain.trim();
                plain_t == title_trimmed
                    || first_line == title_trimmed
                    || (b.block_type == "todo"
                        && (format!("[ ] {plain_t}") == title_trimmed
                            || format!("[x] {plain_t}") == title_trimmed
                            || format!("[X] {plain_t}") == title_trimmed))
            });
        if !first_matches {
            let (plain, m) = parse_inline_marks(title_trimmed);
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
        return empty_doc_edit();
    }

    let full_text = lines.join("\n");
    rich_doc_edit(full_text, marks, blocks)
}

/// Builds a rich `TextEdit` from unsaved `PendingDocEdit` blocks without mutating the
/// committed `NoteDetail` (so `active_note.blocks` keeps real database IDs and HLCs).
pub fn pending_doc_to_edit(title: &str, blocks: &[NewBlockInput]) -> TextEdit {
    let fake_blocks: Vec<BlockItem> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| BlockItem {
            id: format!("pending-{i}"),
            note_id: String::new(),
            position: format!("a{i:04}"),
            block_type: b.block_type.clone(),
            content: b.content.clone(),
            checked: b.checked,
            indent: b.indent,
            deleted: false,
            hlc: String::new(),
            updated_at: 0,
            props_json: b.props_json.clone(),
        })
        .collect();
    let synthetic = NoteDetail {
        id: String::new(),
        title: title.to_string(),
        kind: "note".to_string(),
        pinned: false,
        trashed: false,
        created_at: 0,
        updated_at: 0,
        hlc: String::new(),
        preview: String::new(),
        todo_done: 0,
        todo_total: 0,
        tags: Vec::new(),
        blocks: fake_blocks,
    };
    note_to_doc_edit(&synthetic)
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
        let mut line = edit.text[p.range.start..p.range.end].trim();
        if matches!(p.block, Block::Bullet(_)) {
            if let Some(rest) = line
                .strip_prefix("[ ] ")
                .or_else(|| line.strip_prefix("[x] "))
                .or_else(|| line.strip_prefix("[X] "))
            {
                line = rest.trim();
            }
        }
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

/// Parses inline Markdown (`***bold+italic***`, `**bold**`, `*italic*`, `~~strike~~`, `` `code` ``,
/// including nested marks) into plain text and byte-offset `MarkRange`s relative to the line start.
pub fn parse_inline_marks(src: &str) -> (String, Vec<MarkRange>) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut marks = Vec::new();
    let mut i = 0;

    let trim_valid = |inner: &str| {
        !inner.is_empty()
            && !inner.starts_with(char::is_whitespace)
            && !inner.ends_with(char::is_whitespace)
    };

    while i < len {
        // Inline code: `...` (verbatim; never parses nested marks inside code)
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
        // Bold + Italic: ***...***
        if i + 2 < len
            && bytes[i] == b'*'
            && bytes[i + 1] == b'*'
            && bytes[i + 2] == b'*'
            && let Some(rel_end) = src[i + 3..].find("***")
            && trim_valid(&src[i + 3..i + 3 + rel_end])
        {
            let inner = &src[i + 3..i + 3 + rel_end];
            let (inner_plain, inner_marks) = parse_inline_marks(inner);
            let start = out.len();
            out.push_str(&inner_plain);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Bold));
            marks.push(MarkRange::new(start..end, Mark::Italic));
            for mut m in inner_marks {
                m.start += start;
                m.end += start;
                marks.push(m);
            }
            i += rel_end + 6;
            continue;
        }
        // Bold: **...**
        if i + 1 < len
            && bytes[i] == b'*'
            && bytes[i + 1] == b'*'
            && let Some(rel_end) = src[i + 2..].find("**")
            && trim_valid(&src[i + 2..i + 2 + rel_end])
        {
            let inner = &src[i + 2..i + 2 + rel_end];
            let (inner_plain, inner_marks) = parse_inline_marks(inner);
            let start = out.len();
            out.push_str(&inner_plain);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Bold));
            for mut m in inner_marks {
                m.start += start;
                m.end += start;
                marks.push(m);
            }
            i += rel_end + 4;
            continue;
        }
        // Strike: ~~...~~
        if i + 1 < len
            && bytes[i] == b'~'
            && bytes[i + 1] == b'~'
            && let Some(rel_end) = src[i + 2..].find("~~")
            && trim_valid(&src[i + 2..i + 2 + rel_end])
        {
            let inner = &src[i + 2..i + 2 + rel_end];
            let (inner_plain, inner_marks) = parse_inline_marks(inner);
            let start = out.len();
            out.push_str(&inner_plain);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Strike));
            for mut m in inner_marks {
                m.start += start;
                m.end += start;
                marks.push(m);
            }
            i += rel_end + 4;
            continue;
        }
        // Italic: *...* (single asterisk, not `**`, not starting/ending with whitespace)
        if bytes[i] == b'*'
            && i + 1 < len
            && bytes[i + 1] != b'*'
            && let Some(rel_end) = find_single_closing_star(&src[i + 1..])
            && trim_valid(&src[i + 1..i + 1 + rel_end])
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let (inner_plain, inner_marks) = parse_inline_marks(inner);
            let start = out.len();
            out.push_str(&inner_plain);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Italic));
            for mut m in inner_marks {
                m.start += start;
                m.end += start;
                marks.push(m);
            }
            i += rel_end + 2;
            continue;
        }
        // Italic: _..._ (word-boundary underscores only, so snake_case and #blood_tag stay literal)
        if bytes[i] == b'_'
            && !out.chars().last().is_some_and(|c| c.is_ascii_alphanumeric())
            && let Some(rel_end) = find_closing_underscore(&src[i + 1..])
            && trim_valid(&src[i + 1..i + 1 + rel_end])
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let (inner_plain, inner_marks) = parse_inline_marks(inner);
            let start = out.len();
            out.push_str(&inner_plain);
            let end = out.len();
            marks.push(MarkRange::new(start..end, Mark::Italic));
            for mut m in inner_marks {
                m.start += start;
                m.end += start;
                marks.push(m);
            }
            i += rel_end + 2;
            continue;
        }

        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, marks)
}

/// Finds the first closing `_` that is not immediately followed by an ASCII alphanumeric char.
fn find_closing_underscore(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    for (i, &ch) in b.iter().enumerate() {
        if ch == b'_' {
            let next_alnum = b.get(i + 1).is_some_and(|n| n.is_ascii_alphanumeric());
            if !next_alnum {
                return Some(i);
            }
        }
    }
    None
}

/// Finds the first closing single `*` (skipping `**` pairs so `*a **b** c*` finds the real end).
fn find_single_closing_star(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut in_double = false;
    while i < b.len() {
        if i + 1 < b.len() && b[i] == b'*' && b[i + 1] == b'*' {
            in_double = !in_double;
            i += 2;
            continue;
        }
        if b[i] == b'*' && !in_double {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Serializes inline marks overlapping `[line_start, line_end)` back into valid CommonMark
/// markers with proper nesting and whitespace pushed outside emphasis delimiters.
pub fn serialize_inline_marks(
    full_text: &str,
    line_start: usize,
    line_end: usize,
    marks: &[MarkRange],
) -> String {
    if line_start >= line_end {
        return String::new();
    }
    let trim_ws_span = |mut s: usize, mut e: usize| -> Option<(usize, usize)> {
        let slice = &full_text[s..e];
        let lead = slice.len() - slice.trim_start().len();
        let trail = slice.len() - slice.trim_end().len();
        s += lead;
        e = e.saturating_sub(trail);
        (s < e).then_some((s, e))
    };

    let mut relevant: Vec<(usize, usize, Mark)> = Vec::new();
    for m in marks {
        let s = m.start.max(line_start);
        let e = m.end.min(line_end);
        if s >= e {
            continue;
        }
        match m.mark {
            Mark::Code => relevant.push((s, e, Mark::Code)),
            Mark::Bold | Mark::Italic | Mark::Strike => {
                // Keep emphasis markers hugging non-whitespace text so `*hello *` becomes `*hello* `.
                if let Some((ts, te)) = trim_ws_span(s, e) {
                    relevant.push((ts, te, m.mark.clone()));
                }
            }
            _ => {}
        }
    }
    if relevant.is_empty() {
        return full_text[line_start..line_end].to_string();
    }

    // Collect boundary points and coalesce adjacent runs sharing identical active marks.
    let mut cuts = vec![line_start, line_end];
    for &(s, e, _) in &relevant {
        cuts.push(s);
        cuts.push(e);
    }
    cuts.sort_unstable();
    cuts.dedup();

    #[derive(Clone, Copy, PartialEq, Eq, Default)]
    struct Flags {
        code: bool,
        bold: bool,
        italic: bool,
        strike: bool,
    }

    let mut runs: Vec<(usize, usize, Flags)> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let has = |kind: Mark| relevant.iter().any(|(s, e, m)| *s <= a && *e >= b && *m == kind);
        let code = has(Mark::Code);
        let flags = Flags {
            code,
            bold: !code && has(Mark::Bold),
            italic: !code && has(Mark::Italic),
            strike: !code && has(Mark::Strike),
        };
        if let Some(last) = runs.last_mut().filter(|r| r.2 == flags && r.1 == a) {
            last.1 = b;
        } else {
            runs.push((a, b, flags));
        }
    }

    // Emit properly nested open/close tags ordered by longest contiguous mark extent so outer
    // spans wrap inner spans without delimiter collisions. When Italic shares a boundary with an
    // asymmetric Bold span (e.g. Bold(0..3) inside Italic(0..7)), use `_` for that Italic wrapper
    // so CommonMark never sees ambiguous `***foo** bar*` or `****`.
    let mut out = String::with_capacity(line_end - line_start + relevant.len() * 4);
    let mut open_stack: Vec<(Mark, &'static str)> = Vec::new();

    let want = |flags: Flags, m: &Mark| match m {
        Mark::Code => flags.code,
        Mark::Bold => flags.bold,
        Mark::Italic => flags.italic,
        Mark::Strike => flags.strike,
        _ => false,
    };

    for (idx, &(a, b, flags)) in runs.iter().enumerate() {
        // Close down to the deepest open mark that is no longer active.
        if let Some(first_off) = open_stack.iter().position(|(m, _)| !want(flags, m)) {
            while open_stack.len() > first_off {
                let (_, tag) = open_stack.pop().unwrap();
                out.push_str(tag);
            }
        }

        // Collect newly active marks and sort by contiguous end index descending (outermost first).
        let extent_of = |m: &Mark| -> usize {
            let mut end = idx;
            while end + 1 < runs.len() && want(runs[end + 1].2, m) {
                end += 1;
            }
            end
        };
        let mut to_open: Vec<(Mark, usize, u8)> = Vec::new();
        for (prio, candidate) in [
            (0u8, Mark::Strike),
            (1u8, Mark::Bold),
            (2u8, Mark::Italic),
            (3u8, Mark::Code),
        ] {
            if want(flags, &candidate) && !open_stack.iter().any(|(m, _)| *m == candidate) {
                to_open.push((candidate.clone(), extent_of(&candidate), prio));
            }
        }
        to_open.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.2.cmp(&y.2)));

        let bold_ext = if flags.bold { Some(extent_of(&Mark::Bold)) } else { None };
        let bold_already_open = open_stack.iter().any(|(om, _)| *om == Mark::Bold);
        let prev_alnum = a > line_start
            && full_text[line_start..a]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric());

        for (m, ext, _) in to_open {
            let tag = match m {
                Mark::Code => "`",
                Mark::Bold => "**",
                Mark::Strike => "~~",
                Mark::Italic => {
                    let next_end_byte = runs[ext].1;
                    let next_alnum = next_end_byte < line_end
                        && full_text[next_end_byte..line_end]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    // Only disambiguate with `_` when Italic shares its opening or closing run
                    // with an asymmetric Bold span (e.g. `Bold(0..3) + Italic(0..7)` -> `_**foo** bar_`),
                    // leaving strictly nested `**bold *and italic* end**` as standard `*`.
                    let shares_start_diff_end =
                        !bold_already_open && bold_ext.is_some_and(|be| be != ext);
                    let shares_end_diff_start = bold_already_open && bold_ext == Some(ext);
                    if (shares_start_diff_end || shares_end_diff_start)
                        && !prev_alnum
                        && !next_alnum
                    {
                        "_"
                    } else {
                        "*"
                    }
                }
                _ => "",
            };
            out.push_str(tag);
            open_stack.push((m, tag));
        }
        out.push_str(&full_text[a..b]);
    }
    while let Some((_, tag)) = open_stack.pop() {
        out.push_str(tag);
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

    #[test]
    fn inline_marks_edge_cases_nested_whitespace_math_and_snake_case() {
        // 1. Bold + italic on same span (`***...***`).
        let (p, m) = parse_inline_marks("Very ***important*** note");
        assert_eq!(p, "Very important note");
        assert!(m.contains(&MarkRange::new(5..14, Mark::Bold)));
        assert!(m.contains(&MarkRange::new(5..14, Mark::Italic)));
        assert_eq!(serialize_inline_marks(&p, 0, p.len(), &m), "Very ***important*** note");

        // 2. Bold wrapping italic (`**bold *and italic* end**`).
        let (p, m) = parse_inline_marks("**bold *and italic* end**");
        assert_eq!(p, "bold and italic end");
        assert_eq!(serialize_inline_marks(&p, 0, p.len(), &m), "**bold *and italic* end**");

        // 3. Italic wrapping bold (`*italic **and bold** end*`).
        let (p, m) = parse_inline_marks("*italic **and bold** end*");
        assert_eq!(p, "italic and bold end");
        assert_eq!(serialize_inline_marks(&p, 0, p.len(), &m), "*italic **and bold** end*");

        // 4. Asymmetric overlap (`Bold(0..3)` inside `Italic(0..7)` on `"foo bar"`):
        // serializes cleanly using `_**foo** bar_` and round-trips losslessly.
        let asym_marks = vec![
            MarkRange::new(0..3, Mark::Bold),
            MarkRange::new(0..7, Mark::Italic),
        ];
        let asym_md = serialize_inline_marks("foo bar", 0, 7, &asym_marks);
        assert_eq!(asym_md, "_**foo** bar_");
        let (p2, m2) = parse_inline_marks(&asym_md);
        assert_eq!(p2, "foo bar");
        assert!(m2.contains(&MarkRange::new(0..3, Mark::Bold)));
        assert!(m2.contains(&MarkRange::new(0..7, Mark::Italic)));

        // 5. Trailing/leading whitespace inside an emphasis mark is pushed outside delimiters
        // so `*hello *` never corrupts into literal asterisks on reload.
        let ws_marks = vec![MarkRange::new(0..6, Mark::Italic)];
        let ws_md = serialize_inline_marks("hello world", 0, 11, &ws_marks);
        assert_eq!(ws_md, "*hello* world");
        let (p3, m3) = parse_inline_marks(&ws_md);
        assert_eq!(p3, "hello world");
        assert_eq!(m3, vec![MarkRange::new(0..5, Mark::Italic)]);

        // 6. Math expressions, snake_case identifiers, and #tags stay completely literal.
        for literal in [
            "Compute 2 * 3 * 4 = 24",
            "a * b + c * d",
            "Use snake_case_var and #blood_tag_v2",
            "Keep `a * b_c` verbatim",
        ] {
            let (plain, marks) = parse_inline_marks(literal);
            let round = serialize_inline_marks(&plain, 0, plain.len(), &marks);
            assert_eq!(round, literal, "round-trip failed for {literal:?}");
        }
    }

    #[test]
    fn checklist_or_bold_first_line_never_duplicates_headline_on_reload() {
        let core = InMemoryCore::new_empty();
        // Checklist as line 1
        let todo_note = core
            .create_note(
                "Buy milk",
                "note",
                Some(vec![NewBlockInput {
                    block_type: "todo".into(),
                    content: "Buy milk".into(),
                    checked: false,
                    indent: 0,
                    props_json: String::new(),
                }]),
                false,
            )
            .unwrap();
        let edit = note_to_doc_edit(&todo_note);
        assert_eq!(edit.text, "[ ] Buy milk");
        assert_eq!(edit.blocks(), &[Block::Bullet(0)]);
        assert_eq!(doc_edit_title(&edit), "Buy milk");

        // Bold headline as line 1
        let bold_note = core
            .create_note(
                "Blood Notes",
                "note",
                Some(vec![
                    NewBlockInput::typed("h1", "**Blood** Notes"),
                    NewBlockInput::paragraph("Body"),
                ]),
                false,
            )
            .unwrap();
        let bold_edit = note_to_doc_edit(&bold_note);
        assert_eq!(bold_edit.text, "Blood Notes\nBody");
        assert_eq!(bold_edit.blocks(), &[Block::Heading(1), Block::Paragraph]);
        assert_eq!(doc_edit_title(&bold_edit), "Blood Notes");
    }

    #[test]
    fn rich_doc_edit_drops_unpersistable_marks_and_blocks() {
        let mut edit = empty_doc_edit();
        edit.insert("hello");
        edit.set_selection(0, 5);
        edit.toggle_mark(Mark::Underline);
        assert!(
            edit.marks().is_empty(),
            "Mark::Underline must be disallowed so it cannot vanish on reload"
        );
        edit.set_block(Block::Heading(4));
        assert_eq!(
            edit.blocks()[0],
            Block::Heading(1),
            "Block::Heading(4) must be disallowed"
        );
    }
}
