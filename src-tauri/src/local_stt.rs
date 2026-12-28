//! On-device speech-to-text with the Whisper model that ships inside the installer
//! (small.en, q5_1 quantized, 190 MB), run by whisper.cpp: Metal on Apple Silicon, CPU on Windows.
//! Free, offline, and nothing leaves the computer.
//!
//! Speed: the model is loaded and run once at launch (so the first dictation doesn't pay for
//! loading or GPU warm-up), silence is trimmed first and the encoder window is sized to the clip.
//!
//! Accuracy (see `Tuning::default`): long takes are cut at pauses into pieces Whisper can read in
//! one go (handed over whole, it silently lost parts of anything over 30 s), temperature fallback
//! and a cap on output by speech length stop it looping, and any repeated phrase that slips
//! through is collapsed.

use crate::vad;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::OnceLock;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub const MODEL_FILE: &str = "ggml-small.en-q5_1.bin";
const RATE: usize = 16_000;

static PATH: OnceLock<PathBuf> = OnceLock::new();
static CTX: Mutex<Option<WhisperContext>> = Mutex::new(None);
static LOAD_ERR: Mutex<Option<String>> = Mutex::new(None);

/// Finds the bundled model (`<resources>/models/` in an installed app, `src-tauri/resources/`
/// in a development build) and loads it in the background.
pub fn init(resource_dir: Option<PathBuf>) {
    let candidates = [
        resource_dir.as_ref().map(|d| d.join("models").join(MODEL_FILE)),
        resource_dir.as_ref().map(|d| d.join("resources").join(MODEL_FILE)),
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources").join(MODEL_FILE)),
    ];
    #[cfg(test)]
    if let Some(p) = std::env::var_os("MURMUR_MODEL") {
        let _ = PATH.set(PathBuf::from(p));
    }
    if let Some(p) = candidates.into_iter().flatten().find(|p| p.is_file()) {
        let _ = PATH.set(p);
    }
    std::thread::spawn(|| {
        let _ = load();
    });
}

pub fn model_path() -> Option<&'static PathBuf> {
    PATH.get()
}

fn threads() -> i32 {
    #[cfg(test)]
    if let Some(n) = std::env::var("MURMUR_THREADS").ok().and_then(|v| v.parse().ok()) {
        return n;
    }
    std::thread::available_parallelism().map(|n| n.get().clamp(2, 8) as i32).unwrap_or(4)
}

/// Decoding settings. `Tuning::default()` is what dictation uses; the eval harness overrides
/// fields to compare alternatives on the same clips.
#[derive(Clone, Debug)]
pub struct Tuning {
    /// 0 = greedy, otherwise beam search with this width.
    pub beam: i32,
    /// Size the encoder window to the clip (faster) instead of Whisper's full 30 s window.
    pub scaled_ctx: bool,
    /// Smallest sized window, in encoder positions (50 = 1 s, 1500 = the full 30 s).
    pub ctx_min: i32,
    /// Pass the Dictionary to the model as an initial prompt.
    pub prompt: bool,
    /// Temperature fallback step (0 = single pass).
    pub temperature_inc: f32,
    pub entropy_thold: f32,
    pub logprob_thold: f32,
    pub no_speech_thold: f32,
    /// Minimum clip length after padding, in samples.
    pub min_len: usize,
    /// Cap the output at this many tokens per second of speech, plus 12 (0 = no cap). Speech
    /// is ~3-4 tokens/s, so a decode that loops can't run far past what was said.
    pub max_tok_per_s: f32,
    /// Collapse a phrase repeated back to back ("send it. send it. send it.") to one copy.
    pub dedupe: bool,
    /// Longer takes are cut at pauses into pieces of at most this many seconds (0 = never).
    pub chunk_s: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        // Measured on 191 clips, 34 min: LibriSpeech (clean / 10 and 5 dB noise / very quiet /
        // pauses of 2 to 35 s / takes of 33 s to 3 min) plus synthetic dictation. Word error rate:
        // tiny.en 17.2%, base.en 12.7%, small.en 8.7% (large-v3-turbo, too big to ship, 6.2%).
        // A window sized to the clip with a floor of 768 scores as the full 30 s window does and
        // takes about half the time; a floor of 256 makes short clips worse. Beam 5 gains
        // nothing over greedy. Temperature fallback + token cap + loop collapse stop repetition.
        Tuning { beam: 0, scaled_ctx: true, ctx_min: 768, prompt: true, temperature_inc: 0.2, entropy_thold: 2.4, logprob_thold: -1.0, no_speech_thold: 0.6, min_len: RATE * 6 / 5, max_tok_per_s: 5.0, dedupe: true, chunk_s: 28.0 }
    }
}

impl Tuning {
    /// "beam=5,ctx=full,prompt=off,tinc=0.2,ent=2.4,logp=-1,nosp=0.6,min=1.2" (unknown keys ignored)
    pub fn parse(spec: &str) -> Tuning {
        let mut t = Tuning::default();
        for kv in spec.split(',').filter(|x| !x.is_empty()) {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            match k.trim() {
                "beam" => t.beam = v.parse().unwrap_or(t.beam),
                "ctx" => t.scaled_ctx = v != "full",
                "ctxmin" => t.ctx_min = v.parse().unwrap_or(t.ctx_min),
                "prompt" => t.prompt = v != "off",
                "tinc" => t.temperature_inc = v.parse().unwrap_or(t.temperature_inc),
                "ent" => t.entropy_thold = v.parse().unwrap_or(t.entropy_thold),
                "logp" => t.logprob_thold = v.parse().unwrap_or(t.logprob_thold),
                "nosp" => t.no_speech_thold = v.parse().unwrap_or(t.no_speech_thold),
                "min" => t.min_len = (v.parse::<f32>().unwrap_or(1.2) * RATE as f32) as usize,
                "maxtok" => t.max_tok_per_s = v.parse().unwrap_or(t.max_tok_per_s),
                "dedupe" => t.dedupe = v != "off",
                "chunk" => t.chunk_s = v.parse().unwrap_or(t.chunk_s),
                _ => {}
            }
        }
        t
    }
}

fn params<'a>(prompt: &'a str, audio_ctx: i32, t: &Tuning, speech_secs: f32) -> FullParams<'a, 'a> {
    let mut p = if t.beam > 0 {
        FullParams::new(SamplingStrategy::BeamSearch { beam_size: t.beam, patience: -1.0 })
    } else {
        FullParams::new(SamplingStrategy::Greedy { best_of: 1 })
    };
    p.set_language(Some("en"));
    p.set_n_threads(threads());
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_special(false);
    p.set_print_timestamps(false);
    p.set_no_timestamps(true);
    p.set_single_segment(true);
    p.set_no_context(true);
    p.set_suppress_blank(true);
    p.set_suppress_nst(true);
    p.set_temperature_inc(t.temperature_inc);
    p.set_entropy_thold(t.entropy_thold);
    p.set_logprob_thold(t.logprob_thold);
    p.set_no_speech_thold(t.no_speech_thold);
    p.set_audio_ctx(if t.scaled_ctx { audio_ctx } else { 0 });
    if t.max_tok_per_s > 0.0 {
        p.set_max_tokens((speech_secs * t.max_tok_per_s).ceil() as i32 + 12);
    }
    if !prompt.is_empty() {
        p.set_initial_prompt(prompt);
    }
    p
}

/// Loads the model once (and runs it on a second of silence so Metal compiles its kernels now).
fn load() -> Result<(), String> {
    let mut g = CTX.lock();
    if g.is_some() {
        return Ok(());
    }
    let path = PATH.get().ok_or("The speech model is missing from this install. Reinstall Murmur.")?;
    if std::env::var_os("MURMUR_WHISPER_LOG").is_none() {
        whisper_rs::install_logging_hooks();
    }
    let t = std::time::Instant::now();
    #[allow(unused_mut)]
    let mut cp = WhisperContextParameters::default();
    // the eval can turn the GPU off, to stand in for a computer without one
    #[cfg(test)]
    if std::env::var_os("MURMUR_CPU").is_some() {
        cp.use_gpu(false);
    }
    let ctx = WhisperContext::new_with_params(path, cp).map_err(|e| {
        let m = format!("Couldn't load the speech model: {e}");
        *LOAD_ERR.lock() = Some(m.clone());
        m
    })?;
    if let Ok(mut st) = ctx.create_state() {
        let _ = st.full(params("", 512, &Tuning::default(), 1.0), &vec![0.0f32; RATE]);
    }
    crate::report("local_stt_loaded", serde_json::json!({"ms": t.elapsed().as_millis() as u64}));
    *g = Some(ctx);
    *LOAD_ERR.lock() = None;
    Ok(())
}

/// Frees the model. Must run before the process exits (ggml's Metal device asserts at exit that
/// every buffer was released).
pub fn shutdown() {
    *CTX.lock() = None;
}

pub fn ready() -> bool {
    PATH.get().is_some() && LOAD_ERR.lock().is_none()
}

pub fn detail() -> String {
    if let Some(e) = LOAD_ERR.lock().clone() {
        return e;
    }
    if PATH.get().is_none() {
        return "The speech model is missing from this install. Reinstall Murmur.".into();
    }
    "Whisper small.en on this computer".into()
}

/// Collapses a run of the same phrase (2+ words, repeated back to back) into one copy: the
/// signature of a decode stuck in a loop. Single repeated words ("very very") are left alone.
pub fn collapse_repeats(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let key = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let keys: Vec<String> = words.iter().map(|w| key(w)).collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        // longest phrase starting at i that repeats immediately after itself
        let mut skipped = false;
        let max_n = (words.len() - i) / 2;
        for n in (2..=max_n).rev() {
            if keys[i..i + n] == keys[i + n..i + 2 * n] {
                // keep one copy, skip every following repeat
                let mut j = i + n;
                while j + n <= words.len() && keys[i..i + n] == keys[j..j + n] {
                    j += n;
                }
                out.extend_from_slice(&words[i..i + n]);
                i = j;
                skipped = true;
                break;
            }
        }
        if !skipped {
            out.push(words[i]);
            i += 1;
        }
    }
    out.join(" ")
}

/// Spelling hints from the Dictionary, in the style Whisper continues from.
fn initial_prompt(vocab: &[String]) -> String {
    let words: Vec<&str> = vocab.iter().map(|w| w.trim()).filter(|w| !w.is_empty()).take(40).collect();
    if words.is_empty() {
        String::new()
    } else {
        format!("Glossary: {}.", words.join(", "))
    }
}

/// Encoder context for a clip: Whisper uses 50 positions per second of audio. A little headroom
/// keeps accuracy; the full window is 1500 (30 s).
fn audio_ctx(samples: usize, min: i32) -> i32 {
    let secs = samples as f32 / RATE as f32;
    ((secs * 50.0).ceil() as i32 + 64).clamp(min.clamp(1, 1500), 1500)
}

/// Transcribes a finished 16 kHz recording on this computer. Returns "" when nothing was said.
pub fn transcribe(audio: &[f32], vocab: &[String]) -> Result<String, String> {
    transcribe_with(audio, vocab, &Tuning::default())
}

/// Wake-word check of one speech clip: a single decoding pass (no temperature-fallback retries,
/// which can re-run decoding up to five times on noisy room speech), a tight word cap and a
/// smaller window. Measured with small.en on 72 clips (42 with the wake phrase, clean and noisy):
/// 42 heard and about 50 ms a clip on an M5 Max, where the dictation settings heard 38. Not for
/// dictation: there the retries are what stop repetition loops.
pub fn transcribe_wake(audio: &[f32], vocab: &[String]) -> Result<String, String> {
    let one_pass = Tuning { temperature_inc: 0.0, max_tok_per_s: 4.0, ctx_min: 512, ..Tuning::default() };
    transcribe_with(audio, vocab, &one_pass)
}

pub fn transcribe_with(audio: &[f32], vocab: &[String], tune: &Tuning) -> Result<String, String> {
    let Some(t) = vad::trim_silence(audio) else { return Ok(String::new()) };
    load()?;
    let mut buf = t.audio;
    // quiet microphones: bring the peak up to a normal level (at most 20x)
    let peak = buf.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if peak > 0.0 && peak < 0.5 {
        let gain = (0.7 / peak).min(20.0);
        buf.iter_mut().for_each(|v| *v *= gain);
    }
    let prompt = if tune.prompt { initial_prompt(vocab) } else { String::new() };
    let g = CTX.lock();
    let ctx = g.as_ref().ok_or("The speech model didn't load")?;
    let mut state = ctx.create_state().map_err(|e| e.to_string())?;
    // Whisper reads 30 s at a time and, over a longer take, loses whatever falls past where it
    // stops in each window. So long takes go in piece by piece.
    let max = if tune.chunk_s > 0.0 { (tune.chunk_s * RATE as f32) as usize } else { usize::MAX };
    let pieces = vad::split_long(&buf, max);
    let whole = pieces.len() == 1;
    let mut out: Vec<String> = Vec::new();
    for piece in pieces {
        // a piece that is only a long pause has nothing to say
        let voiced_ms = if whole { t.voiced_ms } else { vad::voiced_ms(piece) };
        if voiced_ms < 160 {
            continue;
        }
        // Whisper is unreliable on very short clips: pad to at least 1.2 s
        let mut piece = piece.to_vec();
        if piece.len() < tune.min_len {
            piece.resize(tune.min_len, 0.0);
        }
        state.full(params(&prompt, audio_ctx(piece.len(), tune.ctx_min), tune, piece.len() as f32 / RATE as f32), &piece).map_err(|e| format!("Transcription failed: {e}"))?;
        let mut text = String::new();
        for i in 0..state.full_n_segments() {
            if let Some(seg) = state.get_segment(i) {
                if let Ok(s) = seg.to_str_lossy() {
                    text.push_str(&s);
                }
            }
        }
        let text = if tune.dedupe { collapse_repeats(text.trim()) } else { text.trim().to_string() };
        if vad::is_phantom(&text, voiced_ms) || (!prompt.is_empty() && text == prompt) || text.starts_with('[') || text.starts_with('(') {
            continue;
        }
        out.push(text);
    }
    if out.is_empty() {
        return Ok(String::new());
    }
    Ok(crate::stt::clean_transcript(&out.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_scales_with_length() {
        let min = Tuning::default().ctx_min;
        assert_eq!(audio_ctx(RATE, min), 768);
        assert_eq!(audio_ctx(RATE * 20, min), 1064);
        assert_eq!(audio_ctx(RATE * 60, min), 1500);
    }

    #[test]
    fn collapses_loops() {
        assert_eq!(collapse_repeats("Okay sounds good. Okay sounds good. Okay sounds good."), "Okay sounds good.");
        assert_eq!(collapse_repeats("Add milk to the list Coffee to the list Coffee to the list"), "Add milk to the list Coffee to the list");
        assert_eq!(collapse_repeats("it was very very good"), "it was very very good");
        assert_eq!(collapse_repeats("Ship it on Wednesday."), "Ship it on Wednesday.");
    }

    #[test]
    fn prompt_from_dictionary() {
        assert_eq!(initial_prompt(&[]), "");
        assert_eq!(initial_prompt(&["Murmur".into(), " ".into(), "Tauri".into()]), "Glossary: Murmur, Tauri.");
    }
}

/// Accuracy eval: `MURMUR_EVAL=set.json MURMUR_TUNES="default~;beam5~beam=5" MURMUR_VOCAB="A,B" cargo test --release
/// --lib eval -- --ignored --nocapture` prints one JSON line per clip and setting: {wav, cfg, hyp, ms, ms_all}.
/// `MURMUR_TUNES` is `name~spec` pairs split by `;` (`MURMUR_TUNE=spec` alone runs one unnamed setting).
/// Settings run one after another on each clip, `MURMUR_REPS=n` times round, so GPU load from other
/// programs lands on every setting alike; `ms` is the first pass, `ms_all` every pass.
/// `MURMUR_MODEL=other.bin` tries another model, `MURMUR_CPU=1 MURMUR_THREADS=4` runs without the GPU.
/// Run with `MURMUR_EVAL_SKIP_WARM=1` to skip the three untimed warm-up clips. See docs/accuracy.md.
#[cfg(test)]
mod eval {
    #[test]
    #[ignore]
    fn eval() {
        let Ok(set) = std::env::var("MURMUR_EVAL") else { return };
        let spec = std::env::var("MURMUR_TUNES").unwrap_or_default();
        let mut tunes: Vec<(String, super::Tuning)> = spec.split(';').filter(|x| !x.is_empty()).map(|kv| {
            let (name, s) = kv.split_once('~').unwrap_or((kv, ""));
            (name.to_string(), super::Tuning::parse(s))
        }).collect();
        if tunes.is_empty() {
            tunes.push((String::new(), super::Tuning::parse(&std::env::var("MURMUR_TUNE").unwrap_or_default())));
        }
        let reps: usize = std::env::var("MURMUR_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
        let vocab: Vec<String> = std::env::var("MURMUR_VOCAB").unwrap_or_default().split(',').filter(|w| !w.is_empty()).map(String::from).collect();
        super::init(None);
        let t = std::time::Instant::now();
        super::load().unwrap();
        println!("LOAD {}", t.elapsed().as_millis());
        let items: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(set).unwrap()).unwrap();
        let read = |wav: &str| -> Vec<f32> {
            let mut r = hound::WavReader::open(wav).unwrap();
            r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect()
        };
        // new shapes compile Metal pipelines on first use: keep that out of the timings
        if std::env::var_os("MURMUR_EVAL_SKIP_WARM").is_none() {
            for it in items.iter().take(3) {
                let x = read(it["wav"].as_str().unwrap());
                for (_, tune) in &tunes {
                    let _ = super::transcribe_with(&x, &vocab, tune);
                }
            }
        }
        for it in items {
            let wav = it["wav"].as_str().unwrap();
            let x = read(wav);
            let mut hyps = vec![String::new(); tunes.len()];
            let mut ms: Vec<Vec<u64>> = vec![Vec::new(); tunes.len()];
            for rep in 0..reps {
                for (i, (_, tune)) in tunes.iter().enumerate() {
                    let t = std::time::Instant::now();
                    let hyp = super::transcribe_with(&x, &vocab, tune).unwrap_or_else(|e| format!("ERROR {e}"));
                    ms[i].push(t.elapsed().as_millis() as u64);
                    if rep == 0 {
                        hyps[i] = hyp;
                    }
                }
            }
            for (i, (name, _)) in tunes.iter().enumerate() {
                println!("EVAL {}", serde_json::json!({"wav": wav, "cfg": name, "hyp": hyps[i], "ms": ms[i][0], "ms_all": ms[i]}));
            }
        }
        super::shutdown();
    }
}

/// Speed check on real recordings: `MURMUR_TEST_WAVS=a.wav,b.wav cargo test --release --lib bench -- --ignored --nocapture`
#[cfg(test)]
mod bench {
    #[test]
    #[ignore]
    fn bench() {
        let Ok(list) = std::env::var("MURMUR_TEST_WAVS") else { return };
        super::init(None);
        let t = std::time::Instant::now();
        super::load().unwrap();
        println!("load+warm: {} ms", t.elapsed().as_millis());
        for f in list.split(',') {
            let mut r = hound::WavReader::open(f).unwrap();
            let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
            for _ in 0..2 {
                let t = std::time::Instant::now();
                let out = super::transcribe(&x, &[]).unwrap();
                println!("{:.1}s audio -> {} ms: {out}", x.len() as f32 / 16000.0, t.elapsed().as_millis());
                if let Some(max) = std::env::var("MURMUR_MAX_MS").ok().and_then(|v| v.parse::<u128>().ok()) {
                    assert!(t.elapsed().as_millis() <= max, "slower than {max} ms: is whisper.cpp built with optimisation?");
                }
            }
        }
        super::shutdown();
    }
}
