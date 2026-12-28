//! Keeps what was said until it has been delivered, so a failure after speaking never loses the words.
//!
//! While a take is being transcribed and written, its audio sits in `pending-<time>.wav` in Murmur's
//! data folder; once the words are in History (or nothing was said) the file is deleted. If the take
//! fails, or Murmur quits or crashes in the middle, it becomes `failed-<time>.wav`, and a retry a
//! minute later (or the next start) transcribes it into History. Every take has its own file, because
//! a stopped take can still be finishing while the next one starts. At most five failed ones are kept,
//! as 16 kHz mono 16-bit audio. Only this computer ever has them, and clearing History deletes them.

use parking_lot::Mutex;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const MAX_FAILED: usize = 5;

thread_local! {
    /// The file of the take this thread is working on (each take runs on its own thread).
    static CURRENT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}
/// Failed takes whose words History already shows but couldn't write to disk yet: transcribing them
/// again would only add them twice, so they wait for the next save that works.
static IN_HISTORY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// History shows words that aren't on disk yet. Its own flag: on a full disk there is no recording either.
static UNSAVED: AtomicBool = AtomicBool::new(false);

fn dir() -> PathBuf {
    crate::settings::data_dir()
}

/// The `<kind>-….wav` files in `dir`, oldest first.
fn files(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "wav") && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(kind) && n[kind.len()..].starts_with('-')))
        .collect();
    found.sort();
    found
}

/// pending-1.wav → failed-1.wav, in the same folder.
fn to_failed(pending: &Path) -> Option<PathBuf> {
    let name = pending.file_name()?.to_str()?.replacen("pending", "failed", 1);
    let to = pending.with_file_name(name);
    std::fs::rename(pending, &to).ok()?;
    Some(to)
}

/// Writes 16 kHz mono audio to `path` in one piece (never a half-written file). Best effort: with a
/// full disk the words are simply not kept.
fn write(path: &Path, audio: &[f32]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    let res = (|| -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut file = opts.open(&tmp).map_err(|e| e.to_string())?;
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::new(std::io::BufWriter::new(&mut file), spec).map_err(|e| e.to_string())?;
        for s in audio {
            w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?;
        }
        w.finalize().map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Starts keeping a take, which this thread then works on. Returns whether it could be written.
pub fn stash(audio: &[f32]) -> bool {
    static N: AtomicU64 = AtomicU64::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let path = dir().join(format!("pending-{ms:013}-{}.wav", N.fetch_add(1, Ordering::SeqCst)));
    let ok = write(&path, audio).is_ok();
    CURRENT.with(|c| *c.borrow_mut() = ok.then_some(path));
    ok
}

/// This thread's take didn't come out: keep it for another try.
pub fn fail() {
    if let Some(p) = CURRENT.with(|c| c.borrow_mut().take()) {
        to_failed(&p);
    }
}

/// This thread's take is in History, but History couldn't be written to disk: keep the recording until it is.
pub fn fail_unsaved() {
    UNSAVED.store(true, Ordering::SeqCst);
    if let Some(p) = CURRENT.with(|c| c.borrow_mut().take()).and_then(|p| to_failed(&p)) {
        IN_HISTORY.lock().push(p);
    }
}

/// Whether any words are in History but not on disk yet.
pub fn any_unsaved() -> bool {
    UNSAVED.load(Ordering::SeqCst)
}

/// History is on disk, with everything it shows.
pub fn history_saved() {
    UNSAVED.store(false, Ordering::SeqCst);
    for p in IN_HISTORY.lock().drain(..) {
        let _ = std::fs::remove_file(p);
    }
}

/// Ends the take on every way out of `pipeline`, a panic included.
pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            fail();
        } else if let Some(p) = CURRENT.with(|c| c.borrow_mut().take()) {
            let _ = std::fs::remove_file(p); // delivered, or nothing was said
        }
    }
}

/// At the start, before any take: whatever was being processed when Murmur last ended has failed.
pub fn adopt() {
    adopt_in(&dir());
}
fn adopt_in(dir: &Path) {
    for p in files(dir, "pending") {
        to_failed(&p);
    }
}

/// Recordings still to be transcribed, oldest first; more than the newest five are deleted.
pub fn leftovers() -> Vec<PathBuf> {
    let held = IN_HISTORY.lock().clone();
    leftovers_in(&dir(), &held)
}
fn leftovers_in(dir: &Path, held: &[PathBuf]) -> Vec<PathBuf> {
    let mut all = files(dir, "failed");
    all.retain(|p| !held.contains(p));
    for old in all.drain(..all.len().saturating_sub(MAX_FAILED)) {
        let _ = std::fs::remove_file(old);
    }
    all
}

/// The person cleared History: the recordings go too.
pub fn forget() {
    UNSAVED.store(false, Ordering::SeqCst);
    IN_HISTORY.lock().clear();
    for p in files(&dir(), "failed") {
        let _ = std::fs::remove_file(p);
    }
}

pub fn read(path: &Path) -> Option<Vec<f32>> {
    let (samples, rate) = crate::audio::read_wav(path.to_str()?).ok()?;
    Some(crate::audio::resample_to_16k(&samples, rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_survives_a_round_trip_privately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.wav");
        let audio: Vec<f32> = (0..16_000).map(|i| (i as f32 / 40.0).sin() * 0.5).collect();
        write(&path, &audio).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.len(), audio.len());
        assert!(back.iter().zip(&audio).all(|(a, b)| (a - b).abs() < 0.001));
        assert!(!path.with_extension("tmp").exists());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        // a second take replaces the first
        write(&path, &audio[..8_000]).unwrap();
        assert_eq!(read(&path).unwrap().len(), 8_000);
    }

    #[test]
    fn an_unwritable_place_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("x");
        std::fs::write(&blocked, b"a file, not a folder").unwrap();
        assert!(write(&blocked.join("pending.wav"), &[0.1; 100]).is_err());
    }

    #[test]
    fn a_crashed_take_is_found_again_and_old_ones_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        write(&at("pending-0000000000009-0.wav"), &[0.1; 100]).unwrap();
        for i in 1..=6 {
            write(&at(&format!("failed-000000000000{i}-0.wav")), &[0.1; 100]).unwrap();
        }
        std::fs::write(at("history.json"), b"[]").unwrap();
        // a take still being processed is never picked up as a leftover...
        assert!(leftovers_in(dir.path(), &[]).iter().all(|p| !p.to_string_lossy().contains("pending")));
        assert!(at("pending-0000000000009-0.wav").exists());
        // ...only at the next start, when nothing can be running
        adopt_in(dir.path());
        let left = leftovers_in(dir.path(), &[]);
        assert_eq!(left.len(), MAX_FAILED);
        assert_eq!(left.last().unwrap(), &at("failed-0000000000009-0.wav"));
        assert!(!at("failed-0000000000001-0.wav").exists(), "the oldest was dropped");
        assert!(at("history.json").exists());
        // one whose words are in History already isn't transcribed a second time, nor deleted
        let held = [at("failed-0000000000009-0.wav")];
        assert!(!leftovers_in(dir.path(), &held).contains(&held[0]) && held[0].exists());
    }
}
