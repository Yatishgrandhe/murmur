//! App-aware writing: which app is in front when the shortcut is pressed, and the writing style
//! that fits it (casual in chat apps, email format in mail apps, exact text in code editors...).
//!
//! Only the app's identifier (macOS bundle id / Windows exe name) is read: never window titles or
//! content, and nothing is stored or sent.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Frontmost {
    /// macOS bundle identifier ("com.tinyspeck.slackmacgap") or Windows exe name ("slack.exe").
    pub id: String,
    /// Display name ("Slack"), when the OS gives one.
    pub name: String,
}

/// Writing contexts, in the order the settings page lists them.
pub const CONTEXTS: [(&str, &str); 5] = [("chat", "Chat"), ("email", "Email"), ("code", "Code & terminal"), ("ai", "AI assistants"), ("docs", "Notes & docs")];

/// Style each context uses until the user changes it ("" = the main style).
pub fn default_style(context: &str) -> &'static str {
    match context {
        "chat" => "casual",
        "email" => "email",
        "code" => "clean",
        "ai" => "prompt",
        _ => "",
    }
}

/// (context, macOS bundle id or prefix, Windows exe). A bundle id ending in '.' matches as a prefix.
const APPS: &[(&str, &str, &str)] = &[
    // chat
    ("chat", "com.tinyspeck.slackmacgap", "slack.exe"),
    ("chat", "com.hnc.Discord", "discord.exe"),
    ("chat", "com.microsoft.teams2", "ms-teams.exe"),
    ("chat", "com.microsoft.teams", "teams.exe"),
    ("chat", "net.whatsapp.WhatsApp", "whatsapp.exe"),
    ("chat", "desktop.WhatsApp", "whatsapp.root.exe"),
    ("chat", "ru.keepcoder.Telegram", "telegram.exe"),
    ("chat", "com.tdesktop.Telegram", ""),
    ("chat", "com.apple.MobileSMS", ""),
    ("chat", "org.whispersystems.signal-desktop", "signal.exe"),
    ("chat", "com.facebook.archon", "messenger.exe"),
    ("chat", "com.google.Chat", ""),
    // email
    ("email", "com.apple.mail", ""),
    ("email", "com.microsoft.Outlook", "outlook.exe"),
    ("email", "", "olk.exe"),
    ("email", "com.readdle.smartemail-Mac", ""),
    ("email", "com.readdle.SparkDesktop", "spark.exe"),
    ("email", "com.superhuman.electron", "superhuman.exe"),
    ("email", "org.mozilla.thunderbird", "thunderbird.exe"),
    ("email", "it.bloop.airmail2", ""),
    ("email", "com.mimestream.Mimestream", ""),
    // code & terminal
    ("code", "com.microsoft.VSCode", "code.exe"),
    ("code", "com.microsoft.VSCodeInsiders", "code - insiders.exe"),
    ("code", "com.todesktop.230313mzl4w4u92", "cursor.exe"),
    ("code", "com.exafunction.windsurf", "windsurf.exe"),
    ("code", "com.apple.dt.Xcode", ""),
    ("code", "com.jetbrains.", ""),
    ("code", "", "idea64.exe"),
    ("code", "", "pycharm64.exe"),
    ("code", "", "webstorm64.exe"),
    ("code", "", "rider64.exe"),
    ("code", "", "goland64.exe"),
    ("code", "", "clion64.exe"),
    ("code", "dev.zed.Zed", "zed.exe"),
    ("code", "com.sublimetext.4", "sublime_text.exe"),
    ("code", "com.apple.Terminal", ""),
    ("code", "com.googlecode.iterm2", ""),
    ("code", "dev.warp.Warp-Stable", "warp.exe"),
    ("code", "com.mitchellh.ghostty", "ghostty.exe"),
    ("code", "net.kovidgoyal.kitty", ""),
    ("code", "com.github.wez.wezterm", "wezterm-gui.exe"),
    ("code", "", "windowsterminal.exe"),
    ("code", "", "powershell.exe"),
    ("code", "", "pwsh.exe"),
    ("code", "", "cmd.exe"),
    ("code", "", "devenv.exe"),
    // AI assistants
    ("ai", "com.openai.chat", "chatgpt.exe"),
    ("ai", "com.anthropic.claudefordesktop", "claude.exe"),
    ("ai", "com.openai.codex", "codex.exe"),
    ("ai", "ai.perplexity.mac", "perplexity.exe"),
    // notes & docs
    ("docs", "com.apple.Notes", ""),
    ("docs", "notion.id", "notion.exe"),
    ("docs", "md.obsidian", "obsidian.exe"),
    ("docs", "com.apple.iWork.Pages", ""),
    ("docs", "com.microsoft.Word", "winword.exe"),
    ("docs", "net.shinyfrog.bear", ""),
    ("docs", "com.microsoft.onenote.mac", "onenote.exe"),
    ("docs", "com.craft.CraftDocs", ""),
];

/// Which writing context an app belongs to, if Murmur knows it.
pub fn context_of(app: &Frontmost) -> Option<&'static str> {
    let id = app.id.as_str();
    if id.is_empty() {
        return None;
    }
    let exe = id.to_ascii_lowercase();
    APPS.iter()
        .find(|(_, mac, win)| {
            (!mac.is_empty() && (id == *mac || (mac.ends_with('.') && id.starts_with(mac)))) || (!win.is_empty() && exe == *win)
        })
        .map(|(ctx, _, _)| *ctx)
}

/// The style for a dictation into `app`: the per-context choice when app-aware styles are on,
/// otherwise (or for apps Murmur doesn't know) the main style. The per-context choice applies even
/// when the main style is Prompt: Prompt Mode would otherwise turn a Slack message into a prompt.
pub fn style_for(s: &crate::settings::Settings, app: &Frontmost) -> String {
    if !s.app_styles {
        return s.style.clone();
    }
    let Some(ctx) = context_of(app) else { return s.style.clone() };
    let chosen = s.context_styles.get(ctx).map(String::as_str).unwrap_or_else(|| default_style(ctx));
    match chosen {
        "" | "main" => s.style.clone(),
        "custom" if s.custom_prompt.trim().is_empty() => s.style.clone(),
        other => other.to_string(),
    }
}

/// The app in front right now. Murmur's own windows never take focus, so this is the app the
/// text will be pasted into.
pub fn frontmost() -> Frontmost {
    imp::frontmost()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Frontmost;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    pub fn frontmost() -> Frontmost {
        // AppKit is already linked by Tauri; NSWorkspace is safe to query from any thread.
        unsafe {
            let ws: Option<Retained<AnyObject>> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let Some(ws) = ws else { return Frontmost::default() };
            let app: Option<Retained<AnyObject>> = msg_send![&*ws, frontmostApplication];
            let Some(app) = app else { return Frontmost::default() };
            let id: Option<Retained<NSString>> = msg_send![&*app, bundleIdentifier];
            let name: Option<Retained<NSString>> = msg_send![&*app, localizedName];
            Frontmost { id: id.map(|s| s.to_string()).unwrap_or_default(), name: name.map(|s| s.to_string()).unwrap_or_default() }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Frontmost;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    pub fn frontmost() -> Frontmost {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return Frontmost::default();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return Frontmost::default();
            }
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return Frontmost::default();
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return Frontmost::default();
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let exe = path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
            let name = exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string();
            Frontmost { id: exe, name }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    pub fn frontmost() -> super::Frontmost {
        super::Frontmost::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn app(id: &str) -> Frontmost {
        Frontmost { id: id.into(), name: String::new() }
    }

    #[test]
    fn knows_common_apps() {
        assert_eq!(context_of(&app("com.tinyspeck.slackmacgap")), Some("chat"));
        assert_eq!(context_of(&app("Slack.exe")), Some("chat"));
        assert_eq!(context_of(&app("com.apple.mail")), Some("email"));
        assert_eq!(context_of(&app("com.jetbrains.intellij")), Some("code"));
        assert_eq!(context_of(&app("WindowsTerminal.exe")), Some("code"));
        assert_eq!(context_of(&app("com.anthropic.claudefordesktop")), Some("ai"));
        assert_eq!(context_of(&app("com.apple.Safari")), None);
        assert_eq!(context_of(&app("")), None);
    }

    #[test]
    fn picks_style() {
        let mut s = Settings { style: "clean".into(), ..Default::default() };
        assert_eq!(style_for(&s, &app("com.tinyspeck.slackmacgap")), "casual");
        assert_eq!(style_for(&s, &app("com.apple.mail")), "email");
        assert_eq!(style_for(&s, &app("com.apple.Safari")), "clean");
        s.context_styles.insert("chat".into(), "polished".into());
        assert_eq!(style_for(&s, &app("com.tinyspeck.slackmacgap")), "polished");
        s.context_styles.insert("chat".into(), "main".into());
        assert_eq!(style_for(&s, &app("com.tinyspeck.slackmacgap")), "clean");
        // off: always the main style
        s.app_styles = false;
        assert_eq!(style_for(&s, &app("com.apple.mail")), "clean");
        // Prompt Mode as the main style: known apps still get their own style (the bug: chat apps
        // got prompts), other apps and AI assistants get Prompt
        s.app_styles = true;
        s.style = "prompt".into();
        s.context_styles.clear();
        assert_eq!(style_for(&s, &app("com.tinyspeck.slackmacgap")), "casual");
        assert_eq!(style_for(&s, &app("net.whatsapp.WhatsApp")), "casual");
        assert_eq!(style_for(&s, &app("com.anthropic.claudefordesktop")), "prompt");
        assert_eq!(style_for(&s, &app("com.apple.Safari")), "prompt");
        // "main style" for a context follows Prompt Mode
        s.context_styles.insert("docs".into(), "main".into());
        assert_eq!(style_for(&s, &app("com.apple.Notes")), "prompt");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    /// The shortcut handler and wake word run off the main thread: the lookup must work there.
    #[test]
    fn frontmost_from_background_thread() {
        let f = std::thread::spawn(super::frontmost).join().unwrap();
        // in a test runner some app is always in front (Terminal, the IDE...)
        assert!(!f.id.is_empty(), "no frontmost app: {f:?}");
        println!("frontmost: {f:?}");
    }
}
