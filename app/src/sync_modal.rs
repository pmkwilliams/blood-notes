//! Sync pairing modal: live status, pairing URI, server URL and bearer token.

use crate::bridge::format_relative_time;
use crate::state::AppState;
use crate::sync_worker::SyncStatus;
use crate::theme::{Palette, TOUCH_TARGET, radius, space, ty};
use crate::ui::{dialog_rule, elevate_modal, ghost_button, press_down, press_up, sync_dot};
use rune::{
    Cursor, El, IntoPressHandler, Key, KeyEvent, ScrollSpec, TextEdit, col, el, row, text, text_input,
};

/// `insets` is the top safe area and the bottom safe area or keyboard overlap.
pub fn sync_modal_view(
    s: &AppState,
    t: Palette,
    mobile: bool,
    window_h: f32,
    insets: (f32, f32),
) -> El {
    let field_h = if mobile { 48.0 } else { 38.0 };
    let gutter = if mobile { 18.0 } else { 20.0 };
    let compact = !mobile && window_h - insets.0 - insets.1 <= 600.0;

    let header = row()
        .w_full()
        .pl(gutter)
        .pr(if mobile { space::S1 } else { 10.0 })
        .py(if mobile || compact { space::S2 } else { 14.0 })
        .gap(space::S2)
        .justify_between()
        .center_y()
        .shrink_by(0.0)
        .child(
            text(if mobile { "Sync & pairing" } else { "Sync & Device Pairing" })
                .font(ty::h3(mobile))
                .color(t.ink)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            el().key("sync-modal-close")
                .label(if s.pending_pair.is_some() { "Cancel" } else { "Close" })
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
                .on_press(|s: &mut AppState| s.cancel_pending_pair())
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
                    "bloodnotes://pair…",
                    field_h,
                    mobile,
                    t,
                )
                .grow(1.0)
                .min_w(0.0)
                .secure()
                .on_edit(|s: &mut AppState| &mut s.sync_pair_edit)
                .on_submit(|s: &mut AppState, _| s.apply_pasted_pairing_uri())
                .on_input_key(|s: &mut AppState, ev: &KeyEvent, _| {
                    if ev.key != Key::Enter {
                        return false;
                    }
                    s.apply_pasted_pairing_uri();
                    true
                }),
            )
            .children((!s.sync_pair_edit.text.is_empty()).then(|| {
                ghost_button("btn-clear-pairing-uri", "Clear", false, t, mobile, |s: &mut AppState| {
                    s.sync_pair_edit = TextEdit::new("").secure();
                    s.sync_form_error = None;
                })
                .focusable(true)
                .press_on_return()
            }))
            .child(solid_button(
                "btn-apply-pairing-uri",
                "Pair",
                field_h,
                false,
                t,
                |s: &mut AppState| s.apply_pasted_pairing_uri(),
            )),
    );

    let url_input = field(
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
    .on_submit(|s: &mut AppState, _| s.save_sync_config());
    let url_field = labeled(
        "Server URL",
        t,
        mobile,
        if sensitive_url(&s.sync_url_edit.text) {
            url_input.secure().on_input_key(save_on_enter)
        } else {
            url_input
        },
    );

    let token_field = labeled(
        "Bearer token",
        t,
        mobile,
        field(
            &s.sync_token_edit,
            "sync-token-input",
            "Sync bearer token",
            "bn_live_...",
            field_h,
            mobile,
            t,
        )
        .w_full()
        .secure()
        .on_edit(|s: &mut AppState| &mut s.sync_token_edit)
        .on_submit(|s: &mut AppState, _| s.save_sync_config())
        .on_input_key(save_on_enter),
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
        .focusable(true)
        .press_on_return()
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
                None => text("Save settings to share")
                    .font(ty::SMALL)
                    .color(t.ink_subtle)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            })
            .child(copy),
    );

    let confirmation = s.pending_pair_prompt().filter(|_| !s.is_temporary_session);
    let mut body = col()
        .w_full()
        .px(gutter)
        .py(if compact { 12.0 } else if mobile { 16.0 } else { 20.0 })
        .gap(if compact { 10.0 } else { 16.0 });
    body = match (&confirmation, &s.pending_pair) {
        _ if s.is_temporary_session => body.child(status_line(s, t)),
        (Some((prompt, _)), Some(pair)) => body.child(pair_confirmation(
            prompt,
            &pair.server_url,
            s.reviewing_disconnect(),
            t,
            mobile,
        )),
        _ => body
            .child(status_line(s, t))
            .child(pair_field)
            .child(url_field)
            .child(token_field)
            .child(share_field)
            .children(sync_draft_actions(s, t, mobile)),
    };

    let button_h = if mobile { TOUCH_TARGET } else { 34.0 };
    let mut error = s.sync_form_error.as_ref().filter(|_| !s.is_temporary_session).map(|message| {
        text(message.clone())
            .key("sync-form-error")
            .font(ty::SMALL)
            .color(t.error_text)
            .live_region(rune::LiveRegion::Polite)
            .wrap_anywhere()
            .min_w(0.0)
    });
    let mut footer = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .center_y()
        .shrink_by(0.0);
    if !mobile && let Some(message) = error.take() {
        footer = footer.child(message.grow(1.0));
    }
    let footer = match confirmation {
        _ if s.is_temporary_session => footer.child(solid_button(
            "btn-sync-close", "Close", button_h, false, t,
            |s: &mut AppState| s.close_sync_modal(),
        )),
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

    let mut footer_area = col()
        .frame_motion(rune::Anim::INSTANT)
        .w_full()
        .px(gutter)
        .py(if mobile || compact { 8.0 } else { 14.0 })
        .gap(6.0)
        .shrink_by(0.0)
        .child(dialog_rule(true, t));
    if let Some(message) = error {
        footer_area = footer_area.child(message.w_full());
    }
    let footer = footer_area.child(footer);

    let margin = if mobile { 12.0 } else { 24.0 };
    let (top, bottom) = (insets.0 + margin, insets.1 + margin);
    let available = (window_h - top - bottom).max(0.0);
    let dialog = elevate_modal(
        col()
            .key("sync-modal-dialog")
            .w(480.0)
            .max_w_full()
            .max_h(available)
            .radius(radius::XL)
            .fill(t.modal_bg)
            .border(1.0, t.border_strong),
        t,
    )
    .modal(true, |s: &mut AppState| s.cancel_pending_pair());
    let scroll = |content: El| {
        content.scroll(ScrollSpec { stick_bottom: false })
            .key(if s.pending_pair.is_some() { "pair-review-scroll" } else { "sync-modal-scroll" })
            .scroll_margin(16.0)
            .shrink()
            .min_h(0.0)
    };
    // On a short landscape viewport the fixed header and footer alone can use
    // all available height. Put them in the same scroll region as the form.
    let dialog = if available < 250.0 {
        dialog.child(scroll(col().w_full().child(header).child(body.shrink_by(0.0)).child(footer)))
    } else {
        dialog.child(header).child(scroll(body)).child(footer)
    };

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

fn sync_draft_actions(s: &AppState, t: Palette, mobile: bool) -> Option<El> {
    let configured = !s.sync_config.server_url.is_empty() || !s.sync_config.auth_token.is_empty();
    let dirty = s.sync_draft_dirty();
    (configured || dirty).then(|| {
        row().w_full().justify_between()
            .children(configured.then(|| {
                ghost_button("btn-sync-disconnect", "Disconnect", true, t, mobile,
                    |s: &mut AppState| s.request_disconnect())
                    .focusable(true)
                    .press_on_return()
            }))
            .children(dirty.then(|| {
                ghost_button("btn-sync-discard", "Discard draft", false, t, mobile,
                    |s: &mut AppState| s.discard_sync_draft())
                    .focusable(true)
                    .press_on_return()
            }))
    })
}

// Older saved settings and partially typed URLs may predate validation.
fn sensitive_url(url: &str) -> bool {
    url.contains(['?', '@']) || url.to_ascii_lowercase().contains("bloodnotes:")
}

fn pair_confirmation(prompt: &str, server_url: &str, disconnect: bool, t: Palette, mobile: bool) -> El {
    let warning = if disconnect {
        "This removes the saved URL, token and setup draft from this device. Local notes and notes already on the server stay intact."
    } else {
        "Sync will send your token and upload your entire library, including Trash and previously synced notes. This server can also change notes on this device. Continue only if you trust it."
    };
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
                .wrap_anywhere()
                .w_full(),
        )
        .child(
            text(if disconnect && sensitive_url(server_url) {
                "Saved server".to_string()
            } else {
                server_url.to_string()
            })
                .key("pair-confirm-server")
                .font(ty::mono_field(mobile))
                .color(t.ink_muted)
                .wrap_anywhere()
                .w_full(),
        )
        .child(
            text(warning)
                .key("pair-confirm-warning")
                .font(ty::SMALL)
                .color(t.ink_muted)
                .wrap_anywhere()
                .w_full(),
        )
}

fn status_line(s: &AppState, t: Palette) -> El {
    let label = match &s.sync_status {
        _ if s.is_temporary_session => {
            "Temporary session. Sync is off. Copy your work before restarting Blood Notes.".to_string()
        }
        _ if s.save_error.is_some() => "Unsaved note changes. Retry saving before sync.".to_string(),
        SyncStatus::Unconfigured
            if !s.sync_config.server_url.is_empty() && !s.sync_config.auth_token.is_empty() => {
            "Sync settings saved".to_string()
        }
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
        SyncStatus::Synced { .. } => "Sync configured".to_string(),
        // Transport errors can contain the request URL or a server response.
        SyncStatus::Offline { .. } => "Offline. Check your connection and server URL.".to_string(),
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
                .wrap_anywhere()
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

// Secure fields otherwise treat Return as a line break.
fn save_on_enter(s: &mut AppState, ev: &KeyEvent, _: &mut rune::Tx) -> bool {
    if ev.key != Key::Enter {
        return false;
    }
    s.save_sync_config();
    true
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
        // Keep links out of the visible URL and the share preview, including when
        // the URL or token field already holds a value.
        .on_input_paste(|s: &mut AppState, content, tx| {
            let uri = content.text().trim();
            if !uri.split_once(':').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("bloodnotes")) {
                return false;
            }
            s.sync_pair_edit = TextEdit::new(uri).secure();
            s.sync_form_error = None;
            tx.focus("sync-pair-input", false);
            true
        })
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
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, 1.5, t.accent_warm_ink)
        .role("button")
        .label(label)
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

#[cfg(test)]
#[path = "sync_modal_tests.rs"]
mod tests;
