use crate::bridge::{CoreClient, InMemoryCore};
use crate::state::AppState;
use crate::sync_worker::{SyncStatus, format_pairing_uri};
use rune::TextEdit;
use std::sync::Arc;

#[test]
fn manual_destination_changes_need_review_even_on_the_same_host() {
    let mut s = AppState::new_empty_for_test();
    s.open_sync_modal();
    s.sync_url_edit = TextEdit::new("http://[::1]:8080/old");
    s.sync_token_edit = TextEdit::new("old-token");
    s.save_sync_config();
    assert_eq!(
        s.pending_pair.as_ref().unwrap().server_url,
        "http://[::1]:8080/old"
    );
    assert!(s.core.sync_get_config().unwrap().server_url.is_empty());
    s.confirm_pending_pair();
    let saved = s.core.sync_get_config().unwrap();
    assert_eq!(saved.server_url, "http://[::1]:8080/old");

    for url in [
        "https://new.example",
        "http://[::1]:8080/new",
        "https://[::1]:8080/old",
    ] {
        s.sync_url_edit = TextEdit::new(url);
        s.sync_token_edit = TextEdit::new("edited-token");
        s.trigger_sync_now();
        assert_eq!(s.pending_pair.as_ref().unwrap().server_url, url);
        assert_eq!(s.core.sync_get_config().unwrap(), saved);
        assert_eq!(s.sync_status, SyncStatus::Unconfigured);
        s.cancel_pending_pair();
        assert!(s.sync_modal_open && s.pending_pair.is_none());
        assert_eq!(s.sync_url_edit.text, url);
        assert_eq!(s.sync_token_edit.text, "edited-token");
    }
    s.save_sync_config();
    s.confirm_pending_pair();
    assert_eq!(
        s.core.sync_get_config().unwrap().server_url,
        "https://[::1]:8080/old"
    );
    assert_eq!(s.sync_config.auth_token, "edited-token");
}

#[test]
fn token_changes_require_review_but_unchanged_settings_can_sync_directly() {
    let mut s = AppState::new_demo();
    s.open_sync_modal();
    let saved = s.sync_config.clone();
    s.sync_token_edit = TextEdit::new("replacement");
    for submit in [
        AppState::save_sync_config,
        AppState::trigger_sync_now,
        AppState::apply_pasted_pairing_uri,
    ] {
        submit(&mut s);
        assert_eq!(s.core.sync_get_config().unwrap(), saved);
        assert_eq!(
            s.pending_pair.as_ref().unwrap().server_url,
            saved.server_url
        );
        assert!(s.pending_pair_prompt().unwrap().0.contains("saved token"));
        s.cancel_pending_pair();
        assert_eq!(s.sync_token_edit.text, "replacement");
    }
    s.save_sync_config();
    s.confirm_pending_pair();
    assert_eq!(s.core.sync_get_config().unwrap().auth_token, "replacement");
    assert!(!s.sync_draft_dirty());
    s.trigger_sync_now();
    assert!(s.pending_pair.is_none());
    assert!(matches!(s.sync_status, SyncStatus::Synced { last_sync_ms, .. } if last_sync_ms > 0));
}

#[test]
fn pairing_share_requires_reviewed_settings_and_no_outstanding_paste() {
    let mut s = AppState::new_demo();
    s.open_sync_modal();
    let saved = s.pairing_uri().expect("saved settings are shareable");
    s.sync_url_edit = TextEdit::new("https://different.example");
    assert!(s.pairing_uri().is_none());
    s.discard_sync_draft();
    s.sync_pair_edit = TextEdit::new(format_pairing_uri("https://different.example", "other"));
    assert!(s.pairing_uri().is_none());
    s.discard_sync_draft();
    assert_eq!(s.pairing_uri(), Some(saved));
}

#[test]
fn external_pairing_keeps_the_form_draft_until_discarded() {
    let mut s = AppState::new_demo();
    let incoming = format_pairing_uri("https://incoming.example", "incoming");
    let pasted = format_pairing_uri("https://draft.example", "pasted");
    s.open_sync_modal();
    s.sync_url_edit = TextEdit::new("https://typed.example");
    s.sync_token_edit = TextEdit::new("typed");
    s.sync_pair_edit = TextEdit::new(&pasted);
    for confirm in [false, true] {
        s.handle_open_url(&incoming);
        if confirm {
            s.confirm_pending_pair();
        } else {
            s.cancel_pending_pair();
        }
        s.open_sync_modal();
        assert_eq!(s.sync_url_edit.text, "https://typed.example");
        assert_eq!(s.sync_token_edit.text, "typed");
        assert_eq!(s.sync_pair_edit.text, pasted);
    }
    s.discard_sync_draft();
    assert_eq!(s.sync_url_edit.text, "https://incoming.example");
    assert_eq!(s.sync_token_edit.text, "incoming");
    assert!(s.sync_pair_edit.text.is_empty());
    assert!(!s.sync_draft_dirty());
}

#[test]
fn disconnect_only_clears_credentials_on_success_and_keeps_notes() {
    let mut s = AppState::new_demo();
    s.open_sync_modal();
    let saved = s.sync_config.clone();
    let notes = s.core.list_notes(&Default::default()).unwrap();
    assert!(!notes.is_empty());
    s.sync_url_edit = TextEdit::new("https://unsaved.example");
    s.request_disconnect();
    assert!(s.reviewing_disconnect());
    assert_eq!(
        s.pending_pair.as_ref().unwrap().server_url,
        saved.server_url
    );
    s.cancel_pending_pair();
    assert_eq!(s.core.sync_get_config().unwrap(), saved);
    assert_eq!(s.sync_url_edit.text, "https://unsaved.example");
    s.request_disconnect();
    s.confirm_pending_pair();
    let disconnected = s.core.sync_get_config().unwrap();
    assert!(disconnected.server_url.is_empty() && disconnected.auth_token.is_empty());
    assert_eq!(disconnected.device_id, saved.device_id);
    assert_eq!(disconnected.last_server_seq, 0);
    assert_eq!(s.sync_status, SyncStatus::Unconfigured);
    assert!(!s.sync_draft_dirty());
    assert_eq!(s.core.list_notes(&Default::default()).unwrap(), notes);

    let mut s = AppState::with_core(
        Arc::new(WriteFailure {
            inner: InMemoryCore::new_demo(),
            fail: "sync_set_config",
        }),
        true,
    );
    s.open_sync_modal();
    let saved = s.sync_config.clone();
    s.request_disconnect();
    s.confirm_pending_pair();
    assert!(s.reviewing_disconnect() && s.sync_form_error.is_some());
    assert_eq!(s.core.sync_get_config().unwrap(), saved);
}

#[test]
fn invalid_settings_never_save_share_or_sync() {
    let mut s = AppState::new_demo();
    s.open_sync_modal();
    let saved = s.sync_config.clone();
    for (url, token) in [
        ("", ""),
        ("", "t"),
        ("https://example.com", " "),
        ("https://example.com", "a\nb"),
        ("ftp://invalid", "t"),
        ("https://", "t"),
        ("https://bad host", "t"),
        ("https://good.com@bad.example", "t"),
        ("https://bad.example:99999", "t"),
        ("http://example?token=secret", "t"),
    ] {
        s.sync_url_edit = TextEdit::new(url);
        s.sync_token_edit = TextEdit::new(token);
        assert!(s.pairing_uri().is_none());
        for submit in [AppState::save_sync_config, AppState::trigger_sync_now] {
            submit(&mut s);
            assert!(s.sync_form_error.is_some(), "{url}");
            assert!(s.pending_pair.is_none());
            assert_eq!(s.core.sync_get_config().unwrap(), saved);
        }
    }
}

struct WriteFailure {
    inner: InMemoryCore,
    fail: &'static str,
}

impl CoreClient for WriteFailure {
    fn backend_name(&self) -> &'static str {
        "write failure"
    }

    fn call_raw(&self, req: &str) -> Result<String, String> {
        let request: serde_json::Value = serde_json::from_str(req).unwrap();
        if request["op"] == self.fail {
            return Err("disk full".into());
        }
        self.inner.call_raw(req)
    }
}

#[test]
fn sync_now_waits_for_local_writes_and_checks_the_pull_result() {
    for fail in ["upsert_block", "sync_set_config", "sync_apply_pull"] {
        let core = Arc::new(WriteFailure {
            inner: InMemoryCore::new_empty(),
            fail,
        });
        let mut s = AppState::with_core(core, true);
        s.create_new_note("note", None);
        s.doc_edit.insert("pending");
        s.open_sync_modal();
        s.sync_pair_edit = TextEdit::new(format_pairing_uri("https://sync.example", "t"));
        s.trigger_sync_now();
        assert!(s.pending_pair.is_some());
        s.confirm_pending_pair();
        if fail == "sync_apply_pull" {
            assert!(matches!(s.sync_status, SyncStatus::Offline { .. }));
        } else {
            assert_eq!(s.sync_status, SyncStatus::Unconfigured);
            assert!(s.sync_form_error.is_some(), "{fail}");
            assert_eq!(s.core.sync_get_config().unwrap().server_url, "");
            assert!(s.pending_pair.is_some());
            s.cancel_pending_pair();
            assert!(!s.sync_pair_edit.text.is_empty());
        }
    }
}
