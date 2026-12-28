//! Keeps what was said until it has been delivered, so a failure after speaking never loses the words.
//!
//! While a take is being transcribed and written, its audio sits in `pending.wav` in Murmur's data
//! folder; once the words are in History (or the take was stopped on purpose) the file is deleted. If
//! the take fails, or Murmur quits or crashes in the middle, it becomes `failed.wav`, and the next
//! start (or a retry a minute later) transcribes it into History. At most those two files exist, each
//! holding only the latest take, as 16 kHz mono 16-bit audio. Only this computer ever has them.

use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    crate::settings::data_dir()
}
fn pending() -> PathBuf {
    dir().join("pending.wav")
}
fn failed() -> PathBuf {
    dir().join("failed.wav")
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

/// Starts keeping a take. Returns whether it could be written.
pub fn stash(audio: &[f32]) -> bool {
    write(&pending(), audio).is_ok()
}

/// The words were delivered or stopped on purpose: nothing needs keeping.
pub fn done() {
    let _ = std::fs::remove_file(pending());
}

/// The take didn't come out: keep it for another try (replacing an older failed one).
pub fn fail() {
    let _ = std::fs::rename(pending(), failed());
}

/// Ends the take on every way out of `pipeline`, a panic included.
pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            fail();
        } else {
            done();
        }
    }
}

/// Audio that was kept and is still to be transcribed: (path, samples).
pub fn leftovers() -> Vec<(PathBuf, Vec<f32>)> {
    [failed(), pending()].into_iter().filter_map(|p| Some((p.clone(), read(&p)?))).collect()
}

fn read(path: &Path) -> Option<Vec<f32>> {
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
}
