//! Murmur: hold a shortcut, speak, and polished text appears wherever you're typing.
//!
//! Flow: shortcut down → mic + AI helper warm up → shortcut up (or tap again in hands-free
//! mode) → Whisper transcribes on-device → Claude / ChatGPT rewrites → pasted into the
//! focused app. Esc cancels.

pub mod apps;
pub mod audio;
pub mod chatgpt_stt;
pub mod cli;
pub mod local_stt;
pub mod llm;
pub mod paste;
pub mod perms;
pub mod selection;
pub mod settings;
pub mod setup;
pub mod stt;
pub mod updater;
pub mod vad;
pub mod wake;

use parking_lot::Mutex;
use serde::Serialize;
use settings::{HistoryItem, Settings};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, ShortcutState};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Idle,
    Holding,
    HandsFree,
    Processing,
}

struct Session {
    rec: audio::Recording,
    pending: Result<llm::Pending, String>,
    /// Windows: the OS recognizer's own live session (macOS transcribes the recording instead).
    live: Option<Result<stt::Live, String>>,
    started: Instant,
    /// App in front when the dictation began, and the writing style chosen for it.
    app: apps::Frontmost,
    style: String,
    /// Text that was selected when the shortcut was pressed: the speech says how to change it.
    selection: Option<String>,
    /// Settings as they were at the press (style already chosen): the rewriter was started with
    /// them, so transcribing and delivering use the same ones even if settings change mid-take.
    settings: Settings,
}

pub struct Core {
    settings: Mutex<Settings>,
    /// Name of the app the current dictation goes into (for history).
    last_app: Mutex<String>,
    /// When Murmur was last used (a dictation started or finished): updates wait for a quiet moment.
    last_active: Mutex<Instant>,
    mode: Mutex<Mode>,
    /// Bumped by every dictation and by the stop button: a pipeline whose number is no longer
    /// current was stopped, and must not show anything, paste anything or reset the mode.
    run: std::sync::atomic::AtomicU64,
    session: Mutex<Option<Session>>,
    history: Mutex<Vec<HistoryItem>>,
    registered: Mutex<Option<String>>,
    vibrancy: Mutex<bool>,
    /// Self-test: recorded audio used instead of the microphone.
    test_audio: Mutex<Option<(Vec<f32>, u32)>>,
}

type CoreRef<'a> = State<'a, Arc<Core>>;

fn settings_path() -> PathBuf {
    settings::config_dir().join("settings.json")
}
fn history_path() -> PathBuf {
    settings::data_dir().join("history.json")
}
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

#[derive(Serialize, Clone)]
struct Phase {
    phase: &'static str,
    text: Option<String>,
    detail: Option<String>,
    hands_free: bool,
}

/// Bumped on every phase change; a scheduled dismiss only fires if nothing newer was shown.
static PHASE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn emit_phase(app: &AppHandle, phase: &'static str, text: Option<String>, detail: Option<String>, hands_free: bool) {
    let seq = PHASE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    // Final states get a dismiss from Rust: the overlay's own JS timers can be throttled by
    // macOS while its web view is in the background, which left the pill stuck on screen.
    let linger_ms = match (phase, detail.as_deref()) {
        ("done", Some("copied")) => Some(5_800),
        ("done", Some(_)) | ("error", _) => Some(4_600),
        ("done", None) => Some(1_900),
        ("idle", Some(_)) => Some(1_500),
        _ => None,
    };
    if let Some(ms) = linger_ms {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            if PHASE_SEQ.load(std::sync::atomic::Ordering::SeqCst) == seq {
                let _ = app.emit_to("overlay", "dismiss", ());
            }
        });
    }
    // the pill is click-through except while there is something to stop
    let active = matches!(phase, "listening" | "transcribing" | "rewriting");
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.set_ignore_cursor_events(!active);
    }
    if let Some(item) = DICTATE_ITEM.get() {
        let _ = item.set_text(if active { "Stop Dictation" } else { "Start Dictation" });
    }
    let _ = app.emit("phase", Phase { phase, text, detail, hands_free });
}

/// The tray's Start/Stop Dictation item (its label follows the phase).
static DICTATE_ITEM: std::sync::OnceLock<MenuItem<tauri::Wry>> = std::sync::OnceLock::new();
/// The tray's Prompt Mode check (kept in step when the style changes in the settings window).
static PROMPT_ITEM: std::sync::OnceLock<CheckMenuItem<tauri::Wry>> = std::sync::OnceLock::new();

fn run_id(c: &Core) -> u64 {
    c.run.load(std::sync::atomic::Ordering::SeqCst)
}

/// The stop button (overlay, tray, Esc while processing): ends listening at once and processes
/// what was said; while transcribing/rewriting, abandons the result so nothing is pasted.
fn stop(app: &AppHandle) {
    let c = core(app);
    let m = *c.mode.lock();
    report("stop", serde_json::json!({"mode": format!("{m:?}")}));
    match m {
        Mode::Holding | Mode::HandsFree => finish(app, &c),
        Mode::Processing => abort(app, &c),
        Mode::Idle => {}
    }
}

fn abort(app: &AppHandle, c: &Arc<Core>) {
    {
        let mut m = c.mode.lock();
        if *m != Mode::Processing {
            return;
        }
        c.run.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *m = Mode::Idle;
    }
    let _ = app.global_shortcut().unregister("Escape");
    emit_phase(app, "idle", None, Some("Stopped".into()), false);
}

#[tauri::command]
fn stop_dictation(app: AppHandle) {
    stop(&app);
}

// ───────────────────────────── dictation state machine ─────────────────────────────

fn core(app: &AppHandle) -> Arc<Core> {
    app.state::<Arc<Core>>().inner().clone()
}

fn on_press(app: &AppHandle) {
    let c = core(app);
    let mut m = c.mode.lock();
    match *m {
        Mode::Idle => {
            *m = Mode::Holding;
            drop(m);
            begin(app, &c, false, false);
        }
        Mode::HandsFree => {
            drop(m);
            finish(app, &c);
        }
        _ => {}
    }
}

fn on_release(app: &AppHandle) {
    let c = core(app);
    let mut m = c.mode.lock();
    if *m != Mode::Holding {
        return;
    }
    let held = c.session.lock().as_ref().map(|s| s.started.elapsed()).unwrap_or_default();
    if held < Duration::from_millis(300) {
        // a quick tap = hands-free: keep listening until the shortcut is pressed again
        *m = Mode::HandsFree;
        drop(m);
        emit_phase(app, "listening", None, None, true);
    } else {
        drop(m);
        finish(app, &c);
    }
}

/// Voice editing reads the selected text only when it is on and an AI can do the edit.
fn reads_selection(s: &Settings) -> bool {
    s.voice_edit && s.provider != "off"
}

/// `from_wake`: started by the wake word, i.e. someone talking live: a shorter pause ends the take.
fn begin(app: &AppHandle, c: &Arc<Core>, hands_free: bool, from_wake: bool) {
    *c.last_active.lock() = Instant::now();
    c.run.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut s = c.settings.lock().clone();
    // the app the text will go into decides the style (before the rewriter warms up with it)
    let front = apps::frontmost();
    s.style = apps::style_for(&s, &front);
    // Selected text + shortcut = voice editing ("make this shorter"). Read it now, while that app
    // still has focus and the selection is what the user is looking at.
    let selection = if reads_selection(&s) && paste::accessibility_ok() { selection::selected_text() } else { None };
    if selection.is_some() {
        s.style = "edit".into();
    }
    if c.test_audio.lock().is_none() {
        // Permissions are only ever requested from the setup window, after explaining them,
        // so a key press with something missing opens setup instead of a surprise prompt.
        let p = perms::check();
        let missing = if p.mic != "granted" && p.mic != "unknown" {
            Some("Murmur needs the microphone. Finish setup in the Murmur window.")
        } else if p.speech != "granted" {
            Some("Murmur needs speech recognition. Finish setup in the Murmur window.")
        } else {
            None
        };
        if let Some(msg) = missing {
            *c.mode.lock() = Mode::Idle;
            emit_phase(app, "error", None, Some(msg.into()), false);
            show_main(app, Some("setup"));
            return;
        }
    }
    report("press", serde_json::json!({"provider": s.provider, "voice": stt::engine_for(&s), "accessibility": paste::accessibility_ok()}));
    position_overlay(app);
    if s.sounds {
        audio::blip(audio::Blip::Start);
    }
    let (a2, c2) = (app.clone(), c.clone());
    // live conversation (a chat app, or started by voice): end the take after a short pause
    let live = from_wake || apps::context_of(&front) == Some("chat");
    let pause_ms = if live { s.end_pause_ms.min(settings::LIVE_PAUSE_MS) } else { s.end_pause_ms };
    let vad = Arc::new(Mutex::new((audio::EndOfSpeech::with_pause(pause_ms as f32), Instant::now())));
    let on_level = move |level: f32| {
        let _ = a2.emit_to("overlay", "level", level);
        let mut v = vad.lock();
        let dt = v.1.elapsed().as_secs_f32() * 1000.0;
        v.1 = Instant::now();
        // Hands-free: stop by itself once you've spoken and then paused. (The clock above keeps
        // running while the shortcut is held, so a tap that turns hands-free starts with a sane dt.)
        if *c2.mode.lock() != Mode::HandsFree {
            return;
        }
        let trigger = v.0.push(level, dt);
        if let Some(spoke) = trigger {
            let (a3, c3) = (a2.clone(), c2.clone());
            std::thread::spawn(move || {
                report("auto_stop", serde_json::json!({"spoke": spoke}));
                if spoke {
                    finish(&a3, &c3)
                } else {
                    cancel_with(&a3, "No speech heard. Check Murmur's microphone permission.")
                }
            });
        }
    };
    let rec = match c.test_audio.lock().clone() {
        Some((samples, rate)) => audio::Recording::replay(samples, rate, on_level),
        None => audio::Recording::start(on_level),
    };
    emit_phase(app, "listening", None, None, hands_free);
    if std::env::var_os("MURMUR_SELFTEST").is_none() {
        let _ = app.global_shortcut().register("Escape");
    }
    // Warm up the rewriter now so its startup overlaps with speaking.
    let pending = llm::Pending::start(&s);
    // OpenAI speech needs no live OS session (on Windows that would also send audio to Microsoft)
    let live = if stt::uses_own_audio(&s) {
        if stt::engine_for(&s) == "chatgpt" {
            chatgpt_stt::warm_up();
        }
        None
    } else {
        stt::start_live(&s.language, &s.dictionary)
    };
    // the log gets the selection's length only, never its text
    report("target_app", serde_json::json!({"context": apps::context_of(&front), "style": s.style, "pause_ms": pause_ms, "selection_chars": selection.as_ref().map(|t| t.chars().count())}));
    *c.session.lock() = Some(Session { rec, pending, live, started: Instant::now(), style: s.style.clone(), app: front, selection, settings: s });
}

fn finish(app: &AppHandle, c: &Arc<Core>) {
    report("release", serde_json::json!(null));
    {
        let mut m = c.mode.lock();
        if !matches!(*m, Mode::Holding | Mode::HandsFree) {
            return;
        }
        *m = Mode::Processing;
    }
    let Some(sess) = c.session.lock().take() else {
        *c.mode.lock() = Mode::Idle;
        let _ = app.global_shortcut().unregister("Escape");
        return;
    };
    // Esc stays registered while processing: it (or the stop button) abandons the result
    let (app, c) = (app.clone(), c.clone());
    let run = run_id(&c);
    std::thread::spawn(move || {
        pipeline(&app, &c, sess, run);
        let mut m = c.mode.lock();
        if run_id(&c) == run {
            *m = Mode::Idle;
            drop(m);
            let _ = app.global_shortcut().unregister("Escape");
        }
    });
}

fn cancel(app: &AppHandle) {
    cancel_with(app, "Cancelled");
}

fn cancel_with(app: &AppHandle, msg: &str) {
    let c = core(app);
    {
        let mut m = c.mode.lock();
        if !matches!(*m, Mode::Holding | Mode::HandsFree) {
            return;
        }
        *m = Mode::Idle;
    }
    let _ = app.global_shortcut().unregister("Escape");
    report("cancel", serde_json::json!(null));
    if let Some(sess) = c.session.lock().take() {
        drop(sess.rec);
        if let Some(Ok(l)) = sess.live {
            std::thread::spawn(move || l.cancel());
        }
        if let Ok(p) = sess.pending {
            std::thread::spawn(move || p.cancel());
        }
    }
    emit_phase(app, "idle", None, Some(msg.into()), false);
}

fn pipeline(app: &AppHandle, c: &Arc<Core>, sess: Session, run: u64) {
    let mut s = sess.settings.clone();
    s.style = sess.style.clone();
    *c.last_app.lock() = sess.app.name.clone();
    if s.sounds {
        audio::blip(audio::Blip::Stop);
    }
    let t0 = Instant::now();
    let Session { rec, pending, live, selection, .. } = sess;
    let fail = |msg: String, pending: Result<llm::Pending, String>| {
        report("error", serde_json::json!(msg));
        if let Ok(p) = pending {
            p.cancel();
        }
        if s.sounds {
            audio::blip(audio::Blip::Error);
        }
        emit_phase(app, "error", None, Some(msg), false);
    };

    let audio = match rec.finish() {
        Ok(a) => a,
        Err(e) => return fail(e, pending),
    };
    if run_id(c) != run {
        return; // stopped
    }
    let seconds = audio.len() as f32 / 16_000.0;
    let peak = audio.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    report("audio", serde_json::json!({"seconds": seconds, "peak": peak, "speech": audio::has_speech(&audio), "device": *audio::LAST_DEVICE.lock()}));
    if !audio::has_speech(&audio) {
        if let Ok(p) = pending {
            p.cancel();
        }
        if let Some(Ok(l)) = live {
            l.cancel();
        }
        emit_phase(app, "idle", None, Some("Didn't catch that".into()), false);
        return;
    }
    emit_phase(app, "transcribing", None, None, false);
    let t_stt = Instant::now();
    let (heard, engine) = stt::dictate(live, &audio, &s);
    report("stt", serde_json::json!({"ms": t_stt.elapsed().as_millis() as u64, "ok": heard.is_ok(), "engine": engine}));
    if run_id(c) != run {
        if let Ok(p) = pending {
            p.cancel();
        }
        return; // stopped while transcribing
    }
    let raw = match heard {
        Ok(t) => llm::apply_voice_commands(&t),
        Err(e) => return fail(e, pending),
    };
    if raw.is_empty() {
        if let Ok(p) = pending {
            p.cancel();
        }
        emit_phase(app, "idle", None, Some("Didn't catch that".into()), false);
        return;
    }

    deliver(app, c, &s, raw, pending, seconds, t0, selection, run);
}

/// Rewrites `raw` (if an AI is set up), types/copies the result, and records it in history.
/// With a `selection`, `raw` is an instruction for it and the result replaces the selected text.
#[allow(clippy::too_many_arguments)]
fn deliver(app: &AppHandle, c: &Arc<Core>, s: &Settings, raw: String, pending: Result<llm::Pending, String>, seconds: f32, t0: Instant, selection: Option<String>, run: u64) {
    let mut warning = None;
    let mut used = s.provider.clone();
    if let Some(sel) = selection {
        // Editing: never fall back to typing the instruction over the selection. If the AI can't
        // answer, leave the selected text exactly as it was and say why.
        let label = llm::provider_label(&s.provider);
        let edited = pending.and_then(|p| {
            emit_phase(app, "rewriting", Some(raw.clone()), Some(format!("edit:{label}")), false);
            p.finish_with(&raw, &llm::edit_message(&sel, &raw))
        });
        match edited.map(|t| llm::scrub(&t, &format!("{sel}\n{raw}"))) {
            Ok(t) if !t.trim().is_empty() => {
                let prov = s.provider.clone();
                std::thread::spawn(move || setup::mark_verified(&prov, account_for(&prov)));
                return type_and_record(app, c, s, raw, t, used, None, seconds, t0, run);
            }
            Ok(_) => warning = Some("The AI returned nothing, so the selection wasn't changed.".to_string()),
            Err(e) => {
                if setup::is_auth_error(&e) {
                    setup::clear_verified(&s.provider);
                }
                warning = Some(format!("Couldn't edit the selection: {e}"));
            }
        }
        if run_id(c) != run {
            return;
        }
        report("error", serde_json::json!(warning));
        if s.sounds {
            audio::blip(audio::Blip::Error);
        }
        emit_phase(app, "error", None, warning, false);
        *c.last_active.lock() = Instant::now();
        return;
    }
    let text = match pending {
        Ok(p) if p.is_off() => {
            used = "off".into();
            raw.clone()
        }
        Ok(p) => match llm::trivial_for(&raw, &s.style) {
            Some(t) => {
                p.cancel();
                t
            }
            None => {
                emit_phase(app, "rewriting", Some(raw.clone()), Some(if s.style == "prompt" { format!("prompt:{}", llm::provider_label(&s.provider)) } else { llm::provider_label(&s.provider).into() }), false);
                p.finish_with(&raw, &llm::message_for(&s.style, &raw)).map(|t| llm::scrub(&t, &raw)).map(|t| {
                    // Prompt Mode with questions off, or "no questions" said aloud: no question line, whatever the model wrote
                    if s.style == "prompt" && (!s.prompt_questions || llm::forbids_questions(&raw)) { llm::strip_questions(&t) } else { t }
                }).inspect(|_| {
                    let prov = s.provider.clone();
                    std::thread::spawn(move || setup::mark_verified(&prov, account_for(&prov)));
                }).unwrap_or_else(|e| {
                    if setup::is_auth_error(&e) {
                        setup::clear_verified(&s.provider);
                    }
                    warning = Some(e);
                    used = "off".into();
                    raw.clone()
                })
            }
        },
        Err(e) => {
            warning = Some(e);
            used = "off".into();
            raw.clone()
        }
    };

    type_and_record(app, c, s, raw, text, used, warning, seconds, t0, run);
}

/// Types (or copies) the final text into the app in front and adds it to history.
#[allow(clippy::too_many_arguments)]
fn type_and_record(app: &AppHandle, c: &Arc<Core>, s: &Settings, raw: String, text: String, used: String, mut warning: Option<String>, seconds: f32, t0: Instant, run: u64) {
    if run_id(c) != run {
        report("result", serde_json::json!({"stopped": true}));
        return; // the stop button was pressed while this was being written: paste nothing
    }
    let mut copied = false;
    let selftest_no_paste = std::env::var_os("MURMUR_SELFTEST").is_some() && std::env::var_os("MURMUR_SELFTEST_PASTE").is_none();
    if selftest_no_paste {
        // self-test: don't type into whatever app happens to be focused
    } else if paste::accessibility_ok() && {
        let f = paste::focused_accepts_text();
        report("focus", serde_json::json!({"accepts_text": f}));
        f == Some(false)
    } {
        // nowhere to type (desktop, a button, nothing focused): don't fire a paste into nothing,
        // just leave the dictation on the clipboard and say so
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.clone()));
        copied = true;
    } else if paste::accessibility_ok() {
        if let Err(e) = paste::paste(&text, s.restore_clipboard) {
            let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.clone()));
            warning = Some(format!("Couldn't paste ({e}). It's on your clipboard."));
        }
    } else {
        // no paste permission: hand the rephrased text over via the clipboard instead
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.clone()));
        copied = true;
    }
    // the always-on log keeps counts only; the dictated words go out only in self-test runs (MURMUR_REPORT)
    // "provider" is what produced the text ("off" = raw words); "configured" is what was asked for
    let mut data = serde_json::json!({"ms": t0.elapsed().as_millis() as u64, "warning": warning, "provider": used, "configured": s.provider, "copied": copied,
        "raw_words": raw.split_whitespace().count(), "text_words": text.split_whitespace().count()});
    if std::env::var_os("MURMUR_REPORT").is_some() {
        data["raw"] = raw.clone().into();
        data["text"] = text.clone().into();
    }
    report("result", data);
    let detail = if copied && warning.is_none() { Some("copied".to_string()) } else { warning };
    emit_phase(app, "done", Some(text.clone()), detail, false);

    *c.last_active.lock() = Instant::now();
    let item = HistoryItem { ts: now_ms(), raw, text, provider: used, seconds, ms: t0.elapsed().as_millis() as u64, app: c.last_app.lock().clone(), style: s.style.clone() };
    let mut h = c.history.lock();
    h.insert(0, item);
    h.truncate(500);
    settings::save(&history_path(), &*h);
    drop(h);
    let _ = app.emit("history-changed", ());
}

// ───────────────────────────── wake word ─────────────────────────────

/// Runs for the life of the app. While the wake word is on (and a voice model is installed),
/// keeps a mic stream open, cuts it into short utterances and checks each one on-device.
fn wake_loop(app: AppHandle, c: Arc<Core>) {
    let mut announced = false;
    loop {
        let s = c.settings.lock().clone();
        // macOS checks clips with the bundled model (or Apple's on-device recognizer); Windows uses
        // its offline phrase recognizer
        let local_wake = wake_uses_local(&s.language, cfg!(target_os = "macos"), local_stt::ready());
        if !s.wake_word || !(local_wake || stt::system_status().ready) || !matches!(perms::check().mic, "granted" | "unknown") {
            announced = false;
            std::thread::sleep(Duration::from_millis(700));
            continue;
        }
        if !announced {
            report("wake", serde_json::json!({"listening": true, "phrase": s.wake_phrase}));
            announced = true;
        }
        #[cfg(windows)]
        {
            // Windows' offline phrase recognizer listens for the wake phrase itself.
            let (c2, app2, phrase) = (c.clone(), app.clone(), s.wake_phrase.clone());
            let stop = {
                let (c3, phrase, lang) = (c.clone(), phrase.clone(), s.language.clone());
                move || {
                    let s = c3.settings.lock();
                    !s.wake_word || s.wake_phrase != phrase || s.language != lang
                }
            };
            let res = stt::listen_for_phrase(&phrase, &s.language, stop, move || {
                report("wake_hit", serde_json::json!({"with_command": false}));
                if !claim_wake(&c2, "") {
                    return;
                }
                let (a, c) = (app2.clone(), c2.clone());
                std::thread::spawn(move || on_wake(&a, &c, String::new()));
            });
            if let Err(e) = res {
                report("error", serde_json::json!(format!("wake word: {e}")));
                std::thread::sleep(Duration::from_secs(5));
            }
            continue;
        }
        #[allow(unreachable_code)]
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut seg = wake::Segmenter::new();
        let (app2, c2, stop2, lang) = (app.clone(), c.clone(), stop.clone(), s.language.clone());
        let res = audio::stream_mic(stop.clone(), move |chunk| {
            let s = c2.settings.lock().clone();
            // turned off, or a new language (which may need the other recognizer): start over
            if !s.wake_word || s.language != lang {
                stop2.store(true, std::sync::atomic::Ordering::SeqCst);
                return;
            }
            if *c2.mode.lock() != Mode::Idle {
                seg.reset(); // a dictation is running; don't listen to it
                return;
            }
            for clip in seg.push(chunk) {
                // only the wake check runs here: nothing is logged or sent unless it matches
                let vocab = std::slice::from_ref(&s.wake_phrase);
                let t0 = Instant::now();
                // one decoding pass per speech burst (no retries): bounded cost for room noise and TV
                let heard = if local_wake { local_stt::transcribe_wake(&clip, vocab) } else { stt::transcribe_private(&clip, &s.language, vocab) };
                let hit = heard.ok().and_then(|t| wake::match_wake(&t, &s.wake_phrase));
                // diagnostics without content: clip length, cost and whether it matched, never the words
                report("wake_clip", serde_json::json!({"seconds": clip.len() as f32 / 16_000.0, "matched": hit.is_some(), "ms": t0.elapsed().as_millis() as u64}));
                if let Some(rest) = hit {
                    report("wake_hit", serde_json::json!({"with_command": !rest.is_empty()}));
                    // the rewrite can take seconds: run it off the mic thread so the stream keeps draining
                    if claim_wake(&c2, &rest) {
                        let (a, c) = (app2.clone(), c2.clone());
                        std::thread::spawn(move || on_wake(&a, &c, rest));
                    }
                    seg.reset();
                    break;
                }
            }
        });
        if let Err(e) = res {
            report("error", serde_json::json!(format!("wake word: {e}")));
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}

/// Which recognizer checks wake-word clips: the bundled English model on macOS when it fits the
/// language, otherwise the OS recognizer (Apple's on-device one, or Windows' phrase recognizer).
fn wake_uses_local(language: &str, macos: bool, local_ready: bool) -> bool {
    macos && local_ready && matches!(language, "en" | "auto" | "")
}

/// Moves Idle → Processing (a spoken command) or Idle → HandsFree (just the phrase) right away, on
/// the wake thread, so a second clip can't start another dictation. False if one is running.
fn claim_wake(c: &Core, rest: &str) -> bool {
    let mut m = c.mode.lock();
    if *m != Mode::Idle {
        return false;
    }
    *m = if rest.split_whitespace().count() >= 2 { Mode::Processing } else { Mode::HandsFree };
    true
}

/// Runs after `claim_wake` succeeded.
fn on_wake(app: &AppHandle, c: &Arc<Core>, rest: String) {
    if rest.split_whitespace().count() >= 2 {
        // "Hey Murmur, tell John I'm late" → rewrite and type the command right away
        let run = c.run.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        position_overlay(app);
        let mut s = c.settings.lock().clone();
        let front = apps::frontmost();
        s.style = apps::style_for(&s, &front);
        *c.last_app.lock() = front.name.clone();
        if s.sounds {
            audio::blip(audio::Blip::Stop);
        }
        let _ = app.global_shortcut().register("Escape");
        let raw = llm::apply_voice_commands(&rest);
        let pending = llm::Pending::start(&s);
        deliver(app, c, &s, raw, pending, 0.0, Instant::now(), None, run);
        let mut m = c.mode.lock();
        if run_id(c) == run {
            *m = Mode::Idle;
            drop(m);
            let _ = app.global_shortcut().unregister("Escape");
        }
    } else {
        // just "Hey Murmur" → start listening hands-free (stops by itself after a short pause)
        begin(app, c, true, true);
    }
}

// ───────────────────────────── self-test ─────────────────────────────
//
// MURMUR_SELFTEST=clip.wav runs one full dictation with the clip standing in for the microphone,
// through the real windows, then exits. Findings are written as JSON lines to MURMUR_REPORT.

/// Diagnostic log: always written to the app log (~/Library/Logs/Murmur/murmur.log on macOS),
/// and also to MURMUR_REPORT during self-tests. Contains no audio, only what happened.
pub(crate) fn report(kind: &str, data: serde_json::Value) {
    let line = serde_json::json!({"t": now_ms(), "kind": kind, "data": data});
    let mut paths = vec![log_path()];
    if let Some(p) = std::env::var_os("MURMUR_REPORT") {
        paths.push(PathBuf::from(p));
    }
    for path in paths {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn log_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        dirs::home_dir().unwrap_or_default().join("Library/Logs/Murmur/murmur.log")
    } else {
        settings::data_dir().join("murmur.log")
    }
}

fn window_states(app: &AppHandle) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for label in ["main", "overlay"] {
        if let Some(w) = app.get_webview_window(label) {
            let pos = w.outer_position().ok();
            let size = w.outer_size().ok();
            out.insert(label.into(), serde_json::json!({
                "visible": w.is_visible().unwrap_or(false),
                "focused": w.is_focused().unwrap_or(false),
                "x": pos.map(|p| p.x), "y": pos.map(|p| p.y),
                "w": size.map(|s| s.width), "h": size.map(|s| s.height),
                "scale": w.scale_factor().unwrap_or(1.0),
            }));
        }
    }
    serde_json::Value::Object(out)
}

#[tauri::command]
fn ui_report(page: String, data: serde_json::Value) {
    report(&format!("ui:{page}"), data);
}

fn run_selftest(app: AppHandle, c: Arc<Core>, wav: String) {
    let (samples, rate) = match audio::read_wav(&wav) {
        Ok(x) => x,
        Err(e) => {
            report("error", serde_json::json!(format!("read wav: {e}")));
            return app.exit(2);
        }
    };
    let secs = samples.len() as f32 / rate as f32;
    if let Ok(p) = std::env::var("MURMUR_SELFTEST_PROVIDER") {
        c.settings.lock().provider = p;
    }
    if let Ok(st) = std::env::var("MURMUR_SELFTEST_STYLE") {
        c.settings.lock().style = st;
    }
    *c.test_audio.lock() = Some((samples, rate));
    std::thread::sleep(Duration::from_secs(3));
    report("windows:start", window_states(&app));
    on_press(&app);
    if std::env::var_os("MURMUR_SELFTEST_TAP").is_some() {
        // quick tap → hands-free; Murmur must stop by itself when the clip goes quiet
        std::thread::sleep(Duration::from_millis(120));
        on_release(&app);
        std::thread::sleep(Duration::from_secs_f32(secs.min(6.0) / 2.0));
        report("windows:listening", window_states(&app));
    } else {
        std::thread::sleep(Duration::from_secs_f32(secs.min(6.0) / 2.0));
        report("windows:listening", window_states(&app));
        std::thread::sleep(Duration::from_secs_f32(secs.min(6.0) / 2.0 + 0.3));
        on_release(&app);
    }
    let t = Instant::now();
    while *c.mode.lock() != Mode::Idle && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(20));
    }
    report("pipeline", serde_json::json!({"finished_ms": t.elapsed().as_millis() as u64, "mode": format!("{:?}", *c.mode.lock())}));
    std::thread::sleep(Duration::from_millis(900));
    report("windows:done", window_states(&app));
    std::thread::sleep(Duration::from_millis(2500));
    report("exit", serde_json::json!(null));
    app.exit(0);
}

// ───────────────────────────── windows ─────────────────────────────

/// Lets the pill float over other apps' full-screen Spaces and every desktop, without taking focus.
/// (tao's alwaysOnTop uses the floating level, which can't draw over full-screen apps.)
#[cfg(target_os = "macos")]
fn raise_overlay(w: &tauri::WebviewWindow) {
    use objc2::{msg_send, runtime::AnyObject};
    const CAN_JOIN_ALL_SPACES: usize = 1 << 0;
    const MOVE_TO_ACTIVE_SPACE: usize = 1 << 1;
    const MANAGED: usize = 1 << 2;
    const STATIONARY: usize = 1 << 4;
    const IGNORES_CYCLE: usize = 1 << 6;
    const FULLSCREEN_PRIMARY: usize = 1 << 7;
    const FULLSCREEN_AUXILIARY: usize = 1 << 8;
    const FULLSCREEN_NONE: usize = 1 << 9;
    // screen-saver level: what Electron uses for overlays that must show over full-screen apps
    const OVERLAY_LEVEL: isize = 1000;
    let w2 = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(ptr) = w2.ns_window() else { return };
        // SAFETY: Tauri owns this live NSWindow and we're on the main thread.
        let ns = unsafe { &*(ptr as *mut AnyObject) };
        unsafe {
            let cur: usize = msg_send![ns, collectionBehavior];
            let next = (cur & !(MOVE_TO_ACTIVE_SPACE | MANAGED | FULLSCREEN_PRIMARY | FULLSCREEN_NONE))
                | CAN_JOIN_ALL_SPACES
                | STATIONARY
                | IGNORES_CYCLE
                | FULLSCREEN_AUXILIARY;
            let _: () = msg_send![ns, setCollectionBehavior: next];
            let _: () = msg_send![ns, setLevel: OVERLAY_LEVEL];
            let _: () = msg_send![ns, setHidesOnDeactivate: false];
            let _: () = msg_send![ns, orderFrontRegardless];
        }
    });
}

/// Turns the pill's NSWindow into a non-activating NSPanel. macOS only lets this kind of window
/// (as used by Raycast, Loom, Wispr Flow) sit on top of other apps' native full-screen Spaces;
/// a plain NSWindow stays on the normal desktop no matter its level or collection behavior.
/// Done by giving the existing window an NSPanel subclass (no instance variables of its own).
#[cfg(target_os = "macos")]
fn make_panel(w: &tauri::WebviewWindow) {
    use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
    use objc2::{msg_send, sel};
    extern "C" {
        fn object_setClass(obj: *mut AnyObject, cls: *const AnyClass) -> *const AnyClass;
        fn object_getClass(obj: *const AnyObject) -> *const AnyClass;
        fn class_getInstanceSize(cls: *const AnyClass) -> usize;
    }
    extern "C" fn no(_: *mut AnyObject, _: Sel) -> Bool {
        Bool::NO
    }
    const NONACTIVATING_PANEL: usize = 1 << 7; // NSWindowStyleMaskNonactivatingPanel
    let w2 = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(ptr) = w2.ns_window() else { return };
        let ns = ptr as *mut AnyObject;
        let Some(panel_base) = AnyClass::get(c"NSPanel") else { return };
        let cls = AnyClass::get(c"MurmurOverlayPanel").unwrap_or_else(|| {
            let mut b = ClassBuilder::new(c"MurmurOverlayPanel", panel_base).expect("declare panel class");
            unsafe {
                b.add_method(sel!(canBecomeKeyWindow), no as extern "C" fn(*mut AnyObject, Sel) -> Bool);
                b.add_method(sel!(canBecomeMainWindow), no as extern "C" fn(*mut AnyObject, Sel) -> Bool);
            }
            b.register()
        });
        unsafe {
            // Only swap if the current window class keeps no extra per-instance data
            // (otherwise code reading it after the swap could crash).
            let current = object_getClass(ns);
            let (cur_size, panel_size) = (class_getInstanceSize(current), class_getInstanceSize(cls));
            if cur_size > panel_size {
                report("panel", serde_json::json!({"converted": false, "current_size": cur_size, "panel_size": panel_size}));
                return;
            }
            object_setClass(ns, cls);
            let style: usize = msg_send![&*ns, styleMask];
            let _: () = msg_send![&*ns, setStyleMask: style | NONACTIVATING_PANEL];
            let _: () = msg_send![&*ns, setFloatingPanel: true];
            let _: () = msg_send![&*ns, setBecomesKeyOnlyIfNeeded: true];
        }
        report("panel", serde_json::json!({"converted": true}));
    });
    raise_overlay(w);
}

/// Windows: keep the pill above other windows (incl. borderless full-screen apps like F11 browsers,
/// video players and slideshows), out of Alt-Tab, and never focused. tao rewrites the extended
/// style whenever a window flag changes, so this is re-applied every time the pill is shown.
#[cfg(windows)]
fn raise_overlay(w: &tauri::WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    let w2 = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(h) = w2.hwnd() else { return };
        let hwnd = h.0 as windows_sys::Win32::Foundation::HWND;
        unsafe {
            // read-modify-write keeps tao's WS_EX_LAYERED | WS_EX_TRANSPARENT (click-through)
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
        }
    });
}

#[cfg(not(any(target_os = "macos", windows)))]
fn raise_overlay(w: &tauri::WebviewWindow) {
    let _ = w.set_always_on_top(true);
}

fn position_overlay(app: &AppHandle) {
    let Some(w) = app.get_webview_window("overlay") else { return };
    let cursor = app.cursor_position().ok();
    let monitors = app.available_monitors().unwrap_or_default();
    let mon = cursor
        .and_then(|p| {
            monitors.iter().find(|m| {
                let (pos, sz) = (m.position(), m.size());
                p.x >= pos.x as f64 && p.x < pos.x as f64 + sz.width as f64 && p.y >= pos.y as f64 && p.y < pos.y as f64 + sz.height as f64
            })
        })
        .cloned()
        .or_else(|| app.primary_monitor().ok().flatten());
    let (Some(m), Ok(size)) = (mon, w.outer_size()) else { return };
    // work area = the monitor minus the taskbar (Windows) or Dock and menu bar (macOS), so the pill sits above it
    let wa = m.work_area();
    let (pos, sz, scale) = (&wa.position, &wa.size, m.scale_factor());
    let x = pos.x + (sz.width as i32 - size.width as i32) / 2;
    let y = pos.y + sz.height as i32 - size.height as i32 - (64.0 * scale) as i32;
    let _ = w.set_position(PhysicalPosition::new(x, y));
    raise_overlay(&w);
}

fn show_main(app: &AppHandle, section: Option<&str>) {
    // Stay an accessory (menu-bar) app even with this window open: macOS only lets accessory
    // apps put windows over other apps' full-screen Spaces, which the dictation pill needs.
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        if let Some(s) = section {
            let _ = w.emit("navigate", s);
        }
    }
}

// ───────────────────────────── commands ─────────────────────────────

#[tauri::command]
fn update_status() -> updater::Status {
    updater::status()
}

#[tauri::command]
async fn check_update(app: AppHandle) -> updater::Status {
    tauri::async_runtime::spawn_blocking(move || updater::check(&app)).await.unwrap_or_else(|_| updater::status())
}

/// Installs a downloaded update and restarts Murmur (refused mid-dictation).
#[tauri::command]
fn install_update(app: AppHandle, c: CoreRef) -> Result<(), String> {
    if *c.mode.lock() != Mode::Idle {
        return Err("Finish the dictation first.".into());
    }
    if !updater::is_ready() {
        return Err("No update has been downloaded yet.".into());
    }
    std::thread::spawn(move || {
        if let Err(e) = updater::install_and_restart(&app) {
            report("error", serde_json::json!(e));
        }
    });
    Ok(())
}

#[tauri::command]
fn get_state(c: CoreRef, app: AppHandle) -> serde_json::Value {
    serde_json::json!({
        "settings": *c.settings.lock(),
        "speech": stt::status(),
        "systemSpeech": stt::system_status(),
        "history": *c.history.lock(),
        "platform": std::env::consts::OS,
        "vibrancy": *c.vibrancy.lock(),
        "defaultShortcut": settings::default_shortcut(),
        "launchAtLogin": app.autolaunch().is_enabled().unwrap_or(false),
        "version": app.package_info().version.to_string(),
        "update": updater::status(),
        "contexts": apps::CONTEXTS.iter().map(|(id, label)| serde_json::json!({"id": id, "label": label, "default": apps::default_style(id)})).collect::<Vec<_>>(),
    })
}

#[tauri::command]
fn save_settings(app: AppHandle, c: CoreRef, new: Settings) -> Result<Settings, String> {
    // cleaned (trimmed, defaults for blanks, wake phrase and pause in range); sent back so the
    // settings page shows what is actually in use
    let new = new.normalized();
    let old = c.settings.lock().clone();
    if new.shortcut != old.shortcut {
        register_shortcut(&app, &c, &new.shortcut)?;
    }
    settings::save(&settings_path(), &new);
    stt::configure(&new);
    if let Some(item) = PROMPT_ITEM.get() {
        let _ = item.set_checked(new.style == "prompt");
    }
    *c.settings.lock() = new.clone();
    Ok(new)
}

fn register_shortcut(app: &AppHandle, c: &Core, accel: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let sc: tauri_plugin_global_shortcut::Shortcut = accel.parse().map_err(|e| format!("Invalid shortcut: {e}"))?;
    let prev = c.registered.lock().take();
    if let Some(p) = &prev {
        let _ = gs.unregister(p.as_str());
    }
    match gs.register(sc) {
        Ok(()) => {
            *c.registered.lock() = Some(accel.to_string());
            Ok(())
        }
        Err(e) => {
            // keep the shortcut that worked: a refused new one must not leave Murmur with none
            if let Some(p) = prev {
                if gs.register(p.as_str()).is_ok() {
                    *c.registered.lock() = Some(p);
                }
            }
            Err(format!("That shortcut is taken by another app ({e}). Try a different one."))
        }
    }
}

#[tauri::command]
async fn provider_status() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        let (claude, codex) = std::thread::scope(|s| {
            let a = s.spawn(|| cli::status("claude"));
            let b = s.spawn(|| cli::status("codex"));
            (a.join().unwrap_or_default(), b.join().unwrap_or_default())
        });
        let anthropic_key = settings::get_secret("anthropic_key").is_some();
        let openai_key = settings::get_secret("openai_key").is_some();
        serde_json::json!({
            "verified": {
                "claude": claude.logged_in && setup::is_verified("claude", claude.account.as_deref()),
                "codex": codex.logged_in && setup::is_verified("codex", None),
                "anthropic": anthropic_key && setup::is_verified("anthropic", None),
                "openai": openai_key && setup::is_verified("openai", None),
            },
            "claude": claude,
            "codex": codex,
            "anthropicKey": anthropic_key,
            "openaiKey": openai_key,
            "accessibility": paste::accessibility_ok(),
        })
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
fn setup_provider(provider: String, action: String) -> Result<String, String> {
    let cmd = cli::setup_command(&provider, &action).ok_or("Install it first.")?;
    cli::open_terminal(&cmd)?;
    Ok(cmd)
}

#[tauri::command]
fn set_api_key(name: String, value: String) -> Result<(), String> {
    if name != "anthropic_key" && name != "openai_key" {
        return Err("unknown key".into());
    }
    // a new key hasn't been proven to work yet
    setup::clear_verified(name.trim_end_matches("_key"));
    settings::set_secret(&name, value.trim())
}

/// The signed-in account a provider reports (only Claude Code reports one).
fn account_for(provider: &str) -> Option<String> {
    (provider == "claude").then(|| cli::status("claude").account).flatten()
}

#[derive(Serialize)]
struct Verification {
    ok: bool,
    ms: u64,
    error: Option<String>,
}

/// Proves a connection with one tiny real rewrite through the user's own account. Murmur shows
/// "Connected" only after this (or a real dictation) succeeds.
#[tauri::command]
async fn verify_provider(c: CoreRef<'_>, provider: String) -> Result<Verification, String> {
    if !matches!(provider.as_str(), "claude" | "codex" | "anthropic" | "openai") {
        return Err("unknown provider".into());
    }
    let mut s = c.settings.lock().clone();
    s.provider = provider.clone();
    s.style = "clean".into();
    tauri::async_runtime::spawn_blocking(move || {
        let t = Instant::now();
        let res = llm::Pending::start(&s).and_then(|p| p.finish("um testing testing one two three"));
        let ms = t.elapsed().as_millis() as u64;
        report("verify", serde_json::json!({"provider": provider, "ok": res.as_ref().map(|t| !t.trim().is_empty()).unwrap_or(false), "ms": ms}));
        match res {
            Ok(t) if !t.trim().is_empty() => {
                setup::mark_verified(&provider, account_for(&provider));
                Verification { ok: true, ms, error: None }
            }
            Ok(_) => {
                setup::clear_verified(&provider);
                Verification { ok: false, ms, error: Some("The AI sent back an empty reply.".into()) }
            }
            Err(e) => {
                setup::clear_verified(&provider);
                Verification { ok: false, ms, error: Some(e) }
            }
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn permissions() -> perms::Perms {
    tauri::async_runtime::spawn_blocking(perms::check).await.unwrap_or_else(|_| perms::check())
}

/// Asks for one permission ("mic" | "speech" | "accessibility"); called only from a button in setup.
#[tauri::command]
async fn request_permission(which: String) -> perms::Perms {
    tauri::async_runtime::spawn_blocking(move || perms::request(&which)).await.unwrap_or_else(|_| perms::check())
}

#[tauri::command]
async fn reset_accessibility() -> Result<perms::Perms, String> {
    tauri::async_runtime::spawn_blocking(|| perms::reset_accessibility().map(|_| perms::check())).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn find_installers() -> Vec<setup::InstallerFile> {
    setup::find_installers()
}

/// The user's answer to "move the installer to the Trash?". Nothing is removed unless `delete`.
#[tauri::command]
fn handle_installers(names: Vec<String>, delete: bool) -> Result<usize, String> {
    setup::handle_installers(names, delete)
}

/// Asks for speech-recognition access (macOS prompt; on Windows opens the Speech settings page).
#[tauri::command]
async fn request_speech() -> stt::Status {
    tauri::async_runtime::spawn_blocking(|| {
        stt::request_access();
        stt::status()
    })
    .await
    .unwrap_or_else(|_| stt::status())
}

#[tauri::command]
async fn speech_status() -> stt::Status {
    tauri::async_runtime::spawn_blocking(stt::status).await.unwrap_or_else(|_| stt::status())
}

#[derive(Serialize)]
struct Rewrite {
    text: String,
    ms: u64,
}

/// "Try it" in settings: rewrite typed text with the current AI settings.
#[tauri::command]
async fn test_rewrite(c: CoreRef<'_>, text: String, settings: Option<Settings>) -> Result<Rewrite, String> {
    let s = settings.map(Settings::normalized).unwrap_or_else(|| c.settings.lock().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let t = Instant::now();
        let p = llm::Pending::start(&s)?;
        let text = p.finish(&text)?;
        Ok(Rewrite { text, ms: t.elapsed().as_millis() as u64 })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn clear_history(c: CoreRef) {
    let mut h = c.history.lock();
    h.clear();
    settings::save(&history_path(), &*h);
}

#[tauri::command]
fn delete_history_item(c: CoreRef, ts: u64) {
    let mut h = c.history.lock();
    h.retain(|i| i.ts != ts);
    settings::save(&history_path(), &*h);
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_privacy(which: String) {
    if which == "accessibility" && paste::request_accessibility() {
        return;
    }
    paste::open_privacy_pane(&which);
}

#[tauri::command]
fn set_launch_at_login(app: AppHandle, enabled: bool) -> Result<(), String> {
    let a = app.autolaunch();
    if enabled { a.enable() } else { a.disable() }.map_err(|e| e.to_string())
}

#[tauri::command]
fn pause_shortcut(app: AppHandle, c: CoreRef, paused: bool) -> Result<(), String> {
    // lets the settings page record a new shortcut without triggering dictation
    if paused {
        if let Some(prev) = c.registered.lock().take() {
            let _ = app.global_shortcut().unregister(prev.as_str());
        }
        Ok(())
    } else {
        let s = c.settings.lock().shortcut.clone();
        register_shortcut(&app, &c, &s)
    }
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

// ───────────────────────────── app ─────────────────────────────

pub fn run() {
    let settings: Settings = settings::load::<Settings>(&settings_path()).normalized();
    stt::configure(&settings);
    if settings.voice == "chatgpt" {
        std::thread::spawn(chatgpt_stt::keep_fresh);
    }
    let history: Vec<HistoryItem> = settings::load(&history_path());
    let state = Arc::new(Core {
        settings: Mutex::new(settings),
        last_app: Mutex::new(String::new()),
        last_active: Mutex::new(Instant::now()),
        mode: Mutex::new(Mode::Idle),
        run: std::sync::atomic::AtomicU64::new(0),
        session: Mutex::new(None),
        history: Mutex::new(history),
        registered: Mutex::new(None),
        vibrancy: Mutex::new(false),
        test_audio: Mutex::new(None),
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app, None)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--background"])))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, sc, ev| {
                    if sc.matches(Modifiers::empty(), Code::Escape) {
                        if ev.state() == ShortcutState::Pressed {
                            // listening: throw the take away; processing: abandon the result
                            if *core(app).mode.lock() == Mode::Processing {
                                abort(app, &core(app));
                            } else {
                                cancel(app);
                            }
                        }
                        return;
                    }
                    match ev.state() {
                        ShortcutState::Pressed => on_press(app),
                        ShortcutState::Released => on_release(app),
                    }
                })
                .build(),
        )
        .manage(state.clone())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            update_status,
            check_update,
            install_update,
            get_state,
            save_settings,
            provider_status,
            setup_provider,
            set_api_key,
            request_speech,
            speech_status,
            verify_provider,
            permissions,
            request_permission,
            reset_accessibility,
            find_installers,
            handle_installers,
            test_rewrite,
            clear_history,
            delete_history_item,
            copy_text,
            open_privacy,
            set_launch_at_login,
            pause_shortcut,
            ui_report,
            stop_dictation,
            quit
        ])
        .on_window_event(|w, ev| {
            if let WindowEvent::CloseRequested { api, .. } = ev {
                if w.label() == "main" {
                    api.prevent_close();
                    let _ = w.hide();
                    #[cfg(target_os = "macos")]
                    let _ = w.app_handle().set_activation_policy(tauri::ActivationPolicy::Accessory);
                }
            }
        })
        .setup(move |app| {
            local_stt::init(app.path().resource_dir().ok());
            {
                let c = state.clone();
                let (c2, h) = (state.clone(), app.handle().clone());
                updater::start(
                    app.handle().clone(),
                    move || c.settings.lock().auto_update,
                    // idle: nothing in progress, no dictation for 2 minutes, settings window closed
                    move || {
                        *c2.mode.lock() == Mode::Idle
                            && c2.session.lock().is_none()
                            && c2.last_active.lock().elapsed() > Duration::from_secs(120)
                            && !h.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false))
                    },
                );
            }
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();

            if let Some(main) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                {
                    use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
                    *state.vibrancy.lock() = apply_vibrancy(&main, NSVisualEffectMaterial::Sidebar, Some(NSVisualEffectState::Active), None).is_ok();
                }
                #[cfg(windows)]
                {
                    *state.vibrancy.lock() = window_vibrancy::apply_mica(&main, None).is_ok();
                }
                let _ = &main;
            }
            if let Some(ov) = app.get_webview_window("overlay") {
                // stays up but invisible & click-through; content animates in on demand
                let _ = ov.set_ignore_cursor_events(true);
                #[cfg(target_os = "macos")]
                make_panel(&ov);
                let _ = ov.show();
                position_overlay(&handle);
            }

            let shortcut = state.settings.lock().shortcut.clone();
            let registered = register_shortcut(&handle, &state, &shortcut);
            if let Err(e) = &registered {
                eprintln!("murmur: {e}");
            }
            // ask macOS for paste permission up front (shows the system prompt once if missing)
            let trusted = paste::accessibility_ok() || paste::request_accessibility();
            if let Ok(meta) = std::fs::metadata(log_path()) {
                if meta.len() > 2_000_000 {
                    let _ = std::fs::remove_file(log_path());
                }
            }
            report("startup", serde_json::json!({
                "shortcut": shortcut, "shortcut_ok": registered.is_ok(), "shortcut_error": registered.err(),
                "accessibility": trusted, "exe": std::env::current_exe().ok(),
            }));

            let open = MenuItem::with_id(app, "open", "Open Murmur…", true, None::<&str>)?;
            let dictate = MenuItem::with_id(app, "dictate", "Start Dictation", true, None::<&str>)?;
            let _ = DICTATE_ITEM.set(dictate.clone());
            let history = MenuItem::with_id(app, "history", "History", true, None::<&str>)?;
            let prompt_on = state.settings.lock().style == "prompt";
            let prompt_mode = CheckMenuItem::with_id(app, "prompt", "Prompt Mode: turn speech into AI prompts", true, prompt_on, None::<&str>)?;
            let prompt_item = prompt_mode.clone();
            let _ = PROMPT_ITEM.set(prompt_mode.clone());
            let quit = MenuItem::with_id(app, "quit", "Quit Murmur", true, Some("CmdOrCtrl+Q"))?;
            let update = MenuItem::with_id(app, "update", "Check for Updates…", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&dictate, &prompt_mode, &PredefinedMenuItem::separator(app)?, &open, &history, &update, &PredefinedMenuItem::separator(app)?, &quit])?;
            TrayIconBuilder::with_id("murmur")
                // macOS: monochrome template that adapts to the menu bar; elsewhere: the color icon
                .icon(tauri::image::Image::from_bytes(if cfg!(target_os = "macos") {
                    include_bytes!("../icons/tray.png").as_slice()
                } else {
                    include_bytes!("../icons/32x32.png").as_slice()
                })?)
                .icon_as_template(cfg!(target_os = "macos"))
                .tooltip("Murmur")
                .menu(&menu)
                // macOS: left click shows the menu. Windows: left click opens the window, right click the menu.
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_tray_icon_event(|tray, ev| {
                    if let tauri::tray::TrayIconEvent::Click { button: tauri::tray::MouseButton::Left, button_state: tauri::tray::MouseButtonState::Up, .. } = ev {
                        if !cfg!(target_os = "macos") {
                            show_main(tray.app_handle(), None);
                        }
                    }
                })
                .on_menu_event(move |app, e| match e.id.as_ref() {
                    "prompt" => {
                        let c = core(app);
                        let mut s = c.settings.lock();
                        s.style = if s.style == "prompt" { "clean".into() } else { "prompt".into() };
                        let _ = prompt_item.set_checked(s.style == "prompt");
                        settings::save(&settings_path(), &*s);
                        drop(s);
                        let _ = app.emit("settings-changed", ());
                    }
                    "open" => show_main(app, None),
                    "history" => show_main(app, Some("history")),
                    "update" => {
                        if updater::is_ready() && *core(app).mode.lock() == Mode::Idle {
                            let a = app.clone();
                            std::thread::spawn(move || {
                                if let Err(e) = updater::install_and_restart(&a) {
                                    report("error", serde_json::json!(e));
                                }
                            });
                        } else {
                            show_main(app, Some("home"));
                            let a = app.clone();
                            std::thread::spawn(move || {
                                updater::check(&a);
                            });
                        }
                    }
                    "dictate" => {
                        let c = core(app);
                        let mut m = c.mode.lock();
                        if *m == Mode::Idle {
                            *m = Mode::HandsFree;
                            drop(m);
                            begin(app, &c, true, false);
                        } else {
                            drop(m);
                            stop(app);
                        }
                    }
                    "quit" => {
                        // a downloaded update installs on quit only while automatic updates are on
                        if core(app).settings.lock().auto_update {
                            updater::install_on_quit();
                        }
                        app.exit(0)
                    }
                    _ => {}
                })
                .build(app)?;

            {
                let (h, c) = (handle.clone(), state.clone());
                std::thread::Builder::new().name("murmur-wake".into()).spawn(move || wake_loop(h, c))?;
            }
            if let Ok(wav) = std::env::var("MURMUR_SELFTEST") {
                let (h, c) = (handle.clone(), state.clone());
                std::thread::spawn(move || run_selftest(h, c, wav));
            }

            // first launch of a new version: clear stale permission entries from the old build
            let version = handle.package_info().version.to_string();
            let updated = {
                let mut s = state.settings.lock();
                let changed = s.last_version != version;
                if changed {
                    s.last_version = version.clone();
                    settings::save(&settings_path(), &*s);
                }
                changed && s.onboarded
            };
            if updated && std::env::var_os("MURMUR_SELFTEST").is_none() {
                let cleared = perms::heal_after_update();
                report("perms_healed", serde_json::json!({"version": version, "cleared": cleared}));
            }

            let first_run = { !state.settings.lock().onboarded };
            // Opened by the user → show the window. Started at login (--background) or by a
            // self-test → stay quietly in the menu bar unless setup isn't finished.
            // ...and right after an update installed itself, so it stays quiet in the menu bar
            let background = std::env::args().any(|a| a == "--background") || std::env::var_os("MURMUR_SELFTEST").is_some() || updated;
            if first_run || !background {
                show_main(&handle, None);
            }
            // record what's already granted (never prompts; setup asks, after explaining why)
            std::thread::spawn(|| {
                let p = perms::check();
                report("perms", serde_json::json!({"mic": p.mic, "speech": p.speech, "accessibility": p.accessibility, "not_installed": p.not_installed}));
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Murmur")
        .run(|app, ev| {
            let _ = (&app, &ev); // only used on macOS
            // free the speech model first: whisper.cpp's Metal backend aborts at exit otherwise
            if let tauri::RunEvent::Exit = ev {
                local_stt::shutdown();
            }
            // clicking Murmur in Finder/Spotlight/Dock while it's already running
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = ev {
                show_main(app, None);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_check_engine_follows_language() {
        // macOS, model loaded: English (or the system language) uses the bundled model
        assert!(wake_uses_local("en", true, true));
        assert!(wake_uses_local("auto", true, true));
        // other languages need the OS recognizer, which knows them
        assert!(!wake_uses_local("fr", true, true));
        assert!(!wake_uses_local("ja", true, true));
        // no model, or Windows (its own phrase recognizer)
        assert!(!wake_uses_local("en", true, false));
        assert!(!wake_uses_local("en", false, true));
    }

    #[test]
    fn voice_edit_reads_the_selection_only_when_on() {
        let mut s = Settings::default();
        assert!(reads_selection(&s));
        s.voice_edit = false;
        assert!(!reads_selection(&s));
        s.voice_edit = true;
        s.provider = "off".into();
        assert!(!reads_selection(&s), "no AI to do the edit");
    }
}
