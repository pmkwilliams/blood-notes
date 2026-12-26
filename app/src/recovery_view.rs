//! Review local-only drafts, or resolve a failed save before leaving.
use crate::state::AppState;
use crate::theme::{Palette, radius, ty};
use crate::ui::{danger_button, elevate_modal, ghost_button, ink_button};
use rune::{El, ScrollSpec, Tx, col, row, text};

pub fn bar(s: &AppState, t: Palette, mobile: bool) -> El {
    let count = s.recovery.drafts.len();
    let message = if s.recovery.unreadable && count == 0 {
        "Couldn’t read local drafts"
    } else if s.recovery.write_failed && count == 0 {
        "Couldn’t save local drafts"
    } else if !s.recovery.backed_up() {
        "Unsaved draft in memory"
    } else if count > 1 {
        "Local drafts available"
    } else {
        "Local draft available"
    };
    let bar = crate::status_bar("local-draft-bar", message, t.accent_warm_ink, t);
    if count == 0 {
        return bar.child(ghost_button(
            "btn-retry-drafts",
            "Retry",
            false,
            t,
            mobile,
            |s: &mut AppState| {
                s.retry_draft_file();
            },
        ));
    }
    bar.child(ink_button(
        "btn-review-draft",
        "Review",
        t,
        mobile,
        |s: &mut AppState, tx: &mut Tx| {
            s.review_draft(0, tx);
        },
    ))
}

pub fn dialog(s: &AppState, t: Palette, mobile: bool, height: f32, insets: (f32, f32)) -> El {
    let margin = if mobile { 12.0 } else { 24.0 };
    let (top, bottom) = (insets.0 + margin, insets.1 + margin);
    let r = &s.recovery;
    let mut body = col().w_full().gap(10.0).px(16.0).py(16.0);
    let heading = |label: &str| {
        text(label.to_owned())
            .font(ty::h3(mobile))
            .color(t.ink)
            .wrap()
    };
    let detail = |message: &str| {
        text(message.to_owned())
            .font(ty::SMALL)
            .color(t.ink_muted)
            .wrap()
    };
    let actions = || row().w_full().justify_between().center_y().shrink_by(0.0);
    let close = |label| {
        ghost_button(
            "btn-draft-close",
            label,
            false,
            t,
            mobile,
            |s: &mut AppState| s.recovery.close(),
        )
    };
    let mut footer = col()
        .w_full()
        .px(8.0)
        .py(6.0)
        .shrink_by(0.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border);
    if let Some(exit) = r.pending_exit {
        let (key, back_label) = if s.is_temporary_session {
            body = body.child(heading("Discard temporary notes?"))
                .child(detail("Closing Blood Notes will erase this session. Copy all includes notes, lists, unfinished items and Trash. Paste the Markdown somewhere safe before closing."))
                .child(ghost_button("btn-copy-session", "Copy all", false, t, mobile,
                    |s: &mut AppState, tx: &mut Tx| s.copy_temporary_session(tx)));
            ("btn-keep-session", "Keep editing")
        } else {
            body = body.child(heading("Discard unsaved sync settings?"))
                .child(detail("Your saved settings will stay in place. The changes you entered are only in memory."));
            ("btn-return-to-sync", "Review settings")
        };
        let label = match exit {
            crate::state::ExitAction::Restart => "Discard and restart",
            crate::state::ExitAction::Quit => "Discard and quit",
        };
        let back = ink_button(
            key,
            back_label,
            t,
            mobile,
            |s: &mut AppState, tx: &mut Tx| s.resolve_exit(false, tx),
        );
        let discard = danger_button(
            "btn-discard-setup",
            label,
            t,
            mobile,
            |s: &mut AppState, tx: &mut Tx| s.resolve_exit(true, tx),
        );
        footer = footer.child(if mobile {
            col().w_full().child(back).child(discard)
        } else {
            actions().child(back).child(discard)
        });
    } else if r.quit_prompt {
        let saved = r.backed_up();
        body = body.child(heading("Changes couldn’t be saved")).child(detail(if saved {
            "A local draft is ready to review next time you open Blood Notes. You can also keep editing and retry the save."
        } else {
            "Your changes are still in memory. Keep editing to copy them or retry saving. Quitting may lose these edits."
        }));
        let label = if saved {
            "Quit with draft"
        } else if r.confirm_quit {
            "Discard and quit"
        } else {
            "Quit anyway"
        };
        footer = footer.child(actions().child(close("Keep editing")).child(danger_button(
            "btn-draft-quit",
            label,
            t,
            mobile,
            |s: &mut AppState, tx: &mut Tx| {
                if s.recovery.backed_up() || s.recovery.confirm_quit {
                    tx.quit();
                } else {
                    s.recovery.confirm_quit = true;
                    tx.focus("btn-draft-close", true);
                }
            },
        )));
    } else if let Some(index) = r.review {
        let draft = &r.drafts[index];
        let count = r.drafts.len();
        let mut header = actions().child(heading("Your local draft"));
        if count > 1 {
            header = header.child(
                ghost_button(
                    "btn-draft-next",
                    format!("{} of {count}  →", index + 1),
                    false,
                    t,
                    mobile,
                    move |s: &mut AppState, tx: &mut Tx| s.review_draft((index + 1) % count, tx),
                )
                .label("Next draft"),
            );
        }
        let explanation = if !r.backed_up() {
            "This draft is only in memory. Copy it or restore it as a new note before you quit."
        } else {
            "These edits were saved on this device only. Restoring creates a separate copy that can sync."
        };
        body = body.child(header).child(detail(explanation)).child(
            text(draft.markdown())
                .key("draft-preview")
                .font(ty::body(mobile))
                .color(t.ink)
                .wrap_anywhere()
                .w_full()
                .min_w(0.0)
                .shrink_by(0.0),
        );
        if r.confirm_discard {
            footer = footer.child(
                actions()
                    .child(ghost_button(
                        "btn-draft-cancel",
                        "Cancel",
                        false,
                        t,
                        mobile,
                        |s: &mut AppState| s.recovery.confirm_discard = false,
                    ))
                    .child(danger_button(
                        "btn-draft-discard-confirm",
                        "Discard this draft",
                        t,
                        mobile,
                        |s: &mut AppState| s.remove_reviewed_draft(),
                    )),
            );
        } else {
            let discard = ghost_button(
                "btn-draft-discard",
                "Discard…",
                true,
                t,
                mobile,
                |s: &mut AppState, tx: &mut Tx| {
                    s.recovery.confirm_discard = true;
                    tx.focus_when_shown("btn-draft-cancel", true);
                },
            );
            let copy = ghost_button(
                "btn-draft-copy",
                "Copy Markdown",
                false,
                t,
                mobile,
                |s: &mut AppState, tx: &mut Tx| {
                    if let Some(index) = s.recovery.review {
                        tx.copy(s.recovery.drafts[index].markdown());
                        s.show_toast("Draft copied to clipboard");
                    }
                },
            );
            let restore = ink_button(
                "btn-draft-restore",
                "Restore copy",
                t,
                mobile,
                |s: &mut AppState| s.restore_reviewed_draft(),
            );
            footer = if mobile {
                footer
                    .child(actions().child(discard).child(copy))
                    .child(actions().child(close("Later")).child(restore))
            } else {
                footer.child(
                    actions()
                        .child(close("Later"))
                        .child(discard)
                        .child(copy)
                        .child(restore),
                )
            };
        }
    }

    let available = (height - top - bottom).max(0.0);
    let dialog = elevate_modal(
        col()
            .key("draft-dialog")
            .w(500.0)
            .max_w_full()
            .max_h(available)
            .radius(radius::XL)
            .fill(t.modal_bg)
            .border(1.0, t.border_strong),
        t,
    )
    .modal(true, |s: &mut AppState| s.recovery.close());
    let scroll = |content: El| {
        content
            .key(format!("draft-scroll-{}", r.review.unwrap_or_default()))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .shrink()
            .min_h(0.0)
    };
    let dialog = if available < 250.0 {
        dialog.child(scroll(
            col().w_full().child(body.shrink_by(0.0)).child(footer),
        ))
    } else {
        dialog.child(scroll(body)).child(footer)
    };

    col()
        .key("draft-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(top)
        .pb(bottom)
        .px(12.0)
        .center()
        .fill(t.scrim)
        .child(dialog)
}
