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

/// Keep both ends of a selection attached to unchanged text when a remote edit lands.
/// A point inside replaced text stays as close as possible to its old offset.
pub fn keep_selection(old: &TextEdit, fresh: &mut TextEdit) {
    let (a, b) = (old.text.as_str(), fresh.text.as_str());
    let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let prefix = a.floor_char_boundary(common);
    let tail = a[prefix..].bytes().rev().zip(b[prefix..].bytes().rev())
        .take_while(|(x, y)| x == y).count();
    let old_end = a.ceil_char_boundary(a.len() - tail);
    let new_end = b.len() - (a.len() - old_end);
    let map = |at: usize| {
        if at <= prefix {
            at
        } else if at >= old_end {
            new_end + (at.min(a.len()) - old_end)
        } else {
            b.floor_char_boundary(at.min(new_end))
        }
    };
    fresh.set_selection(map(old.anchor), map(old.focus));
}

/// The first line of `block` that shows text, which is where a title comes from. A
/// code span holding only a space shows none, unless those characters are the title
/// as typed.
fn title_line<'a>(block: &'a BlockItem, title: &str) -> Option<&'a str> {
    title_line_in(&block.block_type, &block.content, title)
}

fn title_line_in<'a>(block_type: &str, content: &'a str, title: &str) -> Option<&'a str> {
    if block_type == "divider" {
        return None;
    }
    content.split('\n').map(str::trim).find(|line| {
        !line.is_empty()
            && (block_type == "code"
                || *line == title
                || !parse_inline_marks(line).0.trim().is_empty())
    })
}

/// Whether a block whose first line of text is `first_line` is the headline of a note
/// titled `title`, as this version or v0.1.14 saved it.
fn is_headline(block_type: &str, first_line: &str, title: &str) -> bool {
    // Code is shown as stored.
    if block_type == "code" {
        return first_line == title;
    }
    let (plain, _) = parse_inline_marks(first_line);
    let plain = plain.trim();
    plain == title
        || first_line == title
        || v0_1_14_text(first_line).trim() == title
        || (block_type == "todo"
            && ["[ ] ", "[x] ", "[X] "].iter().any(|mark| title.strip_prefix(mark) == Some(plain)))
}

/// The text this version shows for the first line of a headline under `title`.
fn shown_headline(block_type: &str, line: &str, title: &str) -> String {
    if line == title || block_type == "code" {
        line.to_string()
    } else {
        parse_inline_marks(line).0.trim().to_string()
    }
}

/// The title to save with `blocks`. A headline this save leaves exactly as stored,
/// and that still shows what it showed when opened, keeps the title it had. v0.1.14
/// read some lines differently and knows its headline by the title it saved, so a new
/// title over the same bytes would make it add a second headline.
pub fn title_for_save(
    edit: &TextEdit,
    source: &[BlockItem],
    blocks: &[NewBlockInput],
    saved: &str,
) -> String {
    let title = saved.trim();
    let before = source.iter().find_map(|b| Some((b, title_line(b, title)?)));
    let shown = doc_edit_title(edit);
    let after = blocks.iter().find(|b| title_line_in(&b.block_type, &b.content, &shown).is_some());
    match (before, after) {
        // The same bytes can show differently: `2*3*4` is italics under the title
        // `234` and plain text under the title `2*3*4`.
        (Some((old, line)), Some(new))
            if !title.is_empty()
                && old.block_type == new.block_type
                && old.content == new.content
                && is_headline(&old.block_type, line, title)
                && shown == shown_headline(&old.block_type, line, title) =>
        {
            saved.to_string()
        }
        _ => shown,
    }
}

/// The text v0.1.14 showed for a line of inline Markdown. It paired delimiters by its
/// own rules and saved the title as it read the headline, so a note it saved last
/// still has that headline, not a second one.
fn v0_1_14_text(src: &str) -> String {
    let valid = |inner: &str| {
        !inner.is_empty()
            && !inner.starts_with(char::is_whitespace)
            && !inner.ends_with(char::is_whitespace)
    };
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    'line: while i < src.len() {
        let rest = &src[i..];
        if let Some(code) = rest.strip_prefix('`')
            && let Some(end) = code.find('`')
            && end > 0
        {
            out.push_str(&code[..end]);
            i += end + 2;
            continue;
        }
        for delimiter in ["***", "**", "~~"] {
            if let Some(body) = rest.strip_prefix(delimiter)
                && let Some(end) = body.find(delimiter)
                && valid(&body[..end])
            {
                out.push_str(&v0_1_14_text(&body[..end]));
                i += end + 2 * delimiter.len();
                continue 'line;
            }
        }
        // Only read after an ASCII delimiter, where byte 1 starts a character.
        let body = if rest.starts_with(['*', '_']) { &rest[1..] } else { "" };
        let close = match rest.as_bytes()[0] {
            b'*' if body.bytes().next().is_some_and(|b| b != b'*') => {
                // The first single `*` outside a `**` pair.
                let (b, mut at, mut paired) = (body.as_bytes(), 0, false);
                loop {
                    match b.get(at) {
                        None => break None,
                        Some(b'*') if b.get(at + 1) == Some(&b'*') => {
                            paired = !paired;
                            at += 2;
                        }
                        Some(b'*') if !paired => break Some(at),
                        Some(_) => at += 1,
                    }
                }
            }
            b'_' if !out.ends_with(|c: char| c.is_ascii_alphanumeric()) => {
                let b = body.as_bytes();
                (0..b.len()).find(|&at| {
                    b[at] == b'_' && !b.get(at + 1).is_some_and(u8::is_ascii_alphanumeric)
                })
            }
            _ => None,
        };
        if let Some(end) = close.filter(|&end| valid(&body[..end])) {
            out.push_str(&v0_1_14_text(&body[..end]));
            i += end + 2;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Builds a single continuous rich `TextEdit` from a Blood `NoteDetail`.
pub fn note_to_doc_edit(note: &NoteDetail) -> TextEdit {
    let mut lines: Vec<String> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    let mut marks: Vec<MarkRange> = Vec::new();
    let mut soft_breaks = Vec::new();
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
        let mut candidates = note
            .blocks
            .iter()
            .filter_map(|b| Some((b, title_line(b, title_trimmed)?)))
            .peekable();
        // Two devices can independently create a first paragraph at the same
        // position. The ID tie-breaker may put the saved headline second.
        // That headline is already in the document, not a separate legacy title.
        let first_key = candidates.peek().map(|(b, _)| b.position.as_str());
        let first_matches = candidates
            .take_while(|(b, _)| Some(b.position.as_str()) == first_key)
            .any(|(b, first_line)| is_headline(&b.block_type, first_line, title_trimmed));
        if !first_matches {
            // A title is plain text. Its punctuation was never Markdown.
            push_line(
                title_trimmed.to_string(),
                Block::Heading(1),
                Vec::new(),
                &mut lines,
                &mut blocks,
                &mut marks,
                &mut byte_offset,
            );
        }
    }

    // A headline with no formatting is stored exactly as typed, which is also what
    // v0.1.14 wrote and what it needs to recognize the headline as the title. Its
    // punctuation is text, not Markdown.
    let literal_title = note
        .blocks
        .iter()
        .find(|b| title_line(b, note.title.trim()).is_some())
        .filter(|b| {
            let title = note.title.trim();
            !title.is_empty() && b.content.split('\n').next().is_some_and(|l| l.trim() == title)
        })
        .map(|b| b.id.as_str());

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
            kind => {
                let blk = match kind {
                    "h1" => Block::Heading(1),
                    "h2" => Block::Heading(2),
                    "h3" => Block::Heading(3),
                    "bullet" | "todo" => Block::Bullet(b.indent.clamp(0, 3) as u8),
                    "numbered" => Block::Numbered(b.indent.clamp(0, 3) as u8),
                    "quote" => Block::Quote,
                    _ => Block::Paragraph,
                };
                for (line, sub) in b.content.split('\n').enumerate() {
                    let (mut plain, mut m) = if line == 0 && literal_title == Some(b.id.as_str()) {
                        (sub.to_string(), Vec::new())
                    } else {
                        parse_inline_marks(sub)
                    };
                    if line > 0 {
                        soft_breaks.push(lines.len() as u32);
                    } else if kind == "todo" {
                        let prefix = if b.checked { "[x] " } else { "[ ] " };
                        plain.insert_str(0, prefix);
                        for mr in &mut m {
                            mr.start += prefix.len();
                            mr.end += prefix.len();
                        }
                    }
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
    rich_doc_edit(full_text, marks, blocks).with_soft_breaks(soft_breaks)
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

pub fn task_marker(line: &str) -> Option<bool> {
    match line.get(..4)? {
        "[ ] " => Some(false),
        "[x] " | "[X] " => Some(true),
        _ => None,
    }
}

/// Converts the rich document back into Blood rows. Soft breaks stay inside their
/// original block, and contiguous code lines share one verbatim code block.
pub fn doc_edit_to_blocks(edit: &TextEdit) -> Vec<NewBlockInput> {
    edit_to_blocks(edit, true)
}

/// `stored` is false for Markdown that leaves the app, where every line is escaped.
fn edit_to_blocks(edit: &TextEdit, stored: bool) -> Vec<NewBlockInput> {
    let paragraphs = edit.paragraphs();
    let marks = edit.marks();
    let mut out: Vec<NewBlockInput> = Vec::new();
    let mut i = 0;
    // The line `doc_edit_title` takes the title from.
    let title_line = paragraphs.iter().position(|p| {
        p.block != Block::Rule
            && !doc_title_text(&edit.text[p.range.clone()], p.block, p.soft_break).is_empty()
    });
    // An unformatted headline is saved as typed, so it always equals the title. See
    // `note_to_doc_edit`. Escaping it would make v0.1.14 add a second headline.
    let inline = |index: usize, start: usize, end: usize| {
        let formatted = marks.iter().any(|m| {
            let (from, to) = (m.start.max(start), m.end.min(end));
            from < to
                && match m.mark {
                    Mark::Code => true,
                    // Emphasis over nothing but spaces is never written.
                    Mark::Bold | Mark::Italic | Mark::Strike => !edit.text[from..to].trim().is_empty(),
                    _ => false,
                }
        });
        if stored && title_line == Some(index) && !paragraphs[index].soft_break && !formatted {
            edit.text[start..end].to_string()
        } else {
            serialize_inline_marks(&edit.text, start, end, marks)
        }
    };

    while i < paragraphs.len() {
        let p = &paragraphs[i];
        // A soft continuation has the same owner even when it begins with "[ ] ".
        // A block style change on the continuation starts a separate stored row.
        if p.soft_break && i > 0 && p.block == paragraphs[i - 1].block {
            let previous = out.last_mut().unwrap();
            previous.content.push('\n');
            previous.content.push_str(&serialize_inline_marks(
                &edit.text, p.range.start, p.range.end, marks,
            ));
            i += 1;
            continue;
        }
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
                let content = inline(i, p.range.start, p.range.end);
                out.push(NewBlockInput::typed(bt, content));
            }
            Block::Quote => {
                let content = inline(i, p.range.start, p.range.end);
                out.push(NewBlockInput::typed("quote", content));
            }
            Block::Bullet(lvl) => {
                // Formatting an entire line can include the marker. It is structural,
                // so only encode the marks that intersect the task's body.
                let task = task_marker(&edit.text[p.range.clone()]);
                let start = p.range.start + if task.is_some() { 4 } else { 0 };
                out.push(NewBlockInput {
                    block_type: if task.is_some() { "todo" } else { "bullet" }.into(),
                    content: inline(i, start, p.range.end),
                    checked: task.unwrap_or(false),
                    indent: lvl as i64,
                    props_json: String::new(),
                });
            }
            Block::Numbered(lvl) => {
                let content = inline(i, p.range.start, p.range.end);
                out.push(NewBlockInput {
                    block_type: "numbered".to_string(),
                    content,
                    checked: false,
                    indent: lvl as i64,
                    props_json: String::new(),
                });
            }
            Block::Paragraph => {
                let content = inline(i, p.range.start, p.range.end);
                out.push(NewBlockInput::paragraph(content));
            }
        }
        i += 1;
    }

    out
}

/// Preserve the original storage of untouched paragraphs. Rune renders different
/// Markdown spellings identically and groups consecutive code rows into one run.
/// Editing a different paragraph must not normalize those rows or lose language tags.
pub fn blocks_for_save(edit: &TextEdit, source: &[BlockItem], saved_title: &str) -> Vec<NewBlockInput> {
    let mut blocks = doc_edit_to_blocks(edit);
    if source.iter().any(|b| b.block_type == "code") {
        let runs: Vec<&[BlockItem]> = source
            .chunk_by(|a, b| a.block_type == b.block_type)
            .filter(|run| run[0].block_type == "code")
            .collect();
        let saved: Vec<String> = runs
            .iter()
            .map(|run| run.iter().map(|b| b.content.as_str()).collect::<Vec<_>>().join("\n"))
            .collect();
        let code: Vec<usize> = (0..blocks.len()).filter(|&i| blocks[i].block_type == "code").collect();
        let mut owner: Vec<Option<usize>> = vec![None; code.len()];
        // Untouched runs claim their rows first, so a new or edited block cannot take them.
        let mut next = 0;
        for (slot, &i) in code.iter().enumerate() {
            if let Some(run) = (next..runs.len()).find(|&r| saved[r] == blocks[i].content) {
                owner[slot] = Some(run);
                next = run + 1;
            }
        }
        // An edited run still begins or ends with a line it was saved with.
        let edge = |old: &str, new: &str| {
            old.split('\n').next() == new.split('\n').next()
                || old.rsplit('\n').next() == new.rsplit('\n').next()
        };
        for slot in 0..code.len() {
            if owner[slot].is_some() {
                continue;
            }
            let lo = owner[..slot].iter().rev().flatten().next().map_or(0, |r| r + 1);
            let hi = owner[slot + 1..].iter().flatten().next().copied().unwrap_or(runs.len());
            owner[slot] = (lo..hi).find(|&r| edge(&saved[r], &blocks[code[slot]].content));
        }
        // Rewritten from end to end, a run is still the one saved in that place when the
        // runs and blocks left between two settled neighbors pair off one to one.
        let mut slot = 0;
        while slot < code.len() {
            if owner[slot].is_some() {
                slot += 1;
                continue;
            }
            let lo = owner[..slot].iter().rev().flatten().next().map_or(0, |r| r + 1);
            let open = owner[slot..].iter().take_while(|o| o.is_none()).count();
            let hi = owner[slot + open..].iter().flatten().next().copied().unwrap_or(runs.len());
            if hi.saturating_sub(lo) == open {
                for (n, o) in owner[slot..slot + open].iter_mut().enumerate() {
                    *o = Some(lo + n);
                }
            }
            slot += open;
        }
        let mut owner = owner.into_iter();
        let mut expanded = Vec::with_capacity(blocks.len());
        for b in blocks {
            match (b.block_type == "code").then(|| owner.next().flatten()).flatten() {
                Some(run) => expanded.extend(split_code_run(runs[run], &b.content)),
                None => expanded.push(b),
            }
        }
        blocks = expanded;
    }

    // A headline with no formatting is stored as typed and read back as typed, so its
    // punctuation is text. An edit that only changes that punctuation is still an edit.
    let title = doc_edit_title(edit);
    let headline = blocks
        .iter()
        .position(|b| title_line_in(&b.block_type, &b.content, &title).is_some());
    let literal = headline.is_some_and(|i| {
        !title.is_empty() && blocks[i].content.split('\n').next().is_some_and(|l| l.trim() == title)
    });

    // The stored headline was shown as typed too, when it equals the title it had.
    let saved_title = saved_title.trim();
    let was_headline = source.iter().position(|b| title_line(b, saved_title).is_some());
    let was_literal = was_headline.is_some_and(|i| {
        !saved_title.is_empty()
            && source[i].content.split('\n').next().is_some_and(|l| l.trim() == saved_title)
    });

    /// How the first line of a block is compared. Stored bytes are kept only when they
    /// will show, where the block now sits, what the editor shows.
    #[derive(Clone, Copy)]
    struct FirstLine {
        /// The edited line is the literal headline: its text is its storage.
        typed_raw: bool,
        /// The stored line counts as the characters it holds, not as Markdown.
        stored_raw: bool,
    }
    let first_line = |old: usize, new: usize| {
        let typed_raw = literal && headline == Some(new);
        FirstLine {
            typed_raw,
            // A literal headline that is still the headline is read as typed again. One
            // that moved off the first line is read as Markdown from now on. A line that
            // only now becomes the literal headline has to be stored as typed, so that
            // v0.1.14 finds it equal to the title.
            stored_raw: if was_headline == Some(old) {
                was_literal && headline == Some(new)
            } else {
                typed_raw
            },
        }
    };

    fn preserve(old: &BlockItem, new: &mut NewBlockInput, first: FirstLine) -> bool {
        if old.block_type != new.block_type || old.indent != new.indent || old.checked != new.checked {
            return false;
        }
        if old.content == new.content {
            return true;
        }
        if old.block_type == "code" || !old.content.contains(inline_syntax) {
            return false;
        }
        // A heading is bold already, so the editor drops that mark. Its markers stay
        // in an untouched heading.
        let heading = matches!(old.block_type.as_str(), "h1" | "h2" | "h3");
        let read = |line: &str| {
            let (text, mut marks) = parse_inline_marks(line);
            marks.retain(|m| !(heading && m.mark == Mark::Bold));
            (text, marks)
        };
        let mut edited = new.content.split('\n');
        for (n, line) in old.content.split('\n').enumerate() {
            let Some(other) = edited.next() else { return false };
            let typed = if first.typed_raw && n == 0 { (other.to_string(), Vec::new()) } else { read(other) };
            let shown = if first.stored_raw && n == 0 { (line.to_string(), Vec::new()) } else { read(line) };
            if line != other && shown != typed {
                return false;
            }
        }
        if edited.next().is_some() {
            return false;
        }
        new.content.clone_from(&old.content);
        true
    }
    let (count, saved) = (blocks.len(), source.len());
    if count == saved {
        for (i, (old, new)) in source.iter().zip(&mut blocks).enumerate() {
            preserve(old, new, first_line(i, i));
        }
    } else {
        for (i, (old, new)) in source.iter().zip(&mut blocks).enumerate() {
            if !preserve(old, new, first_line(i, i)) { break; }
        }
        for (i, (old, new)) in source.iter().rev().zip(blocks.iter_mut().rev()).enumerate() {
            if !preserve(old, new, first_line(saved - 1 - i, count - 1 - i)) { break; }
        }
    }
    blocks
}

/// The editor shows neighboring code blocks as one run. Give each saved block its own
/// lines back, with its language. A boundary survives unless the edit spans it, and then
/// the blocks on both sides stay together under the first one.
fn split_code_run(run: &[BlockItem], content: &str) -> Vec<NewBlockInput> {
    let old: Vec<&str> = run.iter().flat_map(|b| b.content.split('\n')).collect();
    let new: Vec<&str> = content.split('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let tail = old.len() - suffix;
    // Lines changed in place leave every boundary where it was.
    let in_place = old.len() == new.len();
    let mut out = Vec::with_capacity(run.len());
    let (mut end, mut from) = (0, 0);
    let mut group: Option<&BlockItem> = None;
    for (i, block) in run.iter().enumerate() {
        end += block.content.split('\n').count();
        let lead = *group.get_or_insert(block);
        let to = if i + 1 == run.len() {
            new.len()
        } else if in_place || (end <= prefix && end < tail) {
            end
        } else if end >= tail {
            // Lines added exactly at a boundary continue the block above, as Return at
            // the end of its last line does on screen.
            end + new.len() - old.len()
        } else {
            continue;
        };
        group = None;
        // Every line of these blocks was deleted.
        if to > from {
            out.push(NewBlockInput {
                props_json: lead.props_json.clone(),
                ..NewBlockInput::typed("code", new[from..to].join("\n"))
            });
        }
        from = to;
    }
    out
}

/// Derives the note's plain-text sidebar title from the first non-empty editable line.
pub fn doc_edit_title(edit: &TextEdit) -> String {
    for p in edit.paragraphs() {
        if p.block == Block::Rule {
            continue;
        }
        let line = doc_title_text(&edit.text[p.range.clone()], p.block, p.soft_break);
        if !line.is_empty() {
            return line.to_string();
        }
    }
    String::new()
}

/// A line's text as a title: without a task marker or surrounding space.
fn doc_title_text(line: &str, block: Block, soft_break: bool) -> &str {
    if !soft_break && matches!(block, Block::Bullet(_)) && task_marker(line).is_some() {
        &line[4..]
    } else {
        line
    }
    .trim()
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
    blocks_to_markdown(&edit_to_blocks(edit, false))
}

/// Markdown for outside the app from stored blocks. A plain headline is stored as typed
/// (see `note_to_doc_edit`), so its punctuation is escaped here.
pub fn note_markdown(title: &str, blocks: &[NewBlockInput]) -> String {
    let mut blocks = blocks.to_vec();
    let title = title.trim();
    if let Some(first) = blocks
        .iter_mut()
        .find(|b| b.block_type != "divider" && !b.content.trim().is_empty())
        && first.block_type != "code"
        && !title.is_empty()
    {
        let (line, rest) = match first.content.split_once('\n') {
            Some((line, rest)) => (line, Some(rest)),
            None => (first.content.as_str(), None),
        };
        if line.trim() == title && line.contains(inline_syntax) && parse_inline_marks(line).0 != line {
            let mut escaped = String::with_capacity(first.content.len() + 4);
            push_literal(&mut escaped, line, false);
            if let Some(rest) = rest {
                escaped.push('\n');
                escaped.push_str(rest);
            }
            first.content = escaped;
        }
    }
    blocks_to_markdown(&blocks)
}

pub fn blocks_to_markdown(blocks: &[NewBlockInput]) -> String {
    let mut out = Vec::new();
    let mut num = 0usize;
    for b in blocks {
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
            "code" => {
                let fence = backtick_fence(&b.content, 3);
                let info = serde_json::from_str::<serde_json::Value>(&b.props_json).ok();
                let language = info.as_ref()
                    .and_then(|props| props.get("lang")?.as_str())
                    .map(str::trim)
                    .filter(|s| !s.contains(['\n', '\r', '`']))
                    .unwrap_or_default();
                out.push(format!("{fence}{language}\n{}\n{fence}", b.content));
            }
            "divider" => out.push("---".to_string()),
            _ => {
                // A literal opening fence is harmless in a stored paragraph but could
                // swallow the rest of the document when copied into a Markdown renderer.
                let line = b.content.trim_start();
                let ticks = delimiter_len(line, b'`');
                if (ticks >= 3 && !line[ticks..].contains('`')) || line.starts_with("~~~") {
                    let mut literal = b.content[..b.content.len() - line.len()].to_owned();
                    let width = ticks.max(delimiter_len(line, b'~'));
                    for ch in line[..width].chars() {
                        literal.push('\\');
                        literal.push(ch);
                    }
                    literal.push_str(&line[width..]);
                    out.push(literal);
                } else {
                    out.push(b.content.clone());
                }
            }
        }
    }
    out.join("\n")
}

/// Whether an HTML clipboard payload carries any marks or non-paragraph blocks that
/// Blood Notes' rich editor preserves (distinguishing genuine rich HTML from layout-only
/// or syntax-colored `<div>`/`<span>` wrappers such as VS Code copies).
pub fn html_has_kept_formatting(html: &str) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    let parsed = TextEdit::from_html(html);
    let filtered = rich_doc_edit(
        parsed.text.clone(),
        parsed.marks().to_vec(),
        parsed.blocks().to_vec(),
    );
    !filtered.marks().is_empty()
        || filtered.blocks().iter().any(|&b| b != Block::Paragraph)
}

/// Extracts plain text from a clipboard payload, stripping HTML formatting if the clipboard
/// holds only HTML without a plain-text representation. Returns `None` when nothing readable
/// is present so callers leave any existing selection untouched.
pub fn clipboard_plain_text(content: &rune::ClipboardContent) -> Option<String> {
    if !content.text().is_empty() {
        return Some(content.text().to_owned());
    }
    if let Some(html) = content.html() {
        let parsed = TextEdit::from_html(html);
        if !parsed.text.is_empty() {
            return Some(parsed.text.clone());
        }
    }
    None
}

/// Parses pasted Markdown (`raw`) and splices the resulting blocks and inline marks into
/// `edit` at the current selection as a single undo step.
///
/// Returns `false` (leaving `edit` untouched) when `raw` has no recognized Markdown
/// formatting or when the caret sits inside a `Block::Code` block, so Rune's default
/// plain-text paste handles ordinary text verbatim.
pub fn paste_markdown(edit: &mut TextEdit, raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    edit.sync_invariants();
    let (sel_start, sel_end) = edit.range();
    let start_line = edit.line_of_byte(sel_start);
    if edit.blocks().get(start_line) == Some(&Block::Code) {
        return false;
    }
    let at_line_start = sel_start == edit.line_range(start_line).start;
    let Some(parsed) = parse_pasted_markdown(raw, at_line_start) else {
        return false;
    };

    edit.undo_group(|edit| {
        if sel_start < sel_end {
            edit.set_selection(sel_start, sel_end);
            edit.insert("");
        } else {
            edit.set_caret(sel_start);
        }
        let ins_at = sel_start;
        let line_idx = edit.line_of_byte(ins_at);
        let line_range = edit.line_range(line_idx);
        let prefix_empty = ins_at == line_range.start;
        let suffix_empty = ins_at == line_range.end;
        let orig_block = edit.blocks()[line_idx];
        let is_last_line = line_range.end == edit.text.len();

        let last_block = parsed.lines.last().expect("non-empty parsed markdown").block;
        let leading_nl = !prefix_empty
            && (parsed.leading_newline
                || (parsed.lines.len() > 1 && parsed.lines[0].explicit_block)
                || (parsed.lines.len() == 1 && parsed.lines[0].block == Block::Rule));
        let trailing_nl = (!suffix_empty
            && (parsed.trailing_newline || matches!(last_block, Block::Rule | Block::Code)))
            || (suffix_empty && is_last_line && last_block == Block::Rule);

        let first_line_block = if leading_nl {
            orig_block
        } else if prefix_empty && parsed.lines[0].explicit_block {
            parsed.lines[0].block
        } else {
            orig_block
        };

        let mut ins_text = String::with_capacity(raw.len() + 2);
        let mut ins_marks: Vec<MarkRange> = Vec::new();
        let mut added_blocks: Vec<Block> = Vec::new();
        let mut pasted_soft_breaks: Vec<u32> = Vec::new();

        if leading_nl {
            ins_text.push('\n');
            added_blocks.push(parsed.lines[0].block);
        }
        for (i, pl) in parsed.lines.iter().enumerate() {
            if i > 0 {
                ins_text.push('\n');
                added_blocks.push(pl.block);
                if pl.soft_break {
                    pasted_soft_breaks.push((line_idx + added_blocks.len()) as u32);
                }
            }
            let base = ins_at + ins_text.len();
            ins_text.push_str(&pl.text);
            for m in &pl.marks {
                ins_marks.push(MarkRange::new(
                    (base + m.start)..(base + m.end),
                    m.mark.clone(),
                ));
            }
        }
        let mut caret_pos = ins_at + ins_text.len();
        if trailing_nl {
            ins_text.push('\n');
            let tail_block = if !suffix_empty {
                orig_block
            } else {
                Block::Paragraph
            };
            added_blocks.push(tail_block);
            if last_block == Block::Rule && suffix_empty {
                caret_pos = ins_at + ins_text.len();
            }
        }

        let ins_len = ins_text.len();
        let added_lines = added_blocks.len();

        let old_marks = edit.marks().to_vec();
        let old_blocks = edit.blocks().to_vec();
        let old_soft_breaks = edit.soft_breaks().to_vec();

        edit.clear_typing_style();
        edit.set_caret(ins_at);
        edit.insert(&ins_text);

        let mut new_marks = Vec::with_capacity(old_marks.len() + ins_marks.len());
        for m in old_marks {
            if m.end <= ins_at {
                new_marks.push(m);
            } else if m.start >= ins_at {
                new_marks.push(MarkRange::new(
                    (m.start + ins_len)..(m.end + ins_len),
                    m.mark,
                ));
            } else {
                new_marks.push(MarkRange::new(m.start..ins_at, m.mark.clone()));
                new_marks.push(MarkRange::new(
                    (ins_at + ins_len)..(m.end + ins_len),
                    m.mark,
                ));
            }
        }
        new_marks.extend(ins_marks);

        let mut new_blocks = Vec::with_capacity(old_blocks.len() + added_lines);
        new_blocks.extend_from_slice(&old_blocks[..line_idx]);
        new_blocks.push(first_line_block);
        new_blocks.extend_from_slice(&added_blocks);
        new_blocks.extend_from_slice(&old_blocks[line_idx + 1..]);

        let drop_current_soft_break = !leading_nl && prefix_empty && parsed.lines[0].explicit_block;
        let mut new_soft_breaks =
            Vec::with_capacity(old_soft_breaks.len() + pasted_soft_breaks.len());
        for sb in old_soft_breaks {
            let idx = sb as usize;
            if idx < line_idx {
                new_soft_breaks.push(sb);
            } else if idx == line_idx {
                if !drop_current_soft_break {
                    new_soft_breaks.push(sb);
                }
            } else {
                new_soft_breaks.push(sb + added_lines as u32);
            }
        }
        new_soft_breaks.extend(pasted_soft_breaks);

        edit.set_blocks(new_blocks);
        edit.set_soft_breaks(new_soft_breaks);
        edit.set_marks(new_marks);

        // Ensure the caret never rests on a non-editable divider line.
        let caret_line = edit.line_of_byte(caret_pos);
        if edit.blocks().get(caret_line) == Some(&Block::Rule) {
            let blocks = edit.blocks();
            if let Some(next) = (caret_line + 1..blocks.len()).find(|&l| blocks[l] != Block::Rule) {
                caret_pos = edit.line_range(next).start;
            } else if let Some(prev) = (0..caret_line).rev().find(|&l| blocks[l] != Block::Rule) {
                caret_pos = edit.line_range(prev).end;
            }
        }
        edit.set_caret(caret_pos);
    });
    true
}

struct ParsedLine {
    text: String,
    block: Block,
    marks: Vec<MarkRange>,
    soft_break: bool,
    explicit_block: bool,
}

struct ParsedMarkdown {
    lines: Vec<ParsedLine>,
    leading_newline: bool,
    trailing_newline: bool,
}

#[derive(Clone, Copy)]
struct OpenListItem {
    marker_col: usize,
    content_col: usize,
    level: u8,
}

fn leading_columns(line: &str) -> (usize, usize) {
    let mut col = 0usize;
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b' ' => col += 1,
            b'\t' => col += 4 - (col % 4),
            _ => break,
        }
        i += 1;
    }
    (col, i)
}

fn is_divider_line(s: &str) -> bool {
    let Some(&mark) = s.as_bytes().first() else {
        return false;
    };
    if !matches!(mark, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for b in s.bytes() {
        if b == mark {
            count += 1;
        } else if b != b' ' && b != b'\t' {
            return false;
        }
    }
    count >= 3
}

/// Strips optional CommonMark closing `#` sequences (`## Title ##` -> `Title`, leaving `C#`).
fn strip_closing_hashes(s: &str) -> &str {
    let trimmed = s.trim();
    let without = trimmed.trim_end_matches('#');
    if without.len() < trimmed.len()
        && (without.is_empty() || without.ends_with([' ', '\t']))
    {
        without.trim_end()
    } else {
        trimmed
    }
}

/// Parses a fenced code block opener (` ```lang ` or `~~~lang`). Returns `(mark, run_len)`.
fn parse_code_fence_open(body: &str) -> Option<(u8, usize)> {
    let &mark = body.as_bytes().first()?;
    if mark != b'`' && mark != b'~' {
        return None;
    }
    let run = delimiter_len(body, mark);
    if run < 3 {
        return None;
    }
    let info = &body[run..];
    if mark == b'`' && info.contains('`') {
        return None;
    }
    Some((mark, run))
}

fn is_code_fence_close(raw: &str, mark: u8, min_run: usize) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() >= min_run
        && trimmed.bytes().all(|b| b == mark)
}

/// Parses a GFM checkbox (`[ ]`, `[x]`, `[X]`) after a list marker.
fn strip_task_checkbox(s: &str) -> Option<(bool, &str)> {
    let bytes = s.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'[' || bytes[2] != b']' {
        return None;
    }
    let checked = match bytes[1] {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    if bytes.len() == 3 {
        Some((checked, ""))
    } else if matches!(bytes[3], b' ' | b'\t') {
        Some((checked, s[4..].trim_start_matches([' ', '\t'])))
    } else {
        None
    }
}

/// Parses a numbered list marker (`1. `, `2) `, up to 9 digits). Returns `(marker_width, rest)`.
fn strip_numbered_marker(s: &str) -> Option<(usize, &str)> {
    let bytes = s.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && digits < 9 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits == 0 || digits + 1 >= bytes.len() {
        return None;
    }
    if !matches!(bytes[digits], b'.' | b')') {
        return None;
    }
    if !matches!(bytes[digits + 1], b' ' | b'\t') {
        return None;
    }
    let rest = s[digits + 2..].trim_start_matches([' ', '\t']);
    Some((digits + 2, rest))
}

/// Unescapes Markdown block-level escapes (`\`\`\`rust`, `\# heading`, `\- item`, `1\. item`,
/// `\> quote`, `\---`), returning `Some` only when an escape was actually removed.
fn unescape_block_line(s: &str) -> Option<String> {
    // Escaped code fence from `blocks_to_markdown`: `\`\`\`...` or `\~\~\~...`
    for mark in [b'`', b'~'] {
        let mut pairs = 0usize;
        let bytes = s.as_bytes();
        while pairs * 2 + 1 < bytes.len()
            && bytes[pairs * 2] == b'\\'
            && bytes[pairs * 2 + 1] == mark
        {
            pairs += 1;
        }
        if pairs >= 3 {
            let mut out = String::with_capacity(s.len() - pairs);
            for _ in 0..pairs {
                out.push(mark as char);
            }
            out.push_str(&s[pairs * 2..]);
            return Some(out);
        }
    }
    // `1\. item` or `1\) item`
    let bytes = s.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && digits < 9 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0
        && bytes.get(digits) == Some(&b'\\')
        && matches!(bytes.get(digits + 1), Some(b'.' | b')'))
        && matches!(bytes.get(digits + 2), Some(b' ' | b'\t') | None)
    {
        let mut out = String::with_capacity(s.len() - 1);
        out.push_str(&s[..digits]);
        out.push_str(&s[digits + 1..]);
        return Some(out);
    }
    // Leading `\# `, `\> `, `\- `, `\* `, `\+ `, `\---`
    if let Some(after) = s.strip_prefix('\\')
        && !after.is_empty()
    {
        let is_block_escape = match after.as_bytes()[0] {
            b'#' => {
                let n = delimiter_len(after, b'#');
                n <= 6 && after.as_bytes().get(n).is_some_and(|&b| b == b' ' || b == b'\t')
            }
            b'>' => after.len() == 1 || matches!(after.as_bytes()[1], b' ' | b'\t'),
            b'-' | b'*' | b'+' => {
                after.as_bytes().get(1).is_some_and(|&b| b == b' ' || b == b'\t')
                    || is_divider_line(after)
            }
            b'_' => is_divider_line(after),
            _ => false,
        };
        if is_block_escape {
            return Some(after.to_string());
        }
    }
    None
}

fn parse_pasted_markdown(raw: &str, at_line_start: bool) -> Option<ParsedMarkdown> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trailing_newline = normalized.ends_with('\n');
    let mut raw_lines: Vec<&str> = normalized.split('\n').collect();
    if trailing_newline {
        raw_lines.pop();
    }
    if raw_lines.is_empty() {
        return None;
    }

    // Single-line paste in the middle of an existing line: only format inline Markdown
    // (`**bold**`, `*italic*`, `` `code` ``, `~~strike~~`), never block prefixes like `- flag`.
    if raw_lines.len() == 1 && !at_line_start {
        let line = raw_lines[0];
        let (plain, marks) = parse_pasted_inline(line);
        if marks.is_empty() && plain == line {
            return None;
        }
        return Some(ParsedMarkdown {
            lines: vec![ParsedLine {
                text: plain,
                block: Block::Paragraph,
                marks,
                soft_break: false,
                explicit_block: false,
            }],
            leading_newline: false,
            trailing_newline,
        });
    }

    let leading_newline = raw_lines.len() > 1 && raw_lines[0].trim().is_empty();
    let single_line = raw_lines.len() == 1;
    let mut out: Vec<ParsedLine> = Vec::new();
    let mut open: Vec<OpenListItem> = Vec::new();
    let mut in_list = false;
    let mut has_markdown = false;
    let mut i = 0usize;

    while i < raw_lines.len() {
        let raw_line = raw_lines[i];
        i += 1;
        let trimmed_end = raw_line.trim_end_matches([' ', '\t']);
        let (col, from) = leading_columns(trimmed_end);
        let body = &trimmed_end[from..];

        if body.is_empty() {
            in_list = false;
            continue;
        }

        // Fenced code block (` ``` ` or `~~~`).
        if let Some((mark, run)) = parse_code_fence_open(body) {
            let mut code_lines: Vec<String> = Vec::new();
            let mut closed = false;
            while i < raw_lines.len() {
                let next_raw = raw_lines[i];
                i += 1;
                if is_code_fence_close(next_raw, mark, run) {
                    closed = true;
                    break;
                }
                let (_, start) = leading_columns(next_raw);
                let strip = start.min(from);
                code_lines.push(next_raw[strip..].to_string());
            }
            if closed || !code_lines.is_empty() {
                if code_lines.is_empty() {
                    out.push(ParsedLine {
                        text: String::new(),
                        block: Block::Code,
                        marks: Vec::new(),
                        soft_break: false,
                        explicit_block: true,
                    });
                } else {
                    for code_line in code_lines {
                        out.push(ParsedLine {
                            text: code_line,
                            block: Block::Code,
                            marks: Vec::new(),
                            soft_break: false,
                            explicit_block: true,
                        });
                    }
                }
                has_markdown = true;
                open.clear();
                in_list = false;
                continue;
            }
            // Lone unclosed fence with no body lines: fall through as plain text.
        }

        // Divider (`---`, `***`, `___`).
        if is_divider_line(body) {
            out.push(ParsedLine {
                text: String::new(),
                block: Block::Rule,
                marks: Vec::new(),
                soft_break: false,
                explicit_block: true,
            });
            has_markdown = true;
            open.clear();
            in_list = false;
            continue;
        }

        // ATX Heading (`# ` through `###### `, clamped to H1–H3).
        if body.starts_with('#') {
            let level = delimiter_len(body, b'#');
            if level <= 6 && body.as_bytes().get(level).is_some_and(|&b| b == b' ' || b == b'\t') {
                let heading_src = strip_closing_hashes(&body[level..]);
                if !single_line || !heading_src.is_empty() {
                    let (plain, marks) = parse_pasted_inline(heading_src);
                    out.push(ParsedLine {
                        text: plain,
                        block: Block::Heading(level.min(3) as u8),
                        marks,
                        soft_break: false,
                        explicit_block: true,
                    });
                    has_markdown = true;
                    open.clear();
                    in_list = false;
                    continue;
                }
            }
        }

        // Blockquote (`> text`, `> > nested`, or lone `>` in multi-line quote).
        if body.starts_with('>')
            && (body.as_bytes().get(1).is_some_and(|&b| b == b' ' || b == b'\t')
                || (!single_line && body.len() == 1))
        {
            let mut q = body;
            while let Some(after) = q.strip_prefix('>') {
                if let Some(rest) = after.strip_prefix(' ').or_else(|| after.strip_prefix('\t')) {
                    q = rest;
                } else if after.is_empty() {
                    q = "";
                    break;
                } else {
                    break;
                }
            }
            if !single_line || !q.is_empty() {
                let (plain, marks) = parse_pasted_inline(q);
                out.push(ParsedLine {
                    text: plain,
                    block: Block::Quote,
                    marks,
                    soft_break: false,
                    explicit_block: true,
                });
                has_markdown = true;
                open.clear();
                in_list = false;
                continue;
            }
        }

        // Bullet or task item (`- `, `* `, `+ `, with optional `[ ] ` / `[x] `).
        if matches!(body.as_bytes()[0], b'-' | b'*' | b'+')
            && body.as_bytes().get(1).is_some_and(|&b| b == b' ' || b == b'\t')
        {
            let rest = body[2..].trim_start_matches([' ', '\t']);
            if !single_line || !rest.is_empty() {
                let level = push_list_level(&mut open, col, 2);
                if let Some((checked, task_src)) = strip_task_checkbox(rest) {
                    let prefix = if checked { "[x] " } else { "[ ] " };
                    let (plain_body, mut marks) = parse_pasted_inline(task_src);
                    let mut text = String::with_capacity(prefix.len() + plain_body.len());
                    text.push_str(prefix);
                    text.push_str(&plain_body);
                    for m in &mut marks {
                        m.start += prefix.len();
                        m.end += prefix.len();
                    }
                    out.push(ParsedLine {
                        text,
                        block: Block::Bullet(level),
                        marks,
                        soft_break: false,
                        explicit_block: true,
                    });
                } else {
                    let unescaped = unescape_block_line(rest);
                    let item_src = unescaped.as_deref().unwrap_or(rest);
                    let (plain, marks) = parse_pasted_inline(item_src);
                    out.push(ParsedLine {
                        text: plain,
                        block: Block::Bullet(level),
                        marks,
                        soft_break: false,
                        explicit_block: true,
                    });
                }
                has_markdown = true;
                in_list = true;
                continue;
            }
        }

        // Numbered list item (`1. `, `2) `).
        if let Some((width, rest)) = strip_numbered_marker(body)
            && (!single_line || !rest.is_empty())
        {
            let level = push_list_level(&mut open, col, width);
            let unescaped = unescape_block_line(rest);
            let item_src = unescaped.as_deref().unwrap_or(rest);
            let (plain, marks) = parse_pasted_inline(item_src);
            out.push(ParsedLine {
                text: plain,
                block: Block::Numbered(level),
                marks,
                soft_break: false,
                explicit_block: true,
            });
            has_markdown = true;
            in_list = true;
            continue;
        }

        // Indented continuation of an open list item -> soft break inside that item.
        if in_list
            && let Some(prev) = out.last()
            && open.last().is_some_and(|top| col >= top.content_col)
        {
            let unescaped = unescape_block_line(body);
            let src = unescaped.as_deref().unwrap_or(body);
            let (plain, marks) = parse_pasted_inline(src);
            out.push(ParsedLine {
                text: plain,
                block: prev.block,
                marks,
                soft_break: true,
                explicit_block: false,
            });
            continue;
        }

        // Ordinary paragraph line. Keep intentional trailing space when pasting inline text
        // onto a line (e.g. pasting `"**bold** "` at the start of `"world"`).
        let keep_trailing = single_line || (!trailing_newline && i == raw_lines.len());
        let raw_para = if keep_trailing { &raw_line[from..] } else { body };
        let unescaped = unescape_block_line(raw_para);
        if unescaped.is_some() {
            has_markdown = true;
        }
        let para_src = unescaped.as_deref().unwrap_or(raw_para);
        let (plain, marks) = parse_pasted_inline(para_src);
        if !marks.is_empty() || plain != para_src {
            has_markdown = true;
        }
        out.push(ParsedLine {
            text: plain,
            block: Block::Paragraph,
            marks,
            soft_break: false,
            explicit_block: false,
        });
        open.clear();
        in_list = false;
    }

    if !has_markdown || out.is_empty() {
        return None;
    }
    Some(ParsedMarkdown {
        lines: out,
        leading_newline,
        trailing_newline,
    })
}

fn push_list_level(open: &mut Vec<OpenListItem>, col: usize, marker_width: usize) -> u8 {
    while let Some(top) = open.last()
        && col < top.marker_col
    {
        open.pop();
    }
    let level = if let Some(&top) = open.last() {
        if col >= top.content_col {
            top.level.saturating_add(1)
        } else {
            open.pop();
            top.level
        }
    } else {
        (col / 2) as u8
    };
    let clamped = level.min(3);
    open.push(OpenListItem {
        marker_col: col,
        content_col: col + marker_width,
        level: clamped,
    });
    clamped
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
    } else if line.starts_with("[] ") {
        Some((3, Block::Bullet(0)))
    } else if line.starts_with("[ ] ") || line.starts_with("[x] ") || line.starts_with("[X] ") {
        Some((4, Block::Bullet(0)))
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
    let same = |old: &BlockItem, want: &NewBlockInput| {
        old.block_type == want.block_type
            && old.content == want.content
            && old.checked == want.checked
            && old.indent == want.indent
    };

    // Inserting a paragraph above existing text must not rewrite every paragraph
    // below it. Keep the IDs (including code metadata) on the unchanged suffix.
    let prefix = base_blocks.iter().zip(target).take_while(|(a, b)| same(a, b)).count();
    let suffix = base_blocks[prefix..].iter().rev().zip(target[prefix..].iter().rev())
        .take_while(|(a, b)| same(a, b)).count();
    let before = &base_blocks[prefix..base_blocks.len() - suffix];
    let after = &target[prefix..target.len() - suffix];
    let mut plan = AtomicBlockPlan {
        note_id: note_id.to_string(),
        guards: Vec::new(),
        upserts: Vec::new(),
        deletes: Vec::new(),
        baseline_merge: None,
    };

    // Only guard paragraphs this edit will actually replace or delete. A new
    // version of another paragraph is merged by reading the saved note in the tx.
    for (index, old) in before.iter().enumerate() {
        let Some(want) = after.get(index) else {
            plan.guards.push(BlockGuard::Unchanged(old.clone()));
            plan.deletes.push(old.id.clone());
            continue;
        };
        if !same(old, want) {
            plan.guards.push(BlockGuard::Unchanged(old.clone()));
            plan.upserts.push(block_to_upsert_params(&BlockItem {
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

    // Identical neighbors make the choice of which paragraph changed arbitrary. If one
    // of them was changed or deleted elsewhere in the meantime, the two edits together
    // could remove more than either meant to, so the whole look-alike run has to be as
    // it was.
    let alike = |a: &BlockItem, b: &BlockItem| {
        a.block_type == b.block_type
            && a.content == b.content
            && a.checked == b.checked
            && a.indent == b.indent
    };
    if let (Some(first), Some(last)) = (before.first(), before.last()) {
        let above = base_blocks[..prefix].iter().rev().take_while(|b| alike(b, first));
        let below = base_blocks[prefix + before.len()..].iter().take_while(|b| alike(b, last));
        plan.guards.extend(above.chain(below).map(|b| BlockGuard::Unchanged(b.clone())));
    }
    // The same holds inside the range: a paragraph that stays in place there may be the
    // twin of one this edit replaces or deletes.
    let stays = |index: usize, old: &BlockItem| after.get(index).is_some_and(|want| same(old, want));
    let twins: Vec<BlockGuard> = before
        .iter()
        .enumerate()
        .filter(|&(index, old)| {
            stays(index, old)
                && before.iter().enumerate().any(|(i, other)| !stays(i, other) && alike(other, old))
        })
        .map(|(_, old)| BlockGuard::Unchanged(old.clone()))
        .collect();
    plan.guards.extend(twins);

    let insert_at = prefix + before.len();
    let next = base_blocks.get(insert_at).map(|b| b.position.as_str());
    // Let the transaction resolve the next live neighbor. The core can still
    // insert between two identical keys produced by concurrent device edits.
    if after.len() > before.len() && next.is_some()
        && let Some(previous) = base_blocks[..insert_at].last()
    {
        plan.guards.push(BlockGuard::Exists(previous.id.clone()));
        plan.baseline_merge = Some(crate::bridge::BaselineMerge {
            target_id: previous.id.clone(),
            insert_after_target: true,
            ..Default::default()
        });
    }
    let mut prev = None;
    for want in after.iter().skip(before.len()) {
        // At the start there is no predecessor to anchor on.
        let position = if insert_at == 0 && let Some(next) = next {
            let key = crate::bridge::position_between(prev.as_deref(), Some(next))
                .ok_or("Could not place the new paragraph between its neighbors")?;
            prev = Some(key.clone());
            Some(key)
        } else {
            None
        };
        plan.upserts.push(UpsertBlockParams {
            note_id: note_id.to_string(),
            id: None,
            position,
            block_type: want.block_type.clone(),
            content: want.content.clone(),
            checked: Some(want.checked),
            indent: Some(want.indent),
            props_json: (!want.props_json.is_empty()).then(|| want.props_json.clone()),
        });
    }

    core.save_document(&plan, base_title, new_title)
}

/// Backslashes only escape syntax recognized by this inline dialect. Leave paths and
/// unrelated punctuation alone, and never process escapes inside code.
fn inline_syntax(c: char) -> bool {
    matches!(c, '\\' | '*' | '_' | '~' | '`')
}

fn delimiter_len(s: &str, delimiter: u8) -> usize {
    s.bytes().take_while(|&b| b == delimiter).count()
}

// Keep underscores in tags such as #project_name, #work_ and #part-_two.
fn inside_tag(before: &str) -> bool {
    let prefix = before
        .trim_end_matches(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_'));
    prefix.ends_with('#') && before[prefix.len()..].starts_with(char::is_alphabetic)
}

/// A code span ends at a backtick run of exactly the same length as its opener.
fn code_span(src: &str, width: usize) -> Option<(&str, usize)> {
    let mut i = width;
    while let Some(offset) = src[i..].find('`') {
        i += offset;
        let n = delimiter_len(&src[i..], b'`');
        if n == width {
            let mut inner = &src[width..i];
            if inner.starts_with(' ')
                && inner.ends_with(' ')
                && !inner.trim_matches(' ').is_empty()
            {
                inner = &inner[1..inner.len() - 1];
            }
            return Some((inner, i + n));
        }
        i += n;
    }
    None
}

/// Parses inline Markdown into plain text and byte-offset marks. Keep unmatched delimiters
/// in the output until paired, so escaped punctuation and code cannot close an outer mark.
pub fn parse_inline_marks(src: &str) -> (String, Vec<MarkRange>) {
    parse_inline(src, true, false)
}

/// Inline Markdown parser for pasted text: keeps raw `http://` / `https://` URLs verbatim so
/// underscores inside URLs (e.g. `https://example.com/_api_`) are not parsed as italics.
fn parse_pasted_inline(src: &str) -> (String, Vec<MarkRange>) {
    parse_inline(src, true, true)
}

/// Byte length of an `http://` or `https://` URL starting at `rest[0]`, respecting balanced
/// parentheses and stopping before trailing emphasis delimiters.
fn url_prefix_len(rest: &str, trim_underscore: bool) -> Option<usize> {
    let scheme_len = if rest.starts_with("https://") {
        8
    } else if rest.starts_with("http://") {
        7
    } else {
        return None;
    };
    let mut end = scheme_len;
    let mut open_parens = 0usize;
    for (idx, ch) in rest[scheme_len..].char_indices() {
        let abs = scheme_len + idx;
        if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`' | ']') {
            break;
        }
        if ch == '(' {
            open_parens += 1;
        } else if ch == ')' {
            if open_parens == 0 {
                break;
            }
            open_parens -= 1;
        }
        end = abs + ch.len_utf8();
    }
    while end > scheme_len {
        let last = rest.as_bytes()[end - 1];
        if last == b'*' || last == b'~' || (trim_underscore && last == b'_') {
            end -= 1;
        } else {
            break;
        }
    }
    (end > scheme_len).then_some(end)
}

fn parse_inline(src: &str, escapes: bool, protect_urls: bool) -> (String, Vec<MarkRange>) {
    struct Opener {
        delimiter: u8,
        width: usize,
        start: usize,
        first_mark: usize,
    }

    let mut open: Vec<Opener> = Vec::new();
    let mut out = String::with_capacity(src.len());
    let mut marks = Vec::new();
    let mut doubled_escape = false;
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let delimiter = rest.as_bytes()[0];
        if protect_urls
            && delimiter == b'h'
            && !src[..i].ends_with(char::is_alphanumeric)
            && let Some(len) = url_prefix_len(rest, open.iter().any(|o| o.delimiter == b'_'))
        {
            out.push_str(&rest[..len]);
            i += len;
            continue;
        }
        if escapes && delimiter == b'\\' {
            // Only count pairs immediately before a Markdown delimiter. In particular,
            // the two leading backslashes of an existing UNC path are both literal.
            let width = delimiter_len(rest, delimiter);
            let before = &src[..i];
            i += width;
            // An underscore between word characters cannot open emphasis. An
            // older path such as C:\src\_private keeps its directory separator
            // even when a different part of this line contains rich text.
            let literal = width == 1 && before.ends_with(char::is_alphanumeric)
                && src[i..].strip_prefix('_').is_some_and(|s| s.starts_with(char::is_alphanumeric));
            if !literal && src[i..].starts_with(inline_syntax) {
                doubled_escape |= width > 1;
                out.push_str(&rest[..width / 2]);
                if width % 2 == 1 {
                    out.push(src.as_bytes()[i] as char);
                    i += 1;
                }
            } else {
                out.push_str(&rest[..width]);
            }
            continue;
        }
        if !matches!(delimiter, b'*' | b'_' | b'~' | b'`') {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        let mut width = delimiter_len(rest, delimiter);
        if delimiter == b'`' {
            if let Some((inner, len)) = code_span(rest, width) {
                let start = out.len();
                out.push_str(inner);
                marks.push(MarkRange::new(start..out.len(), Mark::Code));
                i += len;
            } else {
                out.push_str(&rest[..width]);
                i += width;
            }
            continue;
        }

        let before = &src[..i];
        i += width;
        let after = &src[i..];
        let can_close = !before.is_empty()
            && !before.ends_with(char::is_whitespace)
            && !(delimiter == b'_' && after.starts_with(char::is_alphanumeric));
        let can_open = !after.is_empty()
            && !after.starts_with(char::is_whitespace)
            && !(delimiter == b'_'
                && (before.ends_with(char::is_alphanumeric) || inside_tag(before)));

        // A shared run can close several marks or close one and open the next.
        while can_close && width > 0 {
            let Some(idx) = open.iter().rposition(|o| {
                o.delimiter == delimiter && (o.width == width || o.width == 3 || width >= 3)
            }) else {
                break;
            };
            let opener = &mut open[idx];
            let used = opener.width.min(width);
            opener.width -= used;
            width -= used;
            let start = opener.start + opener.width;
            out.drain(start..start + used);
            for m in &mut marks[opener.first_mark..] {
                m.start -= used;
                m.end -= used;
            }
            if used >= 2 {
                let mark = if delimiter == b'~' { Mark::Strike } else { Mark::Bold };
                marks.push(MarkRange::new(start..out.len(), mark));
            }
            if used % 2 == 1 {
                marks.push(MarkRange::new(start..out.len(), Mark::Italic));
            }
            let keep = opener.width != 0;
            open.truncate(idx + usize::from(keep));
        }
        let valid_width = match delimiter {
            b'~' => width == 2,
            _ => (1..=3).contains(&width),
        };
        if can_open && valid_width {
            // The nearest opener wins. Keep the stack bounded on long, unmatched input.
            open.retain(|o| o.delimiter != delimiter || o.width != width);
            open.push(Opener {
                delimiter,
                width,
                start: out.len(),
                first_mark: marks.len(),
            });
        }
        out.push_str(&rest[..width]);
    }
    // Older notes also use a single backslash before unmatched punctuation (e.g.
    // a file glob). Only unescape plain lines when doing so protects actual markup
    // or when the writer explicitly doubled a backslash before a delimiter.
    if escapes
        && marks.is_empty()
        && !doubled_escape
        && out.len() != src.len()
        && parse_inline(&out, false, protect_urls).1.is_empty()
    {
        return (src.to_owned(), marks);
    }
    (out, marks)
}

/// Escape literal syntax separately from generated mark delimiters. Keep identifier and tag
/// underscores intact because the core extracts tags directly from the stored Markdown.
fn push_literal(out: &mut String, text: &str, followed_by_mark: bool) {
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let ch = rest.chars().next().unwrap();
        if !inline_syntax(ch) {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let width = delimiter_len(rest, ch as u8);
        let before = &text[..i];
        let after = &rest[width..];
        let escape = match ch {
            '\\' => after.starts_with(inline_syntax) || (after.is_empty() && followed_by_mark),
            '_' if (before.ends_with(char::is_alphanumeric)
                && after.starts_with(char::is_alphanumeric))
                || inside_tag(before) => false,
            '~' if width == 1 && !before.is_empty() && !after.is_empty() => false,
            '*' | '~' | '_' => {
                !before.ends_with(char::is_whitespace) || !after.starts_with(char::is_whitespace)
            }
            _ => true,
        };
        if escape {
            for _ in 0..width {
                out.push('\\');
                out.push(ch);
            }
        } else {
            out.push_str(&rest[..width]);
        }
        i += width;
    }
}

fn backtick_fence(text: &str, minimum: usize) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(minimum.max(longest + 1))
}

fn push_code_span(out: &mut String, text: &str) {
    let fence = backtick_fence(text, 1);
    let pad = text.starts_with('`')
        || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' ') && !text.trim_matches(' ').is_empty());
    out.push_str(&fence);
    if pad {
        out.push(' ');
    }
    out.push_str(text);
    if pad {
        out.push(' ');
    }
    out.push_str(&fence);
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
        let line = &full_text[line_start..line_end];
        // Keep ordinary prose, paths and unmatched punctuation byte-for-byte when safe.
        if !line.contains(inline_syntax) || parse_inline_marks(line).0 == line {
            return line.to_string();
        }
        let mut out = String::with_capacity(line.len());
        push_literal(&mut out, line, false);
        return out;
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
            bold: has(Mark::Bold),
            italic: has(Mark::Italic),
            strike: has(Mark::Strike),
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
        Mark::Bold => flags.bold,
        Mark::Italic => flags.italic,
        Mark::Strike => flags.strike,
        _ => false,
    };

    for (idx, &(mut a, b, flags)) in runs.iter().enumerate() {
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
        ] {
            if want(flags, &candidate) && !open_stack.iter().any(|(m, _)| *m == candidate) {
                to_open.push((candidate.clone(), extent_of(&candidate), prio));
            }
        }
        to_open.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.2.cmp(&y.2)));

        // Crossing marks force an inner span to close and reopen. Keep intervening
        // whitespace outside the reopened span so its delimiter can actually open.
        if !to_open.is_empty() && !flags.code {
            let start = b - full_text[a..b].trim_start().len();
            out.push_str(&full_text[a..start]);
            a = start;
            if a == b {
                continue;
            }
        }

        let bold_ext = if flags.bold { Some(extent_of(&Mark::Bold)) } else { None };
        let bold_already_open = open_stack.iter().any(|(om, _)| *om == Mark::Bold);
        let prev_alnum = a > line_start
            && full_text[line_start..a]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric());

        for (m, ext, _) in to_open {
            let tag = match m {
                Mark::Bold => "**",
                Mark::Strike => "~~",
                Mark::Italic => {
                    let next_end_byte = runs[ext].1;
                    let next_alnum = next_end_byte < line_end
                        && full_text[next_end_byte..line_end]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_alphanumeric());
                    // Only disambiguate with `_` when Italic shares its opening or closing run
                    // with an asymmetric Bold span (e.g. `Bold(0..3) + Italic(0..7)` -> `_**foo** bar_`),
                    // leaving strictly nested `**bold *and italic* end**` as standard `*`.
                    let shares_start_diff_end =
                        !bold_already_open && bold_ext.is_some_and(|be| be != ext);
                    let shares_end_diff_start =
                        bold_already_open && bold_ext.is_some_and(|be| be <= ext);
                    if (shares_start_diff_end || shares_end_diff_start)
                        && !prev_alnum
                        && !next_alnum
                        && !full_text[a..next_end_byte].contains('#')
                        && !inside_tag(&full_text[line_start..a])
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
        if flags.code {
            push_code_span(&mut out, &full_text[a..b]);
        } else {
            push_literal(&mut out, &full_text[a..b], b < line_end || !open_stack.is_empty());
        }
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

    fn code_run(blocks: &[(&str, &str)]) -> Vec<BlockItem> {
        blocks
            .iter()
            .enumerate()
            .map(|(i, (lang, content))| BlockItem {
                id: format!("code-{i}"),
                note_id: "n".into(),
                position: format!("a{i}"),
                block_type: "code".into(),
                content: content.to_string(),
                checked: false,
                indent: 0,
                deleted: false,
                hlc: String::new(),
                updated_at: 0,
                props_json: format!(r#"{{"lang":"{lang}"}}"#),
            })
            .collect()
    }

    fn split(run: &[BlockItem], content: &str) -> Vec<(String, String)> {
        split_code_run(run, content)
            .into_iter()
            .map(|b| {
                let props: serde_json::Value = serde_json::from_str(&b.props_json).unwrap();
                (props["lang"].as_str().unwrap().to_owned(), b.content)
            })
            .collect()
    }

    #[test]
    fn edits_inside_adjacent_code_blocks_keep_their_boundaries_and_languages() {
        let run = code_run(&[("rust", "fn a() {}\nfn b() {}"), ("sql", "SELECT 1;"), ("sh", "ls")]);
        let pair = |lang: &str, text: &str| (lang.to_owned(), text.to_owned());
        // Untouched.
        assert_eq!(
            split(&run, "fn a() {}\nfn b() {}\nSELECT 1;\nls"),
            [pair("rust", "fn a() {}\nfn b() {}"), pair("sql", "SELECT 1;"), pair("sh", "ls")]
        );
        // One character in the first block.
        assert_eq!(
            split(&run, "fn aa() {}\nfn b() {}\nSELECT 1;\nls"),
            [pair("rust", "fn aa() {}\nfn b() {}"), pair("sql", "SELECT 1;"), pair("sh", "ls")]
        );
        // A line added to, and one removed from, the first block.
        assert_eq!(
            split(&run, "fn a() {}\nfn c() {}\nfn b() {}\nSELECT 1;\nls"),
            [pair("rust", "fn a() {}\nfn c() {}\nfn b() {}"), pair("sql", "SELECT 1;"), pair("sh", "ls")]
        );
        assert_eq!(
            split(&run, "fn b() {}\nSELECT 1;\nls"),
            [pair("rust", "fn b() {}"), pair("sql", "SELECT 1;"), pair("sh", "ls")]
        );
        // The middle block edited, then deleted outright.
        assert_eq!(
            split(&run, "fn a() {}\nfn b() {}\nSELECT 2;\nls"),
            [pair("rust", "fn a() {}\nfn b() {}"), pair("sql", "SELECT 2;"), pair("sh", "ls")]
        );
        assert_eq!(
            split(&run, "fn a() {}\nfn b() {}\nls"),
            [pair("rust", "fn a() {}\nfn b() {}"), pair("sh", "ls")]
        );
        // An edit across a boundary joins only the blocks it touched.
        assert_eq!(
            split(&run, "fn a() {}\nfn b() SELECT 1;\nls"),
            [pair("rust", "fn a() {}\nfn b() SELECT 1;"), pair("sh", "ls")]
        );
        // Everything replaced.
        assert_eq!(split(&run, "echo"), [pair("rust", "echo")]);
    }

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
    fn soft_breaks_keep_task_ownership_marks_and_following_rows() {
        let text = "[x] Plan\n[ ] café\n\nAfter\nmore\nNext";
        let second = text.find("café").unwrap();
        let edit = rich_doc_edit(
            text,
            vec![
                MarkRange::new(0..8, Mark::Bold),
                MarkRange::new(second..second + "café".len(), Mark::Italic),
            ],
            vec![
                Block::Bullet(2), Block::Bullet(2), Block::Bullet(2),
                Block::Paragraph, Block::Paragraph, Block::Heading(2),
            ],
        )
        .with_soft_breaks(vec![1, 2, 4]);
        let blocks = doc_edit_to_blocks(&edit);
        assert_eq!(blocks, [
            NewBlockInput {
                checked: true,
                indent: 2,
                ..NewBlockInput::typed("todo", "**Plan**\n[ ] *café*\n")
            },
            NewBlockInput::paragraph("After\nmore"),
            NewBlockInput::typed("h2", "Next"),
        ]);
        let reopened = pending_doc_to_edit(&doc_edit_title(&edit), &blocks);
        assert_eq!(reopened.text, text);
        assert_eq!(reopened.blocks(), edit.blocks());
        assert_eq!(reopened.soft_breaks(), edit.soft_breaks());
        assert_eq!(doc_edit_to_blocks(&reopened), blocks);
    }

    #[test]
    fn empty_first_line_of_soft_paragraph_does_not_duplicate_title() {
        let blocks = [NewBlockInput::typed("todo", "\n[ ] continued")];
        let edit = pending_doc_to_edit("[ ] continued", &blocks);
        assert_eq!(edit.text, "[ ] \n[ ] continued");
        assert_eq!(edit.soft_breaks(), &[1]);
        assert_eq!(doc_edit_title(&edit), "[ ] continued");
        assert_eq!(doc_edit_to_blocks(&edit), blocks);
    }

    #[test]
    fn crossing_emphasis_reopens_after_whitespace_in_both_directions() {
        let text = "one two three";
        for (outer, inner) in [(Mark::Bold, Mark::Italic), (Mark::Italic, Mark::Bold)] {
            let marks = [
                MarkRange::new(0..7, outer.clone()),
                MarkRange::new(4..13, inner.clone()),
            ];
            let md = serialize_inline_marks(text, 0, text.len(), &marks);
            let (plain, reloaded) = parse_inline_marks(&md);
            assert_eq!(plain, text, "{md}");
            assert!(reloaded.contains(&MarkRange::new(0..7, outer)));
            assert!(reloaded.contains(&MarkRange::new(4..7, inner.clone())));
            assert!(reloaded.contains(&MarkRange::new(8..13, inner)));
            assert_eq!(serialize_inline_marks(&plain, 0, plain.len(), &reloaded), md);
        }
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

    #[test]
    fn typed_markdown_stays_literal_in_headline_body_and_clipboard() {
        let mut edit = empty_doc_edit();
        edit.insert("2*3*4 and **raw**\n_é_ `a_b` ~~gone~~ #blood_tag_v2");
        let blocks = doc_edit_to_blocks(&edit);
        // The headline is stored as typed, equal to the title. See `note_to_doc_edit`.
        assert_eq!(blocks[0].content, "2*3*4 and **raw**");
        assert_eq!(blocks[0].content, doc_edit_title(&edit));
        assert_eq!(blocks[1].content, r"\_é\_ \`a_b\` \~\~gone\~\~ #blood_tag_v2");
        assert_eq!(
            doc_edit_to_markdown(&edit),
            format!("# {}\n{}", r"2\*3\*4 and \*\*raw\*\*", blocks[1].content)
        );
        let reopened = pending_doc_to_edit(&doc_edit_title(&edit), &blocks);
        assert_eq!(reopened.text, edit.text);
        assert!(reopened.marks().is_empty());
        assert_eq!(doc_edit_to_markdown(&reopened), doc_edit_to_markdown(&edit));
    }

    #[test]
    fn literal_escapes_do_not_consume_real_marks_or_split_tags() {
        let text = r"É **literal** \*word* #blood_tag_v2 #end_ #one-_two";
        let end = text.find(" #").unwrap();
        let marks = [MarkRange::new(0..end, Mark::Bold)];
        let md = serialize_inline_marks(text, 0, text.len(), &marks);
        let mut tags = std::collections::BTreeSet::new();
        crate::bridge::extract_tags_into(&md, &mut tags);
        assert_eq!(tags.into_iter().collect::<Vec<_>>(), ["blood_tag_v2", "end_", "one-_two"]);
        let (plain, reloaded) = parse_inline_marks(&md);
        assert_eq!(plain, text);
        assert_eq!(reloaded, marks);
        assert_eq!(serialize_inline_marks(&plain, 0, plain.len(), &reloaded), md);
    }

    #[test]
    fn cold_reload_preserves_legacy_paths_and_new_literal_markdown() {
        let core = InMemoryCore::new_empty();
        let path = r"\\server\share";
        let glob = r"\\server\share\*.txt";
        let legacy = vec![
            NewBlockInput::typed("h1", path),
            NewBlockInput::paragraph(glob),
            NewBlockInput::paragraph(r"plain \! \* \_ \~ \citation"),
            NewBlockInput::paragraph(r"**path** \\server\share"),
        ];
        let note = core.create_note(path, "note", Some(legacy.clone()), false).unwrap();
        let edit = note_to_doc_edit(&core.get_note(&note.id).unwrap());
        assert_eq!(doc_edit_title(&edit), path);
        assert_eq!(doc_edit_to_blocks(&edit), legacy);

        let typed = r"\\server\share **raw** \*escaped\* \! \\";
        let edit = rich_doc_edit(typed, vec![], vec![Block::Heading(1)]);
        let blocks = doc_edit_to_blocks(&edit);
        let note = core.create_note(typed, "note", Some(blocks), false).unwrap();
        let reopened = note_to_doc_edit(&core.get_note(&note.id).unwrap());
        assert_eq!(reopened.text, typed);
        assert!(reopened.marks().is_empty());
    }

    #[test]
    fn escapes_are_stable_around_marks_and_unambiguous_text_stays_readable() {
        for text in [r"\*foo\*", r"\\server\share", r"\_x_ and \`y\`", r"\~~hi~~", "👋 ***x***"] {
            let md = serialize_inline_marks(text, 0, text.len(), &[]);
            assert_eq!(parse_inline_marks(&md), (text.to_owned(), vec![]), "{md:?}");
        }
        for text in [r"C:\temp\notes", "2 * 3 * 4", "snake_case #blood_tag", "one ` tick"] {
            assert_eq!(serialize_inline_marks(text, 0, text.len(), &[]), text);
        }
        let text = r"\bold\";
        let marks = [MarkRange::new(1..text.len(), Mark::Bold)];
        let md = serialize_inline_marks(text, 0, text.len(), &marks);
        assert_eq!(parse_inline_marks(&md), (text.to_owned(), marks.to_vec()));
    }

    #[test]
    fn stored_marks_and_verbatim_code_round_trip_with_literal_delimiters() {
        for md in [
            r"2*3*4",
            r"**a \*\*b**",
            r"**strong `**raw**\` end**",
            "**bold***italic*",
            "*italic***bold**",
            "*a**b**c*",
        ] {
            let (plain, marks) = parse_inline_marks(md);
            assert!(!marks.is_empty());
            assert_eq!(serialize_inline_marks(&plain, 0, plain.len(), &marks), md);
        }
        for text in ["a`b", "`ticks`", "``", " padded ", " ", r"\*x\*"] {
            let marks = [MarkRange::new(0..text.len(), Mark::Code)];
            let md = serialize_inline_marks(text, 0, text.len(), &marks);
            assert_eq!(parse_inline_marks(&md), (text.to_owned(), marks.to_vec()), "{md:?}");
        }
        let edit = rich_doc_edit("```rust\nmore", vec![], vec![Block::Paragraph; 2]);
        assert_eq!(doc_edit_to_markdown(&edit), "\\`\\`\\`rust\nmore");
        let edit = rich_doc_edit("a\n```\nb", vec![], vec![Block::Code; 3]);
        assert_eq!(doc_edit_to_markdown(&edit), "````\na\n```\nb\n````");
    }

    #[test]
    fn paste_markdown_formats_blocks_inline_marks_nested_lists_and_fences() {
        let mut edit = empty_doc_edit();
        let md = concat!(
            "# Project Plan ##\n\n",
            "Ship **bold**, *italic*, ~~old~~, and `code` with #blood_tag\n\n",
            "#### Deep Heading\n\n",
            "- Parent\n",
            "    - Four-space child\n",
            "\t\t- Tab grandchild\n",
            "  - Sibling\n",
            "    continued line\n",
            "- [ ] Unchecked **task**\n",
            "- [x] Done *task*\n",
            "1. Step one\n",
            "2) Step two\n\n",
            "> Quoted **thought**\n\n",
            "---\n\n",
            "````markdown\n",
            "# Literal inside fence\n",
            "```rust\n",
            "fn main() {}\n",
            "```\n",
            "````\n",
        );
        assert!(paste_markdown(&mut edit, md));
        let lines: Vec<&str> = edit.text.split('\n').collect();
        assert_eq!(
            lines,
            [
                "Project Plan",
                "Ship bold, italic, old, and code with #blood_tag",
                "Deep Heading",
                "Parent",
                "Four-space child",
                "Tab grandchild",
                "Sibling",
                "continued line",
                "[ ] Unchecked task",
                "[x] Done task",
                "Step one",
                "Step two",
                "Quoted thought",
                "",
                "# Literal inside fence",
                "```rust",
                "fn main() {}",
                "```",
            ]
        );
        assert_eq!(
            edit.blocks(),
            [
                Block::Heading(1),
                Block::Paragraph,
                Block::Heading(3),
                Block::Bullet(0),
                Block::Bullet(1),
                Block::Bullet(2),
                Block::Bullet(1),
                Block::Bullet(1),
                Block::Bullet(0),
                Block::Bullet(0),
                Block::Numbered(0),
                Block::Numbered(0),
                Block::Quote,
                Block::Rule,
                Block::Code,
                Block::Code,
                Block::Code,
                Block::Code,
            ]
        );
        assert_eq!(edit.soft_breaks(), &[7]);

        // Verify inline marks landed on the exact bytes and fenced code has no marks.
        let mark_texts: Vec<(&str, &Mark)> = edit
            .marks()
            .iter()
            .map(|m| (&edit.text[m.start..m.end], &m.mark))
            .collect();
        assert_eq!(
            mark_texts,
            [
                ("bold", &Mark::Bold),
                ("italic", &Mark::Italic),
                ("old", &Mark::Strike),
                ("code", &Mark::Code),
                ("task", &Mark::Bold),
                ("task", &Mark::Italic),
                ("thought", &Mark::Bold),
            ]
        );

        // Single undo reverts the entire paste.
        edit.undo();
        assert_eq!(edit.text, "");
        assert_eq!(edit.blocks(), [Block::Heading(1)]);
        assert!(edit.marks().is_empty());
    }

    #[test]
    fn paste_markdown_protects_urls_plain_text_and_midline_prefixes() {
        let mut edit = rich_doc_edit("Hello world", vec![], vec![Block::Paragraph]);
        edit.set_caret(6);
        assert!(!paste_markdown(&mut edit, "- flag"));
        assert!(!paste_markdown(&mut edit, "# ff0000"));
        assert!(!paste_markdown(&mut edit, "---"));
        assert!(!paste_markdown(&mut edit, "1. 5"));
        assert!(!paste_markdown(&mut edit, "https://example.com/_api_v2_"));
        assert!(!paste_markdown(&mut edit, "foo_bar_baz #my_tag"));
        assert_eq!(edit.text, "Hello world");

        // Inline markdown mid-line preserves spaces and does not bleed outer marks.
        assert!(paste_markdown(&mut edit, "**brave** "));
        assert_eq!(edit.text, "Hello brave world");
        assert_eq!(edit.marks(), &[MarkRange::new(6..11, Mark::Bold)]);

        // URL with underscores inside a Markdown sentence stays intact while bold formats.
        let mut url_edit = rich_doc_edit("", vec![], vec![Block::Paragraph]);
        assert!(paste_markdown(
            &mut url_edit,
            "See **docs** at https://example.com/_foo_ and _https://a.test_"
        ));
        assert_eq!(
            url_edit.text,
            "See docs at https://example.com/_foo_ and https://a.test"
        );
        let mark_texts: Vec<(&str, &Mark)> = url_edit
            .marks()
            .iter()
            .map(|m| (&url_edit.text[m.start..m.end], &m.mark))
            .collect();
        assert_eq!(
            mark_texts,
            [("docs", &Mark::Bold), ("https://a.test", &Mark::Italic)]
        );
    }

    #[test]
    fn paste_markdown_rule_and_code_keep_caret_and_neighbors_clean() {
        // Standalone divider at end of an empty note appends an editable paragraph below.
        let mut edit = empty_doc_edit();
        assert!(paste_markdown(&mut edit, "---"));
        assert_eq!(edit.blocks(), [Block::Rule, Block::Paragraph]);
        assert_eq!(edit.focus, 1);

        // Pasting a fenced code block before existing text keeps existing text outside code.
        let mut edit = rich_doc_edit("After", vec![], vec![Block::Paragraph]);
        edit.set_caret(0);
        assert!(paste_markdown(&mut edit, "```rs\nlet x = 1;\n```"));
        assert_eq!(edit.text, "let x = 1;\nAfter");
        assert_eq!(edit.blocks(), [Block::Code, Block::Paragraph]);

        // Pasting inside a code block declines so Rune pastes verbatim.
        let mut code = rich_doc_edit("fn main() {}", vec![], vec![Block::Code]);
        code.set_caret(code.text.len());
        assert!(!paste_markdown(&mut code, "\n# heading\n**bold**"));
    }

    #[test]
    fn html_has_kept_formatting_distinguishes_rich_html_from_vscode_color_spans() {
        assert!(html_has_kept_formatting("<p><b>Bold</b></p>"));
        assert!(html_has_kept_formatting("<h2>Heading</h2>"));
        assert!(html_has_kept_formatting("<ul><li>Item</li></ul>"));
        assert!(html_has_kept_formatting("<pre>code</pre>"));
        assert!(!html_has_kept_formatting(""));
        assert!(!html_has_kept_formatting("<p>Plain text</p>"));
        assert!(!html_has_kept_formatting(
            r#"<meta charset='utf-8'><div style="color:#d4d4d4"><span style="color:#569cd6"># Title</span></div>"#
        ));
        // Underline is disallowed by Blood Notes' rich_doc_edit.
        assert!(!html_has_kept_formatting("<u>underlined</u>"));
    }
}
