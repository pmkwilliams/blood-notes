//! Background GitHub Releases auto-updater for macOS (automatic download, SHA-256 verification,
//! atomic `.app` bundle swap & relaunch) and Android (1-tap APK download via system handler).

use rune::Waker;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO_URL: &str = "https://github.com/pmkwilliams/blood-notes";
const INITIAL_DELAY: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const MACOS_ZIP_ASSET: &str = "Blood-Notes-macos-arm64.app.zip";
const MACOS_DMG_ASSET: &str = "Blood-Notes-macos-arm64.dmg";
const ANDROID_APK_ASSET: &str = "Blood-Notes-android-arm64.apk";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String },
    ReadyToInstall { version: String, staged_app: PathBuf },
    Available { version: String, download_url: String },
    Failed { message: String, manual: bool },
}

struct Shared {
    status: Mutex<UpdateStatus>,
    revision: AtomicU64,
    waker: Mutex<Option<Waker>>,
    wake: Condvar,
    /// `(stop, manual_check_requested)`
    control: Mutex<(bool, bool)>,
}

pub struct UpdateWorker {
    shared: Arc<Shared>,
    _handle: Option<std::thread::JoinHandle<()>>,
}

impl UpdateWorker {
    pub fn spawn() -> Self {
        let shared = Arc::new(Shared {
            status: Mutex::new(UpdateStatus::Idle),
            revision: AtomicU64::new(0),
            waker: Mutex::new(None),
            wake: Condvar::new(),
            control: Mutex::new((false, false)),
        });
        let bg = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("blood-notes-updater".into())
            .spawn(move || run_loop(bg))
            .ok();
        Self {
            shared,
            _handle: handle,
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut g) = self.shared.waker.lock() {
            *g = Some(waker);
        }
    }

    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> UpdateStatus {
        self.shared
            .status
            .lock()
            .map(|g| g.clone())
            .unwrap_or(UpdateStatus::Idle)
    }

    pub fn check_now(&self) {
        if let Ok(mut g) = self.shared.control.lock() {
            g.1 = true;
            self.shared.wake.notify_all();
        }
    }
}

impl Drop for UpdateWorker {
    fn drop(&mut self) {
        if let Ok(mut g) = self.shared.control.lock() {
            g.0 = true;
            self.shared.wake.notify_all();
        }
    }
}

fn set_status(shared: &Shared, status: UpdateStatus) {
    if let Ok(mut g) = shared.status.lock() {
        if *g == status {
            return;
        }
        *g = status;
    }
    shared.revision.fetch_add(1, Ordering::Relaxed);
    if let Ok(g) = shared.waker.lock()
        && let Some(w) = g.as_ref()
    {
        (w)();
    }
}

fn run_loop(shared: Arc<Shared>) {
    // Wait briefly after launch so startup and initial sync stay instantaneous.
    let mut manual = wait_or_stop(&shared, INITIAL_DELAY);
    if is_stopped(&shared) {
        return;
    }
    loop {
        if let Some(manual_req) = manual.take() {
            perform_check(&shared, manual_req);
        } else {
            perform_check(&shared, false);
        }
        manual = wait_or_stop(&shared, CHECK_INTERVAL);
        if is_stopped(&shared) {
            return;
        }
    }
}

fn is_stopped(shared: &Shared) -> bool {
    shared.control.lock().map(|g| g.0).unwrap_or(true)
}

fn wait_or_stop(shared: &Shared, wait: Duration) -> Option<bool> {
    let Ok(mut g) = shared.control.lock() else {
        return None;
    };
    if g.0 {
        return None;
    }
    if g.1 {
        g.1 = false;
        return Some(true);
    }
    let (mut g, _) = shared.wake.wait_timeout(g, wait).ok()?;
    if g.0 {
        return None;
    }
    if g.1 {
        g.1 = false;
        return Some(true);
    }
    Some(false)
}

fn perform_check(shared: &Shared, manual: bool) {
    // Don't clobber an already staged update unless a newer version arrives.
    let staged_version = match shared.status.lock().ok().as_deref() {
        Some(UpdateStatus::ReadyToInstall { version, .. }) => Some(version.clone()),
        _ => None,
    };
    if manual && staged_version.is_none() {
        set_status(shared, UpdateStatus::Checking);
    }

    let latest_tag = match fetch_latest_tag() {
        Ok(tag) => tag,
        Err(err) => {
            if staged_version.is_none() {
                set_status(
                    shared,
                    UpdateStatus::Failed {
                        message: err,
                        manual,
                    },
                );
            }
            return;
        }
    };

    let latest_ver = latest_tag.trim_start_matches('v').to_string();
    if !is_newer_version(&latest_ver, CURRENT_VERSION) {
        if staged_version.is_none() {
            set_status(
                shared,
                if manual {
                    UpdateStatus::UpToDate
                } else {
                    UpdateStatus::Idle
                },
            );
        }
        return;
    }

    if staged_version.as_deref() == Some(latest_ver.as_str()) {
        return;
    }

    if cfg!(target_os = "macos")
        && let Some(_bundle) = detect_running_macos_app_bundle()
    {
        set_status(
            shared,
            UpdateStatus::Downloading {
                version: latest_ver.clone(),
            },
        );
        match stage_macos_update(&latest_tag, &latest_ver) {
            Ok(staged_app) => {
                set_status(
                    shared,
                    UpdateStatus::ReadyToInstall {
                        version: latest_ver,
                        staged_app,
                    },
                );
            }
            Err(err) => {
                set_status(
                    shared,
                    UpdateStatus::Failed {
                        message: err,
                        manual,
                    },
                );
            }
        }
        return;
    }

    let asset = if cfg!(target_os = "android") {
        ANDROID_APK_ASSET
    } else if cfg!(target_os = "macos") {
        MACOS_DMG_ASSET
    } else {
        ANDROID_APK_ASSET
    };
    let download_url = format!("{REPO_URL}/releases/download/{latest_tag}/{asset}");
    set_status(
        shared,
        UpdateStatus::Available {
            version: latest_ver,
            download_url,
        },
    );
}

/// Follows GitHub's zero-rate-limit `/releases/latest` redirect to read the latest tag name.
fn fetch_latest_tag() -> Result<String, String> {
    let cfg = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build();
    let agent: ureq::Agent = cfg.into();
    let resp = agent
        .get(&format!("{REPO_URL}/releases/latest"))
        .header("User-Agent", &format!("BloodNotes/{CURRENT_VERSION}"))
        .call()
        .map_err(|e| format!("Update check failed: {e}"))?;
    let loc = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| format!("Unexpected redirect status {}", resp.status()))?;
    parse_tag_from_release_url(loc).ok_or_else(|| format!("Could not parse release tag from {loc}"))
}

pub fn parse_tag_from_release_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let (_, tag) = trimmed.rsplit_once("/releases/tag/")?;
    let tag = tag.split(['?', '#']).next()?.trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(cand), Some(cur)) => cand > cur,
        _ => false,
    }
}

pub fn parse_sha256_for_asset(sums_txt: &str, asset: &str) -> Option<String> {
    for line in sums_txt.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Returns the enclosing `.app` bundle path when running inside a packaged macOS `.app`
/// (`<dir>/Blood Notes.app/Contents/MacOS/blood-notes`). Returns `None` for dev/cargo binaries.
pub fn detect_running_macos_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    detect_macos_app_bundle_from_exe(&exe)
}

pub fn detect_macos_app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension()?.to_str()? != "app" {
        return None;
    }
    // Never attempt to overwrite an app running directly from a mounted read-only DMG.
    if app_dir.starts_with("/Volumes/") {
        return None;
    }
    Some(app_dir.to_path_buf())
}

fn update_cache_dir(version: &str) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME environment variable not set")?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("Caches")
        .join("Blood Notes")
        .join("updates")
        .join(format!("v{version}")))
}

fn stage_macos_update(tag: &str, version: &str) -> Result<PathBuf, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into();

    let sums_url = format!("{REPO_URL}/releases/download/{tag}/SHA256SUMS.txt");
    let sums_txt = agent
        .get(&sums_url)
        .header("User-Agent", &format!("BloodNotes/{CURRENT_VERSION}"))
        .call()
        .map_err(|e| format!("Failed to fetch SHA256SUMS: {e}"))?
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Failed to read SHA256SUMS: {e}"))?;

    let expected_hash = parse_sha256_for_asset(&sums_txt, MACOS_ZIP_ASSET)
        .ok_or_else(|| format!("SHA256SUMS missing entry for {MACOS_ZIP_ASSET}"))?;

    let stage_dir = update_cache_dir(version)?;
    let _ = std::fs::remove_dir_all(&stage_dir);
    std::fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed to create update staging directory: {e}"))?;

    let zip_path = stage_dir.join(MACOS_ZIP_ASSET);
    let zip_url = format!("{REPO_URL}/releases/download/{tag}/{MACOS_ZIP_ASSET}");
    let mut resp = agent
        .get(&zip_url)
        .header("User-Agent", &format!("BloodNotes/{CURRENT_VERSION}"))
        .call()
        .map_err(|e| format!("Failed to download update: {e}"))?;

    let mut file = std::fs::File::create(&zip_path)
        .map_err(|e| format!("Failed to create update zip file: {e}"))?;
    let mut reader = resp.body_mut().as_reader();
    let mut hasher = rune_sha::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| format!("Failed writing update zip: {e}"))?;
    }
    file.flush().map_err(|e| format!("Failed flushing zip: {e}"))?;
    drop(file);

    let digest = hasher.finalize();
    let actual_hash = rune_sha::hex_lower(&digest);
    if !rune_sha::constant_time_eq(actual_hash.as_bytes(), expected_hash.as_bytes()) {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err("Update checksum mismatch; aborted".to_string());
    }

    let extract_dir = stage_dir.join("extracted");
    std::fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Failed to create extract dir: {e}"))?;
    let status = std::process::Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip_path)
        .arg(&extract_dir)
        .status()
        .map_err(|e| format!("Failed to run ditto: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err("Failed to extract macOS update bundle".to_string());
    }
    let _ = std::fs::remove_file(&zip_path);

    let staged_app = extract_dir.join("Blood Notes.app");
    let exe_ok = staged_app
        .join("Contents")
        .join("MacOS")
        .join("blood-notes")
        .is_file();
    let lib_ok = staged_app
        .join("Contents")
        .join("MacOS")
        .join("libblood_notes_core.dylib")
        .is_file()
        || staged_app
            .join("Contents")
            .join("Frameworks")
            .join("libblood_notes_core.dylib")
            .is_file();
    if !exe_ok || !lib_ok {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err("Extracted update bundle is incomplete".to_string());
    }
    let _ = std::process::Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staged_app)
        .status();

    Ok(staged_app)
}

/// Spawns a detached helper process that waits for this PID to exit, atomically swaps
/// `staged_app` into the running `.app` bundle path (with rollback on failure), and optionally
/// relaunches the updated app.
pub fn spawn_macos_bundle_swap(staged_app: &Path, relaunch: bool) -> Result<(), String> {
    let target_app = detect_running_macos_app_bundle()
        .ok_or_else(|| "Not running inside a packaged macOS .app bundle".to_string())?;
    if !staged_app.is_dir() {
        return Err("Staged update bundle no longer exists".to_string());
    }
    let pid = std::process::id().to_string();
    let relaunch_flag = if relaunch { "1" } else { "0" };
    let script = r#"
pid="$1"
target="$2"
staged="$3"
relaunch="$4"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
backup="${target}.bak.$$"
stage_root="$(dirname "$(dirname "$staged")")"
if mv "$target" "$backup" && mv "$staged" "$target"; then
  rm -rf "$backup" "$stage_root"
  /usr/bin/xattr -dr com.apple.quarantine "$target" 2>/dev/null || true
  if [ "$relaunch" = "1" ]; then
    /usr/bin/open -n -a "$target"
  fi
else
  if [ -d "$backup" ] && [ ! -d "$target" ]; then
    mv "$backup" "$target"
  fi
fi
"#;
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("blood-notes-updater")
        .arg(pid)
        .arg(&target_app)
        .arg(staged_app)
        .arg(relaunch_flag)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn update installer: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_and_tag_parsing_work() {
        assert_eq!(
            parse_tag_from_release_url(
                "https://github.com/pmkwilliams/blood-notes/releases/tag/v0.1.8"
            ),
            Some("v0.1.8".to_string())
        );
        assert_eq!(
            parse_tag_from_release_url(
                "https://github.com/pmkwilliams/blood-notes/releases/tag/v0.2.0/"
            ),
            Some("v0.2.0".to_string())
        );
        assert!(is_newer_version("0.1.8", "0.1.7"));
        assert!(is_newer_version("v0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.7", "0.1.7"));
        assert!(!is_newer_version("0.1.6", "0.1.7"));
    }

    #[test]
    fn sha256sums_parser_and_macos_bundle_detector_work() {
        let sums = "\
4d99055c3a3566f8ff46acf7323a728387e499c22d1b8d73b30e8d6261864096  Blood-Notes-macos-arm64.app.zip
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  Blood-Notes-android-arm64.apk
";
        assert_eq!(
            parse_sha256_for_asset(sums, MACOS_ZIP_ASSET).as_deref(),
            Some("4d99055c3a3566f8ff46acf7323a728387e499c22d1b8d73b30e8d6261864096")
        );
        assert!(parse_sha256_for_asset(sums, "missing.zip").is_none());

        assert_eq!(
            detect_macos_app_bundle_from_exe(Path::new(
                "/Applications/Blood Notes.app/Contents/MacOS/blood-notes"
            )),
            Some(PathBuf::from("/Applications/Blood Notes.app"))
        );
        assert_eq!(
            detect_macos_app_bundle_from_exe(Path::new("/tmp/target/debug/blood-notes")),
            None
        );
    }
}
