//! Wake word ("Hey Murmur"). Fully on-device: a cheap loudness segmenter finds short bursts of
//! speech, and only those clips are run through the already-loaded Whisper model and matched
//! against the wake phrase. Nothing leaves the computer unless the phrase is heard.

/// Cuts a continuous 16 kHz stream into speech utterances and says when to check one for the wake
/// phrase. A take that starts with the phrase stays open, so a check doesn't wait for the speaker to
/// finish: it runs at the first short pause, or 2 s into speech that hasn't paused.
///
/// Each check is a Whisper pass, so there are at most `MAX_CHECKS` per utterance, and speech that
/// never pauses (a TV) is checked once and then ignored until it does.
pub struct Segmenter {
    /// the utterance so far (from its pre-roll), or the pre-roll while nobody is speaking
    buf: Vec<f32>,
    /// energy and length of the frame being measured (chunks arrive in any size)
    frame_sq: f32,
    frame_len: usize,
    in_speech: bool,
    /// set when an utterance ran past `MAX_LEN`: nothing is collected until it pauses
    draining: bool,
    silence: usize,
    /// where speech began in `buf`
    onset: usize,
    checks: u8,
    /// there has been speech since the last check
    unchecked: bool,
    /// background level (rolling minimum of frame RMS, in samples of stream time)
    floor: crate::audio::RollingMin,
    /// stream time, in samples
    t: usize,
}

const RATE: usize = 16_000;
const FRAME: usize = 480; // 30 ms
const CHECK_PAUSE: usize = RATE * 35 / 100; // a short pause: check what was said
const CHECK_AFTER: usize = RATE * 2; // no pause yet: check while the speaker is still talking
const END_SILENCE: usize = RATE * 7 / 10; // 0.7 s pause ends an utterance
const MAX_LEN: usize = RATE * 8; // longest utterance
const MIN_SPEECH: usize = RATE * 3 / 10; // "Hey Murmur" is ~0.6 s
const PRE_ROLL: usize = RATE * 3 / 10; // keep a little audio from before speech started
const FLOOR_WINDOW: usize = RATE * 3; // background level = quietest frame of the last 3 s
const MAX_CHECKS: u8 = 2;

impl Default for Segmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl Segmenter {
    pub fn new() -> Self {
        Segmenter {
            buf: Vec::new(),
            frame_sq: 0.0,
            frame_len: 0,
            in_speech: false,
            draining: false,
            silence: 0,
            onset: 0,
            checks: 0,
            unchecked: false,
            floor: crate::audio::RollingMin::new(FLOOR_WINDOW as f32),
            t: 0,
        }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.frame_sq = 0.0;
        self.frame_len = 0;
        self.in_speech = false;
        self.draining = false;
        self.silence = 0;
    }

    /// Feed 16 kHz mono samples; returns clips to check. A clip is everything from the start of the
    /// utterance (plus pre-roll) up to the last sample fed, so the take can continue from it.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        let mut due = false;
        for &x in samples {
            self.buf.push(x);
            self.frame_sq += x * x;
            self.frame_len += 1;
            if self.frame_len < FRAME {
                continue;
            }
            let rms = (self.frame_sq / FRAME as f32).sqrt();
            self.frame_sq = 0.0;
            self.frame_len = 0;
            self.t += FRAME;
            // Background level: a rolling minimum. (The lowest value ever seen would stay pinned
            // at the digital silence the mic delivers while it starts, so in a noisy room every
            // frame looked "loud" and the stream became back-to-back 8 s clips of noise.)
            if rms > 0.0 {
                self.floor.push(self.t as f32, rms);
            }
            let floor = self.floor.min().unwrap_or(0.0);
            let loud = rms > (floor * 3.0).max(0.004);
            self.silence = if loud { 0 } else { self.silence + FRAME };
            if self.in_speech {
                self.unchecked |= loud;
                // speech from its onset to the last loud frame
                let spoken = self.buf.len().saturating_sub(self.onset + self.silence);
                let paused = self.silence >= CHECK_PAUSE && self.unchecked;
                let long = self.checks == 0 && self.buf.len() - self.onset >= CHECK_AFTER;
                if self.checks < MAX_CHECKS && spoken >= MIN_SPEECH && (paused || long) {
                    due = true;
                    self.checks += 1;
                    self.unchecked = false;
                }
                let too_long = self.buf.len() >= MAX_LEN;
                if self.silence >= END_SILENCE || too_long {
                    if std::mem::take(&mut due) {
                        out.push(self.buf.clone());
                    }
                    self.buf.clear();
                    self.in_speech = false;
                    self.draining = too_long && self.silence < CHECK_PAUSE;
                }
                continue;
            }
            if self.draining {
                self.draining = self.silence < CHECK_PAUSE;
            } else if loud {
                self.in_speech = true;
                self.onset = self.buf.len() - FRAME;
                self.checks = 0;
                self.unchecked = true;
            }
            let keep = PRE_ROLL + if self.in_speech { FRAME } else { 0 };
            if self.buf.len() > keep {
                let cut = self.buf.len() - keep;
                self.buf.drain(..cut);
                self.onset = self.onset.saturating_sub(cut);
            }
        }
        if due {
            out.push(self.buf.clone());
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
/// `similar`, and starting with the same sound: "farmer" and "warmer" are one letter from "murmur"
/// but are other words.
fn is_name(key: &str, name: &str) -> bool {
    key.chars().next() == name.chars().next() && similar(key, name)
}

/// Short sounds people make before the phrase ("Um, hey Murmur"); at most two are skipped.
const FILLERS: [&str; 14] =
    ["um", "umm", "uh", "uhh", "uhm", "oh", "ah", "er", "erm", "hmm", "hm", "so", "well", "okay"];
const MAX_FILLERS: usize = 2;

/// Matches the name at `toks[j]` (one token, or two adjacent ones spoken as one: "Mur mur");
/// returns the index of the last token used.
fn match_name(toks: &[Tok], j: usize, name: &str) -> Option<usize> {
    let t = toks.get(j)?;
    if is_name(&t.key, name) {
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
                .any(|g| t.key.strip_prefix(g.as_str()).is_some_and(|rest| is_name(rest, name)));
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
        // Whisper sometimes writes a noise before "hey" as "I'm"
        let filler = |t: &Tok| FILLERS.contains(&t.word.as_str()) || (t.word == "i'm" && toks.get(skip).is_some_and(|n| n.word == "hey"));
        if skip > 0 && !toks.get(skip - 1).is_some_and(filler) {
            break;
        }
        if let Some(last) = match_at(&toks, skip, prefix, &name) {
            // the remainder, taken from the original text so punctuation/case survive
            let rest = transcript[toks[last].end..]
                .trim_start_matches(|c: char| c.is_whitespace() || ",.;:!?-\u{2013}\u{2014}\u{2026}".contains(c))
                .trim();
            let rest = if rest.chars().any(char::is_alphanumeric) { rest } else { "" };
            return Some(rest.to_string());
        }
    }
    None
}

/// What Whisper writes for "murmur" when it isn't told to expect it, beyond what `match_wake` takes.
const HEARD_AS: [&str; 8] = ["mama", "muma", "rumor", "ruma", "remember", "murr", "murrow", "mers"];

/// Second opinion on a clip that matched: `unprompted` is the same clip decoded without the wake
/// phrase as a spelling hint. With the hint, Whisper writes "Hey Murmur" for "Hey Marvin", "Hey
/// Mona" or "Hey farmer"; without it those come out as what they are, and this returns false.
/// Only the default name has known mishearings, so other phrases are not second-guessed.
pub fn confirm_wake(unprompted: &str, phrase: &str) -> bool {
    let name = tokenize(phrase).pop().map(|t| t.word);
    if name.as_deref() != Some("murmur") || match_wake(unprompted, phrase).is_some() {
        return true;
    }
    let toks = tokenize(unprompted);
    let heard = toks.iter().skip_while(|t| FILLERS.contains(&t.word.as_str()) && !GREETINGS.contains(&t.word.as_str()));
    let mut heard = heard.map(|t| t.word.as_str());
    heard.next().is_some_and(|g| GREETINGS.contains(&g)) && heard.next().is_some_and(|w| HEARD_AS.contains(&w))
}

/// The transcript of a whole wake-word take without the wake phrase (and any filler) that opens
/// it, its first letter capitalised. Unchanged when it doesn't open with the phrase.
pub fn strip_wake(transcript: &str, phrase: &str) -> String {
    let Some(rest) = match_wake(transcript, phrase) else { return transcript.to_string() };
    if !rest.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    let mut chars = rest.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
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
    fn rejects_words_that_only_rhyme() {
        for t in ["Hey farmer", "Hey, warmer today", "Hey Barma"] {
            assert_eq!(wakes(t), None, "{t}");
        }
        assert_eq!(wakes("I'm hey Murmur").as_deref(), Some(""));
        assert_eq!(wakes("I'm a mermaid"), None);
    }

    #[test]
    fn second_opinion() {
        let ok = |t: &str| confirm_wake(t, "Hey Murmur");
        for t in ["Hey, murmur.", "Hey mama!", "Hey, rumor, what is on today?", "Hey remember, open my notes.", "Um, hey, Murr.", "Okay, remember."] {
            assert!(ok(t), "{t}");
        }
        for t in ["Hey Marvin", "Hey Mona", "Hey mom.", "A. Farmer.", "Hey Merlin.", "Hey, Mary.", "Hey Murphy!", "See you next time.", "remember the milk", ""] {
            assert!(!ok(t), "{t}");
        }
        assert!(confirm_wake("Hey Travis", "Hey Jarvis"));
    }

    #[test]
    fn strips_the_phrase_from_a_take() {
        let strip = |t: &str| strip_wake(t, "Hey Murmur");
        assert_eq!(strip("Hey Murmur, write an email to John."), "Write an email to John.");
        assert_eq!(strip("Um, hey Mermer. tell Sam I'm late, OK?"), "Tell Sam I'm late, OK?");
        assert_eq!(strip("Hey Murmur... \"Quoted\" first"), "\"Quoted\" first");
        assert_eq!(strip("Hey Murmur, $5 is owed"), "$5 is owed");
        assert_eq!(strip("Hey Murmur, \u{e9}crire"), "\u{c9}crire");
        assert_eq!(strip("Hey Murmur.\nLine one.\nLine two."), "Line one.\nLine two.");
        assert_eq!(strip("Hey Murmur."), "");
        assert_eq!(strip("write hey Murmur down"), "write hey Murmur down");
        assert_eq!(strip("  as it was  "), "  as it was  ");
    }

    /// 16 kHz test signals
    fn quiet(secs: f32) -> Vec<f32> {
        vec![0.0005; (secs * RATE as f32) as usize]
    }
    fn speech(secs: f32) -> Vec<f32> {
        // with the short dips between syllables that keep it apart from the background level
        (0..(secs * RATE as f32) as usize).map(|i| if i % (RATE / 2) >= RATE * 2 / 5 { 0.0005 } else { 0.05 * (i as f32 * 0.07).sin() }).collect()
    }
    /// Feeds `x` in mic-sized chunks; for each clip, the number of samples fed so far and its length.
    fn feed(s: &mut Segmenter, x: &[f32]) -> Vec<(usize, usize)> {
        let (mut fed, mut out) = (0, Vec::new());
        for chunk in x.chunks(528) {
            fed += chunk.len();
            out.extend(s.push(chunk).into_iter().map(|c| (fed, c.len())));
        }
        out
    }
    fn secs(n: usize) -> f32 {
        n as f32 / RATE as f32
    }

    #[test]
    fn segmenter_checks_at_a_short_pause() {
        let x = [quiet(1.0), speech(0.8), quiet(2.0)].concat();
        let got = feed(&mut Segmenter::new(), &x);
        assert_eq!(got.len(), 1, "{got:?}");
        let (at, len) = got[0];
        assert!((secs(at) - 2.15).abs() < 0.1, "checked at {} s", secs(at));
        // pre-roll, speech and the pause, nothing dropped
        assert!((secs(len) - 1.45).abs() < 0.1, "clip of {} s", secs(len));
    }

    #[test]
    fn segmenter_checks_while_still_talking_and_the_clip_is_everything_so_far() {
        let x = [quiet(1.0), speech(5.0)].concat();
        let mut s = Segmenter::new();
        let (mut fed, mut clips) = (0, Vec::new());
        for chunk in x.chunks(528) {
            fed += chunk.len();
            clips.extend(s.push(chunk).into_iter().map(|c| (fed, c)));
        }
        assert_eq!(clips.len(), 1);
        let (at, clip) = &clips[0];
        assert!((secs(*at) - 3.0).abs() < 0.1, "checked at {} s", secs(*at));
        assert_eq!(&clip[..], &x[at - clip.len()..*at]);
    }

    #[test]
    fn segmenter_checks_an_utterance_at_most_twice() {
        // "Hey ... murmur ... and ... more", pauses shorter than the one that ends an utterance
        let x = [quiet(1.0), speech(0.4), quiet(0.5), speech(0.4), quiet(0.5), speech(0.4), quiet(0.5), speech(1.0), quiet(2.0)].concat();
        let got = feed(&mut Segmenter::new(), &x);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[1].1 > got[0].1 + RATE / 2);
    }

    #[test]
    fn segmenter_ignores_speech_that_never_pauses() {
        let mut s = Segmenter::new();
        assert_eq!(feed(&mut s, &[quiet(1.0), speech(30.0)].concat()).len(), 1);
        // and listens again after it does
        assert_eq!(feed(&mut s, &[quiet(1.0), speech(0.8), quiet(1.0)].concat()).len(), 1);
    }

    #[test]
    fn segmenter_reset_starts_over() {
        let mut s = Segmenter::new();
        feed(&mut s, &[quiet(1.0), speech(1.0)].concat());
        s.reset();
        let got = feed(&mut s, &[quiet(1.0), speech(0.8), quiet(1.0)].concat());
        assert_eq!(got.len(), 1);
        assert!(secs(got[0].1) < 1.6);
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
    /// Wake eval on a labelled set (`MURMUR_WAKE_SET=set.json`, items {wav, wake, text, ...}):
    /// `direct` = the whole file through the wake check, `live` = streamed through the segmenter in
    /// 33 ms chunks like the microphone delivers them, one wake check per clip it hands over.
    #[test]
    #[ignore]
    fn wake_eval() {
        let Ok(set) = std::env::var("MURMUR_WAKE_SET") else { return };
        crate::local_stt::init(None);
        let items: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(set).unwrap()).unwrap();
        let vocab = vec!["Hey Murmur".to_string()];
        // MURMUR_WAKE_CONFIRM=1 adds the second, unprompted decode of clips that matched
        let confirm = std::env::var_os("MURMUR_WAKE_CONFIRM").is_some();
        let check = |x: &[f32]| {
            let a = crate::local_stt::transcribe_wake(x, &vocab).unwrap_or_default();
            if confirm && match_wake(&a, "Hey Murmur").is_some() {
                let b = crate::local_stt::transcribe_wake(x, &[]).unwrap_or_default();
                if !confirm_wake(&b, "Hey Murmur") {
                    return format!("(vetoed: {b}) {a}");
                }
            }
            a
        };
        let (mut np, mut nn, mut dh, mut df, mut lh, mut lf, mut checks, mut ms) = (0, 0, 0, 0, 0, 0, 0, 0u128);
        let mut first_check = Vec::new();
        for it in &items {
            let mut r = hound::WavReader::open(it["wav"].as_str().unwrap()).unwrap();
            let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
            let wake = it["wake"].as_bool().unwrap();
            if wake { np += 1 } else { nn += 1 }
            let direct = check(&x);
            let d = match_wake(&direct, "Hey Murmur").is_some();
            // quiet room before and after, at the level the file's own gaps have
            let room: Vec<f32> = (0..RATE).map(|i| if (i * 7919) % 3 == 0 { 0.0012 } else { -0.0009 }).collect();
            let stream = [room.clone(), x.clone(), room.clone(), room].concat();
            let mut seg = Segmenter::new();
            let (mut live, mut heard, mut fed) = (false, Vec::new(), 0);
            'stream: for chunk in stream.chunks(528) {
                fed += chunk.len();
                for clip in seg.push(chunk) {
                    let t = std::time::Instant::now();
                    let h = check(&clip);
                    ms += t.elapsed().as_millis();
                    checks += 1;
                    live = match_wake(&h, "Hey Murmur").is_some();
                    heard.push(h);
                    if live {
                        if wake && x.len() > RATE * 3 { first_check.push((fed - RATE) as f32 / RATE as f32) }
                        break 'stream;
                    }
                }
            }
            if wake { dh += d as u32; lh += live as u32 } else { df += d as u32; lf += live as u32 }
            if (wake && !(d && live)) || (!wake && (d || live)) {
                println!("{} [{} {} {}] said {:?} direct({d}) {direct:?} live({live}) {heard:?}",
                    if wake { "MISS " } else { "FALSE" }, it["voice"].as_str().unwrap(), it["rate"], it["cond"].as_str().unwrap(), it["text"].as_str().unwrap());
            }
        }
        let n = first_check.len().max(1) as f32;
        println!("EVAL direct hits {dh}/{np} false {df}/{nn} | live hits {lh}/{np} false {lf}/{nn} | checks {checks} ({:.2}/file, avg {} ms) | long wake files: hit {:.2} s into the file on average", checks as f32 / items.len() as f32, ms / (checks.max(1) as u128), first_check.iter().sum::<f32>() / n);
        crate::local_stt::shutdown();
    }
}
