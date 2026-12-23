#![cfg(not(target_arch = "wasm32"))]

use blood_notes::bridge::{BloodFfiCore, CoreClient, ListNotesParams, NewBlockInput, NoteDetail};
use blood_notes::sync_worker::{SyncStatus, SyncWorker};
use serde_json::{Value, json};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const AUTH_TOKEN: &str = "test-secret-token";
const POLL_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("failed to create temp dir {}: {e}", path.display()));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn ensure_running(&mut self) {
        if let Ok(Some(status)) = self.child.try_wait() {
            panic!("blood-notes-server exited prematurely with status {status}");
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Binaries {
    core_lib: PathBuf,
    server: PathBuf,
    mcp: PathBuf,
}

fn locate_binaries() -> Result<Binaries, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let blood_dir = manifest_dir
        .parent()
        .ok_or_else(|| "CARGO_MANIFEST_DIR has no parent".to_string())?
        .join("blood");

    let lib_candidates = [
        blood_dir.join("ffi/libblood_notes_core.so"),
        blood_dir.join("ffi/libblood_notes_core.dylib"),
    ];
    let core_lib = lib_candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| {
            format!(
                "missing Blood core FFI library (checked {} and {})",
                lib_candidates[0].display(),
                lib_candidates[1].display()
            )
        })?;

    let server = blood_dir.join("server/blood-notes-server");
    if !server.is_file() {
        return Err(format!("missing server binary at {}", server.display()));
    }

    let mcp = blood_dir.join("mcp/blood-notes-mcp");
    if !mcp.is_file() {
        return Err(format!("missing mcp binary at {}", mcp.display()));
    }

    Ok(Binaries {
        core_lib,
        server,
        mcp,
    })
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral localhost port");
    listener
        .local_addr()
        .expect("read ephemeral port")
        .port()
}

fn wait_until<F>(timeout: Duration, desc: &str, mut cond: F)
where
    F: FnMut() -> bool,
{
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("timed out after {timeout:?} waiting for: {desc}");
}

fn todo_items(note: &NoteDetail) -> Vec<(String, bool)> {
    note.blocks
        .iter()
        .filter(|b| !b.deleted && b.block_type == "todo")
        .map(|b| (b.content.clone(), b.checked))
        .collect()
}

#[test]
fn e2e_live_sync_and_mcp() {
    let bins = match locate_binaries() {
        Ok(b) => b,
        Err(reason) => {
            eprintln!("SKIPPING e2e_live_sync_and_mcp: {reason}");
            return;
        }
    };

    // Declared first so it is dropped last (after server & device handles are cleaned up).
    let tmp = TempDirGuard::new("blood-notes-e2e");
    let server_db = tmp.path().join("server.db");
    let mac_db = tmp.path().join("mac.db");
    let android_db = tmp.path().join("android.db");

    // 1-2. Start real blood-notes-server on an ephemeral localhost port.
    let port = pick_free_port();
    let server_url = format!("http://127.0.0.1:{port}");
    println!("[e2e] starting blood-notes-server on {server_url}");

    let server_child = Command::new(&bins.server)
        .arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("--db")
        .arg(&server_db)
        .arg("--token")
        .arg(AUTH_TOKEN)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn {}: {e}", bins.server.display()));
    let mut server_guard = ChildGuard::new(server_child);

    // 3. Poll GET /health until 200 OK (timeout 5s).
    let http = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .new_agent();
    let health_url = format!("{server_url}/health");
    wait_until(POLL_TIMEOUT, "GET /health 200 OK", || {
        server_guard.ensure_running();
        match http.get(&health_url).call() {
            Ok(resp) => resp.status() == 200,
            Err(_) => false,
        }
    });
    println!("[e2e] server /health is 200 OK");

    // 4. Open Device A (Mac) and Device B (Android) as two separate BloodFfiCore handles.
    let dev_a = Arc::new(
        BloodFfiCore::open(&bins.core_lib, mac_db.to_str().expect("utf-8 mac_db"))
            .expect("open Device A (Mac) BloodFfiCore"),
    );
    let dev_b = Arc::new(
        BloodFfiCore::open(
            &bins.core_lib,
            android_db.to_str().expect("utf-8 android_db"),
        )
        .expect("open Device B (Android) BloodFfiCore"),
    );

    // 5. Configure both devices via sync_set_config and start a real SyncWorker on each.
    let mut cfg_a = dev_a.sync_get_config().expect("Device A sync_get_config");
    cfg_a.server_url = server_url.clone();
    cfg_a.auth_token = AUTH_TOKEN.to_string();
    let cfg_a = dev_a
        .sync_set_config(&cfg_a)
        .expect("Device A sync_set_config");

    let mut cfg_b = dev_b.sync_get_config().expect("Device B sync_get_config");
    cfg_b.server_url = server_url.clone();
    cfg_b.auth_token = AUTH_TOKEN.to_string();
    let cfg_b = dev_b
        .sync_set_config(&cfg_b)
        .expect("Device B sync_set_config");

    assert_ne!(
        cfg_a.device_id, cfg_b.device_id,
        "Device A and Device B must have distinct device_ids"
    );

    let worker_a = SyncWorker::spawn(Arc::clone(&dev_a) as Arc<dyn CoreClient>);
    let worker_b = SyncWorker::spawn(Arc::clone(&dev_b) as Arc<dyn CoreClient>);

    wait_until(POLL_TIMEOUT, "both workers reach initial Synced state", || {
        matches!(worker_a.status(), SyncStatus::Synced { .. })
            && matches!(worker_b.status(), SyncStatus::Synced { .. })
    });
    // Give the WebSocket handshake threads a brief moment to settle on /ws.
    std::thread::sleep(Duration::from_millis(150));
    println!(
        "[e2e] workers online: A={} B={}",
        cfg_a.device_id, cfg_b.device_id
    );

    // 6. Live Mac -> Android sync.
    let rev_b_before_create = worker_b.revision();
    let initial_items = vec![
        NewBlockInput {
            block_type: "todo".to_string(),
            content: "Milk".to_string(),
            checked: false,
            indent: 0,
            props_json: String::new(),
        },
        NewBlockInput {
            block_type: "todo".to_string(),
            content: "Eggs".to_string(),
            checked: false,
            indent: 0,
            props_json: String::new(),
        },
        NewBlockInput {
            block_type: "todo".to_string(),
            content: "Coffee".to_string(),
            checked: false,
            indent: 0,
            props_json: String::new(),
        },
    ];
    let created = dev_a
        .create_note("Weekend Groceries #home", "list", Some(initial_items), false)
        .expect("Device A create_note");
    let list_id = created.id.clone();
    worker_a.notify_local_change();

    wait_until(
        POLL_TIMEOUT,
        "Device B automatically receives 'Weekend Groceries #home' via WS",
        || {
            worker_b.revision() > rev_b_before_create
                && dev_b
                    .list_notes(&ListNotesParams::default())
                    .map(|notes| notes.iter().any(|n| n.id == list_id))
                    .unwrap_or(false)
        },
    );

    let note_b = dev_b.get_note(&list_id).expect("Device B get_note");
    assert_eq!(note_b.title, "Weekend Groceries #home");
    assert_eq!(note_b.kind, "list");
    assert!(
        note_b.tags.iter().any(|t| t == "home"),
        "expected #home tag on Device B, got {:?}",
        note_b.tags
    );
    assert_eq!(
        todo_items(&note_b),
        vec![
            ("Milk".to_string(), false),
            ("Eggs".to_string(), false),
            ("Coffee".to_string(), false),
        ]
    );
    println!("[e2e] step 6 passed: Mac -> Android live WS sync delivered list + 3 items + #home");

    // 7. Concurrent edit convergence: B checks off "Milk", A adds "Avocados".
    let milk_id = note_b
        .blocks
        .iter()
        .find(|b| !b.deleted && b.content == "Milk")
        .expect("Milk block on Device B")
        .id
        .clone();

    dev_b
        .toggle_todo(&milk_id, Some(true))
        .expect("Device B toggle_todo Milk");
    dev_a
        .add_todo_items(&list_id, &["Avocados".to_string()])
        .expect("Device A add_todo_items Avocados");

    worker_b.notify_local_change();
    worker_a.notify_local_change();

    let expected_after_concurrent = vec![
        ("Milk".to_string(), true),
        ("Eggs".to_string(), false),
        ("Coffee".to_string(), false),
        ("Avocados".to_string(), false),
    ];

    wait_until(
        POLL_TIMEOUT,
        "Device A and Device B converge after concurrent edits",
        || {
            let a_ok = dev_a
                .get_note(&list_id)
                .map(|n| todo_items(&n) == expected_after_concurrent)
                .unwrap_or(false);
            let b_ok = dev_b
                .get_note(&list_id)
                .map(|n| todo_items(&n) == expected_after_concurrent)
                .unwrap_or(false);
            a_ok && b_ok
        },
    );
    println!("[e2e] step 7 passed: concurrent edits converged on both Mac and Android");

    // 8. Remote POST /mcp -> Live Mac & Android push.
    let rev_a_before_mcp = worker_a.revision();
    let rev_b_before_mcp = worker_b.revision();

    let mcp_req = json!({
        "jsonrpc": "2.0",
        "id": 42,
        "method": "tools/call",
        "params": {
            "name": "add_todo_items",
            "arguments": {
                "id": list_id,
                "items": ["Sourdough"]
            }
        }
    });
    let mcp_url = format!("{server_url}/mcp");
    let mut mcp_resp = http
        .post(&mcp_url)
        .header("Authorization", &format!("Bearer {AUTH_TOKEN}"))
        .header("Content-Type", "application/json")
        .send_json(&mcp_req)
        .expect("POST /mcp add_todo_items");
    assert_eq!(mcp_resp.status(), 200);
    let mcp_json: Value = mcp_resp
        .body_mut()
        .read_json()
        .expect("parse POST /mcp JSON-RPC response");
    assert_eq!(mcp_json["id"], json!(42));
    assert_eq!(
        mcp_json["result"]["isError"],
        json!(false),
        "remote /mcp returned tool error: {mcp_json}"
    );

    let expected_after_mcp = vec![
        ("Milk".to_string(), true),
        ("Eggs".to_string(), false),
        ("Coffee".to_string(), false),
        ("Avocados".to_string(), false),
        ("Sourdough".to_string(), false),
    ];

    wait_until(
        POLL_TIMEOUT,
        "both Device A and Device B automatically receive 'Sourdough' via WS",
        || {
            let a_ok = worker_a.revision() > rev_a_before_mcp
                && dev_a
                    .get_note(&list_id)
                    .map(|n| todo_items(&n) == expected_after_mcp)
                    .unwrap_or(false);
            let b_ok = worker_b.revision() > rev_b_before_mcp
                && dev_b
                    .get_note(&list_id)
                    .map(|n| todo_items(&n) == expected_after_mcp)
                    .unwrap_or(false);
            a_ok && b_ok
        },
    );
    println!("[e2e] step 8 passed: remote /mcp add_todo_items pushed live to both Mac and Android");

    // 9. Local stdio blood-notes-mcp against Device A's DB.
    let mut mcp_child = Command::new(&bins.mcp)
        .arg("--db")
        .arg(&mac_db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn {}: {e}", bins.mcp.display()));

    {
        let stdin = mcp_child.stdin.as_mut().expect("mcp stdin");
        let init_msg = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "e2e-live-sync", "version": "0.1.0" }
            }
        });
        let search_msg = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "search_notes",
                "arguments": { "query": "Sourdough" }
            }
        });
        writeln!(stdin, "{init_msg}").expect("write initialize to mcp stdin");
        writeln!(stdin, "{search_msg}").expect("write search_notes to mcp stdin");
    }

    let output = mcp_child
        .wait_with_output()
        .expect("wait for blood-notes-mcp");
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "blood-notes-mcp exited with {:?}, stderr: {stderr_str}",
        output.status
    );

    let stdout_str = String::from_utf8(output.stdout).expect("mcp stdout UTF-8");
    let lines: Vec<&str> = stdout_str.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        2,
        "expected 2 JSON-RPC response lines from blood-notes-mcp, got: {stdout_str}"
    );

    let init_reply: Value = serde_json::from_str(lines[0]).expect("parse initialize reply");
    assert_eq!(init_reply["id"], json!(1));
    assert_eq!(init_reply["result"]["serverInfo"]["name"], json!("blood-notes"));

    let search_reply: Value = serde_json::from_str(lines[1]).expect("parse search_notes reply");
    assert_eq!(search_reply["id"], json!(2));
    assert_eq!(
        search_reply["result"]["isError"],
        json!(false),
        "search_notes returned error: {search_reply}"
    );
    let search_text = search_reply["result"]["content"][0]["text"]
        .as_str()
        .expect("search_notes text content");
    assert!(
        search_text.contains("Weekend Groceries #home"),
        "expected 'Weekend Groceries #home' in search_notes output, got: {search_text}"
    );
    println!("[e2e] step 9 passed: local stdio blood-notes-mcp found 'Weekend Groceries #home'");

    // Explicit clean shutdown order so background WS threads disconnect promptly before temp cleanup.
    drop(worker_b);
    drop(worker_a);
    drop(server_guard);
    drop(dev_b);
    drop(dev_a);
    drop(tmp);
}
