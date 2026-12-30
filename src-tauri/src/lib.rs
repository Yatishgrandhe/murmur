//! Murmur: hold a shortcut, speak, and polished text appears wherever you're typing.
//!
//! Flow: shortcut down → mic + AI helper warm up → shortcut up (or tap again in hands-free
//! mode) → Whisper transcribes on-device → Claude / ChatGPT rewrites → pasted into the
//! focused app. Esc cancels.

pub mod apps;
pub mod audio;
pub mod chatgpt_stt;
pub mod cli;
pub mod keep;
pub mod local_stt;
pub mod llm;
pub mod memory;
pub mod paste;
pub mod perms;
pub mod research;
pub mod selection;
pub mod settings;
pub mod setup;
pub mod snippets;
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
    /// Tracks speech and quiet for this take (shared with the microphone's level callback).
    ears: Ears,
    /// Started by the wake word: what is needed to take the phrase off the transcript.
    wake: Option<WakeTake>,
}

/// End-of-speech detector and when it was last fed.
type Ears = Arc<Mutex<(audio::EndOfSpeech, Instant)>>;

/// A take opened by "Hey Murmur …": the recording starts with the clip that matched.
#[derive(Clone)]
struct WakeTake {
    phrase: String,
    /// samples of the matched clip at the start of the recording
    lead: usize,
    /// what the wake check heard after the phrase
    rest: String,
}

/// The wake loop's microphone, carried over into the take it starts, so no word is lost between them.
struct WakeAudio {
    clip: Vec<f32>,
    more: std::sync::mpsc::Receiver<Vec<f32>>,
    take: WakeTake,
}

pub struct Core {
    settings: Mutex<Settings>,
    /// Name of the app the current dictation goes into (for history).
    last_app: Mutex<String>,
    /// When Murmur was last used (a dictation started or finished): updates wait for a quiet moment.
    last_active: Mutex<Instant>,
    /// When the settings window last gained or lost focus: updates wait while it's being used.
    window_touched: Mutex<Instant>,
    mode: Mutex<Mode>,
    /// Bumped by every dictation and by the stop button: a pipeline whose number is no longer
    /// current was stopped, and must not show anything, paste anything or reset the mode.
    run: std::sync::atomic::AtomicU64,
    session: Mutex<Option<Session>>,
    history: Mutex<Vec<HistoryItem>>,
    registered: Mutex<Option<String>>,
    vibrancy: Mutex<bool>,
    /// The pill's Research button: whether this take has one, whether it was pressed (on or off),
    /// and whether the search under way was skipped.
    research_offered: std::sync::atomic::AtomicBool,
    research: Mutex<Option<bool>>,
    research_skipped: std::sync::atomic::AtomicBool,
    /// Self-test: recorded audio used instead of the microphone.
    test_audio: Mutex<Option<(Vec<f32>, u32)>>,
    /// While a take started by the wake word is open: the wake loop's audio goes here.
    /// Give-up on a take with no speech heard: write it anyway (it began as a held shortcut).
    keep_quiet_take: std::sync::atomic::AtomicBool,
    wake_tx: Mutex<Option<std::sync::mpsc::Sender<Vec<f32>>>>,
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
    /// While listening: the state of the Research button, if this take has one.
    research: Option<bool>,
}

/// Bumped on every phase change; a scheduled dismiss only fires if nothing newer was shown.
static PHASE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The phase shown last (the self-test script waits for one).
static PHASE_NOW: Mutex<&str> = Mutex::new("idle");

fn emit_phase(app: &AppHandle, phase: &'static str, text: Option<String>, detail: Option<String>, hands_free: bool) {
    let seq = PHASE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    *PHASE_NOW.lock() = phase;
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
    let active = matches!(phase, "listening" | "transcribing" | "rewriting" | "researching");
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.set_ignore_cursor_events(!active);
    }
    if let Some(item) = DICTATE_ITEM.get() {
        let _ = item.set_text(if active { "Stop Dictation" } else { "Start Dictation" });
    }
    let research = (phase == "listening").then(|| core(app)).filter(|c| c.research_offered.load(std::sync::atomic::Ordering::SeqCst)).map(|c| c.research.lock().unwrap_or(false));
    let _ = app.emit("phase", Phase { phase, text, detail, hands_free, research });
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

/// The pill's Research button: look the problem up on the web before the prompt is pasted.
#[tauri::command]
fn set_research(c: CoreRef, on: bool) {
    *c.research.lock() = Some(on);
}

/// The pill's Skip button: paste the prompt without waiting for the research.
#[tauri::command]
fn skip_research(c: CoreRef) {
    c.research_skipped.store(true, std::sync::atomic::Ordering::SeqCst);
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
            begin(app, &c, false, None);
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
    let (held, spoke, label) = match c.session.lock().as_ref() {
        Some(s) => (s.started.elapsed(), s.ears.lock().0.spoke(), target_label(&s.app, &s.style)),
        None => (Duration::ZERO, false, None),
    };
    if release_goes_hands_free(held, spoke) {
        // held a while: a quick "yes" may have been missed by the meter, so never throw this take away
        c.keep_quiet_take.store(held >= Duration::from_millis(700), std::sync::atomic::Ordering::SeqCst);
        *m = Mode::HandsFree;
        drop(m);
        emit_phase(app, "listening", None, label, true);
    } else {
        drop(m);
        finish(app, &c);
    }
}

/// Letting go of the shortcut ends a push-to-talk take, but only one that was really held and has
/// speech in it. A tap (slow ones too), or letting go before saying anything, means hands-free: the
/// take stays open until it goes quiet or is stopped.
fn release_goes_hands_free(held: Duration, spoke: bool) -> bool {
    held < Duration::from_millis(700) || (!spoke && held < Duration::from_millis(1_200))
}

/// What the pill shows about where the text is going: "Email · Mail", "Prompt · Claude".
fn target_label(front: &apps::Frontmost, style: &str) -> Option<String> {
    let kind = match (style, apps::context_of(front)) {
        ("edit", _) => "Editing",
        ("prompt", _) => "Prompt",
        (_, Some("email")) => "Email",
        (_, Some("chat")) => "Chat",
        (_, Some("code")) => "Code",
        (_, Some("docs")) => "Notes",
        (_, Some("ai")) => "AI",
        _ => return None,
    };
    Some(if front.name.is_empty() { kind.to_string() } else { format!("{kind} · {}", front.name) })
}

/// A window left open behind other apps (setup, often) must not hold back updates for good: after
/// 10 minutes in the background it counts as closed.
fn window_lets_update(visible: bool, focused: bool, since_touched: Duration) -> bool {
    !visible || (!focused && since_touched > Duration::from_secs(600))
}

/// Voice editing reads the selected text only when it is on and an AI can do the edit.
fn reads_selection(s: &Settings) -> bool {
    s.voice_edit && s.provider != "off"
}

/// Runs `f`, turning a panic into an Err so a thread that must tidy up afterwards still does.
fn guarded<R>(f: impl FnOnce() -> R) -> Result<R, ()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|_| ())
}

/// A panic while a take starts must not leave the mode on Holding: no shortcut press would work again.
fn begin(app: &AppHandle, c: &Arc<Core>, hands_free: bool, wake: Option<WakeAudio>) {
    if guarded(|| begin_take(app, c, hands_free, wake)).is_err() {
        report("error", serde_json::json!("panic while starting a take"));
        c.run.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *c.mode.lock() = Mode::Idle;
        drop(c.session.lock().take());
        let _ = app.global_shortcut().unregister("Escape");
        emit_phase(app, "error", None, Some("Something went wrong starting to listen. Try again.".into()), false);
    }
}

/// `wake`: started by the wake word on macOS; the take continues the audio it was heard in.
fn begin_take(app: &AppHandle, c: &Arc<Core>, hands_free: bool, wake: Option<WakeAudio>) {
    *c.last_active.lock() = Instant::now();
    let run = c.run.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    c.keep_quiet_take.store(false, std::sync::atomic::Ordering::SeqCst);
    let mut s = c.settings.lock().clone();
    // the app the text will go into decides the style (before the rewriter warms up with it)
    let front = apps::frontmost();
    s.style = apps::style_for(&s, &front);
    // Selected text + shortcut = voice editing ("make this shorter"). Read it now, while that app
    // still has focus and the selection is what the user is looking at.
    // "Hey Murmur, tell John I'm late" is a dictation, not an instruction for text left selected.
    let wake_command = wake.as_ref().is_some_and(|w| !w.take.rest.is_empty());
    let selection = if !wake_command && reads_selection(&s) && paste::accessibility_ok() { selection::selected_text() } else { None };
    if selection.is_some() {
        s.style = "edit".into();
    }
    // (a take the wake word opened is already receiving microphone audio)
    if c.test_audio.lock().is_none() && wake.is_none() {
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
            report("error", serde_json::json!(msg));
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
    let by_wake = wake.is_some();
    let mut eos = audio::EndOfSpeech::with_pause(s.end_pause_ms as f32);
    if wake_command {
        eos.assume_spoke(); // "Hey Murmur, <command>": going quiet now is enough to finish
    }
    let ears: Ears = Arc::new(Mutex::new((eos, Instant::now())));
    let ears2 = ears.clone();
    let ring_on = std::sync::atomic::AtomicBool::new(false);
    let on_level = move |level: f32| {
        let _ = a2.emit_to("overlay", "level", level);
        // read before locking `ears`: on_release takes these two locks in the other order
        let hands_free = *c2.mode.lock() == Mode::HandsFree;
        let mut v = ears2.lock();
        let dt = v.1.elapsed().as_secs_f32() * 1000.0;
        v.1 = Instant::now();
        // While the shortcut is held only listen; hands-free, stop once you've spoken and gone quiet.
        if !hands_free {
            v.0.observe(level, dt);
            return;
        }
        let trigger = v.0.push(level, dt);
        let quiet = v.0.quiet_fraction();
        drop(v);
        // the ring on the stop button; 0 is sent once, when speech resumes
        if ring_on.swap(quiet > 0.0, std::sync::atomic::Ordering::Relaxed) || quiet > 0.0 {
            let _ = a2.emit_to("overlay", "quiet", quiet);
        }
        if let Some(spoke) = trigger {
            let (a3, c3) = (a2.clone(), c2.clone());
            std::thread::spawn(move || {
                report("auto_stop", serde_json::json!({"spoke": spoke}));
                if spoke || c3.keep_quiet_take.load(std::sync::atomic::Ordering::SeqCst) {
                    finish(&a3, &c3)
                } else if by_wake {
                    cancel_with(&a3, "Didn't hear anything")
                } else {
                    cancel_with(&a3, "No speech heard. Check Murmur's microphone permission.")
                }
            });
        }
    };
    let mut wake_take = None;
    let rec = match (c.test_audio.lock().clone(), wake) {
        (_, Some(w)) => {
            wake_take = Some(w.take);
            audio::Recording::fed(w.clip, w.more, on_level)
        }
        (Some((samples, rate)), None) => audio::Recording::replay(samples, rate, on_level),
        (None, None) => {
            let (a3, c3) = (app.clone(), c.clone());
            audio::Recording::start(on_level, move || {
                // on its own thread: ending the take waits for the microphone thread
                std::thread::spawn(move || end_failed_take(&a3, &c3, run));
            })
        }
    };
    if fault("mic_drop") {
        // self-test: the microphone goes away 2.5 s into the take
        let (lost, a3, c3) = (rec.lost_flag(), app.clone(), c.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2_500));
            lost.store(true, std::sync::atomic::Ordering::SeqCst);
            end_failed_take(&a3, &c3, run);
        });
    }
    c.research_offered.store(s.style == "prompt" && s.research != "off" && research::available(&s.provider), std::sync::atomic::Ordering::SeqCst);
    c.research_skipped.store(false, std::sync::atomic::Ordering::SeqCst);
    *c.research.lock() = std::env::var_os("MURMUR_SELFTEST_RESEARCH").map(|_| true);
    emit_phase(app, "listening", None, target_label(&front, &s.style), hands_free);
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
    report("target_app", serde_json::json!({"context": apps::context_of(&front), "style": s.style, "pause_ms": s.end_pause_ms, "wake": by_wake, "selection_chars": selection.as_ref().map(|t| t.chars().count())}));
    *c.session.lock() = Some(Session { rec, pending, live, started: Instant::now(), style: s.style.clone(), app: front, selection, settings: s, ears, wake: wake_take });
    // stopped while it was still starting (nothing to stop was registered yet): close it now, or the
    // microphone would stay open with no take to end
    if run_id(c) != run || *c.mode.lock() == Mode::Idle {
        if let Some(sess) = c.session.lock().take() {
            if let Some(Ok(l)) = sess.live {
                l.cancel();
            }
            if let Ok(p) = sess.pending {
                p.cancel();
            }
        }
        emit_phase(app, "idle", None, Some("Stopped".into()), false);
    }
}

/// The microphone couldn't be opened: end the take now, so the pill shows why instead of listening
/// to nothing until someone presses stop.
fn end_failed_take(app: &AppHandle, c: &Arc<Core>, run: u64) {
    for _ in 0..100 {
        if run_id(c) != run {
            return;
        }
        // `begin` may still be setting this take up
        if c.session.lock().is_some() {
            return finish(app, c);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
        if guarded(|| pipeline(&app, &c, sess, run)).is_err() && run_id(&c) == run {
            // the take's audio is kept (see keep::Guard): say so, and try it again shortly
            report("error", serde_json::json!("panic in the pipeline"));
            emit_phase(&app, "error", None, Some("Something went wrong. Your recording is kept and will go to History shortly.".into()), false);
            recover_later(&app, &c);
        }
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
    let Session { rec, pending, live, selection, app: target, wake, .. } = sess;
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

    let lost = rec.lost_flag();
    let audio = match rec.finish() {
        Ok(a) => a,
        Err(e) => return fail(e, pending),
    };
    let lost = lost.load(std::sync::atomic::Ordering::SeqCst);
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
        if lost {
            return fail("The microphone stopped sending audio before anything was said. Check that it is connected.".into(), Err(String::new()));
        }
        emit_phase(app, "idle", None, Some("Didn't catch that".into()), false);
        return;
    }
    // From here the words are kept on disk until they are delivered (or the take was stopped on purpose)
    let _keep = keep::Guard;
    let kept = keep::stash(&audio);
    if fault("quit") {
        std::process::exit(3); // self-test: Murmur dies while transcribing
    }
    emit_phase(app, "transcribing", None, None, false);
    let t_stt = Instant::now();
    let mut hints = s.clone();
    if let Some(w) = &wake {
        hints.dictionary.push(w.phrase.clone()); // so the phrase is recognised again, and removed
    }
    let (mut heard, engine) = stt::dictate(live, &audio, &hints);
    if fault("stt_error") {
        heard = Err("Injected failure".into());
    }
    report("stt", serde_json::json!({"ms": t_stt.elapsed().as_millis() as u64, "ok": heard.is_ok(), "engine": engine}));
    if fault("panic") {
        panic!("injected");
    }
    if fault("stop") {
        abort(app, c); // self-test: the stop button is pressed while it is being transcribed
    }
    if run_id(c) != run {
        if let Ok(p) = pending {
            p.cancel();
        }
        // stopped on purpose: nothing is typed, but what was said is not lost
        if let Ok(t) = &heard {
            keep_stopped(app, c, &s, t.trim(), seconds, t0);
        }
        return; // stopped while transcribing
    }
    let raw = match heard {
        Ok(t) => llm::apply_voice_commands(&match &wake {
            Some(w) => without_wake(t, w, &audio, &s),
            None => t,
        }),
        Err(e) => {
            // the recording stays (keep::fail) and is transcribed again shortly
            keep::fail();
            recover_later(app, c);
            return fail(if kept { format!("{e} Your recording is kept and will go to History shortly.") } else { e }, pending);
        }
    };
    if raw.is_empty() {
        if let Ok(p) = pending {
            p.cancel();
        }
        emit_phase(app, "idle", None, Some("Didn't catch that".into()), false);
        return;
    }

    let note = lost.then(|| MIC_LOST.to_string());
    // a snippet's phrase said on its own: paste its saved text, no AI involved
    if selection.is_none() {
        if let Some(text) = snippets::matching(&s.snippets, &raw).map(String::from) {
            if let Ok(p) = pending {
                p.cancel();
            }
            s.style = "snippet".into();
            return type_and_record(app, c, &s, raw, text, "snippet".into(), None, seconds, t0, &target, run, Extras { note, ..Default::default() });
        }
    }
    let (raw, send) = if s.voice_send && selection.is_none() && snippets::may_send(apps::context_of(&target)) { snippets::split_send(&raw) } else { (raw, false) };
    deliver(app, c, &s, raw, pending, seconds, t0, selection, &target, run, note, send);
}

const MIC_LOST: &str = "The microphone dropped out partway, so only what it heard before that was captured.";

/// Self-test only: MURMUR_SELFTEST_FAULT=<name> makes one thing go wrong (see run_selftest).
fn fault(name: &str) -> bool {
    std::env::var_os("MURMUR_SELFTEST").is_some() && std::env::var("MURMUR_SELFTEST_FAULT").is_ok_and(|v| v == name)
}

/// The transcript of a take the wake word started, without the wake phrase. The whole recording is
/// transcribed at once; if the phrase isn't recognised this time, what was heard after it by the
/// wake check is joined to a transcript of everything said since.
fn without_wake(full: String, w: &WakeTake, audio: &[f32], s: &Settings) -> String {
    if wake::match_wake(&full, &w.phrase).is_some() {
        return wake::strip_wake(&full, &w.phrase);
    }
    let since = audio.get(w.lead..).filter(|a| audio::has_speech(a)).and_then(|a| stt::dictate(None, a, s).0.ok()).unwrap_or_default();
    format!("{} {since}", w.rest).trim().to_string()
}

/// Rewrites `raw` (if an AI is set up), types/copies the result, and records it in history.
/// With a `selection`, `raw` is an instruction for it and the result replaces the selected text.
#[allow(clippy::too_many_arguments)]
fn deliver(app: &AppHandle, c: &Arc<Core>, s: &Settings, raw: String, pending: Result<llm::Pending, String>, seconds: f32, t0: Instant, selection: Option<String>, target: &apps::Frontmost, run: u64, note: Option<String>, send: bool) {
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
                return type_and_record(app, c, s, raw, t, used, None, seconds, t0, target, run, Extras { note, ..Default::default() });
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
    let mut extras = Extras { note, send, ..Default::default() };
    let text = match pending {
        Ok(p) if p.is_off() => {
            used = "off".into();
            raw.clone()
        }
        Ok(p) => match llm::trivial_for(&raw, &s.style).filter(|_| s.translate_to().is_none()) {
            Some(t) => {
                p.cancel();
                t
            }
            None => {
                let prompt = s.style == "prompt";
                let now = now_ms();
                let earlier: Vec<HistoryItem> = if prompt && s.link_context { memory::related(&c.history.lock(), &raw, &s.provider, now).into_iter().cloned().collect() } else { vec![] };
                extras.linked = earlier.len();
                let button = *c.research.lock();
                let research = (prompt && research::wanted(s, button, &raw)).then(|| {
                    let (s, raw, c, earlier) = (s.clone(), raw.clone(), c.clone(), earlier.first().map(|h| h.raw.clone()));
                    std::thread::spawn(move || {
                        research::run(&s, &raw, earlier.as_deref(), || run_id(&c) != run || c.research_skipped.load(std::sync::atomic::Ordering::SeqCst))
                    })
                });
                if prompt {
                    report("prompt", serde_json::json!({"linked": earlier.len(), "link_ms": now_ms() - now, "research": research.is_some(), "button": button}));
                }
                let label = llm::provider_label(&s.provider);
                emit_phase(app, "rewriting", Some(raw.clone()), Some(match (prompt, earlier.len()) {
                    (false, _) => label.into(),
                    (true, 0) => format!("prompt:{label}"),
                    (true, n) => format!("prompt:{label}, using {n} earlier prompt{}", if n == 1 { "" } else { "s" }),
                }), false);
                let message = llm::message_with(&s.style, &raw, &memory::context_block(&earlier.iter().collect::<Vec<_>>(), now), research.is_some());
                let written = p.finish_with(&raw, &message).map(|t| llm::scrub_as(&t, &raw, s.translate_to().is_some())).map(|t| {
                    // Prompt Mode with questions off, or "no questions" said aloud: no question line, whatever the model wrote
                    if s.style == "prompt" && (!s.prompt_questions || llm::forbids_questions(&raw)) { llm::strip_questions(&t) } else { t }
                });
                // no prompt to put them under: don't keep the search running
                if written.is_err() {
                    c.research_skipped.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let written = written.map(|t| match research {
                    Some(search) => {
                        if !search.is_finished() && run_id(c) == run {
                            emit_phase(app, "researching", None, None, false);
                        }
                        match search.join() {
                            Ok(Ok(found)) => {
                                let skipped = c.research_skipped.load(std::sync::atomic::Ordering::SeqCst);
                                if found.is_empty() && !skipped && (button == Some(true) || research::asked_for(&raw)) {
                                    warning = Some("Research found nothing useful, so this is the prompt alone.".into());
                                }
                                extras.findings = found;
                            }
                            Ok(Err(why)) => warning = Some(format!("No research in this prompt: {why}.")),
                            Err(_) => warning = Some("No research in this prompt: it stopped unexpectedly.".into()),
                        }
                        research::attach(&t, &extras.findings)
                    }
                    None => t,
                });
                written.inspect(|_| {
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

    type_and_record(app, c, s, raw, text, used, warning, seconds, t0, target, run, extras);
}

/// What Prompt Mode added to a prompt, for History.
#[derive(Default)]
struct Extras {
    linked: usize,
    findings: Vec<String>,
    /// Something to tell the user about the take itself (the microphone dropped out).
    note: Option<String>,
    /// "Send it" was said: press Return once the text is in.
    send: bool,
}

/// Types (or copies) the final text into the app the dictation began in and adds it to history.
#[allow(clippy::too_many_arguments)]
fn type_and_record(app: &AppHandle, c: &Arc<Core>, s: &Settings, raw: String, text: String, used: String, mut warning: Option<String>, seconds: f32, t0: Instant, target: &apps::Frontmost, run: u64, mut extras: Extras) {
    if run_id(c) != run {
        report("result", serde_json::json!({"stopped": true}));
        keep_stopped(app, c, s, &raw, seconds, t0);
        return; // the stop button was pressed while this was being written: paste nothing
    }
    warning = join_notes(warning, extras.note.take());
    let mut copied = false;
    let selftest_no_paste = std::env::var_os("MURMUR_SELFTEST").is_some() && std::env::var_os("MURMUR_SELFTEST_PASTE").is_none();
    if selftest_no_paste {
        // self-test: don't type into whatever app happens to be focused
    } else if paste::accessibility_ok() && !back_in_front(target) {
        // the app the text was meant for is gone or won't come forward: never type it elsewhere
        (copied, warning) = copy_instead(&text, warning);
    } else if run_id(c) != run {
        report("result", serde_json::json!({"stopped": true}));
        keep_stopped(app, c, s, &raw, seconds, t0);
        return; // stopped while the app was coming back to the front
    } else if paste::accessibility_ok() && {
        let f = paste::focused_accepts_text();
        report("focus", serde_json::json!({"accepts_text": f}));
        f == Some(false)
    } {
        // nowhere to type (desktop, a button, nothing focused): don't fire a paste into nothing,
        // just leave the dictation on the clipboard and say so
        (copied, warning) = copy_instead(&text, warning);
    } else if paste::accessibility_ok() && paste::blocked_by_elevation(target) {
        // Windows silently drops keys sent to an app running as administrator: leave the text on the clipboard and say so
        const NOTE: &str = "This app runs as administrator, so Windows blocks typing into it. The text is on your clipboard: Ctrl+V.";
        (copied, warning) = copy_instead(&text, Some(warning.map_or_else(|| NOTE.to_string(), |w| format!("{NOTE} {w}"))));
    } else if paste::accessibility_ok() {
        // a message with a warning (the AI failed, half the words are missing) is for the user to check first
        let send = extras.send && warning.is_none();
        match paste::paste(&text, s.restore_clipboard) {
            Ok(()) if send => {
                if let Err(e) = send_pasted(target, || run_id(c) == run) {
                    warning = Some(e);
                }
            }
            Ok(()) => {}
            Err(e) => {
                warning = Some(match paste::copy(&text) {
                    Ok(()) => format!("Couldn't paste ({e}). It's on your clipboard."),
                    Err(_) => format!("Couldn't paste ({e}). The text is in History."),
                });
            }
        }
    } else {
        // no paste permission: hand the rephrased text over via the clipboard instead
        (copied, warning) = copy_instead(&text, warning);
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
    // in History before the pill says "done", so a History that can't be written is said there
    let item = HistoryItem { ts: now_ms(), raw, text: text.clone(), provider: used, seconds, ms: t0.elapsed().as_millis() as u64, app: c.last_app.lock().clone(), style: s.style.clone(), linked: extras.linked, findings: extras.findings };
    if let Err(e) = add_history(app, c, item) {
        report("error", serde_json::json!(format!("history: {e}")));
        keep::fail_unsaved(); // the recording stays on disk until History does
        recover_later(app, c);
        warning = join_notes(warning, Some(format!("Couldn't save this to History ({e}).")));
    }
    emit_phase(app, "done", Some(text), done_detail(copied, warning), false);
    *c.last_active.lock() = Instant::now();
}

/// "Send it": presses Return in the app the text just went into. Not if that app is no longer in
/// front, or the take was stopped: Return must never land anywhere else.
fn send_pasted(target: &apps::Frontmost, current: impl Fn() -> bool) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(250)); // the app reads the clipboard a moment after the keystroke
    let now = apps::frontmost();
    let same = now.pid == target.pid && now.window == target.window && now.host == target.host;
    if !same || !current() {
        return Err("Pasted, but not sent: you switched to something else.".into());
    }
    report("send", serde_json::json!(null));
    paste::press_return().map_err(|e| format!("Pasted, but not sent ({e})."))
}

/// Puts an item at the top of History and writes it to disk. Err: why the file couldn't be written
/// (the item is still in History until Murmur quits).
fn add_history(app: &AppHandle, c: &Core, item: HistoryItem) -> Result<(), String> {
    let mut h = c.history.lock();
    h.insert(0, item);
    h.truncate(500);
    let saved = settings::save(&history_path(), &*h);
    if saved.is_ok() {
        keep::history_saved();
    }
    drop(h);
    let _ = app.emit("history-changed", ());
    saved
}

/// A take stopped on purpose (stop button, Esc while processing) after its words were heard: nothing is
/// typed, but the words go to History, marked as stopped, so they are not lost.
fn keep_stopped(app: &AppHandle, c: &Arc<Core>, s: &Settings, words: &str, seconds: f32, t0: Instant) {
    // a spoken edit instruction ("make this shorter") is not words anyone would look for
    if words.is_empty() || s.style == "edit" {
        return;
    }
    let from = c.last_app.lock().clone();
    let item = HistoryItem { ts: now_ms(), raw: words.into(), text: words.into(), provider: "off".into(), seconds, ms: t0.elapsed().as_millis() as u64, app: if from.is_empty() { "Stopped".into() } else { format!("{from} (stopped)") }, style: s.style.clone(), ..Default::default() };
    if let Err(e) = add_history(app, c, item) {
        report("error", serde_json::json!(format!("history: {e}")));
        keep::fail_unsaved();
        recover_later(app, c);
    }
}

/// Two things to tell the user, as one line.
fn join_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    }
}

/// What the pill says next to a finished dictation: the warning, or that the text is on the clipboard
/// (both, when the warning came with a copy: the person must still be told where the text is).
fn done_detail(copied: bool, warning: Option<String>) -> Option<String> {
    match (copied, warning) {
        (true, None) => Some("copied".into()),
        (true, Some(w)) => Some(format!("{w} It's on your clipboard.")),
        (false, w) => w,
    }
}

/// Takes that were kept on disk (see keep.rs) are transcribed into History: after a quit or crash
/// while one was being processed, or after one failed.
fn recover_kept(app: &AppHandle, c: &Arc<Core>) {
    static BUSY: Mutex<()> = Mutex::new(());
    let Some(_one_at_a_time) = BUSY.try_lock() else { return };
    if keep::any_unsaved() {
        let h = c.history.lock();
        if settings::save(&history_path(), &*h).is_ok() {
            keep::history_saved();
        } else {
            recover_later(app, c); // still full: again in a minute, until it works
        }
    }
    for file in keep::leftovers() {
        // the speech model works on one thing at a time: a new dictation goes first
        while *c.mode.lock() != Mode::Idle {
            std::thread::sleep(Duration::from_millis(500));
        }
        let audio = keep::read(&file).unwrap_or_default();
        if !audio::has_speech(&audio) {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        let s = c.settings.lock().clone();
        let heard = stt::dictate(None, &audio, &s).0.map(|t| llm::apply_voice_commands(&t));
        report("recover", serde_json::json!({"seconds": audio.len() as f32 / 16_000.0, "ok": heard.as_ref().is_ok_and(|t| !t.is_empty())}));
        match heard {
            Ok(words) if !words.is_empty() => {
                let ts = now_ms();
                let item = HistoryItem { ts, raw: words.clone(), text: words, provider: "off".into(), seconds: audio.len() as f32 / 16_000.0, app: "Recovered".into(), style: s.style.clone(), ..Default::default() };
                // the file goes only once History holds the words
                if add_history(app, c, item).is_ok() {
                    let _ = std::fs::remove_file(&file);
                } else {
                    c.history.lock().retain(|i| i.ts != ts); // the next try would add it again
                }
            }
            Ok(_) => {
                let _ = std::fs::remove_file(&file); // nothing was said in it
            }
            Err(_) => {} // stays for the next start
        }
    }
}

/// Tries the kept takes again a minute from now (a network problem or a busy model may be over).
fn recover_later(app: &AppHandle, c: &Arc<Core>) {
    let (app, c) = (app.clone(), c.clone());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        recover_kept(&app, &c);
    });
}

/// Leaves the text on the clipboard when it can't be typed: (copied, warning).
fn copy_instead(text: &str, warning: Option<String>) -> (bool, Option<String>) {
    match paste::copy(text) {
        Ok(()) => (true, warning),
        Err(e) => (false, Some(format!("Couldn't copy the text ({e}). It's in History."))),
    }
}

/// Rewriting takes a moment, and the user may have switched apps: bring back the one they spoke into.
fn back_in_front(target: &apps::Frontmost) -> bool {
    let ok = paste::refocus(target);
    if !ok {
        report("refocus", serde_json::json!({"ok": false}));
    }
    ok
}

// ───────────────────────────── wake word ─────────────────────────────

/// Runs for the life of the app. While the wake word is on (and a voice model is installed),
/// keeps a mic stream open, cuts it into short utterances and checks each one on-device.
fn wake_loop(app: AppHandle, c: Arc<Core>) {
    let mut announced = false;
    let mut last_error = String::new(); // logged once, not on every retry (no microphone, for days)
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
                if !claim_wake(&c2) {
                    return;
                }
                let (a, c) = (app2.clone(), c2.clone());
                std::thread::spawn(move || begin(&a, &c, true, None));
            });
            match res {
                Err(e) => {
                    if e != last_error {
                        report("error", serde_json::json!(format!("wake word: {e}")));
                        last_error = e;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
                Ok(()) => last_error.clear(),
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
            wake_chunk(&app2, &c2, &mut seg, chunk, &s, local_wake);
        });
        match res {
            Err(e) => {
                if e != last_error {
                    report("error", serde_json::json!(format!("wake word: {e}")));
                    last_error = e;
                }
                std::thread::sleep(Duration::from_secs(3));
            }
            Ok(()) => last_error.clear(),
        }
    }
}

/// One piece of the wake loop's microphone audio. Idle: look for the wake phrase. During a take the
/// phrase started: the audio belongs to that take. During any other dictation: ignore it.
fn wake_chunk(app: &AppHandle, c: &Arc<Core>, seg: &mut wake::Segmenter, chunk: &[f32], s: &Settings, local_wake: bool) {
    if *c.mode.lock() != Mode::Idle {
        let mut tx = c.wake_tx.lock();
        if tx.as_ref().is_some_and(|t| t.send(chunk.to_vec()).is_err()) {
            *tx = None; // that take is over
        }
        seg.reset();
        return;
    }
    for clip in seg.push(chunk) {
        // only the wake check runs here: nothing is logged or sent unless it matches
        let vocab = std::slice::from_ref(&s.wake_phrase);
        let t0 = Instant::now();
        // one decoding pass per check (no retries): bounded cost for room noise and TV
        let heard = if local_wake { local_stt::transcribe_wake(&clip, vocab) } else { stt::transcribe_private(&clip, &s.language, vocab) };
        let hit = heard.ok().and_then(|t| wake::match_wake(&t, &s.wake_phrase));
        // diagnostics without content: clip length, cost and whether it matched, never the words
        report("wake_clip", serde_json::json!({"seconds": clip.len() as f32 / 16_000.0, "matched": hit.is_some(), "ms": t0.elapsed().as_millis() as u64}));
        let Some(rest) = hit else { continue };
        report("wake_hit", serde_json::json!({"with_command": !rest.is_empty()}));
        // The take continues this very stream, starting with the clip: "Hey Murmur, write to John …
        // (pause) … that I'm late" is one take, and ends when it goes quiet like any other.
        let (tx, more) = std::sync::mpsc::channel();
        *c.wake_tx.lock() = Some(tx);
        if claim_wake(c) {
            let take = WakeTake { phrase: s.wake_phrase.clone(), lead: clip.len(), rest };
            let (a, c) = (app.clone(), c.clone());
            // off the mic thread, so the stream keeps draining
            std::thread::spawn(move || begin(&a, &c, true, Some(WakeAudio { clip, more, take })));
        }
        seg.reset();
        break;
    }
}

/// Which recognizer checks wake-word clips: the bundled English model on macOS when it fits the
/// language, otherwise the OS recognizer (Apple's on-device one, or Windows' phrase recognizer).
fn wake_uses_local(language: &str, macos: bool, local_ready: bool) -> bool {
    macos && local_ready && matches!(language, "en" | "auto" | "")
}

/// Moves Idle → HandsFree right away, on the wake thread, so a second clip can't start another
/// dictation. False if one is running.
fn claim_wake(c: &Core) -> bool {
    let mut m = c.mode.lock();
    if *m != Mode::Idle {
        return false;
    }
    *m = Mode::HandsFree;
    true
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
            let _ = f.write_all(format!("{line}\n").as_bytes()); // one write, so lines from two threads can't mix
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

/// MURMUR_SELFTEST_STEPS="press;wait:listening;click:#research;release;wait:researching;click:#skip;idle" drives
/// the take the way a person would, through the real pill: `click` dispatches a real pointerdown in the
/// overlay's web view, so the JS -> command -> pipeline path runs. Steps: press, release, stop, sleep:ms,
/// wait:phase, idle (until the take is over), click:selector, probe:selector (reports what the button
/// looks like, never any text), procs:text (how many processes have it in their command line).
fn selftest_steps(app: &AppHandle, c: &Arc<Core>, steps: &str) {
    let ui = |js: String| {
        if let Some(w) = app.get_webview_window("overlay") {
            let _ = w.eval(js);
        }
    };
    // finds the button (it may take a moment to be drawn), acts on it, and says what it saw
    let on_button = |sel: &str, click: bool| {
        let sel = serde_json::json!(sel);
        ui(format!(
            "(()=>{{let n=0;const go=()=>{{const b=document.querySelector({sel});if(!b&&++n<60)return setTimeout(go,50);\
             {}__TAURI__.core.invoke('ui_report',{{page:'selftest',data:{{sel:{sel},click:{click},found:!!b,marked:b?.dataset.m??null,pressed:b?.getAttribute('aria-pressed')??null,disabled:b?.disabled??null}}}})}};go()}})()",
            if click { "if(b){b.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,cancelable:true,button:0,pointerType:'mouse'}));b.dataset.m='1'}" } else { "" }
        ));
    };
    for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (cmd, arg) = step.split_once(':').unwrap_or((step, ""));
        report("step", serde_json::json!({"step": step}));
        let waited = |ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !ok() && t.elapsed() < Duration::from_secs(120) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        match cmd {
            "press" => on_press(app),
            "release" => on_release(app),
            "stop" => stop(app),
            "sleep" => std::thread::sleep(Duration::from_millis(arg.parse().unwrap_or(0))),
            "wait" => waited(&|| *PHASE_NOW.lock() == arg),
            "idle" => waited(&|| *c.mode.lock() == Mode::Idle),
            "click" => on_button(arg, true),
            "probe" => on_button(arg, false),
            "procs" => {
                let n = std::process::Command::new("pgrep").args(["-f", arg]).output().map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().count());
                report("procs", serde_json::json!({"match": arg, "count": n}));
            }
            _ => report("error", serde_json::json!(format!("unknown self-test step {step}"))),
        }
    }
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
    std::thread::sleep(Duration::from_secs(3));
    report("windows:start", window_states(&app));
    if std::env::var_os("MURMUR_SELFTEST_WAKE").is_some() {
        // the clip goes through the wake-word path (as the always-on mic would), then silence
        let s = c.settings.lock().clone();
        let audio = audio::resample_to_16k(&samples, rate);
        let mut seg = wake::Segmenter::new();
        let (mut at, t, mut started) = (0, Instant::now(), false);
        while t.elapsed() < Duration::from_secs_f32(secs + 60.0) {
            let chunk: Vec<f32> = (at..at + 528).map(|i| audio.get(i).copied().unwrap_or(0.0)).collect();
            at += chunk.len();
            wake_chunk(&app, &c, &mut seg, &chunk, &s, local_stt::ready());
            let idle = *c.mode.lock() == Mode::Idle;
            started |= !idle;
            if idle && (started || at > audio.len() + 5 * 16_000) {
                break;
            }
            // real time, catching up after a slow check like the buffered microphone does
            std::thread::sleep(Duration::from_secs_f32(at as f32 / 16_000.0).saturating_sub(t.elapsed()));
        }
        report("pipeline", serde_json::json!({"finished_ms": t.elapsed().as_millis() as u64, "woke": started}));
        report("exit", serde_json::json!(null));
        return app.exit(0);
    }
    if let Some(n) = std::env::var("MURMUR_SELFTEST_SOAK").ok().and_then(|v| v.parse::<u32>().ok()) {
        return soak(&app, &c, samples, rate, n);
    }
    // MURMUR_SELFTEST_MIC: open the real microphone instead (what happens on a computer without one?)
    if std::env::var_os("MURMUR_SELFTEST_MIC").is_none() {
        *c.test_audio.lock() = Some((samples, rate));
    }
    let steps = std::env::var("MURMUR_SELFTEST_STEPS").ok();
    match &steps {
        Some(steps) => selftest_steps(&app, &c, steps),
        None => on_press(&app),
    }
    if steps.is_some() {
        // the script above ran the take
    } else if std::env::var_os("MURMUR_SELFTEST_TAP").is_some() {
        // quick tap → hands-free; Murmur must stop by itself when the clip goes quiet
        std::thread::sleep(Duration::from_millis(120));
        on_release(&app);
        std::thread::sleep(Duration::from_secs_f32(secs.min(6.0) / 2.0));
        report("windows:listening", window_states(&app));
    } else {
        std::thread::sleep(Duration::from_secs_f32(secs.min(6.0) / 2.0));
        report("windows:listening", window_states(&app));
        std::thread::sleep(Duration::from_secs_f32(secs - secs.min(6.0) / 2.0 + 0.3));
        on_release(&app);
    }
    let t = Instant::now();
    while *c.mode.lock() != Mode::Idle && t.elapsed() < Duration::from_secs(120) {
        std::thread::sleep(Duration::from_millis(20));
    }
    report("pipeline", serde_json::json!({"finished_ms": t.elapsed().as_millis() as u64, "mode": format!("{:?}", *c.mode.lock())}));
    std::thread::sleep(Duration::from_millis(900));
    report("windows:done", window_states(&app));
    std::thread::sleep(Duration::from_millis(2500));
    report("exit", serde_json::json!(null));
    app.exit(0);
}

/// MURMUR_SELFTEST_SOAK=N: N dictations of the clip in a row (leaks, leftover helpers, memory growth),
/// with an external sampler watching this process. 0 = hold still instead: MURMUR_SOAK_LISTEN=secs keeps
/// one take open that long, otherwise the app just idles for MURMUR_SOAK_IDLE secs (default 300).
fn soak(app: &AppHandle, c: &Arc<Core>, samples: Vec<f32>, rate: u32, n: u32) {
    let secs = samples.len() as f32 / rate as f32;
    let env_secs = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
    if n == 0 {
        if let Some(l) = std::env::var("MURMUR_SOAK_LISTEN").ok().and_then(|v| v.parse::<f32>().ok()) {
            *c.test_audio.lock() = Some((samples, rate));
            on_press(app);
            report("soak", serde_json::json!({"state": "listening"}));
            std::thread::sleep(Duration::from_secs_f32(l));
            on_release(app);
        } else {
            report("soak", serde_json::json!({"state": "idle"}));
            std::thread::sleep(Duration::from_secs_f32(env_secs("MURMUR_SOAK_IDLE", 300.0)));
        }
        return app.exit(0);
    }
    for i in 1..=n {
        *c.test_audio.lock() = Some((samples.clone(), rate));
        on_press(app);
        std::thread::sleep(Duration::from_secs_f32(secs + 0.2));
        on_release(app);
        let t = Instant::now();
        while *c.mode.lock() != Mode::Idle && t.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(20));
        }
        report("soak", serde_json::json!({"i": i, "ms": t.elapsed().as_millis() as u64}));
        // the pill shows the result for a moment, like it does after a real dictation
        std::thread::sleep(Duration::from_secs_f32(env_secs("MURMUR_SOAK_GAP", 1.0)));
    }
    report("soak", serde_json::json!({"state": "done"}));
    std::thread::sleep(Duration::from_secs_f32(env_secs("MURMUR_SOAK_IDLE", 60.0)));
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
    const MAX_EXTRA: usize = 64;
    let w2 = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(ptr) = w2.ns_window() else { return };
        let ns = ptr as *mut AnyObject;
        let Some(panel_base) = AnyClass::get(c"NSPanel") else { return };
        // tao's window class keeps a few bytes of its own after NSWindow's. On macOS 27, where NSPanel
        // is no bigger than NSWindow, the panel class needs the same room there: those bytes stay
        // tao's, and the object keeps the size it was allocated with.
        let cur_size = unsafe { class_getInstanceSize(object_getClass(ns)) };
        let extra = cur_size.saturating_sub(unsafe { class_getInstanceSize(panel_base) });
        if extra > MAX_EXTRA {
            report("panel", serde_json::json!({"converted": false, "extra": extra}));
            return;
        }
        let cls = AnyClass::get(c"MurmurOverlayPanel").unwrap_or_else(|| {
            let mut b = ClassBuilder::new(c"MurmurOverlayPanel", panel_base).expect("declare panel class");
            unsafe {
                b.add_method(sel!(canBecomeKeyWindow), no as extern "C" fn(*mut AnyObject, Sel) -> Bool);
                b.add_method(sel!(canBecomeMainWindow), no as extern "C" fn(*mut AnyObject, Sel) -> Bool);
            }
            for i in 0..extra.div_ceil(8) {
                b.add_ivar::<u64>(&std::ffi::CString::new(format!("_murmurRoom{i}")).expect("no NUL"));
            }
            b.register()
        });
        unsafe {
            // Only swap if the panel class covers everything the window object holds
            // (otherwise code reading it after the swap could crash).
            let panel_size = class_getInstanceSize(cls);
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

/// Top-left (physical pixels) of the pill: centred in the work area, 64 logical pixels above its bottom edge.
/// `logical` is the pill's size in logical pixels, `scale` the monitor's.
fn overlay_origin(work_pos: (i32, i32), work_size: (u32, u32), logical: (f64, f64), scale: f64) -> (i32, i32) {
    let (w, h) = ((logical.0 * scale).round() as i32, (logical.1 * scale).round() as i32);
    (work_pos.0 + (work_size.0 as i32 - w) / 2, work_pos.1 + work_size.1 as i32 - h - (64.0 * scale) as i32)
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
    // Its logical size, scaled for the monitor it is going to: on Windows the window is resized to that monitor's scale
    // once it arrives, so the size it has now (the old monitor's) would centre it wrongly.
    let own = w.scale_factor().unwrap_or(1.0).max(0.1);
    let (x, y) = overlay_origin((wa.position.x, wa.position.y), (wa.size.width, wa.size.height), (size.width as f64 / own, size.height as f64 / own), m.scale_factor());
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
    let new = Settings { settings_rev: settings::SETTINGS_REV, ..new }.normalized();
    let old = c.settings.lock().clone();
    if new.shortcut != old.shortcut {
        register_shortcut(&app, &c, &new.shortcut)?;
    }
    if let Err(e) = settings::save(&settings_path(), &new) {
        // the page reverts to what was there: so does the shortcut
        if new.shortcut != old.shortcut {
            let _ = register_shortcut(&app, &c, &old.shortcut);
        }
        return Err(format!("Couldn't save your settings: {e}"));
    }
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
    if let Err(e) = settings::save(&history_path(), &*h) {
        report("error", serde_json::json!(format!("history: {e}")));
        let _ = std::fs::remove_file(history_path()); // cleared means gone, also on a full disk
    }
    // the other places words can be: kept recordings, and a History file that couldn't be read
    keep::forget();
    let _ = std::fs::remove_file(settings::unreadable_copy(&history_path()));
}

#[tauri::command]
fn delete_history_item(c: CoreRef, ts: u64) {
    let mut h = c.history.lock();
    h.retain(|i| i.ts != ts);
    if let Err(e) = settings::save(&history_path(), &*h) {
        report("error", serde_json::json!(format!("history: {e}")));
    }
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
    let settings: Settings = settings::load::<Settings>(&settings_path()).migrated().normalized();
    stt::configure(&settings);
    if settings.voice == "chatgpt" {
        std::thread::spawn(chatgpt_stt::keep_fresh);
    }
    let history: Vec<HistoryItem> = settings::load(&history_path());
    if settings::unreadable_copy(&history_path()).exists() || settings::unreadable_copy(&settings_path()).exists() {
        report("error", serde_json::json!("a settings or history file couldn't be read: it was kept as .unreadable"));
    }
    let state = Arc::new(Core {
        settings: Mutex::new(settings),
        last_app: Mutex::new(String::new()),
        last_active: Mutex::new(Instant::now()),
        window_touched: Mutex::new(Instant::now()),
        mode: Mutex::new(Mode::Idle),
        run: std::sync::atomic::AtomicU64::new(0),
        session: Mutex::new(None),
        history: Mutex::new(history),
        registered: Mutex::new(None),
        vibrancy: Mutex::new(false),
        research_offered: Default::default(),
        research: Mutex::new(None),
        research_skipped: Default::default(),
        test_audio: Mutex::new(None),
        wake_tx: Mutex::new(None),
        keep_quiet_take: Default::default(),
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
            set_research,
            skip_research,
            quit
        ])
        .on_window_event(|w, ev| {
            if matches!(ev, WindowEvent::Focused(_)) && w.label() == "main" {
                *core(w.app_handle()).window_touched.lock() = Instant::now();
            }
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
                    // idle: nothing in progress, no dictation for 2 minutes, settings window not in use
                    move || {
                        *c2.mode.lock() == Mode::Idle
                            && c2.session.lock().is_none()
                            && c2.last_active.lock().elapsed() > Duration::from_secs(120)
                            && h.get_webview_window("main").is_none_or(|w| {
                                window_lets_update(w.is_visible().unwrap_or(false), w.is_focused().unwrap_or(true), c2.window_touched.lock().elapsed())
                            })
                    },
                );
            }
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            keep::adopt(); // before any take can start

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
            let trusted = paste::accessibility_ok() || (std::env::var_os("MURMUR_SELFTEST").is_none() && paste::request_accessibility());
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
            let copy_last = MenuItem::with_id(app, "copy-last", "Copy Last Dictation", true, None::<&str>)?;
            let history = MenuItem::with_id(app, "history", "History", true, None::<&str>)?;
            let prompt_on = state.settings.lock().style == "prompt";
            let prompt_mode = CheckMenuItem::with_id(app, "prompt", "Prompt Mode: turn speech into AI prompts", true, prompt_on, None::<&str>)?;
            let prompt_item = prompt_mode.clone();
            let _ = PROMPT_ITEM.set(prompt_mode.clone());
            let quit = MenuItem::with_id(app, "quit", "Quit Murmur", true, Some("CmdOrCtrl+Q"))?;
            let update = MenuItem::with_id(app, "update", "Check for Updates…", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&dictate, &copy_last, &prompt_mode, &PredefinedMenuItem::separator(app)?, &open, &history, &update, &PredefinedMenuItem::separator(app)?, &quit])?;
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
                        if let Err(e) = settings::save(&settings_path(), &*s) {
                            report("error", serde_json::json!(format!("settings: {e}")));
                        }
                        drop(s);
                        let _ = app.emit("settings-changed", ());
                    }
                    "open" => show_main(app, None),
                    "history" => show_main(app, Some("history")),
                    "copy-last" => {
                        // off the menu's thread: another app may hold the clipboard for a moment
                        let last = core(app).history.lock().first().map(|i| i.text.clone());
                        let a = app.clone();
                        std::thread::spawn(move || {
                            let (phase, text, detail) = match last.map(|t| paste::copy(&t).map(|_| t)) {
                                Some(Ok(t)) => ("done", Some(t), Some("copied".to_string())),
                                Some(Err(e)) => ("error", None, Some(format!("Couldn't copy the text ({e}). It's in History."))),
                                None => ("error", None, Some("Nothing dictated yet.".to_string())),
                            };
                            if *core(&a).mode.lock() == Mode::Idle {
                                position_overlay(&a);
                                emit_phase(&a, phase, text, detail, false);
                            }
                        });
                    }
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
                            begin(app, &c, true, None);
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
            {
                // a take that was being processed when Murmur last quit goes to History now
                let (h, c) = (handle.clone(), state.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(3));
                    recover_kept(&h, &c);
                });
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
                    let _ = settings::save(&settings_path(), &*s);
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
    fn the_pill_is_centred_for_the_monitor_it_goes_to() {
        // 520 x 150 logical, 1920 x 1040 work area at 100%: centred, 64 px above the bottom
        assert_eq!(overlay_origin((0, 0), (1920, 1040), (520.0, 150.0), 1.0), (700, 826));
        // the same pill on a second monitor to the right at 200% (its work area 3840 x 2080 from x = 1920):
        // 1040 x 300 physical there, not the 520 x 150 it had on the first monitor
        assert_eq!(overlay_origin((1920, 0), (3840, 2080), (520.0, 150.0), 2.0), (1920 + 1400, 2080 - 300 - 128));
        // a monitor left of the first one has negative coordinates
        assert_eq!(overlay_origin((-1280, 0), (1280, 984), (520.0, 150.0), 1.0), (-1280 + 380, 770));
        // 125% and 150% round to whole pixels
        assert_eq!(overlay_origin((0, 0), (1536, 816), (520.0, 150.0), 1.25), ((1536 - 650) / 2, 816 - 188 - 80));
    }

    /// The overlay is 520 px wide and its position maths assumes the same window on every platform.
    #[test]
    fn windows_config_keeps_the_overlay_of_the_base_config() {
        let load = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
        let (base, win) = (load(include_str!("../tauri.conf.json")), load(include_str!("../tauri.windows.conf.json")));
        let overlay = |v: &serde_json::Value| v["app"]["windows"].as_array().unwrap().iter().find(|w| w["label"] == "overlay").cloned().expect("overlay window");
        let (b, w) = (overlay(&base), overlay(&win));
        for key in ["url", "width", "height", "decorations", "transparent", "alwaysOnTop", "skipTaskbar", "resizable", "focusable", "visible"] {
            assert_eq!(b[key], w[key], "overlay {key} differs between tauri.conf.json and tauri.windows.conf.json");
        }
        assert_eq!(w["width"], 520);
    }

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
    fn a_slow_tap_keeps_listening() {
        let ms = Duration::from_millis;
        assert!(release_goes_hands_free(ms(120), false));
        // the bug: a 400 ms tap ended the take before a word was said
        assert!(release_goes_hands_free(ms(400), false));
        assert!(release_goes_hands_free(ms(400), true));
        assert!(release_goes_hands_free(ms(1100), false), "let go before saying anything");
        // really held, and spoken: push-to-talk ends on release
        assert!(!release_goes_hands_free(ms(1200), true));
        assert!(!release_goes_hands_free(ms(1200), false), "a held word the meter missed still counts");
        assert!(!release_goes_hands_free(ms(5000), false));
    }

    #[test]
    fn a_forgotten_window_does_not_block_updates() {
        let min = |m: u64| Duration::from_secs(m * 60);
        assert!(window_lets_update(false, false, min(0)), "closed");
        assert!(!window_lets_update(true, true, min(60)), "in use");
        assert!(!window_lets_update(true, false, min(5)), "just switched away, perhaps to grant a permission");
        assert!(window_lets_update(true, false, min(11)), "left open behind other apps");
    }

    #[test]
    fn the_pill_says_where_the_text_is() {
        assert_eq!(done_detail(false, None), None);
        assert_eq!(done_detail(true, None).as_deref(), Some("copied"));
        assert_eq!(done_detail(false, Some("No AI".into())).as_deref(), Some("No AI"));
        // a warning must not hide that the text was only copied
        assert_eq!(done_detail(true, Some("No AI.".into())).as_deref(), Some("No AI. It's on your clipboard."));
        assert_eq!(join_notes(Some("a".into()), Some("b".into())).as_deref(), Some("a b"));
        assert_eq!(join_notes(None, Some("b".into())).as_deref(), Some("b"));
        assert_eq!(join_notes(None, None), None);
    }

    #[test]
    fn a_panic_is_caught_so_the_mode_can_be_reset() {
        assert!(guarded(|| 7).is_ok());
        assert!(guarded(|| -> u8 { panic!("boom") }).is_err());
    }

    #[test]
    fn pill_names_the_target() {
        let mail = apps::Frontmost { id: "com.apple.mail".into(), name: "Mail".into(), ..Default::default() };
        assert_eq!(target_label(&mail, "email").as_deref(), Some("Email · Mail"));
        assert_eq!(target_label(&mail, "edit").as_deref(), Some("Editing · Mail"));
        let claude = apps::Frontmost { id: "com.anthropic.claudefordesktop".into(), name: "Claude".into(), ..Default::default() };
        assert_eq!(target_label(&claude, "prompt").as_deref(), Some("Prompt · Claude"));
        assert_eq!(target_label(&apps::Frontmost::default(), "clean"), None);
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
