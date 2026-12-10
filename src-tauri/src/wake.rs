//! Wake word ("Hey Murmur"). Fully on-device: a cheap loudness segmenter finds short bursts of
//! speech, and only those clips are run through the already-loaded Whisper model and matched
//! against the wake phrase. Nothing leaves the computer unless the phrase is heard.

/// Cuts a continuous 16 kHz stream into speech utterances.
pub struct Segmenter {
    buf: Vec<f32>,
    in_speech: bool,
    silence: usize,
    /// background level (rolling minimum of frame RMS, in samples of stream time)
    floor: crate::audio::RollingMin,
    /// stream time, in samples
    t: usize,
}

const RATE: usize = 16_000;
const FRAME: usize = 480; // 30 ms
const END_SILENCE: usize = RATE * 7 / 10; // 0.7 s pause ends an utterance
const MAX_LEN: usize = RATE * 8; // longest clip we bother transcribing
const MIN_LEN: usize = RATE * 4 / 10; // "Hey Murmur" is ~0.6 s
const PRE_ROLL: usize = RATE * 3 / 10; // keep a little audio from before speech started
const FLOOR_WINDOW: usize = RATE * 3; // background level = quietest frame of the last 3 s

impl Default for Segmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl Segmenter {
    pub fn new() -> Self {
        Segmenter { buf: Vec::new(), in_speech: false, silence: 0, floor: crate::audio::RollingMin::new(FLOOR_WINDOW as f32), t: 0 }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.in_speech = false;
        self.silence = 0;
    }

    /// Feed 16 kHz mono samples; returns finished utterances.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        for frame in samples.chunks(FRAME) {
            let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
            self.t += frame.len();
            // Background level: a rolling minimum. (The lowest value ever seen would stay pinned
            // at the digital silence the mic delivers while it starts, so in a noisy room every
            // frame looked "loud" and the stream became back-to-back 8 s clips of noise.)
            if rms > 0.0 {
                self.floor.push(self.t as f32, rms);
            }
            let floor = self.floor.min().unwrap_or(0.0);
            let loud = rms > (floor * 3.0).max(0.004);
            self.buf.extend_from_slice(frame);
            if self.in_speech {
                if loud {
                    self.silence = 0;
                } else {
                    self.silence += frame.len();
                }
                let done = self.silence >= END_SILENCE || self.buf.len() >= MAX_LEN;
                if done {
                    let clip = std::mem::take(&mut self.buf);
                    let speech_len = clip.len().saturating_sub(self.silence);
                    // clips cut at MAX_LEN are kept too: the phrase is at their start
                    if speech_len >= MIN_LEN {
                        out.push(clip);
                    }
                    self.in_speech = false;
                    self.silence = 0;
                }
            } else if loud {
                self.in_speech = true;
                self.silence = 0;
                let keep = self.buf.len().min(PRE_ROLL + frame.len());
                self.buf.drain(..self.buf.len() - keep);
            } else if self.buf.len() > PRE_ROLL {
                self.buf.drain(..self.buf.len() - PRE_ROLL);
            }
        }
        out
    }
}

/// A word of the transcript: its lowercase text, phonetic key and where it ends in the original.
struct Tok {
    word: String,
    key: String,
    end: usize,
}

/// Words are runs of alphanumerics and apostrophes; everything else separates them.
fn tokenize(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut start = None;
    let push = |a: usize, b: usize, out: &mut Vec<Tok>| {
        let word = s[a..b].to_lowercase();
        out.push(Tok { key: phonetic(&word), word, end: b });
    };
    for (idx, ch) in s.char_indices() {
        let is_w = ch.is_alphanumeric() || ch == '\'';
        match (is_w, start) {
            (true, None) => start = Some(idx),
            (false, Some(a)) => {
                push(a, idx, &mut out);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        push(a, s.len(), &mut out);
    }
    out
}

/// A light phonetic key: vowels (and y) become one class, c/q→k, z→s, repeats collapse and a
/// trailing plural 's' drops. "Mermer", "Murmer", "Myrmur", "Murmurs" all key to "marmar".
fn phonetic(word: &str) -> String {
    let mut key = String::new();
    for c in word.chars().filter(|c| c.is_alphanumeric()) {
        let c = match c.to_ascii_lowercase() {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' => 'a',
            'c' | 'q' => 'k',
            'z' => 's',
            c => c,
        };
        if !key.ends_with(c) {
            key.push(c);
        }
    }
    if key.len() > 3 && key.ends_with('s') {
        key.pop();
    }
    key
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Phonetic keys within a small edit distance: exact for short keys, 1 for most names.
fn similar(key: &str, target: &str) -> bool {
    let allowed = match target.len() {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    edit_distance(key, target) <= allowed
}

const GREETINGS: [&str; 7] = ["hey", "hi", "okay", "ok", "a", "hay", "hei"];
/// Short sounds people make before the phrase ("Um, hey Murmur"); at most two are skipped.
const FILLERS: [&str; 14] =
    ["um", "umm", "uh", "uhh", "uhm", "oh", "ah", "er", "erm", "hmm", "hm", "so", "well", "okay"];
const MAX_FILLERS: usize = 2;

/// Matches the name at `toks[j]` (one token, or two adjacent ones spoken as one: "Mur mur");
/// returns the index of the last token used.
fn match_name(toks: &[Tok], j: usize, name: &str) -> Option<usize> {
    let t = toks.get(j)?;
    if similar(&t.key, name) {
        return Some(j);
    }
    // a split name must line up exactly; a fuzzy join would let "Mark, more…" through
    let next = toks.get(j + 1)?;
    (phonetic(&format!("{}{}", t.word, next.word)) == name).then_some(j + 1)
}

/// Tries to match the whole phrase starting at token `i`; returns the last token used.
fn match_at(toks: &[Tok], i: usize, prefix: &[String], name: &str) -> Option<usize> {
    let Some(first) = prefix.first() else {
        return match_name(toks, i, name);
    };
    let t = toks.get(i)?;
    let first_key = phonetic(first);
    let is_greeting = GREETINGS.contains(&t.word.as_str()) || similar(&t.key, &first_key);
    if !is_greeting {
        // greeting and name glued into one word: "Heymurmur", "Hamurmur"
        if prefix.len() == 1 {
            let glued = GREETINGS
                .iter()
                .map(|g| phonetic(g))
                .chain(std::iter::once(first_key))
                .filter(|g| g.len() >= 2)
                .any(|g| t.key.strip_prefix(g.as_str()).is_some_and(|rest| similar(rest, name)));
            if glued {
                return Some(i);
            }
        }
        return None;
    }
    let mut j = i + 1;
    for w in &prefix[1..] {
        if !similar(&toks.get(j)?.key, &phonetic(w)) {
            return None;
        }
        j += 1;
    }
    match_name(toks, j, name).or_else(|| {
        // "Hey there Murmur"
        if prefix.len() == 1 && toks.get(j)?.word == "there" {
            match_name(toks, j + 1, name)
        } else {
            None
        }
    })
}

/// If the transcript starts with the wake phrase, returns what was said after it ("" if nothing).
///
/// The phrase's last word is the name ("hey murmur" -> "murmur"); any words before it are the
/// greeting, which is fuzzy ("hi", "okay", "a" all pass). Words are compared by a phonetic key
/// (see `phonetic`), so Whisper's usual spellings of the name match. "Mermaid" is accepted on
/// purpose: it is one sound off and Whisper does write it for "murmur". "Murmuring" / "murmured"
/// are not (two or more sounds off). The phrase must open the utterance, after at most two filler
/// words, so "I heard a murmur" never wakes the app.
pub fn match_wake(transcript: &str, phrase: &str) -> Option<String> {
    let toks = tokenize(transcript);
    let target: Vec<String> = tokenize(phrase).into_iter().map(|t| t.word).collect();
    let (name, prefix) = target.split_last()?;
    let name = phonetic(name);
    if name.is_empty() {
        return None;
    }
    for skip in 0..=MAX_FILLERS {
        if skip > 0 && !toks.get(skip - 1).is_some_and(|t| FILLERS.contains(&t.word.as_str())) {
            break;
        }
        if let Some(last) = match_at(&toks, skip, prefix, &name) {
            // the remainder, taken from the original text so punctuation/case survive
            let rest = transcript[toks[last].end..].trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
            return Some(rest.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wakes(t: &str) -> Option<String> {
        match_wake(t, "Hey Murmur")
    }

    #[test]
    fn matches_plain_and_misheard() {
        for t in [
            "Hey Murmur.", "hey murmur", "HEY MURMUR!", "Hey, Mermer!", "Hey, mermer", "Hey, Mermer.",
            "Hey Murmer", "Hey Mermur", "Hey Murmurs", "Hey Merma", "Hey Mermaid", "Hey Myrmur",
            "Hay Murmur", "Hi Murmur", "Okay Murmur", "OK, Murmur.", "A murmur.", "Hey there, Murmur",
            "\"Hey Murmur...\"", "Hey Murmur\u{2026}", "Hey Murmur's",
        ] {
            assert_eq!(wakes(t).as_deref(), Some(""), "{t}");
        }
    }

    #[test]
    fn matches_split_and_joined_name() {
        for t in ["Hey, Mer Mer.", "Hey mur-mur", "Heymurmur", "Hey-Murmur", "Hamurmur", "Okaymurmur"] {
            assert_eq!(wakes(t).as_deref(), Some(""), "{t}");
        }
        assert_eq!(wakes("Hey Mur mur, open notes").as_deref(), Some("open notes"));
        assert_eq!(wakes("Heymurmur open notes").as_deref(), Some("open notes"));
    }

    #[test]
    fn skips_leading_filler() {
        assert_eq!(wakes("Um, hey Murmur").as_deref(), Some(""));
        assert_eq!(wakes("Oh hey Murmur, what's next?").as_deref(), Some("what's next?"));
        assert_eq!(wakes("So, hey Murmur").as_deref(), Some(""));
        assert_eq!(wakes("Um, uh, hey Murmur").as_deref(), Some(""));
        // more than two fillers, or a non-filler, means the phrase did not open the utterance
        assert_eq!(wakes("Um uh so hey Murmur"), None);
        assert_eq!(wakes("Then hey Murmur"), None);
    }

    #[test]
    fn returns_the_command() {
        assert_eq!(wakes("Hey Murmur, tell John I'm running late.").as_deref(), Some("tell John I'm running late."));
        assert_eq!(wakes("hey mermer send the report").as_deref(), Some("send the report"));
        assert_eq!(wakes("Hey Mermaid, New Note: Buy milk!").as_deref(), Some("New Note: Buy milk!"));
    }

    #[test]
    fn ignores_other_speech() {
        for t in [
            "I heard a murmur in the hall", "Hey Maria", "Thank you.", "murmurs of the crowd were loud",
            "Hello there", "Hey mom", "Hey man", "Hey Mike", "Hey Siri", "Hey Mark", "hamburger",
            "Hey, remember the milk", "Hey number nine", "Hey Murmuring", "Hey Mark, more coffee",
            "Murmur", "", "...",
        ] {
            assert_eq!(wakes(t), None, "{t}");
        }
    }

    #[test]
    fn custom_phrase() {
        assert_eq!(match_wake("Hey Jarvis, open notes", "Hey Jarvis").as_deref(), Some("open notes"));
        assert_eq!(match_wake("Hi Jarvis.", "Hey Jarvis").as_deref(), Some(""));
        assert_eq!(match_wake("Computer, new note", "Computer").as_deref(), Some("new note"));
        assert_eq!(match_wake("Hey Maria", "Hey Jarvis"), None);
        assert_eq!(match_wake("Hey Jarvis", ""), None);
    }

    #[test]
    fn segmenter_finds_utterance() {
        let mut s = Segmenter::new();
        let quiet = vec![0.0005f32; RATE];
        let speech: Vec<f32> = (0..RATE).map(|i| 0.05 * (i as f32 * 0.07).sin()).collect();
        assert!(s.push(&quiet).is_empty());
        assert!(s.push(&speech).is_empty());
        let got = s.push(&quiet);
        assert_eq!(got.len(), 1);
        assert!(got[0].len() >= RATE && got[0].len() < RATE * 2 + PRE_ROLL);
        // a click is not an utterance
        let mut click = vec![0.0005f32; RATE];
        click[100..400].iter_mut().for_each(|x| *x = 0.3);
        assert!(s.push(&click).is_empty() && s.push(&quiet).is_empty());
    }

    #[test]
    fn segmenter_handles_a_noisy_room_after_mic_start() {
        // the mic delivers digital silence while it starts, then a noisy room (rms 0.01), then
        // "Hey Murmur" (1 s), then the room again. Expect one short clip, not 8 s blocks of noise.
        let mut s = Segmenter::new();
        let room = |n: usize| -> Vec<f32> { (0..n).map(|i| if (i * 7919) % 3 == 0 { 0.012 } else { -0.009 }).collect() };
        let speech: Vec<f32> = (0..RATE).map(|i| 0.08 * (i as f32 * 0.07).sin()).collect();
        let mut clips = s.push(&vec![0.0f32; RATE / 5]);
        clips.extend(s.push(&room(RATE * 2)));
        clips.extend(s.push(&speech));
        clips.extend(s.push(&room(RATE * 10)));
        assert_eq!(clips.len(), 1, "got {} clips: room noise was taken for speech", clips.len());
        assert!(clips[0].len() < RATE * 2 + PRE_ROLL, "clip of {} s", clips[0].len() as f32 / RATE as f32);
    }

    /// Wake-word bench on real audio: `MURMUR_WAKE_SET=set.json cargo test --release --lib wake_bench
    /// -- --ignored --nocapture`. Compares the dictation decoding settings with the wake check's
    /// single pass: hits, false wakes, and model time per clip.
    #[test]
    #[ignore]
    fn wake_bench() {
        let Ok(set) = std::env::var("MURMUR_WAKE_SET") else { return };
        crate::local_stt::init(None);
        let items: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(set).unwrap()).unwrap();
        let vocab = vec!["Hey Murmur".to_string()];
        let mut acc = [[0u32; 4]; 2]; // per variant: hits, false wakes, ms on wake clips, ms on other clips
        for it in &items {
            let mut r = hound::WavReader::open(it["wav"].as_str().unwrap()).unwrap();
            let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
            let wake = it["wake"].as_bool().unwrap();
            for (i, f) in [crate::local_stt::transcribe as fn(&[f32], &[String]) -> Result<String, String>, crate::local_stt::transcribe_wake].iter().enumerate() {
                let t = std::time::Instant::now();
                let hit = f(&x, &vocab).ok().and_then(|t| match_wake(&t, "Hey Murmur")).is_some();
                let ms = t.elapsed().as_millis() as u32;
                let a = &mut acc[i];
                if wake { a[0] += hit as u32; a[2] += ms } else { a[1] += hit as u32; a[3] += ms }
            }
        }
        let np = items.iter().filter(|i| i["wake"] == true).count().max(1) as u32;
        let nn = items.iter().filter(|i| i["wake"] == false).count().max(1) as u32;
        for (name, a) in [("dictation settings", acc[0]), ("wake single pass  ", acc[1])] {
            println!("WAKE {name} hits {}/{np}  false wakes {}/{nn}  avg ms: wake clips {} other clips {}", a[0], a[1], a[2] / np, a[3] / nn);
        }
        crate::local_stt::shutdown();
    }

    /// Streams recordings through the live chain (segmenter -> wake check -> phrase match) in
    /// 100 ms chunks like the microphone delivers them:
    /// `MURMUR_WAKE_WAVS=a.wav,b.wav cargo test --release --lib wake_pipeline -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn wake_pipeline() {
        let Ok(list) = std::env::var("MURMUR_WAKE_WAVS") else { return };
        crate::local_stt::init(None);
        let vocab = vec!["Hey Murmur".to_string()];
        for wav in list.split(',') {
            let mut r = hound::WavReader::open(wav).unwrap();
            let mut x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
            // a second of quiet room before and after, as the stream would have
            let room = vec![0.002f32; RATE];
            x = [room.clone(), x, room.clone(), room].concat();
            let mut seg = Segmenter::new();
            let mut hits = Vec::new();
            for chunk in x.chunks(RATE / 10) {
                for clip in seg.push(chunk) {
                    let heard = crate::local_stt::transcribe_wake(&clip, &vocab).unwrap_or_default();
                    hits.push((clip.len() as f32 / RATE as f32, match_wake(&heard, "Hey Murmur")));
                }
            }
            println!("PIPE {wav}: clips {:?}", hits);
        }
        crate::local_stt::shutdown();
    }
}
