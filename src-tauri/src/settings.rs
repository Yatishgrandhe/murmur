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
    /// Hands-free: how long a pause after speech ends the take (ms). Live chats (and takes started
    /// by the wake word) use at most `LIVE_PAUSE_MS`. The stop button ends a take at once.
    pub end_pause_ms: u32,
    /// Prompt Mode: end prompts by inviting the assistant to ask up to 3 clarifying questions.
    /// Off (or the speaker saying "no questions"): prompts tell it to proceed on stated assumptions.
    pub prompt_questions: bool,
}

/// Pause that ends a hands-free take in a live conversation (chat apps, wake word).
pub const LIVE_PAUSE_MS: u32 = 700;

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
            end_pause_ms: 1000,
            prompt_questions: true,
        }
    }
}

/// Accepted values (anything else is replaced by the default on save).
pub const PROVIDERS: [&str; 5] = ["claude", "codex", "anthropic", "openai", "off"];
pub const STYLES: [&str; 6] = ["clean", "polished", "casual", "email", "prompt", "custom"];
pub const VOICES: [&str; 3] = ["local", "chatgpt", "system"];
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
        or_default(&mut self.language, "auto");
        or_default(&mut self.claude_model, &d.claude_model);
        self.codex_model = self.codex_model.trim().to_string();
        or_default(&mut self.anthropic_model, &d.anthropic_model);
        or_default(&mut self.openai_model, &d.openai_model);
        let mut seen = std::collections::HashSet::new();
        self.dictionary = self.dictionary.iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty() && seen.insert(w.clone())).collect();
        self.context_styles.retain(|_, v| v == "main" || STYLES.contains(&v.as_str()));
        self.wake_phrase = normalize_wake_phrase(&self.wake_phrase);
        self.end_pause_ms = self.end_pause_ms.clamp(END_PAUSE_RANGE.0, END_PAUSE_RANGE.1);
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

#[derive(Clone, Debug, Serialize, Deserialize)]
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
}

pub fn load<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save<T: Serialize>(path: &Path, v: &T) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(b) = serde_json::to_vec_pretty(v) {
        let tmp = path.with_extension("tmp");
        let wrote_tmp = std::fs::write(&tmp, &b).is_ok();
        if wrote_tmp {
            // Windows can refuse the rename for a moment while another process has the file open
            for attempt in 0..3 {
                if std::fs::rename(&tmp, path).is_ok() {
                    return;
                }
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
            }
        }
        // rename keeps failing: write the file directly
        let _ = std::fs::write(path, &b);
        if wrote_tmp {
            let _ = std::fs::remove_file(&tmp);
        }
    }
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
}
