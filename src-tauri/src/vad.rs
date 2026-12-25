//! Shared audio helpers for speech recognition: an energy VAD that trims silence (and decides
//! "nothing was said"), 16 kHz WAV encoding, and a filter for phrases speech models invent from
//! silence ("Thank you.", "Thanks for watching!").

const RATE: usize = 16_000;
const FRAME: usize = RATE / 50; // 20 ms

// ───────────────────────────── voice activity ─────────────────────────────

fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
}

/// Result of trimming: the samples to upload and how much of them is voiced.
pub struct Trimmed {
    pub audio: Vec<f32>,
    pub voiced_ms: usize,
}

/// Second-order IIR section (RBJ cookbook), used to band-limit the signal the VAD looks at.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn new(high_pass: bool, freq: f32) -> Self {
        let w = std::f32::consts::TAU * freq / RATE as f32;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let b = if high_pass { [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0] } else { [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0] };
        Biquad { b: [b[0] / a0, b[1] / a0, b[2] / a0], a: [-2.0 * cos / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The speech band (200 Hz – 4 kHz): fans, air conditioning, traffic rumble, mains hum and hiss
/// mostly fall outside it, so they no longer look like speech (or hide it).
pub fn speech_band(x: &[f32]) -> Vec<f32> {
    let (mut hp, mut hp2, mut lp) = (Biquad::new(true, 200.0), Biquad::new(true, 200.0), Biquad::new(false, 4000.0));
    x.iter().map(|&v| lp.run(hp2.run(hp.run(v)))).collect()
}

fn db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}

/// Per-20 ms-frame speech decision. Looks at speech-band energy only, and sets the threshold
/// from the clip's own contrast: the noise floor is the quietest 10% of frames, the speech level
/// the loudest 5%. In a quiet room that asks for ~9.5 dB above the floor (as before); in a noisy
/// one, where speech stands out by less, the margin shrinks with it (down to 3 dB), so speech at
/// 0–5 dB SNR is still found. Gaps under 100 ms between speech frames are bridged.
fn voiced_frames(x: &[f32]) -> Vec<bool> {
    let band = speech_band(x);
    let frames: Vec<f32> = band.chunks(FRAME).map(|f| db(rms(f))).collect();
    if frames.is_empty() {
        return vec![];
    }
    let mut sorted = frames.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = sorted[sorted.len() / 10].max(db(1e-4));
    let peak = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let margin = (0.4 * (peak - floor)).clamp(3.0, 9.5);
    let thresh = (floor + margin).max(db(0.003));
    let mut voiced: Vec<bool> = frames.iter().map(|&e| e > thresh).collect();
    // bridge short gaps (stops and plosives inside a word)
    let mut last: Option<usize> = None;
    for i in 0..voiced.len() {
        if voiced[i] {
            if let Some(l) = last {
                if i - l > 1 && i - l <= 5 {
                    voiced[l + 1..i].iter_mut().for_each(|v| *v = true);
                }
            }
            last = Some(i);
        }
    }
    voiced
}

/// Energy VAD (see `voiced_frames`). Keeps 300 ms around speech; returns None when there is less
/// than ~150 ms of speech in total.
pub fn trim_silence(x: &[f32]) -> Option<Trimmed> {
    let voiced = voiced_frames(x);
    let n_voiced = voiced.iter().filter(|&&v| v).count();
    if n_voiced < 8 {
        return None;
    }
    let first = voiced.iter().position(|&v| v)?;
    let last = voiced.iter().rposition(|&v| v)?;
    let pad = 15; // 300 ms
    let start = first.saturating_sub(pad) * FRAME;
    let end = ((last + 1 + pad) * FRAME).min(x.len());
    Some(Trimmed { audio: x[start..end].to_vec(), voiced_ms: n_voiced * 20 })
}

/// Cuts a long take into pieces of at most `max` samples, each cut in the middle of the quietest
/// 400 ms of the last part of the piece (a breath or a pause), so no word is split. Nothing is
/// dropped: the pieces joined are the input.
pub fn split_long(x: &[f32], max: usize) -> Vec<&[f32]> {
    const QUIET: usize = 20; // frames: 400 ms
    let max = max.max(QUIET * FRAME * 4);
    if x.len() <= max {
        return vec![x];
    }
    let power: Vec<f32> = speech_band(x).chunks(FRAME).map(|f| f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).collect();
    let mut out = Vec::new();
    let mut start = 0;
    while x.len() - start > max {
        // look for the cut in the last 40% of the piece
        let (lo, hi) = ((start + max * 6 / 10) / FRAME, (start + max) / FRAME);
        let from = (lo..=hi - QUIET).min_by(|&a, &b| {
            let e = |i: usize| power[i..i + QUIET].iter().sum::<f32>();
            e(a).partial_cmp(&e(b)).unwrap_or(std::cmp::Ordering::Equal)
        }).unwrap_or(hi - QUIET);
        let cut = (from + QUIET / 2) * FRAME;
        out.push(&x[start..cut]);
        start = cut;
    }
    out.push(&x[start..]);
    out
}

/// Whether there is enough speech here to be worth transcribing (same bar as `trim_silence`).
pub fn voiced_ms(x: &[f32]) -> usize {
    voiced_frames(x).iter().filter(|&&v| v).count() * 20
}

/// 16 kHz mono 16-bit PCM WAV in memory, normalized so quiet microphones still upload a clear signal.
pub fn wav_bytes(audio: &[f32]) -> Vec<u8> {
    let peak = audio.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let gain = if peak > 0.0 { (0.8 / peak).clamp(1.0, 20.0) } else { 1.0 };
    let data_len = (audio.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&(RATE as u32).to_le_bytes());
    b.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for v in audio {
        b.extend_from_slice(&(((v * gain).clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

// ───────────────────────────── hallucinations ─────────────────────────────

/// Phrases speech models produce from silence or breath noise (subtitle credits in their
/// training data). Dropped only when there was very little actual speech.
const PHANTOMS: [&str; 14] = [
    "thank you", "thanks", "thank you very much", "thanks for watching", "thank you for watching",
    "thanks for watching!", "you", "so", "the", "oh", "bye", "okay", "subtitles by the amara.org community", "please subscribe",
];

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '.').collect::<String>().trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

pub fn is_phantom(text: &str, voiced_ms: usize) -> bool {
    let n = norm(text);
    if n.is_empty() {
        return true;
    }
    if n.starts_with("subtitles by") || n.starts_with("transcribed by") || n.starts_with("captions by") {
        return true;
    }
    voiced_ms < 1_200 && PHANTOMS.iter().any(|p| norm(p) == n)
}
/// Whether a failure is worth retrying with the OS recognizer (network/server trouble), as
/// opposed to something the user must fix (sign-in).
pub fn is_transient(err: &str) -> bool {
    err.starts_with("Network") || err.contains("busy") || err.contains("timed out") || err.contains("limit was reached")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: usize, amp: f32) -> Vec<f32> {
        (0..RATE * ms / 1000).map(|i| amp * (i as f32 * 0.07).sin()).collect()
    }

    #[test]
    fn silence_is_skipped() {
        assert!(trim_silence(&vec![0.0; RATE * 2]).is_none());
        assert!(trim_silence(&tone(2000, 0.001)).is_none());
    }

    #[test]
    fn trims_around_speech() {
        let mut x = vec![0.0005; RATE];
        x.extend(tone(1000, 0.3));
        x.extend(vec![0.0005; RATE]);
        let t = trim_silence(&x).unwrap();
        assert!(t.voiced_ms >= 900 && t.voiced_ms <= 1020, "{}", t.voiced_ms);
        // 1 s of speech + 2 × 300 ms padding
        assert!(t.audio.len() <= RATE * 17 / 10 && t.audio.len() >= RATE * 15 / 10, "{}", t.audio.len());
    }

    fn noise(n: usize, amp: f32, seed: u32) -> Vec<f32> {
        // xorshift white noise
        let mut x = seed.max(1);
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; (x as f32 / u32::MAX as f32 * 2.0 - 1.0) * amp }).collect()
    }

    fn voice(ms: usize, amp: f32) -> Vec<f32> {
        // 150 Hz voice with harmonics, syllable-rate modulated
        (0..RATE * ms / 1000).map(|i| {
            let t = i as f32 / RATE as f32;
            let env = 0.6 + 0.4 * (t * 4.0 * std::f32::consts::TAU).sin();
            env * amp * (1..8).map(|h| (t * 150.0 * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum::<f32>()
        }).collect()
    }

    #[test]
    fn finds_speech_in_white_noise_at_low_snr() {
        // ~3 dB SNR: the old fixed 3x-floor threshold called this silence
        let n = noise(RATE * 3, 0.1, 9);
        let mut x = n.clone();
        let v = voice(1000, 0.1);
        x[RATE..RATE * 2].iter_mut().zip(&v).for_each(|(a, b)| *a += b);
        let t = trim_silence(&x).expect("speech in noise was dropped");
        assert!(t.voiced_ms >= 300 && t.voiced_ms <= 1400, "{}", t.voiced_ms);
    }

    #[test]
    fn rumble_is_not_speech() {
        // loud 50 Hz hum + a little hiss, no speech: nothing to transcribe
        let x: Vec<f32> = (0..RATE * 3).map(|i| 0.3 * (i as f32 / RATE as f32 * 50.0 * std::f32::consts::TAU).sin()).zip(noise(RATE * 3, 0.002, 3)).map(|(a, b)| a + b).collect();
        assert!(trim_silence(&x).is_none());
        // the same hum under speech doesn't hide it either
        let mut y = x.clone();
        y[RATE..RATE * 2].iter_mut().zip(voice(1000, 0.08)).for_each(|(a, b)| *a += b);
        assert!(trim_silence(&y).is_some());
    }

    #[test]
    fn steady_noise_alone_is_nothing() {
        assert!(trim_silence(&noise(RATE * 3, 0.05, 5)).is_none());
    }

    #[test]
    fn long_takes_split_at_pauses() {
        // 4 × (8 s of speech + 1 s of silence), pieces of at most 20 s
        let mut x = Vec::new();
        for _ in 0..4 {
            x.extend(voice(8000, 0.2));
            x.extend(vec![0.0; RATE]);
        }
        let parts = split_long(&x, RATE * 20);
        assert_eq!(parts.concat(), x);
        assert!(parts.len() > 1);
        let mut at = 0;
        for p in &parts[..parts.len() - 1] {
            assert!(p.len() <= RATE * 20, "{}", p.len());
            at += p.len();
            assert_eq!(x[at], 0.0, "cut inside speech at {at}");
        }
        assert_eq!(split_long(&x[..RATE * 5], RATE * 20).len(), 1);
    }

    #[test]
    fn wav_header() {
        let b = wav_bytes(&[0.0, 0.5, -0.5]);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(b.len(), 44 + 6);
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 16_000);
    }

    #[test]
    fn phantoms() {
        assert!(is_phantom("Thank you.", 400));
        assert!(!is_phantom("Thank you.", 3000));
        assert!(is_phantom("Subtitles by the Amara.org community", 5000));
        assert!(!is_phantom("Ship it on Tuesday.", 400));
        assert!(is_phantom("  ", 4000));
    }

}

/// Noisy-room evaluation through the app's real gate (has_speech → trim → Whisper):
/// `MURMUR_VAD_EVAL=set.json cargo test --release --lib vad_eval -- --ignored --nocapture`
/// where set.json is `[{"wav": "...", "text": "..."}]` ("" text = noise only, nothing should be typed).
#[cfg(test)]
mod eval {
    #[test]
    #[ignore]
    fn vad_eval() {
        let Ok(set) = std::env::var("MURMUR_VAD_EVAL") else { return };
        crate::local_stt::init(None);
        let items: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(set).unwrap()).unwrap();
        for it in items {
            let wav = it["wav"].as_str().unwrap();
            let mut r = hound::WavReader::open(wav).unwrap();
            let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
            let t = std::time::Instant::now();
            let gate = crate::audio::has_speech(&x);
            let trim_t = std::time::Instant::now();
            let trimmed = super::trim_silence(&x);
            let trim_us = trim_t.elapsed().as_micros() as u64;
            let hyp = if gate { crate::local_stt::transcribe(&x, &[]).unwrap_or_default() } else { String::new() };
            let voiced = trimmed.as_ref().map(|t| t.voiced_ms).unwrap_or(0);
            let hyp = if super::is_phantom(&hyp, voiced) { String::new() } else { hyp };
            println!("EVAL {}", serde_json::json!({"wav": wav, "hyp": hyp, "gate": gate, "kept_s": trimmed.map(|t| t.audio.len() as f32 / 16000.0), "trim_us": trim_us, "ms": t.elapsed().as_millis() as u64}));
        }
        crate::local_stt::shutdown();
    }
}
