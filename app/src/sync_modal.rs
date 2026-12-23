//! Sync pairing modal: live status, pairing URI, server URL and bearer token.

use crate::bridge::format_relative_time;
use crate::state::AppState;
use crate::sync_worker::SyncStatus;
use crate::theme::{Palette, TOUCH_TARGET, radius, space, ty};
use crate::ui::{dialog_rule, elevate_modal, ghost_button, press_down, press_up, sync_dot};
use rune::{
    Cursor, El, IntoPressHandler, Key, KeyEvent, ScrollSpec, TextEdit, col, el, row, text, text_input,
};

/// `insets` is the top safe area and the bottom safe area or keyboard overlap. The body
/// scrolls inside whatever height is left, so the header and footer always stay reachable.
pub fn sync_modal_view(
    s: &AppState,
    t: Palette,
    mobile: bool,
    window_h: f32,
    insets: (f32, f32),
) -> El {
    let field_h = if mobile { 48.0 } else { 38.0 };
    let gutter = if mobile { 18.0 } else { 20.0 };

    let header = row()
        .w_full()
        .pl(gutter)
        .pr(if mobile { space::S1 } else { 10.0 })
        .py(if mobile { space::S2 } else { 14.0 })
        .gap(space::S2)
        .justify_between()
        .center_y()
        .shrink_by(0.0)
        .child(
            text("Sync & Device Pairing")
                .font(ty::h3(mobile))
                .color(t.ink)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            el().key("sync-modal-close")
                .label("Close")
                .size(
                    if mobile { TOUCH_TARGET } else { 28.0 },
                    if mobile { TOUCH_TARGET } else { 28.0 },
                )
                .center()
                .radius(radius::MD)
                .continuous_corners()
                .hover_group()
                .hover_fill(t.surface_hover)
                .press_scale(0.96)
                .press_motion(press_down(), press_up())
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppState| s.close_sync_modal())
                .child(
                    rune::icon(&crate::icons::CLOSE, if mobile { 18.0 } else { 16.0 })
                        .color(t.ink_muted)
                        .group_color(t.ink),
                ),
        )
        .child(dialog_rule(false, t));

    let pair_field = labeled(
        "Paste pairing URI",
        t,
        mobile,
        row()
            .w_full()
            .gap(space::S2)
            .center_y()
            .child(
                field(
                    &s.sync_pair_edit,
                    "sync-pair-input",
                    "Paste pairing URI",
                    "bloodnotes://pair?url=...",
                    field_h,
                    mobile,
                    t,
                )
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut AppState| &mut s.sync_pair_edit)
                .on_submit(|s: &mut AppState, _| s.apply_pasted_pairing_uri()),
            )
            .child(solid_button(
                "btn-apply-pairing-uri",
                "Pair",
                field_h,
                false,
                t,
                |s: &mut AppState| s.apply_pasted_pairing_uri(),
            )),
    );

    let url_field = labeled(
        "Server URL",
        t,
        mobile,
        field(
            &s.sync_url_edit,
            "sync-url-input",
            "Sync server URL",
            "https://sync.example.com",
            field_h,
            mobile,
            t,
        )
        .w_full()
        .on_edit(|s: &mut AppState| &mut s.sync_url_edit)
        .on_submit(|s: &mut AppState, _| s.save_sync_config()),
    );

    let token_field = labeled(
        "Bearer token",
        t,
        mobile,
        row()
            .w_full()
            .h(field_h)
            .pr(if mobile { 0.0 } else { 5.0 })
            .center_y()
            .radius(radius::MD)
            .continuous_corners()
            .fill(t.surface)
            .border(1.0, t.border)
            .focus_within_ring(1.0, -1.0, t.ink_subtle)
            .child(
                bare_field(
                    &s.sync_token_edit,
                    "sync-token-input",
                    "Sync bearer token",
                    "bn_live_...",
                    field_h,
                    mobile,
                    t,
                )
                .grow(1.0)
                .min_w(0.0)
                .secure()
                .revealed(s.sync_token_revealed)
                .on_edit(|s: &mut AppState| &mut s.sync_token_edit)
                // A secure field takes Return as a line break, so it never submits by itself.
                .on_input_key(|s: &mut AppState, ev: &KeyEvent, _| {
                    let save = ev.key == Key::Enter;
                    if save {
                        s.save_sync_config();
                    }
                    save
                }),
            )
            .child(
                ghost_button(
                    "btn-reveal-token",
                    if s.sync_token_revealed { "Hide" } else { "Show" },
                    false,
                    t,
                    mobile,
                    |s: &mut AppState| s.sync_token_revealed = !s.sync_token_revealed,
                )
                .preserve_focus_on_press(true),
            ),
    );

    let shareable = s.pairing_uri_display();
    let copy = if shareable.is_some() {
        ghost_button(
            "btn-copy-pairing-uri",
            "Copy URI",
            false,
            t,
            mobile,
            |s: &mut AppState, tx: &mut rune::Tx| s.copy_pairing_uri(tx),
        )
    } else {
        el().key("btn-copy-pairing-uri")
            .h(if mobile { TOUCH_TARGET } else { 28.0 })
            .min_w(if mobile { TOUCH_TARGET } else { 0.0 })
            .px(if mobile { space::S2 } else { 9.0 })
            .center()
            .shrink_by(0.0)
            .radius(radius::MD)
            .role("button")
            .disabled(true)
            .child(text("Copy URI").font(ty::SMALL_MEDIUM).color(t.ink_subtle))
            .opacity(0.6)
    };
    let share_field = labeled(
        "Share pairing URI",
        t,
        mobile,
        row()
            .w_full()
            .h(field_h)
            .pl(space::S3)
            .pr(if mobile { 0.0 } else { 5.0 })
            .gap(space::S2)
            .center_y()
            .radius(radius::MD)
            .continuous_corners()
            .border(1.0, t.border)
            .child(match shareable {
                Some(uri) => text(uri)
                    .font(ty::mono_field(mobile))
                    .color(t.ink_muted)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
                None => text("Needs a server URL and token")
                    .font(ty::SMALL)
                    .color(t.ink_subtle)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            })
            .child(copy),
    );

    let confirmation = s.pending_pair_prompt();
    let mut body = col()
        .w_full()
        .px(gutter)
        .py(if mobile { 16.0 } else { 20.0 })
        .gap(16.0);
    body = match (&confirmation, &s.pending_pair) {
        (Some((prompt, _)), Some(pair)) => body.child(pair_confirmation(
            prompt,
            &pair.server_url,
            t,
            mobile,
        )),
        _ => body
            .child(status_line(s, t))
            .child(pair_field)
            .child(url_field)
            .child(token_field)
            .child(share_field),
    };

    let button_h = if mobile { TOUCH_TARGET } else { 34.0 };
    let footer = row()
        .w_full()
        .px(gutter)
        .py(if mobile { 8.0 } else { 14.0 })
        .gap(8.0)
        .justify_end()
        .center_y()
        .shrink_by(0.0)
        .child(dialog_rule(true, t))
        // Beside the buttons, in room the footer already has, so showing it moves nothing.
        .child(match &s.sync_form_error {
            Some(error) => text(error.clone())
                .key("sync-form-error")
                .font(ty::SMALL)
                .color(t.error_text)
                .live_region(rune::LiveRegion::Polite)
                .max_lines(2)
                .grow(1.0)
                .min_w(0.0),
            None => el().grow(1.0),
        });
    let footer = match confirmation {
        Some((_, confirm)) => footer
            .child(solid_button(
                "btn-pair-cancel",
                "Cancel",
                button_h,
                false,
                t,
                |s: &mut AppState| s.cancel_pending_pair(),
            ))
            .child(solid_button(
                "btn-pair-confirm",
                confirm,
                button_h,
                true,
                t,
                |s: &mut AppState| s.confirm_pending_pair(),
            )),
        None => footer
            .child(solid_button(
                "btn-sync-save",
                "Save",
                button_h,
                false,
                t,
                |s: &mut AppState| s.save_sync_config(),
            ))
            .child(solid_button(
                "btn-sync-now",
                "Sync now",
                button_h,
                true,
                t,
                |s: &mut AppState| s.trigger_sync_now(),
            )),
    };

    let margin = if mobile { 12.0 } else { 24.0 };
    let (top, bottom) = (insets.0 + margin, insets.1 + margin);
    let dialog = elevate_modal(
        col()
            .key("sync-modal-dialog")
            .w(480.0)
            .max_w_full()
            .max_h((window_h - top - bottom).max(160.0))
            .radius(radius::XL)
            .fill(t.modal_bg)
            .border(1.0, t.border_strong),
        t,
    )
    .modal(true, |s: &mut AppState| s.close_sync_modal())
        .child(header)
        .child(
            body.scroll(ScrollSpec {
                stick_bottom: false,
            })
            .key("sync-modal-scroll")
            .scroll_margin(16.0)
            .shrink()
            .min_h(0.0),
        )
        .child(footer);

    col()
        .key("sync-modal-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(top)
        .pb(bottom)
        .px(16.0)
        .center()
        .fill(t.scrim)
        .child(dialog)
}

/// What a pairing link asks for, in place of the form until it is answered.
fn pair_confirmation(prompt: &str, server_url: &str, t: Palette, mobile: bool) -> El {
    col()
        .key("pair-confirmation")
        .w_full()
        .gap(8.0)
        .live_region(rune::LiveRegion::Polite)
        .child(
            text(prompt.to_string())
                .key("pair-confirm-prompt")
                .font(ty::UI_MEDIUM)
                .color(t.ink)
                .wrap()
                .w_full(),
        )
        .child(
            text(server_url.to_string())
                .font(ty::mono_field(mobile))
                .color(t.ink_muted)
                .wrap()
                .w_full(),
        )
        .child(
            text("A link asked to sync your notes with this server. Continue only if you trust it.")
                .font(ty::SMALL)
                .color(t.ink_muted)
                .wrap()
                .w_full(),
        )
}

fn status_line(s: &AppState, t: Palette) -> El {
    let label = match &s.sync_status {
        _ if s.is_temporary_session => "Temporary session. Sync is off".to_string(),
        SyncStatus::Unconfigured => "Not set up. Notes stay on this device".to_string(),
        SyncStatus::Syncing => "Syncing...".to_string(),
        SyncStatus::Synced { last_sync_ms, .. } if *last_sync_ms > 0 => {
            let now = s.clock_ms().max(*last_sync_ms);
            match format_relative_time(*last_sync_ms, now).as_str() {
                "now" => "Synced just now".to_string(),
                "Yesterday" => "Synced yesterday".to_string(),
                elapsed => format!("Synced {elapsed} ago"),
            }
        }
        SyncStatus::Synced { .. } => "Synced".to_string(),
        SyncStatus::Offline { reason } => format!("Offline: {reason}"),
        SyncStatus::AuthError => "Sync error: the server rejected this token".to_string(),
    };
    row()
        .key("sync-status")
        .w_full()
        .gap(9.0)
        .items_start()
        .child(sync_dot(s, t).mt(5.5))
        .child(
            text(label)
                .font(ty::SMALL_MEDIUM)
                .color(t.ink)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn labeled(label: &'static str, t: Palette, mobile: bool, control: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(text(label).font(ty::group(mobile)).color(t.ink_muted))
        .child(control)
}

fn bare_field(
    edit: &TextEdit,
    key: &'static str,
    label: &'static str,
    placeholder: &'static str,
    h: f32,
    mobile: bool,
    t: Palette,
) -> El {
    text_input(edit, ty::mono_field(mobile))
        .key(key)
        .label(label)
        .single_line()
        .clip_rounded(radius::MD)
        .align_y(rune::Align::Center)
        .placeholder(placeholder, t.ink_subtle)
        .color(t.ink)
        .caret(t.accent_red, t.selection_bg)
        .h(h)
        .px(12.0)
        .on_input_change(|s: &mut AppState, _| s.sync_form_error = None)
}

fn field(
    edit: &TextEdit,
    key: &'static str,
    label: &'static str,
    placeholder: &'static str,
    h: f32,
    mobile: bool,
    t: Palette,
) -> El {
    bare_field(edit, key, label, placeholder, h, mobile, t)
        .radius(radius::MD)
        .continuous_corners()
        .fill(t.surface)
        .border(1.0, t.border)
        .focus_within_ring(1.0, -1.0, t.ink_subtle)
}

fn solid_button<M>(
    key: &'static str,
    label: &'static str,
    h: f32,
    primary: bool,
    t: Palette,
    on_press: impl IntoPressHandler<M>,
) -> El {
    let button = el()
        .key(key)
        .h(h)
        .px(14.0)
        .center()
        .shrink_by(0.0)
        .radius(radius::MD)
        .continuous_corners()
        .press_scale(0.97)
        .press_motion(press_down(), press_up())
        .cursor(Cursor::Pointer)
        .on_press(on_press);
    let label = text(label).font(ty::SMALL_MEDIUM);
    if primary {
        button
            .fill(t.primary_bg)
            .hover_brightness(if t.dark { 0.90 } else { 1.15 })
            .child(label.color(t.primary_fg))
    } else {
        button
            .fill(t.surface)
            .border(1.0, t.border)
            .hover_fill(t.surface_hover)
            .child(label.color(t.ink))
    }
}
