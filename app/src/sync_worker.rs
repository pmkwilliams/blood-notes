//! Background HTTP + WebSocket live sync worker & `bloodnotes://pair` URI helpers.
//!
//! Shares an `Arc<dyn CoreClient>` handle safely with the UI thread:
//! 1. Runs `sync_prepare_push` -> `POST <server_url>/api/sync` -> `sync_apply_pull`.
//! 2. Maintains a WebSocket connection to `<ws_url>/ws?token=<token>`, listening for
//!    `{"type": "sync_available", ...}` wakeups to trigger immediate pulls.
//! 3. Uses capped exponential backoff (1s -> 2s -> 4s -> ... -> 30s) when offline,
//!    waking immediately on `notify_local_change()`, `trigger_sync_now()`, or config updates.

use crate::bridge::{CoreClient, PullPayload, SyncConfig, SyncRequest, now_ms};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Live synchronization status displayed in the sidebar footer and Sync Modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    Unconfigured,
    Syncing,
    Synced { last_sync_ms: i64, server_seq: i64 },
    Offline { reason: String },
    /// The server answered, and refused the token. Waiting won't fix it; new settings will.
    AuthError,
}

/// Parsed fields from a `bloodnotes://pair?url=<encoded>&token=<encoded>` URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingConfig {
    pub server_url: String,
    pub auth_token: String,
}

/// Formats a `bloodnotes://pair?url=<encoded>&token=<encoded>` deep link.
pub fn format_pairing_uri(server_url: &str, auth_token: &str) -> String {
    let url = encode_uri_component(server_url.trim());
    let tok = encode_uri_component(auth_token.trim());
    format!("bloodnotes://pair?url={url}&token={tok}")
}

/// Parses a `bloodnotes://pair?url=<encoded>&token=<encoded>` deep link.
pub fn parse_pairing_uri(uri: &str) -> Result<PairingConfig, String> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("bloodnotes://pair")
        .ok_or_else(|| "pairing URI must start with bloodnotes://pair".to_string())?;
    let query = rest
        .strip_prefix('?')
        .or_else(|| rest.strip_prefix("/?"))
        .ok_or_else(|| "pairing URI is missing query parameters (?url=...&token=...)".to_string())?;

    let mut url: Option<String> = None;
    let mut token: Option<String> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let key = decode_uri_component(k)?;
        let val = decode_uri_component(v)?;
        match key.as_str() {
            "url" => url = Some(val.trim().to_string()),
            "token" => token = Some(val.trim().to_string()),
            _ => {}
        }
    }

    let server_url = url
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "pairing URI is missing required 'url' parameter".to_string())?;
    if !server_url.starts_with("http://") && !server_url.starts_with("https://") {
        return Err("pairing URI 'url' must start with http:// or https://".to_string());
    }
    let auth_token = token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "pairing URI is missing required 'token' parameter".to_string())?;

    Ok(PairingConfig {
        server_url,
        auth_token,
    })
}

/// Converts an HTTP(S) sync server URL into the corresponding WebSocket wakeup URL.
pub fn build_ws_url(server_url: &str, auth_token: &str) -> Result<String, String> {
    let base = server_url.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if base.starts_with("wss://") || base.starts_with("ws://") {
        base.to_string()
    } else {
        return Err(format!("unsupported sync URL scheme: {base}"));
    };
    let tok = encode_uri_component(auth_token.trim());
    Ok(format!("{ws_base}/ws?token={tok}"))
}

/// RFC 3986 percent-encoding for URI query components.
pub fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// RFC 3986 percent-decoding for URI query components (treats `+` as space).
pub fn decode_uri_component(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err("truncated percent-encoding in URI".to_string());
                }
                let hi = hex_val(bytes[i + 1])
                    .ok_or_else(|| "invalid hex digit in URI percent-encoding".to_string())?;
                let lo = hex_val(bytes[i + 2])
                    .ok_or_else(|| "invalid hex digit in URI percent-encoding".to_string())?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8 sequence in URI".to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Result of a single HTTP push/pull sync cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncCycleResult {
    pub pushed: usize,
    pub applied: i64,
    pub server_seq: i64,
}

/// Why a sync cycle failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    /// HTTP 401: the bearer token is wrong or revoked.
    Auth,
    Other(String),
}

impl From<String> for SyncError {
    fn from(reason: String) -> Self {
        Self::Other(reason)
    }
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth => f.write_str("the server rejected this token"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

/// Executes one complete push+pull sync cycle against `<server_url>/api/sync`.
#[cfg(not(target_arch = "wasm32"))]
pub fn perform_http_sync_once(
    core: &dyn CoreClient,
    cfg: &SyncConfig,
) -> Result<SyncCycleResult, SyncError> {
    if cfg.server_url.trim().is_empty() || cfg.auth_token.trim().is_empty() {
        return Err(SyncError::Other(
            "sync server URL and bearer token are required".to_string(),
        ));
    }

    let batch = core.sync_prepare_push()?;
    let pushed = batch.ops.len();
    let req_body = SyncRequest {
        device_id: cfg.device_id.clone(),
        since_seq: batch.since_seq,
        ops: batch.ops,
    };

    let endpoint = format!("{}/api/sync", cfg.server_url.trim().trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();

    let mut response = agent
        .post(&endpoint)
        .header("Authorization", &format!("Bearer {}", cfg.auth_token.trim()))
        .header("Content-Type", "application/json")
        .send_json(&req_body)
        .map_err(|e| match e {
            ureq::Error::StatusCode(401) => SyncError::Auth,
            e => SyncError::Other(format!("sync POST failed: {e}")),
        })?;

    let pull: PullPayload = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("invalid /api/sync response JSON: {e}"))?;

    let applied = core.sync_apply_pull(pull.server_seq, &pull.acked_op_ids, &pull.ops)?;
    Ok(SyncCycleResult {
        pushed,
        applied: applied.applied,
        server_seq: applied.last_server_seq,
    })
}

#[derive(Default)]
struct SignalState {
    dirty: bool,
    force_sync: bool,
    config_gen: u64,
    shutdown: bool,
}

struct SyncShared {
    core: Arc<dyn CoreClient>,
    status: Mutex<SyncStatus>,
    remote_revision: AtomicU64,
    waker: Mutex<Option<rune::Waker>>,
    sync_signal: Mutex<SignalState>,
    sync_cv: Condvar,
    ws_cv: Condvar,
}

impl SyncShared {
    fn set_status(&self, next: SyncStatus) {
        if let Ok(mut st) = self.status.lock() {
            if *st == next {
                return;
            }
            *st = next;
        }
        self.wake_ui();
    }

    fn wake_ui(&self) {
        if let Ok(guard) = self.waker.lock()
            && let Some(waker) = guard.as_ref()
        {
            waker();
        }
    }

    fn current_config(&self) -> Option<SyncConfig> {
        let cfg = self.core.sync_get_config().ok()?;
        if cfg.server_url.trim().is_empty() || cfg.auth_token.trim().is_empty() {
            None
        } else {
            Some(cfg)
        }
    }

    fn is_shutdown(&self) -> bool {
        self.sync_signal.lock().map(|g| g.shutdown).unwrap_or(true)
    }

    fn config_gen(&self) -> u64 {
        self.sync_signal.lock().map(|g| g.config_gen).unwrap_or(0)
    }

    fn request_sync(&self, force: bool) {
        if let Ok(mut sig) = self.sync_signal.lock() {
            sig.dirty = true;
            if force {
                sig.force_sync = true;
            }
            self.sync_cv.notify_all();
            if force {
                self.ws_cv.notify_all();
            }
        }
    }
}

/// Handle to the live background HTTP + WebSocket sync worker.
pub struct SyncWorker {
    shared: Arc<SyncShared>,
}

impl SyncWorker {
    /// Spawns background sync + WebSocket threads bound to `core`.
    pub fn spawn(core: Arc<dyn CoreClient>) -> Self {
        let initial_status = match core.sync_get_config() {
            Ok(cfg) if !cfg.server_url.trim().is_empty() && !cfg.auth_token.trim().is_empty() => {
                SyncStatus::Synced {
                    last_sync_ms: 0,
                    server_seq: cfg.last_server_seq,
                }
            }
            _ => SyncStatus::Unconfigured,
        };

        let shared = Arc::new(SyncShared {
            core,
            status: Mutex::new(initial_status),
            remote_revision: AtomicU64::new(0),
            waker: Mutex::new(None),
            sync_signal: Mutex::new(SignalState {
                dirty: true, // Trigger an immediate sync cycle on startup if configured
                force_sync: false,
                config_gen: 0,
                shutdown: false,
            }),
            sync_cv: Condvar::new(),
            ws_cv: Condvar::new(),
        });

        #[cfg(not(target_arch = "wasm32"))]
        {
            let sync_shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("blood-sync-http".to_string())
                .spawn(move || http_sync_loop(sync_shared));

            let ws_shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("blood-sync-ws".to_string())
                .spawn(move || ws_listen_loop(ws_shared));
        }

        Self { shared }
    }

    /// Registers Rune's frame waker so remote sync updates immediately redraw the UI.
    pub fn set_waker(&self, waker: rune::Waker) {
        if let Ok(mut guard) = self.shared.waker.lock() {
            *guard = Some(waker);
        }
    }

    /// Returns the latest live sync status.
    pub fn status(&self) -> SyncStatus {
        self.shared
            .status
            .lock()
            .map(|g| g.clone())
            .unwrap_or(SyncStatus::Unconfigured)
    }

    /// Monotonic revision bumped whenever remote sync ops are applied to the local DB.
    pub fn revision(&self) -> u64 {
        self.shared.remote_revision.load(Ordering::Acquire)
    }

    /// Wakes the sync loop immediately after a local edit is committed to the core DB.
    pub fn notify_local_change(&self) {
        self.shared.request_sync(false);
    }

    /// Triggers an immediate sync cycle and resets backoff (manual "Sync Now").
    pub fn trigger_sync_now(&self) {
        self.shared.request_sync(true);
    }

    /// Signals that `server_url` or `auth_token` changed so both HTTP & WS reconnect immediately.
    pub fn notify_config_changed(&self) {
        if let Ok(mut sig) = self.shared.sync_signal.lock() {
            sig.config_gen = sig.config_gen.wrapping_add(1);
            sig.dirty = true;
            sig.force_sync = true;
            self.shared.sync_cv.notify_all();
            self.shared.ws_cv.notify_all();
        }
    }
}

impl Drop for SyncWorker {
    fn drop(&mut self) {
        if let Ok(mut sig) = self.shared.sync_signal.lock() {
            sig.shutdown = true;
            self.shared.sync_cv.notify_all();
            self.shared.ws_cv.notify_all();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn http_sync_loop(shared: Arc<SyncShared>) {
    let mut backoff_secs: u64 = 1;

    loop {
        if shared.is_shutdown() {
            return;
        }

        let Some(cfg) = shared.current_config() else {
            shared.set_status(SyncStatus::Unconfigured);
            backoff_secs = 1;
            let guard = match shared.sync_signal.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let mut g = guard;
            g.dirty = false;
            g.force_sync = false;
            while !g.shutdown && !g.dirty && !g.force_sync {
                g = match shared.sync_cv.wait(g) {
                    Ok(next) => next,
                    Err(_) => return,
                };
            }
            continue;
        };

        // Clear dirty/force flags before running the cycle so any new edit arriving during
        // the network call triggers an immediate follow-up cycle.
        if let Ok(mut sig) = shared.sync_signal.lock() {
            sig.dirty = false;
            sig.force_sync = false;
        }

        shared.set_status(SyncStatus::Syncing);
        match perform_http_sync_once(shared.core.as_ref(), &cfg) {
            Ok(res) => {
                backoff_secs = 1;
                if res.applied > 0 {
                    shared.remote_revision.fetch_add(1, Ordering::AcqRel);
                }
                shared.set_status(SyncStatus::Synced {
                    last_sync_ms: now_ms(),
                    server_seq: res.server_seq,
                });

                // Wait for next local change, WS sync_available wakeup, config change,
                // or periodic safety reconciliation (60s).
                let guard = match shared.sync_signal.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                if !guard.shutdown && !guard.dirty && !guard.force_sync {
                    let _ = shared.sync_cv.wait_timeout(guard, Duration::from_secs(60));
                }
            }
            // Trying the same token again can't help, so this waits for another one, or for
            // `Sync now`. Both set `force_sync`; edits made meanwhile stay queued in the core.
            Err(SyncError::Auth) => {
                backoff_secs = 1;
                shared.set_status(SyncStatus::AuthError);
                let Ok(mut guard) = shared.sync_signal.lock() else {
                    return;
                };
                while !guard.shutdown && !guard.force_sync {
                    guard = match shared.sync_cv.wait(guard) {
                        Ok(next) => next,
                        Err(_) => return,
                    };
                }
            }
            Err(SyncError::Other(reason)) => {
                shared.set_status(SyncStatus::Offline { reason });
                let wait = Duration::from_secs(backoff_secs);
                backoff_secs = (backoff_secs * 2).min(30);

                let guard = match shared.sync_signal.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                if !guard.shutdown && !guard.dirty && !guard.force_sync {
                    let _ = shared.sync_cv.wait_timeout(guard, wait);
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn ws_listen_loop(shared: Arc<SyncShared>) {
    use tungstenite::Message;
    use tungstenite::stream::MaybeTlsStream;

    let mut backoff_secs: u64 = 1;

    loop {
        if shared.is_shutdown() {
            return;
        }

        let cfg_gen = shared.config_gen();
        let Some(cfg) = shared.current_config() else {
            backoff_secs = 1;
            let guard = match shared.sync_signal.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let mut g = guard;
            while !g.shutdown && g.config_gen == cfg_gen && !g.force_sync {
                g = match shared.ws_cv.wait(g) {
                    Ok(next) => next,
                    Err(_) => return,
                };
            }
            continue;
        };

        let Ok(ws_url) = build_ws_url(&cfg.server_url, &cfg.auth_token) else {
            wait_ws_backoff(&shared, cfg_gen, Duration::from_secs(30));
            continue;
        };

        match tungstenite::connect(ws_url.as_str()) {
            Ok((mut socket, _resp)) => {
                backoff_secs = 1;
                // Set a short read timeout so we periodically notice shutdown or config updates.
                match socket.get_ref() {
                    MaybeTlsStream::Plain(tcp) => {
                        let _ = tcp.set_read_timeout(Some(Duration::from_secs(2)));
                    }
                    MaybeTlsStream::Rustls(tls) => {
                        let _ = tls.get_ref().set_read_timeout(Some(Duration::from_secs(2)));
                    }
                    _ => {}
                }

                // Trigger a catch-up pull right after WS reconnects so we never miss events
                // that happened while the socket was down.
                shared.request_sync(false);

                loop {
                    if shared.is_shutdown() || shared.config_gen() != cfg_gen {
                        let _ = socket.close(None);
                        break;
                    }
                    match socket.read() {
                        Ok(Message::Text(txt)) => {
                            if is_sync_available_frame(txt.as_str()) {
                                shared.request_sync(false);
                            }
                        }
                        Ok(Message::Ping(payload)) => {
                            let _ = socket.send(Message::Pong(payload));
                        }
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(ref io_err))
                            if matches!(
                                io_err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    }
                }
            }
            Err(_) => {
                let wait = Duration::from_secs(backoff_secs);
                backoff_secs = (backoff_secs * 2).min(30);
                wait_ws_backoff(&shared, cfg_gen, wait);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn wait_ws_backoff(shared: &SyncShared, cfg_gen: u64, wait: Duration) {
    if let Ok(guard) = shared.sync_signal.lock()
        && !guard.shutdown
        && guard.config_gen == cfg_gen
        && !guard.force_sync
    {
        let _ = shared.ws_cv.wait_timeout(guard, wait);
    }
}

/// Checks whether a WebSocket text frame is a `{"type": "sync_available", ...}` wakeup.
pub fn is_sync_available_frame(frame: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(frame)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
        .is_some_and(|t| t == "sync_available")
}
