//! In-app updates from GitHub Releases (Tauri's updater: signed packages, `latest.json` manifest).
//!
//! Fully automatic (when auto-update is on): Murmur checks 20 s after launch and then every hour,
//! downloads a new version quietly, and installs it by itself as soon as Murmur is idle (no
//! dictation running or in the last 2 minutes, settings window closed or unused for 10 minutes), then
//! reopens in the menu bar. "Restart to update" and quitting install it sooner. Releases are signed with the same
//! certificate, so macOS keeps Murmur's permissions across the update.

use parking_lot::Mutex;
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Serialize, Clone, Default)]
pub struct Status {
    /// "idle" | "checking" | "downloading" | "ready" | "current" | "error"
    pub state: &'static str,
    /// The new version, when one was found.
    pub version: Option<String>,
    /// Download progress 0–100 while downloading.
    pub progress: Option<u8>,
    pub notes: Option<String>,
    pub error: Option<String>,
}

static STATUS: Mutex<Status> = Mutex::new(Status { state: "idle", version: None, progress: None, notes: None, error: None });
static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);
static BUSY: Mutex<()> = Mutex::new(());

pub fn status() -> Status {
    STATUS.lock().clone()
}

fn set(app: &AppHandle, st: Status) {
    *STATUS.lock() = st.clone();
    let _ = app.emit("update", st);
}

pub fn is_ready() -> bool {
    READY.lock().is_some()
}

const CHECK_EVERY: Duration = Duration::from_secs(3600);

/// Background loop: first check 20 s after launch, then hourly; once an update is downloaded,
/// install it the first time `idle()` says Murmur isn't being used.
pub fn start(app: AppHandle, enabled: impl Fn() -> bool + Send + 'static, idle: impl Fn() -> bool + Send + 'static) {
    std::thread::Builder::new()
        .name("murmur-updater".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(20));
            let mut next_check = std::time::Instant::now();
            loop {
                if enabled() {
                    if !is_ready() && std::time::Instant::now() >= next_check {
                        check(&app);
                        next_check = std::time::Instant::now() + CHECK_EVERY;
                    }
                    if is_ready() && idle() {
                        crate::report("update_auto_install", serde_json::json!(status().version));
                        if let Err(e) = install_and_restart(&app) {
                            crate::report("update_error", serde_json::json!(e));
                            set(&app, Status { state: "error", error: Some(e), ..Default::default() });
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        })
        .ok();
}

/// Checks for a new version and downloads it. Blocking; safe to call from any thread.
pub fn check(app: &AppHandle) -> Status {
    let Some(_g) = BUSY.try_lock() else { return status() };
    if is_ready() {
        return status();
    }
    set(app, Status { state: "checking", ..Default::default() });
    let res = tauri::async_runtime::block_on(async {
        let Some(update) = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())? else {
            return Ok::<_, String>(None);
        };
        let version = update.version.clone();
        let notes = update.body.clone();
        set(app, Status { state: "downloading", version: Some(version.clone()), progress: Some(0), notes: notes.clone(), error: None });
        let (mut got, app2, v2, n2) = (0usize, app.clone(), version.clone(), notes.clone());
        let mut last = 0u8;
        let bytes = update
            .download(
                move |chunk, total| {
                    got += chunk;
                    if let Some(t) = total.filter(|t| *t > 0) {
                        let p = ((got as u64 * 100) / t).min(100) as u8;
                        if p >= last + 5 {
                            last = p;
                            set(&app2, Status { state: "downloading", version: Some(v2.clone()), progress: Some(p), notes: n2.clone(), error: None });
                        }
                    }
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(Some((update, bytes, version, notes)))
    });
    let st = match res {
        Ok(Some((update, bytes, version, notes))) => {
            *READY.lock() = Some((update, bytes));
            crate::report("update_ready", serde_json::json!({"version": version}));
            Status { state: "ready", version: Some(version), progress: Some(100), notes, error: None }
        }
        Ok(None) => Status { state: "current", ..Default::default() },
        Err(e) => {
            crate::report("update_error", serde_json::json!(e));
            Status { state: "error", error: Some(friendly(&e)), ..Default::default() }
        }
    };
    set(app, st.clone());
    st
}

fn friendly(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("signature") {
        "The update's signature didn't match, so it wasn't installed.".into()
    } else if l.contains("network") || l.contains("dns") || l.contains("connect") || l.contains("timed out") || l.contains("request") {
        "Couldn't reach GitHub to check for updates.".into()
    } else {
        format!("Update check failed: {e}")
    }
}

/// Installs the downloaded update and restarts Murmur. Returns false when nothing is downloaded.
pub fn install_and_restart(app: &AppHandle) -> Result<bool, String> {
    let Some((update, bytes)) = READY.lock().take() else { return Ok(false) };
    crate::report("update_install", serde_json::json!({"version": update.version}));
    // free the speech model first (whisper.cpp's Metal backend aborts if it's alive at exit)
    crate::local_stt::shutdown();
    update.install(bytes).map_err(|e| format!("Couldn't install the update: {e}"))?;
    // Windows never gets here: the installer closes Murmur and reopens it when it's done
    relaunch(app);
}

/// Reopens Murmur after an update. macOS: a detached helper waits until this process has fully
/// exited, then opens the app in the background (opening it while we're still running would hit
/// the single-instance check, and the new copy would quit). The first launch after an update
/// stays in the menu bar either way.
fn relaunch(app: &AppHandle) -> ! {
    #[cfg(target_os = "macos")]
    {
        let bundle = std::env::current_exe().ok().and_then(|p| p.ancestors().nth(3).map(|b| b.to_path_buf()));
        if let Some(bundle) = bundle.filter(|b| b.extension().is_some_and(|e| e == "app")) {
            let spawned = std::process::Command::new("/bin/sh")
                .args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open -g \"$2\" --args --background", "murmur-relaunch"])
                .arg(std::process::id().to_string())
                .arg(&bundle)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if spawned.is_ok() {
                app.exit(0);
                // app.exit returns once the event loop is told to stop; don't fall through
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
    app.restart()
}

/// Quitting with an update downloaded: install it so the next launch is the new version.
pub fn install_on_quit() {
    if let Some((update, bytes)) = READY.lock().take() {
        crate::report("update_install_on_quit", serde_json::json!({"version": update.version}));
        crate::local_stt::shutdown();
        // Windows: the installer reopens Murmur afterwards unless told not to, and this is a quit
        let _ = update.restart_after_install(false).install(bytes);
    }
}
