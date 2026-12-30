//! Persistent settings + dictation history (JSON in the app config dir). API keys live in the OS keychain.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Global shortcut, Tauri accelerator syntax ("Alt+Space").
    pub shortcut: String,
    /// "claude" | "codex" | "anthropic" | "openai" | "off"
    pub provider: String,
    /// "clean" | "polished" | "casual" | "email" | "custom"
    pub style: String,
    pub custom_prompt: String,
    /// Whisper model id (see stt::MODELS).
    pub model: String,
    /// "auto" or an ISO code like "en".
    pub language: String,
    /// Claude Code model alias used with a Claude plan ("haiku" is fastest).
    pub claude_model: String,
    /// Optional Codex model override ("" = the user's Codex default).
    pub codex_model: String,
    pub anthropic_model: String,
    pub openai_model: String,
    /// Speech-to-text engine: "local" (the Whisper model bundled with Murmur, on this computer),
    /// "chatgpt" (through Codex's ChatGPT sign-in) or "system" (the OS's built-in recognizer).
    /// A new field name, so every install starts on "local".
    pub voice: String,
    /// Pick the writing style from the app being dictated into (casual in Slack, email format in
    /// Mail...). Off: always `style`.
    pub app_styles: bool,
    /// Select text, hold the shortcut and say what to change ("make this shorter"): the AI rewrites
    /// the selection instead of typing the words. Needs an AI provider and Accessibility.
    pub voice_edit: bool,
    /// Per-context style overrides ("chat" → "polished"; "main" = use `style`). Contexts missing
    /// here use apps::default_style.
    pub context_styles: HashMap<String, String>,
    /// Check GitHub Releases for a new version and install it.
    pub auto_update: bool,
    /// Words / names the speech model and the rewriter must spell exactly.
    pub dictionary: Vec<String>,
    pub restore_clipboard: bool,
    pub sounds: bool,
    pub onboarded: bool,
    /// Murmur version that last ran: on the first launch after an update, stale macOS permission
    /// entries left by the previous build are cleared so the new build can be allowed.
    pub last_version: String,
    /// Hands-free start by voice ("Hey Murmur"). Keeps the mic open while on.
    pub wake_word: bool,
    pub wake_phrase: String,
    /// Hands-free: how long a pause after speech ends the take (ms), the same everywhere. The stop
    /// button or the shortcut ends a take at once.
    pub end_pause_ms: u32,
    /// Prompt Mode: end prompts by inviting the assistant to ask up to 3 clarifying questions.
    /// Off (or the speaker saying "no questions"): prompts tell it to proceed on stated assumptions.
    pub prompt_questions: bool,
    /// Prompt Mode: link earlier prompts about the same problem (from History) into a new one.
    pub link_context: bool,
    /// Prompt Mode web research: "button" (a Research button on the pill), "auto" (also by itself
    /// when the problem needs facts from the web) or "off".
    pub research: String,
    /// Phrases that paste a saved text ("my address").
    pub snippets: Vec<crate::snippets::Snippet>,
    /// Language the text is written in ("es"), whatever was spoken. "" = the language spoken.
    pub write_in: String,
    /// Ending a message with "send it" presses Return after pasting (chat apps and AI assistants only).
    pub voice_send: bool,
    /// Which one-time migrations this file has had (see `migrated`). Its own field default: a file
    /// written before the field existed must read as 0, not as the current revision.
    #[serde(default)]
    pub settings_rev: u32,
}

/// Current settings revision.
pub const SETTINGS_REV: u32 = 1;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            shortcut: default_shortcut().into(),
            provider: "claude".into(),
            style: "clean".into(),
            custom_prompt: String::new(),
            model: "base.en".into(),
            language: "en".into(),
            claude_model: "haiku".into(),
            codex_model: String::new(),
            anthropic_model: "claude-haiku-5-5".into(),
            openai_model: "gpt-5-mini".into(),
            voice: "local".into(),
            app_styles: true,
            voice_edit: true,
            context_styles: HashMap::new(),
            auto_update: true,
            dictionary: vec![],
            restore_clipboard: false,
            sounds: true,
            onboarded: false,
            last_version: String::new(),
            wake_word: false,
            wake_phrase: "Hey Murmur".into(),
            end_pause_ms: 3000,
            prompt_questions: true,
            link_context: true,
            research: "button".into(),
            snippets: vec![],
            write_in: String::new(),
            voice_send: false,
            settings_rev: SETTINGS_REV,
        }
    }
}

/// Accepted values (anything else is replaced by the default on save).
pub const PROVIDERS: [&str; 5] = ["claude", "codex", "anthropic", "openai", "off"];
pub const STYLES: [&str; 6] = ["clean", "polished", "casual", "email", "prompt", "custom"];
pub const VOICES: [&str; 3] = ["local", "chatgpt", "system"];
pub const RESEARCH: [&str; 3] = ["button", "auto", "off"];
/// Languages the AI can write in (code, name used in the instructions).
pub const WRITE_IN: [(&str, &str); 14] = [("en", "English"), ("es", "Spanish"), ("fr", "French"), ("de", "German"), ("it", "Italian"), ("pt", "Portuguese"),
    ("hi", "Hindi"), ("te", "Telugu"), ("ta", "Tamil"), ("zh", "Chinese"), ("ja", "Japanese"), ("ko", "Korean"), ("ar", "Arabic"), ("ru", "Russian")];
/// Longest wake phrase, in words (the settings page says 1–4).
pub const WAKE_MAX_WORDS: usize = 4;
/// Range for the hands-free end-of-speech pause.
pub const END_PAUSE_RANGE: (u32, u32) = (300, 5_000);

/// The wake phrase as the wake check uses it: whitespace collapsed, at most `WAKE_MAX_WORDS`
/// words, and the default when nothing usable is left.
pub fn normalize_wake_phrase(p: &str) -> String {
    let words: Vec<&str> = p.split_whitespace().take(WAKE_MAX_WORDS).collect();
    if words.iter().all(|w| !w.chars().any(char::is_alphanumeric)) {
        return Settings::default().wake_phrase;
    }
    words.join(" ")
}

impl Settings {
    /// The language to translate into, or None to keep the one spoken. Edits of selected text say
    /// themselves what to do.
    pub fn translate_to(&self) -> Option<&'static str> {
        if self.style == "edit" { return None; }
        WRITE_IN.iter().find(|(c, _)| *c == self.write_in).map(|(_, n)| *n)
    }

    /// One-time changes to a settings file from an older version. Call once on load, before
    /// `normalized`.
    pub fn migrated(mut self) -> Self {
        // rev 1: the old defaults (1 and 1.5 s) cut people off, so they become 3 s; any other value
        // was picked by the user and stays
        if self.settings_rev < 1 && matches!(self.end_pause_ms, 1000 | 1500) {
            self.end_pause_ms = 3000;
        }
        self.settings_rev = SETTINGS_REV;
        self
    }

    /// Cleans settings before they are saved and used: unknown choices fall back to the default,
    /// text fields are trimmed, empty model names use the default model, the Dictionary loses
    /// blanks and duplicates, and the wake phrase and pause are kept in range.
    pub fn normalized(mut self) -> Self {
        let d = Settings::default();
        let pick = |v: &mut String, ok: &[&str], dflt: &str| {
            let t = v.trim().to_string();
            *v = if ok.contains(&t.as_str()) { t } else { dflt.to_string() };
        };
        let or_default = |v: &mut String, dflt: &str| {
            let t = v.trim();
            *v = if t.is_empty() { dflt.to_string() } else { t.to_string() };
        };
        or_default(&mut self.shortcut, &d.shortcut);
        pick(&mut self.provider, &PROVIDERS, &d.provider);
        pick(&mut self.style, &STYLES, &d.style);
        pick(&mut self.voice, &VOICES, &d.voice);
        pick(&mut self.research, &RESEARCH, &d.research);
        or_default(&mut self.language, "auto");
        or_default(&mut self.claude_model, &d.claude_model);
        self.codex_model = self.codex_model.trim().to_string();
        or_default(&mut self.anthropic_model, &d.anthropic_model);
        or_default(&mut self.openai_model, &d.openai_model);
        let mut seen = std::collections::HashSet::new();
        self.dictionary = self.dictionary.iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty() && seen.insert(w.clone())).collect();
        self.snippets = crate::snippets::normalized(&self.snippets);
        let w = self.write_in.trim().to_string();
        self.write_in = if WRITE_IN.iter().any(|(c, _)| *c == w) { w } else { String::new() };
        self.context_styles.retain(|_, v| v == "main" || STYLES.contains(&v.as_str()));
        self.wake_phrase = normalize_wake_phrase(&self.wake_phrase);
        self.end_pause_ms = self.end_pause_ms.clamp(END_PAUSE_RANGE.0, END_PAUSE_RANGE.1);
        // whatever is saved from now on is current (a page that leaves the field out sends 0)
        self.settings_rev = SETTINGS_REV;
        self
    }
}

pub fn default_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "Alt+Space"
    } else {
        "Ctrl+Shift+Space"
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryItem {
    pub ts: u64,
    pub raw: String,
    pub text: String,
    pub provider: String,
    pub seconds: f32,
    pub ms: u64,
    /// App the text went into ("Slack") and the style used, when known.
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub style: String,
    /// Prompt Mode: how many earlier prompts were linked, and what research found.
    #[serde(default)]
    pub linked: usize,
    #[serde(default)]
    pub findings: Vec<String>,
}

pub fn load<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default() };
    match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            // the next save would replace this file with an empty one: keep what is there (an empty or
            // blank file has nothing worth keeping)
            if !bytes.iter().all(u8::is_ascii_whitespace) {
                let _ = std::fs::rename(path, unreadable_copy(path));
            }
            T::default()
        }
    }
}

/// Where `load` leaves a file it couldn't read (history.json → history.unreadable).
pub fn unreadable_copy(path: &Path) -> PathBuf {
    path.with_extension("unreadable")
}

/// Writes the new file beside the old one and swaps them, so the old file stays whole if the disk is
/// full or the app dies half way. Err says why nothing was saved.
pub fn save<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let b = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    // dictations and snippets are private: only this user may read the file
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(&b)?;
        f.sync_all()
    });
    if let Err(e) = written {
        // never write over the old file instead: on a full disk that empties it
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    // Windows can refuse the rename for a moment while another process has the file open
    for attempt in 0..3 {
        if std::fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    // the rename keeps failing: the new file is complete in `tmp`, so writing over the old one needs
    // no more room than it had, and `tmp` stays if that fails too
    std::fs::write(path, &b).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("Murmur")
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("Murmur")
}

/// Where the large voice models live. On Windows that is the non-roaming local app data folder
/// (the roaming folder would sync gigabytes of models across machines); elsewhere it is data_dir().
pub fn models_base_dir() -> PathBuf {
    #[cfg(windows)]
    {
        dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Murmur")
    }
    #[cfg(not(windows))]
    {
        data_dir()
    }
}

const KEYRING_SERVICE: &str = "app.murmur.dictation";

pub fn get_secret(name: &str) -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, name).ok()?.get_password().ok().filter(|s| !s.is_empty())
}

pub fn set_secret(name: &str, value: &str) -> Result<(), String> {
    let e = keyring::Entry::new(KEYRING_SERVICE, name).map_err(|e| e.to_string())?;
    if value.is_empty() {
        let _ = e.delete_credential();
        Ok(())
    } else {
        e.set_password(value).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_survive_normalizing() {
        let d = Settings::default();
        let n = d.clone().normalized();
        assert_eq!(serde_json::to_value(&d).unwrap(), serde_json::to_value(&n).unwrap());
        // the paste setting starts off: the dictation stays on the clipboard
        assert!(!d.restore_clipboard);
    }

    #[cfg(unix)]
    #[test]
    fn saved_files_are_private_and_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        for _ in 0..2 {
            save(&p, &Settings::default()).unwrap();
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn write_in_takes_known_languages_only() {
        let with = |w: &str| Settings { write_in: w.into(), ..Default::default() }.normalized();
        assert_eq!(with(" es ").translate_to(), Some("Spanish"));
        assert_eq!(with("klingon").write_in, "");
        assert_eq!(with("").translate_to(), None);
        assert_eq!(Settings { style: "edit".into(), ..with("es") }.translate_to(), None);
    }

    #[test]
    fn normalizes_on_save() {
        let s = Settings {
            shortcut: "  ".into(),
            provider: "gemini".into(),
            style: " polished ".into(),
            voice: "whisper".into(),
            language: "".into(),
            claude_model: " ".into(),
            codex_model: " gpt-5 ".into(),
            anthropic_model: "".into(),
            openai_model: "  gpt-5 ".into(),
            dictionary: vec![" Murmur ".into(), "".into(), "Murmur".into(), "Kubernetes".into()],
            context_styles: [("chat".to_string(), "main".to_string()), ("email".to_string(), "bogus".to_string()), ("ai".to_string(), "prompt".to_string())].into(),
            wake_phrase: "  hey   there   computer  please  now ".into(),
            end_pause_ms: 50,
            ..Default::default()
        }
        .normalized();
        let d = Settings::default();
        assert_eq!(s.shortcut, d.shortcut);
        assert_eq!(s.provider, "claude");
        assert_eq!(s.style, "polished");
        assert_eq!(s.voice, "local");
        assert_eq!(s.language, "auto");
        assert_eq!(s.claude_model, "haiku");
        assert_eq!(s.codex_model, "gpt-5");
        assert_eq!(s.anthropic_model, d.anthropic_model);
        assert_eq!(s.openai_model, "gpt-5");
        assert_eq!(s.dictionary, vec!["Murmur".to_string(), "Kubernetes".to_string()]);
        assert_eq!(s.context_styles.len(), 2);
        assert!(!s.context_styles.contains_key("email"));
        assert_eq!(s.wake_phrase, "hey there computer please");
        assert_eq!(s.end_pause_ms, END_PAUSE_RANGE.0);
        assert_eq!(Settings { end_pause_ms: 60_000, ..Default::default() }.normalized().end_pause_ms, END_PAUSE_RANGE.1);
        assert_eq!(normalize_wake_phrase("  , "), "Hey Murmur");
        assert_eq!(normalize_wake_phrase("Okay   Murmur"), "Okay Murmur");
    }

    /// A small volume that is genuinely full (MURMUR_FULL_DISK_DIR=/Volumes/...): saving must leave the
    /// file that was there whole, and say it failed.
    #[test]
    #[ignore]
    fn a_full_disk_keeps_the_old_file() {
        let Some(dir) = std::env::var_os("MURMUR_FULL_DISK_DIR") else { return };
        let path = PathBuf::from(dir).join("history.json");
        let old: Vec<String> = (0..20).map(|i| format!("word {i}")).collect();
        std::fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        let big: Vec<String> = (0..200_000).map(|i| format!("a longer entry number {i}")).collect();
        let _ = save(&path, &big);
        let now: Vec<String> = serde_json::from_slice(&std::fs::read(&path).unwrap_or_default()).unwrap_or_default();
        assert_eq!(now, old, "the saved file was lost: {} bytes left", std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0));
    }

    #[test]
    fn a_save_that_cannot_finish_leaves_the_old_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        save(&path, &vec!["first".to_string()]).unwrap();
        // the new file can't be written (a folder is in its way): the old one must not be touched
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        assert!(save(&path, &vec!["second".to_string(), "third".to_string()]).is_err());
        let now: Vec<String> = load(&path);
        assert_eq!(now, vec!["first".to_string()]);
        // and once it can, it saves, leaving no temporary file behind
        std::fs::remove_dir(path.with_extension("tmp")).unwrap();
        save(&path, &vec!["second".to_string()]).unwrap();
        assert_eq!(load::<Vec<String>>(&path), vec!["second".to_string()]);
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn an_unreadable_file_is_kept_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        std::fs::write(&path, b"[{\"ts\": 1, \"raw\": \"words I said").unwrap(); // cut off half way
        assert!(load::<Vec<String>>(&path).is_empty());
        assert_eq!(std::fs::read(unreadable_copy(&path)).unwrap(), b"[{\"ts\": 1, \"raw\": \"words I said");
        // the app then saves a new history: the old bytes are still there to be recovered
        save(&path, &vec!["new".to_string()]).unwrap();
        assert!(unreadable_copy(&path).exists());
        // a missing or empty file has nothing to keep
        let other = dir.path().join("settings.json");
        assert!(load::<Vec<String>>(&other).is_empty());
        std::fs::write(&other, b"  \n").unwrap();
        assert!(load::<Vec<String>>(&other).is_empty());
        assert!(!unreadable_copy(&other).exists());
    }

    fn from_file(json: &str) -> Settings {
        serde_json::from_str::<Settings>(json).unwrap().migrated().normalized()
    }

    #[test]
    fn old_short_pause_becomes_three_seconds_once() {
        let s = from_file(r#"{"end_pause_ms":1000}"#);
        assert_eq!((s.end_pause_ms, s.settings_rev), (3000, SETTINGS_REV));
        assert_eq!(from_file("{}").end_pause_ms, 3000);
        assert_eq!(from_file(r#"{"end_pause_ms":5000}"#).end_pause_ms, 5000);
        // any other old value was the user's choice
        assert_eq!(from_file(r#"{"end_pause_ms":2200}"#).end_pause_ms, 2200);
        assert_eq!(from_file(r#"{"end_pause_ms":600}"#).end_pause_ms, 600);
        // chosen after the migration: kept
        assert_eq!(from_file(r#"{"end_pause_ms":1500,"settings_rev":1}"#).end_pause_ms, 1500);
        // saved, then loaded again: nothing changes a second time
        let saved = serde_json::to_string(&Settings { end_pause_ms: 1500, settings_rev: 0, ..Default::default() }.normalized()).unwrap();
        assert_eq!(from_file(&saved).end_pause_ms, 1500);
    }
}
