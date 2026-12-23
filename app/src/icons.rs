//! Vector icons on a 16 point grid, so no control depends on a symbol font being installed.

use rune::Icon;

pub static CHECK: Icon = Icon {
    name: "bn-check",
    view: 16.0,
    body: r#"<path d="M3.25 8.5L6.5 11.75L12.75 4.75" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHEVRON_DOWN: Icon = Icon {
    name: "bn-chevron-down",
    view: 16.0,
    body: r#"<path d="M3.5 6L8 10.5L12.5 6" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHEVRON_RIGHT: Icon = Icon {
    name: "bn-chevron-right",
    view: 16.0,
    body: r#"<path d="M6 3.5L10.5 8L6 12.5" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHEVRON_LEFT: Icon = Icon {
    name: "bn-chevron-left",
    view: 16.0,
    body: r#"<path d="M10 3.5L5.5 8L10 12.5" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CLOSE: Icon = Icon {
    name: "bn-close",
    view: 16.0,
    body: r#"<path d="M4.25 4.25L11.75 11.75M11.75 4.25L4.25 11.75" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};

pub static ARROW_UP: Icon = Icon {
    name: "bn-arrow-up",
    view: 16.0,
    body: r#"<path d="M8 12.75V3.5M4.25 7L8 3.25L11.75 7" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ARROW_DOWN: Icon = Icon {
    name: "bn-arrow-down",
    view: 16.0,
    body: r#"<path d="M8 3.25V12.5M4.25 9L8 12.75L11.75 9" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SUN: Icon = Icon {
    name: "bn-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.75" stroke="currentColor" stroke-width="1"/><path d="M8 1.25V2.75M8 13.25V14.75M1.25 8H2.75M13.25 8H14.75M3.23 3.23L4.29 4.29M11.71 11.71L12.77 12.77M3.23 12.77L4.29 11.71M11.71 4.29L12.77 3.23" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};

pub static MOON: Icon = Icon {
    name: "bn-moon",
    view: 16.0,
    body: r#"<path d="M13.75 9.6A6 6 0 1 1 6.4 2.25A4.75 4.75 0 0 0 13.75 9.6Z" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/>"#,
};

pub static SEARCH: Icon = Icon {
    name: "bn-search",
    view: 16.0,
    body: r#"<path d="M11.5 7A4.5 4.5 0 1 1 2.5 7A4.5 4.5 0 0 1 11.5 7ZM10.25 10.25L13.5 13.5" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Clean plus symbol for New Note.
pub static PLUS: Icon = Icon {
    name: "bn-plus",
    view: 16.0,
    body: r#"<path d="M8 3.25V12.75M3.25 8H12.75" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};

/// A sheet with an open, crisp pen across its upper-right corner.
pub static NOTE_PLUS: Icon = Icon {
    name: "bn-note-plus",
    view: 16.0,
    body: r#"<path d="M7.5 2.75H4.25A1.75 1.75 0 0 0 2.5 4.5V11.75A1.75 1.75 0 0 0 4.25 13.5H11.5A1.75 1.75 0 0 0 13.25 11.75V8.5M6.5 9.5L7.25 6.75L11.75 2.25A1.25 1.25 0 0 1 13.5 4L9 8.5L6.5 9.5Z" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Two ticked lines.
pub static LIST_PLUS: Icon = Icon {
    name: "bn-list-plus",
    view: 16.0,
    body: r#"<path d="M2 4.5L3.25 5.75L5.75 3M2 11.25L3.25 12.5L5.75 9.75M8.75 4.5H14M8.75 11.25H14" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static HASH: Icon = Icon {
    name: "bn-hash",
    view: 16.0,
    body: r#"<path d="M6.5 2.75L5 13.25M11 2.75L9.5 13.25M3 5.75H13.25M2.75 10.25H13" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Stationary outer frame of `shadcn-geist`'s custom `SidebarIcon` normalized onto our 16×16
/// icon grid with matching `stroke-width="1"`.
pub static SIDEBAR_FRAME: Icon = Icon {
    name: "bn-sidebar-frame",
    view: 16.0,
    body: r#"<rect width="12" height="12" x="2" y="2" rx="1.5" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Animated inner padding line of `shadcn-geist`'s custom `SidebarIcon` (`x=4.67, y=5.33..10.67`).
pub static SIDEBAR_LINE: Icon = Icon {
    name: "bn-sidebar-line",
    view: 16.0,
    body: r#"<line x1="4.75" y1="5.25" x2="4.75" y2="10.75" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Horizontal three-dot overflow trigger.
pub static MORE_HORIZONTAL: Icon = Icon {
    name: "bn-more-horizontal",
    view: 16.0,
    body: r#"<circle cx="3.25" cy="8" r="0.65" stroke="currentColor" stroke-width="1"/><circle cx="8" cy="8" r="0.65" stroke="currentColor" stroke-width="1"/><circle cx="12.75" cy="8" r="0.65" stroke="currentColor" stroke-width="1"/>"#,
};

/// 45° push-pin outline for unpinned notes.
pub static PIN: Icon = Icon {
    name: "bn-pin",
    view: 16.0,
    body: r#"<path d="M9.75 2.5L13.5 6.25M10.25 3L7.5 6.25L5.25 6.75L9.25 10.75L9.75 8.5L13 5.75M7.25 8.75L3 13" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// 45° filled push-pin for pinned notes (tinted Blood red).
pub static PIN_FILLED: Icon = Icon {
    name: "bn-pin-filled",
    view: 16.0,
    body: r#"<path d="M10.25 3L7.5 6.25L5.25 6.75L9.25 10.75L9.75 8.5L13 5.75Z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round"/><path d="M9.75 2.5L13.5 6.25M7.25 8.75L3 13" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};

/// Signature solid crimson ink drop: rounded bulb with a crisp nib leaning subtly upper-right.
pub static INK_DROP: Icon = Icon {
    name: "bn-ink-drop",
    view: 16.0,
    body: r#"<path d="M12.35 2.15C9.45 3.15 4.4 6.2 4.1 9.6C3.88 12.1 5.95 14 8.45 13.78C11.35 13.52 13.25 10.65 13.15 7.45C13.08 5.2 12.75 3.45 12.35 2.15Z" fill="currentColor"/>"#,
};

/// Small unchecked box for slash menu to-do badge.
pub static TODO_BOX: Icon = Icon {
    name: "bn-todo-box",
    view: 16.0,
    body: r#"<rect x="2.75" y="2.75" width="10.5" height="10.5" rx="2.5" stroke="currentColor" stroke-width="1"/><path d="M5.5 8.25L7.25 10L10.75 6.25" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Minimal code brackets for slash menu code badge.
pub static CODE_BRACKETS: Icon = Icon {
    name: "bn-code-brackets",
    view: 16.0,
    body: r#"<path d="M5.75 4.5L2.25 8L5.75 11.5M10.25 4.5L13.75 8L10.25 11.5" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Optically centered double-quote glyph for slash menu quote badge.
pub static QUOTE_MARK: Icon = Icon {
    name: "bn-quote-mark",
    view: 16.0,
    body: r#"<path d="M6.75 5.25C5 5.6 3.75 6.85 3.75 8.5V10.75H6.5V8.25H5.15C5.25 7.2 5.9 6.55 6.75 6.25V5.25ZM12.25 5.25C10.5 5.6 9.25 6.85 9.25 8.5V10.75H12V8.25H10.65C10.75 7.2 11.4 6.55 12.25 6.25V5.25Z" fill="currentColor"/>"#,
};

/// Rounded box with a diagonal slash for opening the `/` block menu on mobile.
pub static SLASH_BOX: Icon = Icon {
    name: "bn-slash-box",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.5" stroke="currentColor" stroke-width="1"/><path d="M9.5 5L6.5 11" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};

/// Curved counter-clockwise undo arrow for mobile formatting bar.
pub static UNDO: Icon = Icon {
    name: "bn-undo",
    view: 16.0,
    body: r#"<path d="M5.75 3.75L2.75 6.75L5.75 9.75M3 6.75H9.25A3.5 3.5 0 0 1 9.25 13.75H7.25" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Curved clockwise redo arrow for mobile formatting bar.
pub static REDO: Icon = Icon {
    name: "bn-redo",
    view: 16.0,
    body: r#"<path d="M10.25 3.75L13.25 6.75L10.25 9.75M13 6.75H6.75A3.5 3.5 0 0 0 6.75 13.75H8.75" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Minimal bullet list icon for the mobile formatting bar.
pub static BULLET_LIST: Icon = Icon {
    name: "bn-bullet-list",
    view: 16.0,
    body: r#"<circle cx="3.25" cy="4.5" r="0.85" fill="currentColor"/><circle cx="3.25" cy="8" r="0.85" fill="currentColor"/><circle cx="3.25" cy="11.5" r="0.85" fill="currentColor"/><path d="M6.25 4.5H13.5M6.25 8H13.5M6.25 11.5H13.5" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};
