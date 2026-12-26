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
    // A scheme and host are the same in any letter case.
    const PREFIX: &str = "bloodnotes://pair";
    let rest = trimmed
        .get(..PREFIX.len())
        .filter(|start| start.eq_ignore_ascii_case(PREFIX))
        .map(|_| &trimmed[PREFIX.len()..])
        .ok_or_else(|| "pairing URI must start with bloodnotes://pair".to_string())?;
    let query = rest
        .strip_prefix('?')
        .or_else(|| rest.strip_prefix("/?"))
        .ok_or_else(|| "pairing URI is missing query parameters (?url=...&token=...)".to_string())?;
    // What follows `#` is a fragment, not part of the last parameter.
    let query = query.split('#').next().unwrap_or(query);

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
        // A link that names two servers or two tokens doesn't say which one it means.
        let slot = match key.as_str() {
            "url" => &mut url,
            "token" => &mut token,
            _ => continue,
        };
        if slot.replace(val.trim().to_string()).is_some() {
            return Err(format!("pairing URI repeats the '{key}' parameter"));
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
    /// Settings or the saved cursor changed while this cycle was outstanding.
    Superseded,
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
            Self::Superseded => f.write_str("sync settings changed"),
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
    sync_once(core, cfg, || true)
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_once(
    core: &dyn CoreClient,
    cfg: &SyncConfig,
    still_current: impl Fn() -> bool,
) -> Result<SyncCycleResult, SyncError> {
    if cfg.server_url.trim().is_empty() || cfg.auth_token.trim().is_empty() {
        return Err(SyncError::Other(
            "sync server URL and bearer token are required".to_string(),
        ));
    }

    // Both checks run inside separate short core transactions. A save can happen
    // during the POST, including before notify_config_changed reaches the worker.
    let current = |saved: &SyncConfig| saved == cfg && still_current();
    let batch = core
        .sync_prepare_push_if(&current)
        .map_err(|_| "could not read local sync data".to_string())?
        .ok_or(SyncError::Superseded)?;
    let pushed = batch.ops.len();
    let req_body = SyncRequest {
        device_id: cfg.device_id.clone(),
        since_seq: batch.since_seq,
        ops: batch.ops,
    };

    let endpoint = format!("{}/api/sync", cfg.server_url.trim().trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        // The reply to a sync request comes from the server it was sent to. A redirect
        // would be followed as a bare GET and its answer taken for the sync reply.
        .max_redirects(0)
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
    if !response.status().is_success() {
        return Err(SyncError::Other(format!(
            "the sync server answered HTTP {}. Check the server URL.",
            response.status().as_u16()
        )));
    }

    let pull: PullPayload = response
        .body_mut()
        .read_json()
        .map_err(|e| format!("invalid /api/sync response JSON: {e}"))?;

    let applied = core
        .sync_apply_pull_if(&current, &pull)
        .map_err(|_| "could not save the sync response".to_string())?
        .ok_or(SyncError::Superseded)?;
    Ok(SyncCycleResult {
        pushed,
        applied: applied.applied,
        server_seq: applied.last_server_seq,
    })
}

struct SignalState {
    status: SyncStatus,
    dirty: bool,
    force_sync: bool,
    config_gen: u64,
    shutdown: bool,
}

struct SyncShared {
    core: Arc<dyn CoreClient>,
    remote_revision: AtomicU64,
    waker: Mutex<Option<rune::Waker>>,
    sync_signal: Mutex<SignalState>,
    sync_cv: Condvar,
    ws_cv: Condvar,
}

impl SyncShared {
    fn set_status(&self, generation: u64, next: SyncStatus) -> bool {
        let Ok(mut sig) = self.sync_signal.lock() else {
            return false;
        };
        if sig.shutdown || sig.config_gen != generation {
            return false;
        }
        if sig.status != next {
            sig.status = next;
            drop(sig);
            self.wake_ui();
        }
        true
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
            remote_revision: AtomicU64::new(0),
            waker: Mutex::new(None),
            sync_signal: Mutex::new(SignalState {
                status: initial_status,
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
            .sync_signal
            .lock()
            .map(|g| g.status.clone())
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
        let configured = self.shared.current_config().is_some();
        if let Ok(mut sig) = self.shared.sync_signal.lock() {
            sig.config_gen = sig.config_gen.wrapping_add(1);
            sig.status = if configured { SyncStatus::Syncing } else { SyncStatus::Unconfigured };
            sig.dirty = true;
            sig.force_sync = true;
            self.shared.sync_cv.notify_all();
            self.shared.ws_cv.notify_all();
        }
        self.shared.wake_ui();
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
        // Consume wakeups before reading settings. A save during that read must
        // still wake the loop, even if the old settings were unconfigured.
        let generation = {
            let Ok(mut sig) = shared.sync_signal.lock() else { return };
            if sig.shutdown {
                return;
            }
            if sig.force_sync {
                backoff_secs = 1;
            }
            sig.dirty = false;
            sig.force_sync = false;
            sig.config_gen
        };

        let Some(mut cfg) = shared.current_config() else {
            if !shared.set_status(generation, SyncStatus::Unconfigured) {
                continue;
            }
            backoff_secs = 1;
            let Ok(mut guard) = shared.sync_signal.lock() else { return };
            while !guard.shutdown && !guard.dirty {
                guard = match shared.sync_cv.wait(guard) {
                    Ok(next) => next,
                    Err(_) => return,
                };
            }
            continue;
        };

        if !shared.set_status(generation, SyncStatus::Syncing) {
            continue;
        }
        let result = sync_once(shared.core.as_ref(), &cfg, || {
            shared.sync_signal.lock().is_ok_and(|sig| !sig.shutdown && sig.config_gen == generation)
        });
        let (status, wait) = match result {
            Ok(res) => {
                backoff_secs = 1;
                if res.applied > 0 {
                    shared.remote_revision.fetch_add(1, Ordering::AcqRel);
                }
                cfg.last_server_seq = res.server_seq;
                let synced = SyncStatus::Synced {
                    last_sync_ms: now_ms(),
                    server_seq: res.server_seq,
                };
                (synced, Some(Duration::from_secs(60)))
            }
            Err(SyncError::Superseded) => continue,
            Err(SyncError::Auth) => (SyncStatus::AuthError, None),
            Err(SyncError::Other(reason)) => {
                let wait = Duration::from_secs(backoff_secs);
                backoff_secs = (backoff_secs * 2).min(30);
                (SyncStatus::Offline { reason }, Some(wait))
            }
        };

        // A 401 or transport failure never reaches the guarded merge. Check the
        // saved destination too, then publish only within this worker generation.
        if shared.current_config().as_ref() != Some(&cfg) || !shared.set_status(generation, status) {
            continue;
        }
        let Ok(mut guard) = shared.sync_signal.lock() else { return };
        if let Some(wait) = wait {
            if !guard.shutdown && !guard.dirty {
                let _ = shared.sync_cv.wait_timeout(guard, wait);
            }
        } else {
            // After a 401 only a settings change or explicit Sync Now can help.
            while !guard.shutdown && !guard.force_sync {
                guard = match shared.sync_cv.wait(guard) {
                    Ok(next) => next,
                    Err(_) => return,
                };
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
            while !g.shutdown && g.config_gen == cfg_gen {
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_link_that_repeats_a_parameter_is_refused() {
        let good = "bloodnotes://pair?url=https%3A%2F%2Fone.example&token=t";
        assert_eq!(parse_pairing_uri(good).unwrap().server_url, "https://one.example");
        for extra in ["&url=https%3A%2F%2Ftwo.example", "&token=other"] {
            let err = parse_pairing_uri(&format!("{good}{extra}")).unwrap_err();
            assert!(err.contains("repeats"), "{err}");
        }
        assert!(parse_pairing_uri(&format!("{good}&note=ignored")).is_ok());
    }
    use crate::bridge::{InMemoryCore, SyncOp};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    fn accept_post(server: &TcpListener) -> (TcpStream, SyncRequest) {
        server.set_nonblocking(true).unwrap();
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(5), "no sync POST");
            let Ok((mut stream, _)) = server.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut size = 0;
            for line in reader.by_ref().lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some(len) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = len.trim().parse().unwrap();
                }
            }
            if first.starts_with("GET ") {
                // Refuse the worker's independent WebSocket upgrade.
                reply(&mut stream, "404 Not Found", "");
                continue;
            }
            assert!(first.starts_with("POST /api/sync "));
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            return (stream, serde_json::from_slice(&body).unwrap());
        }
    }

    fn reply(stream: &mut TcpStream, status: &str, body: &str) {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).unwrap();
    }

    fn remote_note() -> SyncOp {
        let source = InMemoryCore::new_empty();
        source.create_note("remote", "note", None, false).unwrap();
        let mut op = source.sync_prepare_push().unwrap().ops.remove(0);
        op.entity_id = "from-server".into();
        let mut payload: serde_json::Value = serde_json::from_str(&op.payload_json).unwrap();
        payload["id"] = op.entity_id.clone().into();
        op.payload_json = payload.to_string();
        op
    }

    #[test]
    fn sqlite_sync_guards_reject_an_old_token_and_commit_the_current_reply() {
        let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../blood/ffi")
            .join(format!("libblood_notes_core{}", std::env::consts::DLL_SUFFIX));
        let core = crate::bridge::BloodFfiCore::open(&lib, ":memory:").unwrap();
        let old = core.sync_patch_config(Some("https://one.example"), Some("a"), None, None).unwrap();
        core.create_note("local", "note", None, false).unwrap();
        let cfg = core.sync_patch_config(None, Some("b"), None, None).unwrap();
        let stale = |saved: &SyncConfig| *saved == old;
        let current = |saved: &SyncConfig| *saved == cfg;
        assert!(core.sync_prepare_push_if(&stale).unwrap().is_none());
        let pending = core.sync_prepare_push_if(&current).unwrap().unwrap();
        let pull = PullPayload {
            server_seq: 42,
            acked_op_ids: pending.ops.iter().map(|op| op.op_id.clone()).collect(),
            ops: vec![],
        };
        assert!(core.sync_apply_pull_if(&stale, &pull).unwrap().is_none());
        assert_eq!(core.sync_prepare_push().unwrap(), pending);
        assert_eq!(core.sync_apply_pull_if(&current, &pull).unwrap().unwrap().acked, 1);
        assert!(core.sync_prepare_push().unwrap().ops.is_empty());
        assert_eq!(core.sync_get_config().unwrap().last_server_seq, 42);
    }

    #[test]
    fn delayed_reply_cannot_merge_ack_or_advance_another_destination() {
        for (next_url, next_token) in [
            (Some("https://new.example"), None),
            (None, Some("other")),
            (Some(""), Some("")),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", server.local_addr().unwrap());
            let core = Arc::new(InMemoryCore::new_empty());
            let cfg = core.sync_patch_config(Some(&url), Some("first"), None, None).unwrap();
            core.create_note("local", "note", None, false).unwrap();
            let client = core.clone();
            let old = cfg.clone();
            let cycle = std::thread::spawn(move || perform_http_sync_once(&*client, &old));
            let (mut stream, request) = accept_post(&server);
            assert!(!request.ops.is_empty());

            // Save before any worker notification. Even a reply acknowledging the new
            // queue's ids must leave that queue and all local data untouched.
            core.sync_patch_config(next_url, next_token, None, None).unwrap();
            let pending = core.sync_prepare_push().unwrap();
            let pull = PullPayload {
                server_seq: 42,
                acked_op_ids: pending.ops.iter().map(|op| op.op_id.clone()).collect(),
                ops: vec![remote_note()],
            };
            reply(&mut stream, "200 OK", &serde_json::to_string(&pull).unwrap());
            assert_eq!(cycle.join().unwrap(), Err(SyncError::Superseded));
            assert_eq!(core.sync_prepare_push().unwrap(), pending);
            assert!(core.get_note("from-server").is_err());
            // Stale settings cannot be used to prepare a new request either.
            assert_eq!(perform_http_sync_once(&*core, &cfg), Err(SyncError::Superseded));
        }
    }

    #[test]
    fn token_change_resets_cursor_and_requeues_pulled_and_acknowledged_items() {
        let core = InMemoryCore::new_empty();
        core.sync_patch_config(Some("https://one.example"), Some("a"), None, None).unwrap();
        core.create_note("local", "list", None, false).unwrap();
        let ids: Vec<_> = core.sync_prepare_push().unwrap().ops.into_iter().map(|op| op.op_id).collect();
        assert_eq!(core.sync_apply_pull(17, &ids, &[remote_note()]).unwrap().applied, 1);
        let mut cfg = core.sync_get_config().unwrap();
        core.sync_set_config(&cfg).unwrap();
        assert!(core.sync_prepare_push().unwrap().ops.is_empty());
        cfg.auth_token = "b".into();
        assert_eq!(core.sync_set_config(&cfg).unwrap().last_server_seq, 0);
        let pending = core.sync_prepare_push().unwrap();
        assert_eq!(pending.since_seq, 0);
        assert_eq!(pending.ops.len(), ids.len() + 1);
        assert!(pending.ops.iter().any(|op| op.entity_id == "from-server"));
    }

    #[test]
    fn a_deleted_block_never_sends_its_old_text_or_properties_to_a_new_destination() {
        let core = InMemoryCore::new_empty();
        let mut block = crate::bridge::NewBlockInput::paragraph("private");
        block.props_json = r#"{"lang":"sensitive"}"#.to_string();
        let note = core.create_note("Test", "note", Some(vec![block]), false).unwrap();
        let id = &note.blocks[0].id;
        core.delete_block(id).unwrap();
        for token in ["one", "two"] {
            core.sync_patch_config(Some("https://server.example"), Some(token), None, None).unwrap();
            let batch = core.sync_prepare_push().unwrap();
            let op = batch.ops.iter().find(|op| &op.entity_id == id).unwrap();
            assert!(!op.payload_json.contains("private") && !op.payload_json.contains("sensitive"));
            let deleted: crate::bridge::BlockItem = serde_json::from_str(&op.payload_json).unwrap();
            assert!(deleted.deleted);
        }
    }

    #[test]
    fn changing_destination_keeps_only_the_purge_marker_for_erased_notes() {
        let core = InMemoryCore::new_empty();
        let note = core.create_note("erased title", "note", Some(vec![
            crate::bridge::NewBlockInput::paragraph("erased body"),
        ]), false).unwrap();
        let old = core.sync_prepare_push().unwrap();
        core.update_note_meta(&note.id, None, None, Some(true), None).unwrap();
        core.purge_trash(None).unwrap();
        core.sync_patch_config(Some("https://one.example"), Some("a"), None, None).unwrap();
        let pending = core.sync_prepare_push().unwrap();
        assert_eq!(pending.ops.len(), 1);
        let mark = &pending.ops[0];
        assert!(!mark.payload_json.contains("erased"));
        let payload: serde_json::Value = serde_json::from_str(&mark.payload_json).unwrap();
        assert_eq!(payload["purged"], true);
        assert_eq!(core.sync_apply_pull(1, &[], &old.ops).unwrap().applied, 0);
    }

    #[test]
    fn reconnecting_to_identical_settings_accepts_only_the_new_request() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let core = Arc::new(InMemoryCore::new_empty());
        let cfg = core.sync_patch_config(Some(&url), Some("a"), None, None).unwrap();
        let worker = SyncWorker::spawn(core.clone());
        let (mut first, _) = accept_post(&server);
        core.sync_patch_config(Some(""), Some(""), None, None).unwrap();
        worker.notify_config_changed();
        core.sync_set_config(&cfg).unwrap();
        worker.notify_config_changed();
        reply(&mut first, "200 OK", r#"{"server_seq":77}"#);

        let (mut second, request) = accept_post(&server);
        assert_eq!(request.since_seq, 0);
        reply(&mut second, "200 OK", r#"{"server_seq":3}"#);
        let start = Instant::now();
        while !matches!(worker.status(), SyncStatus::Synced { server_seq: 3, .. }) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(core.sync_get_config().unwrap().last_server_seq, 3);
    }

    #[test]
    fn a_pairing_link_ignores_a_fragment_and_the_case_of_its_scheme() {
        let link = "BloodNotes://PAIR?url=https%3A%2F%2Fone.example&token=abc#section";
        let cfg = parse_pairing_uri(link).unwrap();
        assert_eq!((cfg.server_url.as_str(), cfg.auth_token.as_str()), ("https://one.example", "abc"));
        // An encoded `#` is part of the token.
        let cfg = parse_pairing_uri("bloodnotes://pair?url=https%3A%2F%2Fone.example&token=a%23b").unwrap();
        assert_eq!(cfg.auth_token, "a#b");
    }

    #[test]
    fn a_redirect_is_an_error_and_nothing_is_fetched_from_its_target() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        other.set_nonblocking(true).unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        for status in ["301 Moved Permanently", "302 Found", "303 See Other"] {
            let core = Arc::new(InMemoryCore::new_empty());
            let cfg = core.sync_patch_config(Some(&url), Some("tok"), None, None).unwrap();
            let syncing = {
                let core = core.clone();
                std::thread::spawn(move || perform_http_sync_once(&*core, &cfg).map(|_| ()))
            };
            let (mut stream, _) = accept_post(&server);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nLocation: http://{}/api/sync\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                other.local_addr().unwrap()
            )
            .unwrap();
            drop(stream);
            let result = syncing.join().unwrap();
            assert!(matches!(&result, Err(SyncError::Other(why)) if why.contains("HTTP 30")), "{status}");
            assert!(other.accept().is_err(), "{status}: the redirect was followed");
            assert_eq!(core.sync_get_config().unwrap().last_server_seq, 0);
        }
    }

    #[test]
    fn stale_auth_failure_cannot_pause_the_new_destination_or_override_disconnect() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let core = Arc::new(InMemoryCore::new_empty());
        core.sync_patch_config(Some(&url), Some("old"), None, None).unwrap();
        let worker = SyncWorker::spawn(core.clone());
        let (mut first, _) = accept_post(&server);
        // A 401 arriving between save and notification must not suspend sync.
        core.sync_patch_config(None, Some("new"), None, None).unwrap();
        reply(&mut first, "401 Unauthorized", "");
        let (mut next, _) = accept_post(&server);
        assert_eq!(worker.status(), SyncStatus::Syncing);
        let generation = worker.shared.config_gen();
        core.sync_patch_config(Some(""), Some(""), None, None).unwrap();
        worker.notify_config_changed();
        assert_eq!(worker.status(), SyncStatus::Unconfigured);
        assert!(!worker.shared.set_status(generation, SyncStatus::AuthError));
        reply(&mut next, "200 OK", r#"{"server_seq":77}"#);
        let start = Instant::now();
        while worker.shared.sync_signal.lock().unwrap().dirty {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(worker.status(), SyncStatus::Unconfigured);
        assert_eq!(core.sync_get_config().unwrap().last_server_seq, 0);
        assert_eq!(worker.revision(), 0);
    }
}
