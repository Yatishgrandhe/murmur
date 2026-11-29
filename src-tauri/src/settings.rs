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
}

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
        }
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
