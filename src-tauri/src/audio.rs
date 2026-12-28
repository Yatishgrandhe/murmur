//! Microphone capture on a dedicated thread (cpal streams aren't Send on macOS),
//! live level metering for the overlay waves, resampling to 16 kHz mono for Whisper,
//! and tiny synthesized UI sounds.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type Captured = Result<(Vec<f32>, u32), String>;

pub struct Recording {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Captured>>,
    /// Set when the microphone stopped sending audio mid-take (unplugged, AirPods dropped, Mac slept).
    lost: Arc<AtomicBool>,
}

impl Recording {
    /// Starts capturing. `on_level` is called ~30×/s with a 0..1 loudness value; `on_fail` once if
    /// the microphone can't be opened (`finish` then returns the reason) or stops sending audio
    /// mid-take (`finish` then returns what was captured, and `lost` says so).
    pub fn start(on_level: impl Fn(f32) + Send + 'static, on_fail: impl FnOnce() + Send + 'static) -> Recording {
        let stop = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicBool::new(false));
        let (s2, l2) = (stop.clone(), lost.clone());
        let handle = std::thread::Builder::new()
            .name("murmur-mic".into())
            .spawn(move || {
                let mut on_fail = Some(on_fail);
                let res = capture(s2, l2, on_level, || {
                    if let Some(f) = on_fail.take() {
                        f()
                    }
                });
                if res.is_err() {
                    if let Some(f) = on_fail.take() {
                        f()
                    }
                }
                res
            })
            .expect("spawn mic thread");
        Recording { stop, handle: Some(handle), lost }
    }

    /// Whether the microphone dropped out during this take; read it after `finish` (keep the flag first).
    pub fn lost_flag(&self) -> Arc<AtomicBool> {
        self.lost.clone()
    }

    /// Stops and returns 16 kHz mono samples.
    pub fn finish(mut self) -> Result<Vec<f32>, String> {
        self.stop.store(true, Ordering::SeqCst);
        let (samples, rate) = self
            .handle
            .take()
            .unwrap()
            .join()
            .map_err(|_| "Microphone thread crashed".to_string())??;
        if !samples.is_empty() && samples.iter().all(|&s| s == 0.0) {
            return Err(mic_denied_message());
        }
        Ok(resample_to_16k(&samples, rate))
    }
}

impl Recording {
    /// A take fed from audio captured elsewhere (16 kHz mono): the result is `lead` followed by every
    /// chunk received, with the same level meter as the microphone. Ends on `finish` or drop. A closed
    /// channel only lets the level die away, so the pause can still end the take.
    pub fn fed(lead: Vec<f32>, rx: Receiver<Vec<f32>>, on_level: impl Fn(f32) + Send + 'static) -> Recording {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let handle = std::thread::Builder::new()
            .name("murmur-feed".into())
            .spawn(move || Ok((feed(s2, lead, rx, on_level), 16_000)))
            .expect("spawn feed thread");
        Recording { stop, handle: Some(handle), lost: Arc::default() }
    }
}

fn feed(stop: Arc<AtomicBool>, mut samples: Vec<f32>, rx: Receiver<Vec<f32>>, on_level: impl Fn(f32)) -> Vec<f32> {
    let mut level = 0.0f32;
    let mut starved = 0u32;
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(33));
        let start = samples.len();
        rx.try_iter().for_each(|c| samples.extend(c));
        if samples.len() > start {
            starved = 0;
            level = smooth(level, loudness(&samples[start..]));
        } else {
            // a chunk a tick or two late is jitter, not silence
            starved += 1;
            if starved > 3 {
                level = smooth(level, 0.0);
            }
        }
        on_level(level);
    }
    rx.try_iter().for_each(|c| samples.extend(c));
    samples
}

/// The meter rises at once and falls gently.
fn smooth(prev: f32, v: f32) -> f32 {
    if v > prev {
        v
    } else {
        prev * 0.82 + v * 0.18
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn mic_denied_message() -> String {
    if cfg!(target_os = "macos") {
        "Microphone is blocked. Allow Murmur in System Settings › Privacy & Security › Microphone.".into()
    } else {
        "Microphone is blocked. Allow desktop apps in Settings › Privacy › Microphone.".into()
    }
}

/// Name/format of the microphone used last (for the diagnostic log).
pub static LAST_DEVICE: Mutex<String> = Mutex::new(String::new());

/// Streams the microphone continuously (wake word), handing over 16 kHz mono chunks ~30×/s
/// until `stop` is set.
pub fn stream_mic(stop: Arc<AtomicBool>, mut on_chunk: impl FnMut(&[f32])) -> Result<(), String> {
    let buf: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let level = Arc::new(AtomicU32::new(0));
    let gone = Arc::new(AtomicBool::new(false));
    let (stream, rate) = open_input(buf.clone(), level, gone.clone())?;
    // Windows privacy settings that block the mic make it deliver exact zeros forever.
    // ~3 s of them in a row means "blocked", so report it instead of listening to nothing.
    let mut zero_run = 0usize;
    let mut last_audio = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(33));
        let raw = std::mem::take(&mut *buf.lock());
        if gone.load(Ordering::SeqCst) || (raw.is_empty() && last_audio.elapsed() > MIC_SILENT) {
            // unplugged, or switched off: the stream never recovers, so let the caller reopen it
            return Err("The microphone stopped sending audio".into());
        }
        if !raw.is_empty() {
            last_audio = Instant::now();
            let chunk = resample_to_16k(&raw, rate);
            if cfg!(windows) {
                if chunk.iter().all(|&s| s == 0.0) {
                    zero_run += chunk.len();
                } else {
                    zero_run = 0;
                }
                if zero_run >= 3 * 16_000 {
                    drop(stream);
                    return Err(mic_denied_message());
                }
            }
            on_chunk(&chunk);
        }
    }
    drop(stream);
    Ok(())
}

/// A working microphone sends audio many times a second, silence included. None for this long
/// means it's gone.
const MIC_SILENT: Duration = Duration::from_secs(3);

/// Whether a microphone that has been quiet for `silent` is gone. One that never sent anything gets
/// longer: Bluetooth headsets take a few seconds to switch to their microphone.
fn dropped_out(had_audio: bool, silent: Duration) -> bool {
    silent > if had_audio { MIC_SILENT } else { Duration::from_secs(10) }
}

fn no_mic_message() -> String {
    "No microphone found. Connect one, or AirPods or a headset, and try again.".into()
}

/// macOS reports a default input even when there is none, and it fails to open with a code nobody
/// can read. `any_input`: whether the computer has any microphone at all.
fn open_error(e: impl std::fmt::Display, any_input: bool) -> String {
    if any_input {
        format!("Microphone unavailable: {e}")
    } else {
        no_mic_message()
    }
}

fn open_input(buf: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>, gone: Arc<AtomicBool>) -> Result<(cpal::Stream, u32), String> {
    let host = cpal::default_host();
    let dev = host.default_input_device().ok_or_else(no_mic_message)?;
    let cfg = dev
        .default_input_config()
        .map_err(|e| open_error(e, host.input_devices().is_ok_and(|mut d| d.next().is_some())))?;
    *LAST_DEVICE.lock() = format!("{} · {} Hz · {} ch · {:?}", dev.name().unwrap_or_default(), cfg.sample_rate().0, cfg.channels(), cfg.sample_format());
    let rate = cfg.sample_rate().0;
    let ch = cfg.channels() as usize;
    // the device went away (unplugged, AirPods out of range): the stream will never deliver again
    let err_fn = move |e: cpal::StreamError| {
        eprintln!("murmur: audio stream error: {e}");
        gone.store(true, Ordering::SeqCst);
    };
    let stream_cfg: cpal::StreamConfig = cfg.clone().into();

    macro_rules! build {
        ($t:ty, $conv:expr) => {{
            let (b, l) = (buf.clone(), level.clone());
            dev.build_input_stream(
                &stream_cfg,
                move |d: &[$t], _: &_| {
                    let conv = $conv;
                    push(d.chunks(ch).map(|f| f.iter().map(|&s| conv(s)).sum::<f32>() / ch as f32), &b, &l)
                },
                err_fn,
                None,
            )
        }};
    }
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => build!(f32, |s: f32| s),
        cpal::SampleFormat::I16 => build!(i16, |s: i16| s as f32 / 32768.0),
        cpal::SampleFormat::U16 => build!(u16, |s: u16| (s as f32 - 32768.0) / 32768.0),
        cpal::SampleFormat::I32 => build!(i32, |s: i32| s as f32 / 2147483648.0),
        f => return Err(format!("Unsupported microphone format {f:?}")),
    }
    .map_err(|e| format!("Couldn't open microphone: {e}"))?;
    stream.play().map_err(|e| format!("Couldn't start microphone: {e}"))?;
    Ok((stream, rate))
}

fn capture(stop: Arc<AtomicBool>, lost: Arc<AtomicBool>, on_level: impl Fn(f32), mut on_lost: impl FnMut()) -> Captured {
    let buf: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::with_capacity(48_000 * 30)));
    let level = Arc::new(AtomicU32::new(0));
    let gone = Arc::new(AtomicBool::new(false));
    let (stream, rate) = open_input(buf.clone(), level.clone(), gone.clone())?;

    let (mut got, mut last_audio) = (0, Instant::now());
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(33));
        let len = buf.lock().len();
        if len > got {
            (got, last_audio) = (len, Instant::now());
        } else if gone.load(Ordering::SeqCst) || dropped_out(got > 0, last_audio.elapsed()) {
            // unplugged mid-take (or the Mac slept and the stream died): the meter would stay where it was
            // and the take would never go quiet, so end it now with what was captured
            level.store(0, Ordering::Relaxed);
            if !lost.swap(true, Ordering::SeqCst) {
                on_lost();
            }
        }
        on_level(f32::from_bits(level.load(Ordering::Relaxed)));
    }
    drop(stream);
    let samples = std::mem::take(&mut *buf.lock());
    Ok((samples, rate))
    // note: replay() mirrors this loop for self-tests
}

fn push(mono: impl Iterator<Item = f32>, buf: &Mutex<Vec<f32>>, level: &AtomicU32) {
    let mut b = buf.lock();
    let start = b.len();
    b.extend(mono);
    let chunk = &b[start..];
    if chunk.is_empty() {
        return;
    }
    let v = loudness(chunk);
    let prev = f32::from_bits(level.load(Ordering::Relaxed));
    level.store(smooth(prev, v).to_bits(), Ordering::Relaxed);
}

/// Perceptual-ish loudness: speech RMS ~0.01–0.2 → 0..1.
fn loudness(chunk: &[f32]) -> f32 {
    let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len().max(1) as f32).sqrt();
    ((rms.max(1e-5).log10() + 2.6) / 2.0).clamp(0.0, 1.0)
}

impl Recording {
    /// Self-test source: plays back recorded samples in real time instead of the microphone,
    /// driving the same level meter, so the whole app can be exercised without a person talking.
    pub fn replay(samples: Vec<f32>, rate: u32, on_level: impl Fn(f32) + Send + 'static) -> Recording {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let handle = std::thread::spawn(move || {
            let chunk = (rate / 30).max(1) as usize;
            let mut level = 0.0f32;
            let (mut played, t0) = (0, std::time::Instant::now());
            while !s2.load(Ordering::SeqCst) {
                // by the clock, so a slow tick doesn't fall behind real time
                let end = ((t0.elapsed().as_secs_f32() * rate as f32) as usize + chunk).min(samples.len());
                let v = if played < end { loudness(&samples[played..end]) } else { 0.0 };
                played = end;
                level = smooth(level, v);
                on_level(level);
                std::thread::sleep(Duration::from_millis(33));
            }
            // like a microphone: only what was "said" before the take ended
            let mut samples = samples;
            samples.truncate(played);
            Ok((samples, rate))
        });
        Recording { stop, handle: Some(handle), lost: Arc::default() }
    }
}

/// Reads a WAV file as mono f32 (used by the self-test).
pub fn read_wav(path: &str) -> Result<(Vec<f32>, u32), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map_while(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map_while(Result::ok).map(|x| x as f32 / scale).collect()
        }
    };
    let mono = raw.chunks(spec.channels as usize).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    Ok((mono, spec.sample_rate))
}

/// Resample mono audio to 16 kHz. Integer ratios use box-filter decimation;
/// others a moving-average anti-alias filter + linear interpolation (plenty for speech).
pub fn resample_to_16k(x: &[f32], rate: u32) -> Vec<f32> {
    const OUT: u32 = 16_000;
    if rate == OUT || x.is_empty() {
        return x.to_vec();
    }
    if rate.is_multiple_of(OUT) {
        let f = (rate / OUT) as usize;
        return x.chunks(f).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    }
    let ratio = rate as f64 / OUT as f64;
    let src: Vec<f32> = if ratio > 1.0 {
        let w = ratio.ceil() as usize;
        let mut acc = 0.0f32;
        let mut out = Vec::with_capacity(x.len());
        for i in 0..x.len() {
            acc += x[i];
            if i >= w {
                acc -= x[i - w];
            }
            out.push(acc / (i + 1).min(w) as f32);
        }
        out
    } else {
        x.to_vec()
    };
    let n = ((x.len() as f64) / ratio).floor() as usize;
    (0..n)
        .map(|i| {
            let p = i as f64 * ratio;
            let j = p.floor() as usize;
            let t = (p - j as f64) as f32;
            let a = src[j.min(src.len() - 1)];
            let b = src[(j + 1).min(src.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

/// Loudness gate so silence doesn't reach Whisper (which hallucinates "Thank you." on silence).
pub fn has_speech(x: &[f32]) -> bool {
    if x.len() < 16_000 / 4 {
        return false;
    }
    // loudest and quietest 100 ms windows
    let (lo, hi) = x
        .as_chunks::<1600>().0
        .iter()
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .fold((f32::MAX, 0.0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
    // a low-gain mic records speech below the plain threshold: then it must stand out from the rest
    // of the take (steady hiss or hum doesn't)
    hi > 0.006 || (hi > 0.0025 && hi > lo * 2.5)
}

#[derive(Clone, Copy)]
pub enum Blip {
    Start,
    Stop,
    Error,
}

/// Plays a short, soft synthesized chime on the default output device.
pub fn blip(kind: Blip) {
    std::thread::spawn(move || {
        let _ = (|| -> Option<()> {
            let dev = cpal::default_host().default_output_device()?;
            let cfg = dev.default_output_config().ok()?;
            let rate = cfg.sample_rate().0 as f32;
            let ch = cfg.channels() as usize;
            let notes: &[(f32, f32)] = match kind {
                Blip::Start => &[(659.25, 0.07), (987.77, 0.11)],
                Blip::Stop => &[(987.77, 0.06), (739.99, 0.10)],
                Blip::Error => &[(293.66, 0.09), (246.94, 0.16)],
            };
            let mut wave = Vec::new();
            for &(f, d) in notes {
                let n = (d * rate) as usize;
                for i in 0..n {
                    let t = i as f32 / rate;
                    let env = (t / 0.006).min(1.0) * (-(t / d) * 4.0).exp();
                    let s = (std::f32::consts::TAU * f * t).sin() * 0.6 + (std::f32::consts::TAU * f * 2.0 * t).sin() * 0.12;
                    wave.push(s * env * 0.16);
                }
            }
            let len = wave.len();
            let wave = Arc::new(wave);
            let pos = Arc::new(Mutex::new(0usize));
            let stream_cfg = cfg.config();
            // The wave is f32 in -1..1; convert it to whatever sample format the device wants.
            macro_rules! out {
                ($t:ty, $conv:expr) => {{
                    let (w2, p2) = (wave.clone(), pos.clone());
                    let conv = $conv;
                    dev.build_output_stream(
                        &stream_cfg,
                        move |out: &mut [$t], _: &_| {
                            let mut p = p2.lock();
                            for frame in out.chunks_mut(ch) {
                                let v = w2.get(*p).copied().unwrap_or(0.0);
                                *p += 1;
                                let s: $t = conv(v);
                                frame.iter_mut().for_each(|x| *x = s);
                            }
                        },
                        |_| {},
                        None,
                    )
                }};
            }
            let stream = match cfg.sample_format() {
                cpal::SampleFormat::F32 => out!(f32, |v: f32| v),
                cpal::SampleFormat::I16 => out!(i16, |v: f32| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16),
                cpal::SampleFormat::I32 => out!(i32, |v: f32| (v.clamp(-1.0, 1.0) * i32::MAX as f32) as i32),
                _ => return None,
            }
            .ok()?;
            stream.play().ok()?;
            std::thread::sleep(Duration::from_secs_f32(len as f32 / rate + 0.08));
            Some(())
        })();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_microphone_that_stops_is_noticed_but_a_slow_one_is_not() {
        let s = Duration::from_secs;
        assert!(!dropped_out(true, s(2)));
        assert!(dropped_out(true, s(4)), "AirPods out of range mid-take");
        assert!(!dropped_out(false, s(4)), "a headset still switching on");
        assert!(dropped_out(false, s(11)));
    }

    #[test]
    fn resample_lengths() {
        let x = vec![0.5f32; 48_000];
        assert_eq!(resample_to_16k(&x, 48_000).len(), 16_000);
        assert_eq!(resample_to_16k(&vec![0.5f32; 44_100], 44_100).len(), 16_000);
        assert_eq!(resample_to_16k(&vec![0.5f32; 16_000], 16_000).len(), 16_000);
        assert!((resample_to_16k(&x, 48_000)[100] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn resample_keeps_low_tone() {
        // 200 Hz tone at 44.1 kHz should survive with ~unchanged amplitude
        let x: Vec<f32> = (0..44_100).map(|i| (i as f32 / 44_100.0 * 200.0 * std::f32::consts::TAU).sin()).collect();
        let y = resample_to_16k(&x, 44_100);
        let peak = y[1000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.9 && peak < 1.01, "peak {peak}");
    }

    #[test]
    fn speech_gate() {
        assert!(!has_speech(&vec![0.0; 32_000]));
        assert!(!has_speech(&vec![0.3; 1_000]));
        let tone: Vec<f32> = (0..32_000).map(|i| 0.1 * (i as f32 * 0.05).sin()).collect();
        assert!(has_speech(&tone));
        // low-gain mic: quiet words between silences count, the same level held steady doesn't
        let words: Vec<f32> = (0..32_000).map(|i| if i / 4000 % 2 == 0 { 0.006 * (i as f32 * 0.05).sin() } else { 0.0 }).collect();
        assert!(has_speech(&words));
        assert!(!has_speech(&(0..32_000).map(|i| 0.006 * (i as f32 * 0.05).sin()).collect::<Vec<_>>()));
    }
}

/// Minimum of the values seen over the last `window` (ms): the noise floor. Unlike "lowest value
/// ever", one quiet reading (the meter's 0 before the mic's first callback) only lasts one window,
/// and the floor follows a room that gets louder (a fan turning on) within that window.
pub(crate) struct RollingMin {
    window: f32,
    /// (time, value), values increasing from front to back (a monotonic queue)
    q: std::collections::VecDeque<(f32, f32)>,
}

impl RollingMin {
    pub(crate) fn new(window_ms: f32) -> Self {
        RollingMin { window: window_ms, q: std::collections::VecDeque::new() }
    }

    pub(crate) fn push(&mut self, t_ms: f32, v: f32) {
        while self.q.back().is_some_and(|&(_, b)| b >= v) {
            self.q.pop_back();
        }
        self.q.push_back((t_ms, v));
        while self.q.front().is_some_and(|&(t, _)| t_ms - t > self.window) {
            self.q.pop_front();
        }
    }

    /// None until something was pushed.
    pub(crate) fn min(&self) -> Option<f32> {
        self.q.front().map(|&(_, v)| v)
    }
}

/// Decides when a hands-free take is over.
///
/// A moment counts as the user speaking when the level is
/// - above the background noise (a rolling minimum, so it adapts to the room), and
/// - not very far below the user's own voice level, once that is known. Only faint sound is ignored
///   this way: cutting the user off when they speak softer is worse than waiting on someone else;
/// - for at least `MIN_RUN_MS`: a click, a cough or a bumped desk doesn't restart the pause.
///
/// The take ends `pause_ms` after the user's last speech. Speaking again during that pause always
/// keeps it going (the pause can't fire while a run of speech is under way).
pub struct EndOfSpeech {
    floor: RollingMin,
    /// the mic has delivered sound (the meter reads exactly 0 until its first callback)
    live: bool,
    /// typical level of the user's speech (None until they've said something)
    voice: Option<f32>,
    /// sum of levels in confirmed speech so far, to seed `voice` with a mean rather than one reading
    voice_sum: f32,
    voice_n: u32,
    /// current run of above-gate sound: its length, whether it is long enough to be speech
    run_ms: f32,
    run_sum: f32,
    run_n: u32,
    run_confirmed: bool,
    speech_ms: f32,
    last_speech_ms: f32,
    t_ms: f32,
    /// time spent in `push`: the only time that counts toward giving up on silence
    push_ms: f32,
    /// speech was heard before this take began (see `assume_spoke`)
    heard: bool,
    pause_ms: f32,
    fired: bool,
}

impl Default for EndOfSpeech {
    fn default() -> Self {
        Self::new()
    }
}

impl EndOfSpeech {
    /// Default pause after speech that ends the take.
    pub const PAUSE_MS: f32 = 3000.0;
    /// Shortest / longest pause the setting may ask for.
    pub const MIN_PAUSE_MS: f32 = crate::settings::END_PAUSE_RANGE.0 as f32;
    pub const MAX_PAUSE_MS: f32 = crate::settings::END_PAUSE_RANGE.1 as f32;
    /// Speech needed before a pause can end the take (ignores coughs, clicks, the start chime).
    pub const MIN_SPEECH_MS: f32 = 250.0;
    /// The start chime plays through the speakers as the mic opens: don't count it as speech.
    pub const GRACE_MS: f32 = 200.0;
    /// Give up if nothing was said at all.
    pub const NO_SPEECH_MS: f32 = 15_000.0;
    /// Longest hands-free take (10 minutes).
    pub const MAX_MS: f32 = 600_000.0;
    /// How far above the noise floor speech must be (level units: 0.5 = 20 dB). It grows with the
    /// floor: a quiet room hardly moves the meter (so a low-gain mic's speech at 0.10 registers),
    /// a noisy one swings more.
    pub const ABOVE_QUIET_FLOOR: f32 = 0.06;
    pub const ABOVE_FLOOR: f32 = 0.12;
    /// Sound this far below the user's voice is ignored (0.45 = 18 dB). People soften by 10 dB or
    /// more within a sentence, so this only drops faint sound.
    pub const BELOW_VOICE: f32 = 0.45;
    /// Shortest run of sound that is speech: clicks, taps and knocks are shorter.
    pub const MIN_RUN_MS: f32 = 100.0;
    /// Noise-floor window: long enough to always include a breath, so the floor never climbs into the
    /// voice. A fan that starts mid-take stops counting as speech after this long.
    pub const FLOOR_WINDOW_MS: f32 = 7000.0;
    /// Speech averaged into the user's voice level before it is used to ignore quieter sounds
    /// (long enough that a cough or the first loud word doesn't set it).
    pub const VOICE_LEARN_MS: f32 = 800.0;

    pub fn new() -> Self {
        Self::with_pause(Self::PAUSE_MS)
    }

    /// `pause_ms`: how long a pause after speech ends the take (clamped to a sane range).
    pub fn with_pause(pause_ms: f32) -> Self {
        let pause_ms = if pause_ms.is_finite() { pause_ms.clamp(Self::MIN_PAUSE_MS, Self::MAX_PAUSE_MS) } else { Self::PAUSE_MS };
        EndOfSpeech {
            floor: RollingMin::new(Self::FLOOR_WINDOW_MS),
            live: false,
            voice: None,
            voice_sum: 0.0,
            voice_n: 0,
            run_ms: 0.0,
            run_sum: 0.0,
            run_n: 0,
            run_confirmed: false,
            speech_ms: 0.0,
            last_speech_ms: 0.0,
            t_ms: 0.0,
            push_ms: 0.0,
            heard: false,
            pause_ms,
            fired: false,
        }
    }

    pub fn pause_ms(&self) -> f32 {
        self.pause_ms
    }

    /// Whether the user has said something in this take.
    pub fn spoke(&self) -> bool {
        self.heard || self.speech_ms >= Self::MIN_SPEECH_MS
    }

    /// The user was already heard (a wake command): the quiet pause alone may end the take.
    pub fn assume_spoke(&mut self) {
        self.heard = true;
        self.last_speech_ms = self.t_ms;
    }

    /// How much of the ending pause has gone by, for the ring on the pill: 0.0 while the user is
    /// speaking or before they have, 1.0 when the take is about to end.
    pub fn quiet_fraction(&self) -> f32 {
        if !self.spoke() {
            return 0.0;
        }
        ((self.t_ms - self.last_speech_ms) / self.pause_ms).clamp(0.0, 1.0)
    }

    /// The level a moment must exceed to be the user speaking.
    fn gate(&self) -> f32 {
        let floor = self.floor.min().unwrap_or(0.0);
        let gate = floor + (Self::ABOVE_QUIET_FLOOR + floor * 0.4).min(Self::ABOVE_FLOOR);
        match self.voice {
            // only once the voice level is learned: a cough as the first sound mustn't set the bar
            Some(v) if self.speech_ms >= Self::VOICE_LEARN_MS => gate.max(v - Self::BELOW_VOICE),
            _ => gate,
        }
    }

    fn learn_voice(&mut self, level: f32) {
        self.voice_sum += level;
        self.voice_n += 1;
        self.voice = Some(match self.voice {
            // a mean while learning, then a slow average that follows their level
            Some(v) if self.speech_ms >= Self::VOICE_LEARN_MS => v + (level - v) * 0.05,
            _ => self.voice_sum / self.voice_n as f32,
        });
    }

    /// Feed one loudness sample (0..1) taken `dt_ms` after the previous one, without ending the take
    /// (the shortcut is held).
    pub fn observe(&mut self, level: f32, dt_ms: f32) {
        // one sample stands for at most ~100 ms: a stalled callback must not count as a long
        // stretch of speech (or of silence)
        let dt_ms = dt_ms.clamp(0.0, 100.0);
        self.t_ms += dt_ms;
        // the meter reads exactly 0 until the mic delivers its first audio: not a noise reading
        self.live |= level > 0.0;
        if self.live {
            self.floor.push(self.t_ms, level);
        }
        if self.live && level > self.gate() && self.t_ms > Self::GRACE_MS {
            self.run_ms += dt_ms;
            self.run_sum += level;
            self.run_n += 1;
            if self.run_confirmed {
                self.speech_ms += dt_ms;
                self.learn_voice(level);
                self.last_speech_ms = self.t_ms;
            } else if self.run_ms >= Self::MIN_RUN_MS {
                // long enough to be speech: the whole run counts
                self.run_confirmed = true;
                self.speech_ms += self.run_ms;
                let mean = self.run_sum / self.run_n as f32;
                for _ in 0..self.run_n {
                    self.learn_voice(mean);
                }
                self.last_speech_ms = self.t_ms;
            }
        } else {
            // a run that ended short (click, tap) is forgotten: it doesn't restart the pause
            self.run_ms = 0.0;
            self.run_sum = 0.0;
            self.run_n = 0;
            self.run_confirmed = false;
        }
    }

    /// `observe`, then decide: Some(true) when the speaker has finished, Some(false) if they never
    /// spoke.
    pub fn push(&mut self, level: f32, dt_ms: f32) -> Option<bool> {
        if self.fired {
            return None;
        }
        self.observe(level, dt_ms);
        self.push_ms += dt_ms.clamp(0.0, 100.0);
        let spoke = self.spoke();
        // never while sound is under way: if the user starts talking again in the pause, wait
        let quiet = self.run_ms == 0.0;
        // a TV can keep a forgotten take open: write what there is and let go of the mic
        let too_long = self.t_ms >= Self::MAX_MS;
        let result = if spoke && (too_long || quiet && self.t_ms - self.last_speech_ms >= self.pause_ms) {
            Some(true)
        } else if !spoke && quiet && self.push_ms >= Self::NO_SPEECH_MS {
            Some(false)
        } else {
            None
        };
        self.fired = result.is_some();
        result
    }
}

#[cfg(test)]
mod eos_tests {
    use super::EndOfSpeech;

    fn run(levels: &[(f32, u32)]) -> Option<(bool, f32)> {
        run_with(EndOfSpeech::new(), levels)
    }

    fn run_with(mut e: EndOfSpeech, levels: &[(f32, u32)]) -> Option<(bool, f32)> {
        let mut t = 0.0;
        for &(level, ms) in levels {
            for _ in 0..(ms / 33) {
                t += 33.0;
                if let Some(r) = e.push(level, 33.0) {
                    return Some((r, t));
                }
            }
        }
        None
    }

    /// The take ended about `pause` after speech that stopped at `last` (the meter's steps are 33 ms).
    fn assert_ends_after(r: Option<(bool, f32)>, last: f32, pause: f32) {
        let (spoke, t) = r.expect("the take never ended");
        assert!(spoke);
        assert!((last + pause - 100.0..last + pause + 200.0).contains(&t), "fired at {t} ms, speech ended at {last}");
    }

    #[test]
    fn quiet_voice_with_pauses_is_not_cut_off() {
        // real MacBook Air levels: quiet speech ≈ 0.25–0.35, room ≈ 0.02; 2.5 s thinking gaps
        let r = run(&[(0.02, 400), (0.3, 1500), (0.03, 2500), (0.26, 1200), (0.02, 2500), (0.33, 1000), (0.02, 2500)]);
        assert_eq!(r, None, "stopped while the user was still mid-thought");
    }

    #[test]
    fn stops_three_seconds_after_the_last_word() {
        assert_ends_after(run(&[(0.02, 297), (0.3, 1980), (0.02, 6000)]), 2277.0, 3000.0);
    }

    #[test]
    fn a_take_that_never_goes_quiet_ends_after_ten_minutes() {
        let (spoke, t) = run(&[(0.3, 792), (0.02, 198)].repeat(800)).expect("the take never ended");
        assert!(spoke && (598_000.0..602_000.0).contains(&t), "{t}");
    }

    #[test]
    fn a_shorter_pause_setting_is_honoured() {
        let r = run_with(EndOfSpeech::with_pause(1500.0), &[(0.02, 297), (0.3, 1188), (0.02, 4000)]);
        assert_ends_after(r, 1485.0, 1500.0);
    }

    #[test]
    fn starting_loud_then_talking_softer_is_not_cut_off() {
        // 10 dB (0.25) softer for 8 s, with short word gaps
        let mut levels = vec![(0.02, 297), (0.65, 2970)];
        for _ in 0..8 {
            levels.extend([(0.4, 792), (0.15, 198)]);
        }
        assert_eq!(run(&levels), None, "the softer voice was taken for someone else");
        levels.push((0.02, 6000));
        assert!(run(&levels).unwrap().0);
    }

    #[test]
    fn a_low_gain_mic_registers() {
        for level in [0.10, 0.15] {
            assert_ends_after(run(&[(0.01, 297), (level, 1980), (0.01, 6000)]), 2277.0, 3000.0);
        }
    }

    #[test]
    fn observe_never_fires_and_hands_over_to_push() {
        let mut e = EndOfSpeech::new();
        // 20 s held in silence: nothing fires, and it doesn't count toward giving up
        for _ in 0..600 {
            e.observe(0.02, 33.0);
        }
        assert!(!e.spoke());
        assert_eq!(e.push(0.02, 33.0), None, "held silence counted toward the no-speech limit");
        for _ in 0..60 {
            e.observe(0.4, 33.0);
        }
        for _ in 0..30 {
            e.observe(0.02, 33.0);
        }
        assert!(e.spoke());
        // released ~1 s into the pause: push ends it ~2 s later
        assert_ends_after(run_with(e, &[(0.02, 6000)]), -990.0, 3000.0);
    }

    #[test]
    fn assumed_speech_ends_after_the_pause() {
        let mut e = EndOfSpeech::new();
        e.assume_spoke();
        assert!(e.spoke());
        assert_ends_after(run_with(e, &[(0.02, 6000)]), 0.0, 3000.0);
        // and more speech still restarts the pause
        let mut e = EndOfSpeech::new();
        e.assume_spoke();
        assert_ends_after(run_with(e, &[(0.02, 1980), (0.4, 990), (0.02, 6000)]), 2970.0, 3000.0);
    }

    #[test]
    fn quiet_fraction_fills_during_the_pause() {
        let mut e = EndOfSpeech::new();
        let mut feed = |level: f32, n: u32| {
            for _ in 0..n {
                e.push(level, 33.0);
            }
            e.quiet_fraction()
        };
        assert_eq!(feed(0.02, 100), 0.0, "before they have spoken");
        assert_eq!(feed(0.4, 40), 0.0, "while speaking");
        let half = feed(0.02, 46);
        assert!((0.4..0.6).contains(&half), "{half}");
        assert_eq!(feed(0.4, 10), 0.0, "speaking again empties the ring");
        assert_eq!(feed(0.02, 120), 1.0);
    }

    #[test]
    fn a_fan_turning_on_does_not_hold_the_take_forever() {
        let (spoke, t) = run(&[(0.02, 297), (0.55, 1980), (0.02, 990), (0.3, 30_000)]).expect("the fan held the take open");
        assert!(spoke && t < 3267.0 + 11_000.0, "fired at {t} ms");
    }

    #[test]
    fn pause_is_clamped() {
        assert_eq!(EndOfSpeech::with_pause(10.0).pause_ms(), EndOfSpeech::MIN_PAUSE_MS);
        assert_eq!(EndOfSpeech::with_pause(1e9).pause_ms(), EndOfSpeech::MAX_PAUSE_MS);
        assert_eq!(EndOfSpeech::with_pause(f32::NAN).pause_ms(), EndOfSpeech::PAUSE_MS);
    }

    #[test]
    fn start_chime_and_stalls_are_not_speech() {
        // chime right as the mic opens, then a stalled 2 s callback: neither counts as speech
        let mut e = EndOfSpeech::new();
        for _ in 0..5 {
            assert_eq!(e.push(0.7, 33.0), None);
        }
        assert_eq!(e.push(0.7, 2000.0), None);
        for _ in 0..200 {
            assert_eq!(e.push(0.02, 33.0), None, "a chime + stall ended the take");
        }
    }

    #[test]
    fn loud_room_still_works() {
        // noisy café: floor 0.25, speech 0.5
        let (spoke, _) = run(&[(0.25, 500), (0.5, 1500), (0.25, 6000)]).unwrap();
        assert!(spoke);
    }

    #[test]
    fn silence_gives_up() {
        let (spoke, t) = run(&[(0.01, 20_000)]).unwrap();
        assert!(!spoke && t >= 15_000.0);
    }

    #[test]
    fn a_click_is_not_speech() {
        let r = run(&[(0.02, 300), (0.6, 99), (0.02, 6000)]);
        assert_eq!(r, None);
    }

    // ── regressions: the take must end on the user's pause, whatever else the mic hears ──

    #[test]
    fn noisy_room_after_mic_warm_up_still_ends() {
        // The meter reads 0 until the mic's first callback, then a fan / café at 0.22. That first
        // zero must not pin the noise floor, or the fan counts as speech and the take never ends.
        assert_ends_after(run(&[(0.0, 132), (0.22, 600), (0.55, 1500), (0.22, 9000)]), 2211.0, 3000.0);
    }

    #[test]
    fn faint_talk_doesnt_hold_the_take_open() {
        // the user (close to the mic, 0.7) stops; a TV far away (0.18–0.24, 23 dB down) goes on
        let mut levels = vec![(0.02, 297), (0.7, 1980)];
        for i in 0..40 {
            levels.push((if i % 2 == 0 { 0.24 } else { 0.18 }, 198));
        }
        assert_ends_after(run(&levels), 2277.0, 3000.0);
    }

    #[test]
    fn a_blip_in_the_pause_doesnt_restart_the_wait() {
        assert_ends_after(run(&[(0.02, 297), (0.4, 1485), (0.02, 1485), (0.7, 33), (0.02, 6000)]), 1782.0, 3000.0);
    }

    #[test]
    fn speaking_again_in_the_pause_keeps_listening() {
        // barge-in 2.9 s into the 3 s pause
        let r = run(&[(0.02, 297), (0.4, 1485), (0.02, 2904), (0.4, 1485), (0.02, 6000)]);
        assert_ends_after(r, 297.0 + 1485.0 + 2904.0 + 1485.0, 3000.0);
    }

    #[test]
    fn a_loud_cough_first_doesnt_lock_out_a_quieter_voice() {
        let r = run(&[(0.02, 297), (0.8, 165), (0.02, 297), (0.35, 1980), (0.02, 6000)]);
        assert_ends_after(r, 297.0 + 165.0 + 297.0 + 1980.0, 3000.0);
    }

    #[test]
    fn long_unbroken_speech_is_never_gated_out() {
        // 6 s without a single dip: still speech the whole time
        let r = run(&[(0.02, 300), (0.5, 6000), (0.02, 2500)]);
        assert_eq!(r, None, "the rolling floor climbed into the voice and ended the take mid-speech");
    }

    #[test]
    fn fed_recording_returns_lead_then_chunks_and_survives_a_dropped_sender() {
        use std::sync::{Arc, Mutex};
        let levels = Arc::new(Mutex::new(Vec::new()));
        let l2 = levels.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let rec = super::Recording::fed(vec![0.1; 100], rx, move |v| l2.lock().unwrap().push(v));
        tx.send(vec![0.2; 528]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        tx.send(vec![0.3; 528]).unwrap();
        drop(tx);
        // the level must die away once the sender is gone (however slow the machine's ticks are)
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 10 && !(levels.lock().unwrap().len() > 8 && *levels.lock().unwrap().last().unwrap() < 0.3) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let out = rec.finish().unwrap();
        assert_eq!(out, [vec![0.1; 100], vec![0.2; 528], vec![0.3; 528]].concat());
        let levels = levels.lock().unwrap();
        let peak = levels.iter().fold(0.0f32, |m, &v| m.max(v));
        assert!(peak > 0.9, "peak {peak}");
        assert!(*levels.last().unwrap() < 0.3, "the level didn't die away: {levels:?}");
    }

    /// Real audio: EOS_WAVS=<dir of wav files> cargo test --release --lib eos_wavs -- --ignored --nocapture
    /// Runs each file through the microphone's own meter (10 ms callbacks, read every 33 ms).
    #[test]
    #[ignore]
    fn eos_wavs() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let dir = std::env::var("EOS_WAVS").expect("set EOS_WAVS");
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
        files.sort();
        for path in files {
            let (x, rate) = super::read_wav(path.to_str().unwrap()).unwrap();
            let (buf, level) = (parking_lot::Mutex::new(Vec::new()), AtomicU32::new(0));
            let mut e = EndOfSpeech::new();
            let mut next = 0.033;
            let mut fired = None;
            let (mut t, mut fed) = (0.0f32, 0);
            for c in x.chunks((rate / 100) as usize) {
                super::push(c.iter().copied(), &buf, &level);
                fed += c.len();
                t = fed as f32 / rate as f32;
                if t >= next {
                    next += 0.033;
                    if let Some(r) = e.push(f32::from_bits(level.load(Ordering::Relaxed)), 33.0) {
                        fired = Some(r);
                        break;
                    }
                }
            }
            let gate = super::has_speech(&super::resample_to_16k(&x, rate));
            println!("{:28} fired {:?} at {t:5.2} s, spoke {}, has_speech {gate}", path.file_name().unwrap().to_string_lossy(), fired, e.spoke());
        }
    }

    #[test]
    fn rolling_min_forgets_old_lows() {
        let mut m = super::RollingMin::new(1000.0);
        assert_eq!(m.min(), None);
        m.push(0.0, 0.0);
        m.push(500.0, 0.3);
        assert_eq!(m.min(), Some(0.0));
        m.push(1200.0, 0.4);
        assert_eq!(m.min(), Some(0.3), "a reading older than the window still set the floor");
        m.push(1300.0, 0.1);
        assert_eq!(m.min(), Some(0.1));
    }
}

#[cfg(test)]
mod mic_error_tests {
    #[test]
    fn no_microphone_is_said_in_plain_words() {
        let msg = super::open_error("An unknown error unknown to the coreaudio-rs API occurred", false);
        assert!(msg.starts_with("No microphone found") && !msg.contains("coreaudio"));
        assert!(super::open_error("busy", true).contains("busy"), "a real device's error is kept");
    }
}
