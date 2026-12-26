//! Small shared pieces: brand mark, list progress, sculpted keycaps, ghost buttons,
//! machined popover/modal elevation, and the toast.

use crate::icons;
use crate::state::{AppState, EmptySearchAction, Toast};
use crate::sync_worker::SyncStatus;
use crate::theme::{Palette, TOUCH_TARGET, radius, ty};
use rune::{
    Beat, Color, Curve, Cursor, Easing, El, IntoPressHandler, Sequence, Shadow, Spring, Transition,
    col, el, icon, row, text,
};

/// `shadcn-geist` `geist-sidebar-close-hint` (1050ms) sampled natively on Rune's display-rate
/// GPU render clock — zero timer polling, zero layout rebuilds, zero sub-pixel clip flicker.
const SIDEBAR_CLOSE_HINT: &[Beat] = &[
    Beat::new(0.0).translate(0.0, 0.0).opacity(1.0),
    Beat::new(0.294)
        .translate(-2.2, 0.0)
        .opacity(0.0)
        .easing(Easing::cubic(0.32, 0.0, 0.67, 0.0)),
    Beat::new(0.305)
        .translate(0.0, 0.0)
        .opacity(0.0)
        .easing(Easing::LINEAR),
    Beat::new(0.546)
        .translate(0.0, 0.0)
        .opacity(0.0)
        .easing(Easing::LINEAR),
    Beat::new(1.05)
        .translate(0.0, 0.0)
        .opacity(1.0)
        .easing(Easing::cubic(0.4, 0.0, 0.2, 1.0)),
];

/// `shadcn-geist` `geist-sidebar-open-hint` (680ms) sampled natively on Rune's display-rate
/// GPU render clock.
const SIDEBAR_OPEN_HINT: &[Beat] = &[
    Beat::new(0.0).translate(0.0, 0.0).opacity(1.0),
    Beat::new(0.122)
        .translate(0.0, 0.0)
        .opacity(0.0)
        .easing(Easing::EASE_OUT),
    Beat::new(0.136)
        .translate(-2.2, 0.0)
        .opacity(0.0)
        .easing(Easing::LINEAR),
    Beat::new(0.231)
        .translate(-2.2, 0.0)
        .opacity(0.0)
        .easing(Easing::LINEAR),
    Beat::new(0.367)
        .translate(-0.7, 0.0)
        .opacity(1.0)
        .easing(Easing::cubic(0.22, 1.0, 0.36, 1.0)),
    Beat::new(0.68)
        .translate(0.0, 0.0)
        .opacity(1.0)
        .easing(Easing::cubic(0.22, 1.0, 0.36, 1.0)),
];

/// Custom `shadcn-geist` `SidebarIcon` inside a 28×28 ghost toggle button (`SIDEBAR_TOGGLE_BUTTON_CLASS`).
/// On pointer entry, plays the 680ms open or 1050ms close inner-line hint animation natively on
/// Rune's GPU render clock while the outer frame stays stationary.
pub fn sidebar_toggle_button(s: &AppState, t: Palette) -> El {
    let open = s.sidebar_open();
    let label = if open { "Hide sidebar" } else { "Show sidebar" };

    let mut line = icon(&icons::SIDEBAR_LINE, 17.0)
        .color(t.ink_muted)
        .group_color(t.ink)
        .absolute(0.0, 0.0);
    if let Some(hint) = s.sidebar_icon_hint {
        let beats = if hint.is_close {
            SIDEBAR_CLOSE_HINT
        } else {
            SIDEBAR_OPEN_HINT
        };
        line = line
            .key(format!("sidebar-icon-line-{}", hint.seq))
            .sequence(Sequence::new(beats).release());
    }

    let glyph = el()
        .size(17.0, 17.0)
        .shrink_by(0.0)
        .child(
            icon(&icons::SIDEBAR_FRAME, 17.0)
                .color(t.ink_muted)
                .group_color(t.ink),
        )
        .child(line);

    let mut btn = el()
        .key("sidebar-toggle")
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .label(label)
        .help(label)
        .expanded(open)
        .size(28.0, 28.0)
        .shrink_by(0.0)
        .center()
        .radius(radius::MD)
        .continuous_corners()
        .hover_group()
        .hover_fill(t.ghost_hover_bg())
        .press_fill(t.ghost_press_bg())
        .press_scale(0.98)
        .press_motion(
            Curve::tween(0.10, Easing::EASE_OUT),
            Curve::tween(0.15, Easing::EASE_OUT),
        )
        .cursor(Cursor::Pointer)
        .on_hover_change(|s: &mut AppState, inside, _| {
            if inside {
                s.trigger_sidebar_icon_hint();
            }
        })
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            tx.motion_curve(sidebar_motion());
            s.toggle_sidebar();
        })
        .child(glyph);
    // In Focus Mode the toggle floats over scrollable document prose, so give it a matching
    // translucent document fill + subtle backdrop blur.
    if !open {
        btn = btn.fill(t.floating_control_bg()).backdrop_blur(8.0);
    }
    btn
}

/// Shared zero-bounce ease-out curve for sidebar open/close transitions (`160ms`, no spring overshoot).
pub fn sidebar_motion() -> Curve {
    Curve::tween(0.16, Easing::cubic(0.16, 1.0, 0.3, 1.0))
}

/// Standard mechanical press curve: 70ms ease-out down, 130ms ease-out up.
pub fn press_down() -> Curve {
    Curve::tween(0.07, Easing::EASE_OUT)
}

pub fn press_up() -> Curve {
    Curve::tween(0.13, Easing::EASE_OUT)
}

/// Signature crimson ink-drop brand mark.
pub fn brand_mark(size: f32, t: Palette) -> El {
    icon(&icons::INK_DROP, size)
        .color(t.accent_red)
        .shrink_by(0.0)
}

/// Miniature 36 × 2pt monochrome progress bar for lists, turning into a crisp 12pt check when
/// every item is done.
pub fn list_progress(done: i64, total: i64, t: Palette) -> El {
    if total <= 0 {
        return el();
    }
    if done >= total {
        return icon(&icons::CHECK, 12.0)
            .color(t.accent_warm_ink)
            .shrink_by(0.0);
    }
    let ratio = (done.max(0) as f32 / total as f32).clamp(0.0, 1.0);
    let fill_w = (ratio * 36.0 * 2.0).round() / 2.0;
    let mut track = el()
        .w(36.0)
        .h(2.0)
        .shrink_by(0.0)
        .radius(radius::PILL)
        .fill(t.border_strong);
    if fill_w > 0.0 {
        track = track.child(
            el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(fill_w)
                .radius(radius::PILL)
                .fill(t.accent_warm_ink),
        );
    }
    track
}

/// Warm parchment-gold 2pt rounded vertical selection edge pinned inside an active menu or palette
/// row, gliding smoothly via `matched_in_place`.
pub fn selection_tick(matched_key: &'static str, height: f32, t: Palette) -> El {
    el().key(matched_key)
        .matched(matched_key)
        .matched_in_place()
        .matched_motion(Spring::new(0.20, 0.06))
        .pin(Some(1.0), None, None, None)
        .w(2.0)
        .h(height)
        .radius(radius::PILL)
        .fill(t.accent_warm)
}

/// Applies continuous corners, two-layer optical shadow, dark top specular rim, and fast
/// entrance/exit fade to floating dialogs (Command Palette & Sync Modal).
pub fn elevate_modal(dialog: El, t: Palette) -> El {
    let mut d = dialog
        .continuous_corners()
        .box_shadow(t.modal_contact_shadow())
        .box_shadow(t.modal_shadow())
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.12, Easing::EASE_OUT),
            Curve::tween(0.09, Easing::EASE_IN),
        );
    if let Some(rim) = t.top_specular() {
        d = d.box_shadow(rim);
    }
    d
}

/// A keyboard shortcut in one sculpted keycap, with its glyphs spaced so `⌘` never overlaps its letter.
pub fn keycap(shortcut: &str, fill: Color, t: Palette) -> El {
    keycap_sized(shortcut, fill, t, false)
}

/// [`keycap`], scaled up on mobile so no label falls below 12pt.
pub fn keycap_sized(shortcut: &str, fill: Color, t: Palette, mobile: bool) -> El {
    let mut glyphs = row().gap(2.5).center_y();
    for ch in shortcut.chars() {
        glyphs = glyphs.child(
            text(ch.to_string())
                .font(ty::meta(mobile))
                .color(t.ink_muted),
        );
    }
    let mut cap = el()
        .h(if mobile { 22.0 } else { 20.0 })
        .px(6.0)
        .center()
        .shrink_by(0.0)
        .radius(radius::SM)
        .continuous_corners()
        .fill(fill)
        .border(1.0, t.border)
        .box_shadow(t.keycap_bevel())
        .child(glyphs);
    if let Some(rim) = t.card_specular() {
        cap = cap.box_shadow(rim);
    }
    cap
}

/// Compact 18pt sculpted keycap for quiet desktop shortcut hints (e.g. palette footer).
pub fn mini_keycap(glyph: &str, t: Palette) -> El {
    let mut cap = el()
        .h(18.0)
        .min_w(18.0)
        .px(4.5)
        .center()
        .shrink_by(0.0)
        .radius(radius::SM)
        .continuous_corners()
        .fill(t.surface)
        .border(1.0, t.border)
        .box_shadow(t.keycap_bevel())
        .child(text(glyph).font(ty::MONO_XS).color(t.ink_muted));
    if let Some(rim) = t.card_specular() {
        cap = cap.box_shadow(rim);
    }
    cap
}

/// A borderless text button: muted at rest, full ink on hover (crimson when `destructive`).
/// On mobile it is a 44pt touch target with no hover chrome.
pub fn ghost_button<M>(
    key: &str,
    label: impl Into<String>,
    destructive: bool,
    t: Palette,
    mobile: bool,
    on_press: impl IntoPressHandler<M>,
) -> El {
    text_button(key, label.into(), destructive, t.ink_muted, t, mobile, on_press)
}

/// An explicit action below an empty result, outside the list Enter opens.
pub(crate) fn empty_search_button(s: &AppState, t: Palette, mobile: bool) -> Option<El> {
    let (key, label) = match s.empty_search_action()? {
        EmptySearchAction::SearchAll => ("search-all", "Search all notes".to_string()),
        EmptySearchAction::Create(q) => ("search-create", format!("Create note “{q}”")),
    };
    Some(
        row()
            .key(key)
            .label(label.clone())
            .w_full()
            .h(TOUCH_TARGET)
            .px(10.0)
            .gap(6.0)
            .center()
            .radius(radius::MD)
            .fill(t.surface)
            .hover_fill(t.surface_hover)
            .cursor(Cursor::Pointer)
            // The search field keeps focus, where ⌘↵ does the same.
            .press_motion(press_down(), press_up())
            .press_scale(0.98)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| s.act_on_empty_search(tx))
            .child(
                text(label)
                    .font(ty::SMALL_MEDIUM)
                    .color(t.ink)
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
            )
            .children((!mobile && s.palette_open).then(|| mini_keycap("⌘↵", t))),
    )
}

/// A borderless text button that starts at full `t.ink` weight (e.g. primary inline actions
/// like `Restore` in the Trash banner).
pub fn ink_button<M>(
    key: &str,
    label: impl Into<String>,
    t: Palette,
    mobile: bool,
    on_press: impl IntoPressHandler<M>,
) -> El {
    text_button(key, label.into(), false, t.ink, t, mobile, on_press)
}

/// A destructive [`ghost_button`] that is crimson at rest: for the press that can't be taken
/// back, and on touch, where there is no hover to warn.
pub fn danger_button<M>(
    key: &str,
    label: impl Into<String>,
    t: Palette,
    mobile: bool,
    on_press: impl IntoPressHandler<M>,
) -> El {
    text_button(key, label.into(), true, t.error_text, t, mobile, on_press)
}

fn text_button<M>(
    key: &str,
    label: String,
    destructive: bool,
    rest: Color,
    t: Palette,
    mobile: bool,
    on_press: impl IntoPressHandler<M>,
) -> El {
    let hot = if destructive {
        t.destructive_hover_text
    } else {
        t.ink
    };
    let button = el()
        .key(key.to_string())
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .h(if mobile { TOUCH_TARGET } else { 28.0 })
        .px(if mobile { 8.0 } else { 9.0 })
        .center()
        .shrink_by(0.0)
        .radius(radius::MD)
        .continuous_corners()
        .hover_group()
        .press_color(hot)
        .press_scale(0.97)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label)
                .font(if mobile {
                    ty::filter(true)
                } else {
                    ty::SMALL_MEDIUM
                })
                .color(rest)
                .group_color(hot),
        );
    if mobile {
        button.min_w(TOUCH_TARGET)
    } else {
        button.hover_fill(if destructive {
            t.accent_red_soft
        } else {
            t.surface_hover
        })
    }
}

/// Lets a text field grow with its text, however long, from one line up. The page scrolls,
/// never the field.
pub fn unbounded(field: El, style: rune::TextStyle) -> El {
    field.min_h(style.line_px())
}

/// A vector-icon button with a spoken name.
pub fn icon_button<M>(
    key: String,
    glyph: &'static rune::Icon,
    label: &'static str,
    size: f32,
    destructive: bool,
    t: Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    let hot = if destructive { t.accent_red } else { t.ink };
    let icon_size = if size >= TOUCH_TARGET { 19.0 } else { 13.0 };
    el().key(key)
        .label(label)
        .size(size, size)
        .center()
        .shrink_by(0.0)
        .radius(radius::SM)
        .continuous_corners()
        .hover_group()
        .hover_fill(if destructive {
            t.accent_red_soft
        } else {
            t.surface_hover
        })
        .press_color(hot)
        .press_scale(0.96)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        // Keep the row's text field focused, so its controls stay up through the press.
        .preserve_focus_on_press(true)
        .on_press(on_press)
        .child(
            icon(glyph, icon_size)
                .color(t.ink_muted)
                .group_color(hot),
        )
}

/// A borderless icon button for window chrome: muted at rest, ink on hover, 28pt on desktop and
/// a 44pt target with a larger glyph on mobile. `label` is its spoken name and its tooltip.
pub fn chrome_button<M>(
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &'static str,
    mobile: bool,
    t: Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    let size = if mobile { TOUCH_TARGET } else { 30.0 };
    let button = el()
        .key(key)
        .label(label)
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, t.accent_warm_ink)
        .size(size, size)
        .center()
        .shrink_by(0.0)
        .radius(radius::MD)
        .continuous_corners()
        .hover_group()
        .press_color(t.ink)
        .press_scale(0.96)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            icon(glyph, if mobile { 21.0 } else { 17.0 })
                .color(t.ink_muted)
                .group_color(t.ink),
        );
    if mobile {
        button
    } else {
        button.hover_fill(t.surface_hover).help(label)
    }
}

/// Status dot shared by the sidebar footer and the sync modal so every state looks identical:
/// hollow ring when offline/unconfigured, crimson with soft 2pt halo when syncing, solid neutral
/// when synced, error crimson on auth failure.
pub fn sync_dot(s: &AppState, t: Palette) -> El {
    let dot = el().size(6.0, 6.0).shrink_by(0.0).radius(radius::PILL);
    match &s.sync_status {
        _ if s.save_error.is_some() => dot.fill(t.error_text),
        _ if s.is_temporary_session => dot.border(1.25, t.ink_subtle),
        SyncStatus::Unconfigured => dot.border(1.25, t.ink_subtle),
        SyncStatus::Syncing => dot.fill(t.accent_red).box_shadow(Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 2.0,
            color: t.accent_red_soft,
            inset: false,
        }),
        SyncStatus::Synced { last_sync_ms: 0, .. } => dot.border(1.25, t.ink_subtle),
        SyncStatus::Synced { .. } => dot.fill(t.accent_warm),
        SyncStatus::Offline { .. } => dot.border(1.25, t.ink_subtle),
        SyncStatus::AuthError => dot.fill(t.error_text),
    }
}

/// The hairline under a dialog's header, or over its footer. It stops short of the dialog's own
/// border, which would otherwise show a notch where the two cross.
pub fn dialog_rule(over: bool, t: Palette) -> El {
    let (top, bottom) = if over { (Some(0.0), None) } else { (None, Some(0.0)) };
    el().pin(Some(1.0), top, Some(1.0), bottom)
        .h(1.0)
        .fill(t.border)
}

/// The surface shared by the slash, tag and overflow menus.
pub fn popover_surface(t: Palette) -> El {
    let mut s = col()
        .padding(4.0)
        .radius(radius::LG)
        .continuous_corners()
        .fill(t.modal_bg)
        .border(1.0, t.border_strong)
        .box_shadow(t.popover_contact_shadow())
        .box_shadow(t.popover_shadow())
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.12, Easing::EASE_OUT),
            Curve::tween(0.09, Easing::EASE_IN),
        );
    if let Some(rim) = t.top_specular() {
        s = s.box_shadow(rim);
    }
    s
}

/// Floating bottom-center feedback, `bottom` points above the window's edge.
pub fn toast_view(toast: &Toast, bottom: f32, t: Palette, mobile: bool) -> El {
    let is_confirmation = toast.undo.is_none()
        && (toast.message.contains("copied")
            || toast.message.contains("Copied")
            || toast.message.contains("Restored")
            || toast.message.contains("Synced")
            || toast.message.contains("Paired"));
    let mut pill = row()
        .key("toast")
        .h(if mobile { TOUCH_TARGET } else { 36.0 })
        .px(14.0)
        .gap(8.0)
        .center_y()
        .radius(radius::LG)
        .continuous_corners()
        .fill(t.modal_bg)
        .border(1.0, t.border_strong)
        .box_shadow(t.popover_contact_shadow())
        .box_shadow(t.popover_shadow())
        .transition(Transition::offset(0.0, 4.0).combined(Transition::opacity()))
        .transition_motion(
            Curve::tween(0.14, Easing::EASE_OUT),
            Curve::tween(0.10, Easing::EASE_IN),
        )
        .live_region(rune::LiveRegion::Polite);
    if let Some(rim) = t.top_specular() {
        pill = pill.box_shadow(rim);
    }
    if toast.undo.is_some() {
        pill = pill.child(
            el().size(5.0, 5.0)
                .shrink_by(0.0)
                .radius(radius::PILL)
                .fill(t.accent_red),
        );
    } else if is_confirmation {
        pill = pill.child(icon(&icons::CHECK, 12.0).color(t.ink_muted).shrink_by(0.0));
    }
    pill = pill.child(text(toast.message.clone()).font(ty::SMALL_MEDIUM).color(t.ink));
    if toast.undo.is_some() {
        pill = pill.pr(4.0).child(
            el().key("btn-toast-undo")
                .h(if mobile { TOUCH_TARGET } else { 28.0 })
                .min_w(TOUCH_TARGET)
                .px(10.0)
                .center()
                .radius(radius::MD)
                .continuous_corners()
                .hover_fill(t.surface_hover)
                .press_scale(0.97)
                .press_motion(press_down(), press_up())
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppState| s.undo_toast())
                .child(
                    text("Undo")
                        .font(ty::SMALL_MEDIUM)
                        .color(t.ink),
                ),
        );
    }
    row()
        .key("toast-layer")
        .pin(Some(0.0), None, Some(0.0), Some(bottom))
        .justify_center()
        .child(pill)
}
