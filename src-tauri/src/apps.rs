//! App-aware writing: which app is in front when the shortcut is pressed, and the writing style
//! that fits it (casual in chat apps, email format in mail apps, exact text in code editors...).
//!
//! Everything that is read, when the shortcut is pressed:
//! - the front app's identifier (macOS bundle id / Windows exe name), display name, process id
//!   and, on Windows, window handle;
//! - for an app Murmur doesn't know (macOS): the URL schemes and category its own Info.plist
//!   declares, cached per bundle id while Murmur runs;
//! - for a web browser: the host name of the page in front ("mail.google.com"), from the page's
//!   address or the address bar. The rest of the address (path, query) is dropped at once;
//! - for a terminal or code editor: the front window's title, only to see whether an AI assistant
//!   (Claude Code, Codex...) is running in it. Only that yes/no is kept;
//! - the kind of the focused field (one line or not), not what is in it.
//!
//! The host, field kind and title come from the Accessibility API Murmur already has permission for
//! (UI Automation on Windows; no AppleScript, no new prompt). No page or window contents are read,
//! and none of this is logged, written to disk or sent.

use serde::Serialize;

#[cfg(target_os = "macos")]
pub use imp::front_pid;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Frontmost {
    /// macOS bundle identifier ("com.tinyspeck.slackmacgap") or Windows exe name ("slack.exe").
    pub id: String,
    /// Display name ("Slack"), when the OS gives one.
    pub name: String,
    /// For a web browser: host of the page in front ("app.slack.com"), lowercase, no "www.".
    /// Empty when it isn't a browser or the host couldn't be read. Never the full address.
    #[serde(skip)]
    pub host: String,
    /// Process id of the app (0 if unknown), used to bring it back before pasting.
    #[serde(skip)]
    pub pid: i32,
    /// Windows: the window (HWND) that was in front. 0 on macOS.
    #[serde(skip)]
    pub window: isize,
    /// The focused field is a one-line field (Subject, To, search).
    #[serde(skip)]
    pub single_line: bool,
    /// A terminal or editor whose window title shows an AI assistant running in it.
    #[serde(skip)]
    pub assistant: bool,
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
/// Both are compared case-insensitively.
const APPS: &[(&str, &str, &str)] = &[
    // chat
    ("chat", "com.tinyspeck.slackmacgap", "slack.exe"),
    ("chat", "com.hnc.Discord", "discord.exe"),
    ("chat", "com.hnc.DiscordPTB", "discordptb.exe"),
    ("chat", "com.hnc.DiscordCanary", "discordcanary.exe"),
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
    ("chat", "us.zoom.xos", "zoom.exe"),
    ("chat", "com.skype.skype", "skype.exe"),
    ("chat", "im.riot.app", "element.exe"),
    ("chat", "com.automattic.beeper.desktop", ""),
    ("chat", "com.tencent.xinWeChat", ""),
    ("chat", "com.viber.osx", ""),
    ("chat", "Mattermost.Desktop", ""),
    ("chat", "chat.rocket", ""),
    ("chat", "org.zulip.zulip-electron", ""),
    ("chat", "org.ferdium.ferdium-app", ""),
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
    ("email", "com.mailspring.mailspring", "mailspring.exe"),
    ("email", "io.canarymail.mac", ""),
    ("email", "com.superhuman.mail", ""),
    ("email", "ch.protonmail.desktop", ""),
    ("email", "notion.mail.id", ""),
    ("email", "com.electron.shortwave", ""),
    ("email", "com.fastmail.mac.Fastmail", ""),
    ("email", "de.tutao.tutanota", ""),
    ("email", "com.missiveapp.osx", ""),
    ("email", "com.frontapp.Front", ""),
    ("email", "io.polymail.osx", ""),
    // code & terminal
    ("code", "com.microsoft.VSCode", "code.exe"),
    ("code", "com.microsoft.VSCodeInsiders", "code - insiders.exe"),
    ("code", "com.vscodium", "vscodium.exe"),
    ("code", "com.todesktop.230313mzl4w4u92", "cursor.exe"),
    ("code", "com.exafunction.windsurf", "windsurf.exe"),
    ("code", "com.apple.dt.Xcode", ""),
    ("code", "com.jetbrains.", ""),
    ("code", "com.google.android.studio", "studio64.exe"),
    ("code", "", "idea64.exe"),
    ("code", "", "pycharm64.exe"),
    ("code", "", "webstorm64.exe"),
    ("code", "", "rider64.exe"),
    ("code", "", "goland64.exe"),
    ("code", "", "clion64.exe"),
    ("code", "dev.zed.Zed", "zed.exe"),
    ("code", "dev.zed.Zed-Preview", ""),
    ("code", "com.sublimetext.4", "sublime_text.exe"),
    ("code", "com.panic.Nova", ""),
    ("code", "com.barebones.bbedit", ""),
    ("code", "com.macromates.TextMate", ""),
    ("code", "com.linear", "linear.exe"),
    ("code", "com.apple.Terminal", ""),
    ("code", "com.googlecode.iterm2", ""),
    ("code", "dev.warp.Warp-Stable", "warp.exe"),
    ("code", "com.mitchellh.ghostty", "ghostty.exe"),
    ("code", "net.kovidgoyal.kitty", ""),
    ("code", "com.github.wez.wezterm", "wezterm-gui.exe"),
    ("code", "org.alacritty", "alacritty.exe"),
    ("code", "co.zeit.hyper", "hyper.exe"),
    ("code", "org.tabby", "tabby.exe"),
    ("code", "com.raphaelamorim.rio", ""),
    ("code", "com.cmuxterm.app", ""),
    ("code", "com.trae.app", ""),
    ("code", "dev.kiro.desktop", ""),
    ("code", "com.google.antigravity", ""),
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
    ("ai", "ai.perplexity.macv3", ""),
    ("ai", "com.t3tools.t3code", ""),
    ("ai", "com.conductor.app", ""),
    ("ai", "com.electron.ollama", ""),
    ("ai", "ai.elementlabs.lmstudio", ""),
    ("ai", "app.msty.app", ""),
    // notes & docs
    ("docs", "com.apple.Notes", ""),
    ("docs", "notion.id", "notion.exe"),
    ("docs", "md.obsidian", "obsidian.exe"),
    ("docs", "com.apple.iWork.Pages", ""),
    ("docs", "com.microsoft.Word", "winword.exe"),
    ("docs", "net.shinyfrog.bear", ""),
    ("docs", "com.microsoft.onenote.mac", "onenote.exe"),
    ("docs", "com.craft.CraftDocs", ""),
    ("docs", "com.lukilabs.lukiapp", "craft.exe"),
    ("docs", "com.electron.logseq", "logseq.exe"),
    ("docs", "com.ulyssesapp.mac", ""),
    ("docs", "com.evernote.Evernote", "evernote.exe"),
];

/// Web browsers (macOS bundle id or prefix ending in '.', Windows exe). For these the context comes
/// from the page's host, not the app. Chrome/Edge/Brave prefixes also cover their beta/dev/canary
/// builds and installed web apps (which are browser windows too).
const BROWSERS: &[(&str, &str)] = &[
    ("com.apple.Safari", ""),
    ("com.apple.SafariTechnologyPreview", ""),
    ("com.google.Chrome", "chrome.exe"),
    ("com.google.Chrome.", ""),
    ("org.chromium.Chromium", "chromium.exe"),
    ("com.microsoft.edgemac", "msedge.exe"),
    ("com.microsoft.edgemac.", ""),
    ("com.brave.Browser", "brave.exe"),
    ("com.brave.Browser.", ""),
    ("company.thebrowser.Browser", "arc.exe"),
    ("company.thebrowser.dia", ""),
    ("org.mozilla.firefox", "firefox.exe"),
    ("org.mozilla.firefoxdeveloperedition", ""),
    ("org.mozilla.nightly", ""),
    ("com.operasoftware.Opera", "opera.exe"),
    ("com.operasoftware.Opera.", ""),
    ("com.vivaldi.Vivaldi", "vivaldi.exe"),
    ("com.kagi.kagimacOS", ""),
    ("app.zen-browser.zen", "zen.exe"),
    ("com.openai.atlas", ""),
    ("ai.perplexity.comet", ""),
    ("com.sigmaos.sigmaos.macos", ""),
];

/// The terminals among the "code" apps: their window titles name the running program, so a bare
/// "claude" or "codex" there means the assistant (in an editor it could just be a folder).
const TERMINALS: &[&str] = &[
    "com.apple.Terminal", "com.googlecode.iterm2", "dev.warp.Warp-Stable", "com.mitchellh.ghostty", "net.kovidgoyal.kitty",
    "com.github.wez.wezterm", "org.alacritty", "co.zeit.hyper", "org.tabby", "com.raphaelamorim.rio", "com.cmuxterm.app",
    "windowsterminal.exe", "powershell.exe", "pwsh.exe", "cmd.exe", "warp.exe", "ghostty.exe", "wezterm-gui.exe",
    "alacritty.exe", "hyper.exe", "tabby.exe",
];

/// Websites by host: (context, host). A host matches itself and any subdomain ("slack.com" covers
/// "acme.slack.com"). "www." is ignored.
const SITES: &[(&str, &str)] = &[
    // email
    ("email", "mail.google.com"),
    ("email", "inbox.google.com"),
    ("email", "outlook.live.com"),
    ("email", "outlook.office.com"),
    ("email", "outlook.office365.com"),
    ("email", "outlook.cloud.microsoft"),
    ("email", "mail.yahoo.com"),
    ("email", "mail.proton.me"),
    ("email", "mail.protonmail.com"),
    ("email", "app.fastmail.com"),
    ("email", "app.hey.com"),
    ("email", "mail.zoho.com"),
    ("email", "mail.superhuman.com"),
    ("email", "mail.aol.com"),
    ("email", "mail.notion.so"),
    ("email", "app.shortwave.com"),
    ("email", "app.tuta.com"),
    ("email", "mail.missiveapp.com"),
    ("email", "app.frontapp.com"),
    // chat
    ("chat", "slack.com"),
    ("chat", "discord.com"),
    ("chat", "web.whatsapp.com"),
    ("chat", "web.telegram.org"),
    ("chat", "messenger.com"),
    ("chat", "teams.microsoft.com"),
    ("chat", "teams.live.com"),
    ("chat", "teams.cloud.microsoft"),
    ("chat", "chat.google.com"),
    ("chat", "messages.google.com"),
    ("chat", "app.element.io"),
    ("chat", "web.skype.com"),
    ("chat", "app.zoom.us"),
    ("chat", "app.mattermost.com"),
    ("chat", "instagram.com"),
    // AI assistants
    ("ai", "chatgpt.com"),
    ("ai", "chat.openai.com"),
    ("ai", "claude.ai"),
    ("ai", "gemini.google.com"),
    ("ai", "aistudio.google.com"),
    ("ai", "notebooklm.google.com"),
    ("ai", "perplexity.ai"),
    ("ai", "copilot.microsoft.com"),
    ("ai", "chat.mistral.ai"),
    ("ai", "chat.deepseek.com"),
    ("ai", "grok.com"),
    ("ai", "poe.com"),
    ("ai", "meta.ai"),
    ("ai", "huggingface.co"),
    ("ai", "v0.dev"),
    ("ai", "v0.app"),
    ("ai", "lovable.dev"),
    ("ai", "bolt.new"),
    // notes & docs
    ("docs", "docs.google.com"),
    ("docs", "keep.google.com"),
    ("docs", "notion.so"),
    ("docs", "notion.site"),
    ("docs", "notion.com"),
    ("docs", "coda.io"),
    ("docs", "quip.com"),
    ("docs", "paper.dropbox.com"),
    ("docs", "craft.do"),
    ("docs", "hackmd.io"),
    ("docs", "evernote.com"),
    ("docs", "onenote.com"),
    ("docs", "sharepoint.com"),
    ("docs", "onedrive.live.com"),
    // code
    ("code", "github.com"),
    ("code", "github.dev"),
    ("code", "gitlab.com"),
    ("code", "bitbucket.org"),
    ("code", "vscode.dev"),
    ("code", "replit.com"),
    ("code", "codesandbox.io"),
    ("code", "csb.app"),
    ("code", "stackblitz.com"),
    ("code", "colab.research.google.com"),
    ("code", "linear.app"),
    ("code", "stackoverflow.com"),
];

/// `id` equals `pattern`, or starts with it when `pattern` ends in '.'; ASCII case-insensitive.
fn id_matches(id: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    if pattern.ends_with('.') {
        id.len() > pattern.len() && id.as_bytes()[..pattern.len()].eq_ignore_ascii_case(pattern.as_bytes())
    } else {
        id.eq_ignore_ascii_case(pattern)
    }
}

/// Whether the app with this bundle id / exe name is a web browser.
pub fn is_browser(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty() && BROWSERS.iter().any(|(mac, win)| id_matches(id, mac) || id_matches(id, win))
}

/// Normalises a host: lowercase, no trailing dot, no leading "www.".
fn normal_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    match h.strip_prefix("www.") {
        Some(rest) => rest.to_string(),
        None => h,
    }
}

/// The host of an http(s) address ("https://user@Mail.Google.com:443/mail/u/0" -> "mail.google.com"),
/// or "" for anything else (file:, about:, chrome:, malformed). Everything after the host is dropped.
pub fn host_of_url(url: &str) -> String {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else { return String::new() };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return String::new();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.starts_with('[') {
        return String::new(); // IPv6 literal: no site to recognise
    }
    let host = host_port.split(':').next().unwrap_or("");
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
        return String::new();
    }
    normal_host(host)
}

/// The host in a browser's address bar text, which may lack the scheme ("mail.google.com/mail/u/0").
/// Search terms and anything that isn't an http(s) address give "".
pub fn host_of_address(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return String::new();
    }
    if t.contains("://") {
        return host_of_url(t);
    }
    let host = host_of_url(&format!("https://{t}"));
    if host.contains('.') { host } else { String::new() }
}

/// Which writing context a website belongs to, from its host ("app.slack.com" -> chat).
pub fn context_of_host(host: &str) -> Option<&'static str> {
    let h = normal_host(host);
    if h.is_empty() {
        return None;
    }
    SITES
        .iter()
        .find(|(_, site)| h == *site || (h.len() > site.len() && h.ends_with(site) && h.as_bytes()[h.len() - site.len() - 1] == b'.'))
        .map(|(ctx, _)| *ctx)
}

/// Which writing context an app belongs to, if Murmur knows it. For a web browser this is the
/// context of the site in front (`None` when the site is unknown or couldn't be read). A terminal
/// or editor running an AI assistant counts as an AI assistant.
pub fn context_of(app: &Frontmost) -> Option<&'static str> {
    let id = app.id.trim();
    if id.is_empty() || is_own(id) {
        return None;
    }
    if is_browser(id) {
        return context_of_host(&app.host);
    }
    if app.assistant {
        return Some("ai");
    }
    known_app(id).or_else(|| learned().lock().get(&id.to_ascii_lowercase()).copied().flatten())
}

fn known_app(id: &str) -> Option<&'static str> {
    APPS.iter().find(|(_, mac, win)| id_matches(id, mac) || id_matches(id, win)).map(|(ctx, _, _)| *ctx)
}

/// Contexts worked out from the Info.plist of apps that aren't in `APPS`, by lowercase bundle id.
fn learned() -> &'static parking_lot::Mutex<std::collections::HashMap<String, Option<&'static str>>> {
    static LEARNED: std::sync::OnceLock<parking_lot::Mutex<std::collections::HashMap<String, Option<&'static str>>>> = std::sync::OnceLock::new();
    LEARNED.get_or_init(Default::default)
}

/// What an unknown app's Info.plist says it is: a mail client claims "mailto:", a messenger claims
/// a messaging scheme or files itself under social networking. Browsers claim "mailto:" and more
/// too, so anything that opens web pages is only ever judged by its developer-tools category.
#[cfg(any(target_os = "macos", test))]
fn context_from_info(schemes: &[String], category: &str) -> Option<&'static str> {
    let claims = |list: &[&str]| schemes.iter().any(|s| list.iter().any(|w| s.eq_ignore_ascii_case(w)));
    if !claims(&["http", "https"]) {
        if claims(&["mailto"]) {
            return Some("email");
        }
        if claims(&["imessage", "sms", "im", "xmpp"]) || category == "public.app-category.social-networking" {
            return Some("chat");
        }
    }
    (category == "public.app-category.developer-tools").then_some("code")
}

/// Whether a terminal's or editor's window title shows an AI assistant running in it. Strict on
/// purpose: a whole part of the title must be the assistant's name, so a file or folder that only
/// mentions one doesn't count.
fn runs_assistant(title: &str, terminal: bool) -> bool {
    // Claude Code titles a terminal "✳ <topic>"
    if terminal && title.trim_start().starts_with("\u{2733}") {
        return true;
    }
    title.split(['\u{2014}', '\u{2013}', '|', '\u{00b7}', '\u{25c2}', ':']).flat_map(|p| p.split(" - ")).any(|part| {
        // drop a leading status mark ("✳ Claude Code", "⠂ aider")
        let part = part.trim().trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(').to_lowercase();
        if matches!(part.as_str(), "claude code" | "gemini cli" | "codex cli") {
            return true;
        }
        if !terminal {
            return false;
        }
        // the running program: "claude", "claude --resume", iTerm's "name (claude)"
        let mut words = part.split_whitespace();
        let first = words.next().unwrap_or("");
        let program = matches!(first, "claude" | "codex" | "aider" | "gemini" | "opencode") && words.next().is_none_or(|w| w.starts_with('-'));
        program || ["(claude)", "(codex)", "(aider)", "(gemini)", "(opencode)"].iter().any(|p| part.ends_with(p))
    })
}

/// Whether `title` of the app `id` should be read as an AI assistant at work.
fn title_shows_assistant(id: &str, title: &str) -> bool {
    runs_assistant(title, TERMINALS.iter().any(|t| id.eq_ignore_ascii_case(t)))
}

/// Murmur itself (bundle id or exe): never a dictation target.
fn is_own(id: &str) -> bool {
    id.eq_ignore_ascii_case("app.murmur.dictation") || id.eq_ignore_ascii_case("murmur.exe")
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
    let style = match chosen {
        "" | "main" => s.style.clone(),
        "custom" if s.custom_prompt.trim().is_empty() => s.style.clone(),
        other => other.to_string(),
    };
    // a Subject, To or search box gets no greeting, sign-off or prompt structure
    if app.single_line && ctx == "email" && matches!(style.as_str(), "email" | "prompt") {
        return "clean".into();
    }
    style
}

/// The app in front right now. Murmur's own windows never take focus, so this is the app the
/// text will be pasted into (if Murmur itself is somehow in front, the result is empty). For a
/// browser, `host` is the site in front when it can be read.
pub fn frontmost() -> Frontmost {
    let mut f = imp::frontmost();
    if is_own(f.id.trim()) {
        return Frontmost::default();
    }
    if !f.host.is_empty() && !is_browser(&f.id) {
        f.host.clear();
    }
    f
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Frontmost;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::time::Instant;

    pub fn frontmost() -> Frontmost {
        let start = Instant::now();
        autoreleasepool(|_| {
            let pid = front_pid().unwrap_or(0);
            if pid <= 0 || pid == std::process::id() as i32 {
                return Frontmost::default();
            }
            let app: Option<Retained<AnyObject>> = unsafe { msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid] };
            let Some(app) = app else { return Frontmost::default() };
            let id: Option<Retained<NSString>> = unsafe { msg_send![&*app, bundleIdentifier] };
            let name: Option<Retained<NSString>> = unsafe { msg_send![&*app, localizedName] };
            let id = id.map(|s| s.to_string()).unwrap_or_default();
            let name = name.map(|s| s.to_string()).unwrap_or_default();
            let browser = super::is_browser(&id);
            if !browser && !id.is_empty() && super::known_app(&id).is_none() {
                let key = id.to_ascii_lowercase();
                // the lock is let go while the bundle is read from disk
                let known = super::learned().lock().contains_key(&key);
                if !known {
                    let url: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, bundleURL] };
                    let context = url.and_then(|u| bundle_context(&u));
                    super::learned().lock().entry(key).or_insert(context);
                }
            }
            let mut f = Frontmost { id, name, pid, ..Default::default() };
            web::read_front(&mut f, browser, start);
            f
        })
    }

    /// NSWorkspace.frontmostApplication is only refreshed by the main run loop, so ask sources that
    /// answer for this moment first.
    pub fn front_pid() -> Option<i32> {
        web::focused_app_pid().or_else(window_list_pid).or_else(workspace_pid)
    }

    /// Owner of the frontmost ordinary window, straight from the window server (needs no
    /// permission: titles and contents aren't asked for).
    fn window_list_pid() -> Option<i32> {
        use core_foundation::array::{CFArray, CFArrayRef};
        use core_foundation::base::{CFType, TCFType};
        use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
        use core_foundation::number::CFNumber;
        use core_foundation::string::CFString;

        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFArrayRef;
        }
        const ON_SCREEN_ONLY: u32 = 1;
        const NO_DESKTOP: u32 = 1 << 4;
        unsafe {
            let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | NO_DESKTOP, 0);
            if list.is_null() {
                return None;
            }
            let list: CFArray = CFArray::wrap_under_create_rule(list);
            // front to back; layer 0 is ordinary windows (not the menu bar, Dock or overlays)
            list.get_all_values().into_iter().find_map(|w| {
                let w: CFDictionary<CFString, CFType> = CFDictionary::wrap_under_get_rule(w as CFDictionaryRef);
                let number = |key: &str| w.find(CFString::new(key)).and_then(|v| v.downcast::<CFNumber>());
                let ordinary = number("kCGWindowLayer")?.to_i64()? == 0 && number("kCGWindowAlpha")?.to_f64()? > 0.0;
                let pid = number("kCGWindowOwnerPID")?.to_i32()?;
                ordinary.then_some(pid)
            })
        }
    }

    fn workspace_pid() -> Option<i32> {
        unsafe {
            let ws: Option<Retained<AnyObject>> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let app: Option<Retained<AnyObject>> = msg_send![&*ws?, frontmostApplication];
            Some(msg_send![&*app?, processIdentifier])
        }
    }

    fn is_a(o: &AnyObject, class: &AnyClass) -> bool {
        unsafe { msg_send![o, isKindOfClass: class] }
    }

    fn entry(dict: &AnyObject, key: &str) -> Option<Retained<AnyObject>> {
        if !is_a(dict, class!(NSDictionary)) {
            return None;
        }
        let key = NSString::from_str(key);
        unsafe { msg_send![dict, objectForKey: &*key] }
    }

    fn items(o: Option<Retained<AnyObject>>) -> Vec<Retained<AnyObject>> {
        let Some(o) = o.filter(|o| is_a(o, class!(NSArray))) else { return Vec::new() };
        let n: usize = unsafe { msg_send![&*o, count] };
        (0..n).map(|i| unsafe { msg_send![&*o, objectAtIndex: i] }).collect()
    }

    fn string(o: Retained<AnyObject>) -> Option<String> {
        o.downcast::<NSString>().ok().map(|s| s.to_string())
    }

    /// The context an app's own Info.plist points to (see `context_from_info`).
    pub(super) fn bundle_context(url: &AnyObject) -> Option<&'static str> {
        let bundle: Option<Retained<AnyObject>> = unsafe { msg_send![class!(NSBundle), bundleWithURL: url] };
        let info: Option<Retained<AnyObject>> = unsafe { msg_send![&*bundle?, infoDictionary] };
        let info = info?;
        let schemes: Vec<String> = items(entry(&info, "CFBundleURLTypes")).iter().flat_map(|t| items(entry(t, "CFBundleURLSchemes"))).filter_map(string).collect();
        let category = entry(&info, "LSApplicationCategoryType").and_then(string).unwrap_or_default();
        super::context_from_info(&schemes, &category)
    }

    /// What the Accessibility API says about the front app. Only a host name, two yes/no answers
    /// and a process id leave this module; addresses and titles are dropped as soon as parsed.
    pub(super) mod web {
        use core_foundation::array::CFArray;
        use core_foundation::base::{CFType, CFTypeID, CFTypeRef, TCFType};
        use core_foundation::boolean::CFBoolean;
        use core_foundation::string::{CFString, CFStringRef};
        use core_foundation::url::CFURL;
        use std::collections::VecDeque;
        use std::time::{Duration, Instant};

        type AXError = i32;
        const AX_OK: AXError = 0;
        /// Runs on every shortcut press: the whole lookup gives up after this.
        const BUDGET: Duration = Duration::from_millis(50);
        /// The first time a browser is asked it may still be building its tree: wait longer then.
        /// With the last call's own timeout this stays under 250 ms.
        const FIRST_BUDGET: Duration = Duration::from_millis(200);
        const RETRY: Duration = Duration::from_millis(30);
        /// Per-call timeout for a busy browser (seconds).
        const CALL_TIMEOUT: f32 = 0.05;
        const MAX_PARENTS: usize = 48;
        const MAX_NODES: usize = 400;
        const MAX_DEPTH: usize = 14;
        /// Processes already asked to turn their accessibility tree on.
        static ASKED: parking_lot::Mutex<Vec<i32>> = parking_lot::Mutex::new(Vec::new());

        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
            fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFStringRef, out: *mut CFTypeRef) -> AXError;
            fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFStringRef, value: CFTypeRef) -> AXError;
            fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> AXError;
            fn AXUIElementGetTypeID() -> CFTypeID;
            fn AXUIElementCreateSystemWide() -> CFTypeRef;
            fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> AXError;
        }

        /// Gives an element a short timeout, so a busy browser can't stall the shortcut.
        unsafe fn bounded(el: CFType) -> CFType {
            if el.type_of() == AXUIElementGetTypeID() {
                AXUIElementSetMessagingTimeout(el.as_CFTypeRef(), CALL_TIMEOUT);
            }
            el
        }

        unsafe fn attr(el: &CFType, name: &str) -> Option<CFType> {
            let a = CFString::new(name);
            let mut out: CFTypeRef = std::ptr::null();
            if AXUIElementCopyAttributeValue(el.as_CFTypeRef(), a.as_concrete_TypeRef(), &mut out) == AX_OK && !out.is_null() {
                Some(bounded(CFType::wrap_under_create_rule(out)))
            } else {
                None
            }
        }

        unsafe fn role(el: &CFType) -> String {
            attr(el, "AXRole").and_then(|v| v.downcast::<CFString>()).map(|s| s.to_string()).unwrap_or_default()
        }

        /// Host of a web area's AXURL (a CFURL; some builds give a string).
        unsafe fn url_host(el: &CFType) -> Option<String> {
            let v = attr(el, "AXURL")?;
            let url = match v.downcast::<CFURL>() {
                Some(u) => u.get_string().to_string(),
                None => v.downcast::<CFString>()?.to_string(),
            };
            let host = super::super::host_of_url(&url);
            (!host.is_empty()).then_some(host)
        }

        /// The process holding keyboard focus, as of now. `None` without Accessibility permission
        /// or when the app doesn't answer.
        pub fn focused_app_pid() -> Option<i32> {
            if !crate::paste::accessibility_ok() {
                return None;
            }
            unsafe {
                let sys_ptr = AXUIElementCreateSystemWide();
                if sys_ptr.is_null() {
                    return None;
                }
                let sys = CFType::wrap_under_create_rule(sys_ptr);
                // on the system-wide element the timeout is process-wide, so put back the value
                // the other Accessibility callers use
                AXUIElementSetMessagingTimeout(sys.as_CFTypeRef(), CALL_TIMEOUT);
                let app = attr(&sys, "AXFocusedApplication");
                AXUIElementSetMessagingTimeout(sys.as_CFTypeRef(), 0.25);
                let mut pid = 0i32;
                (AXUIElementGetPid(app?.as_CFTypeRef(), &mut pid) == AX_OK).then_some(pid)
            }
        }

        /// The app's element, with its tree switched on; `true` if this is the first time.
        unsafe fn open_app(pid: i32) -> Option<(CFType, bool)> {
            let app_ptr = AXUIElementCreateApplication(pid);
            if app_ptr.is_null() {
                return None;
            }
            let app = CFType::wrap_under_create_rule(app_ptr);
            AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), CALL_TIMEOUT);
            // Chromium-based browsers and Electron apps may only build their tree when asked.
            // Asking is slow (Chrome stalls ~50 ms on it), so it's done once per process.
            let first = {
                let mut asked = ASKED.lock();
                let first = !asked.contains(&pid);
                if first {
                    asked.push(pid);
                }
                first
            };
            if first {
                let flag = CFString::new("AXManualAccessibility");
                let _ = AXUIElementSetAttributeValue(app.as_CFTypeRef(), flag.as_concrete_TypeRef(), CFBoolean::true_value().as_CFTypeRef());
            }
            Some((app, first))
        }

        /// Fills in the page's host (browsers), whether an AI assistant runs in the window
        /// (terminals and editors) and whether the focused field is one line.
        pub fn read_front(f: &mut super::Frontmost, browser: bool, start: Instant) {
            if !crate::paste::accessibility_ok() {
                return;
            }
            unsafe {
                let Some((app, first)) = open_app(f.pid) else { return };
                let deadline = start + if first && browser { FIRST_BUDGET } else { BUDGET };
                if browser {
                    f.host = find_host(&app, first, deadline).unwrap_or_default();
                } else if super::super::context_of(f) == Some("code") {
                    let title = attr(&app, "AXFocusedWindow").and_then(|w| attr(&w, "AXTitle")).and_then(|v| v.downcast::<CFString>());
                    f.assistant = title.is_some_and(|t| super::super::title_shows_assistant(&f.id, &t.to_string()));
                }
                // one short lookup, made even when the page lookup used its own budget, but not once
                // a hung app has already cost the whole first-press allowance
                if start.elapsed() >= FIRST_BUDGET {
                    return;
                }
                if let Some(el) = attr(&app, "AXFocusedUIElement") {
                    f.single_line = matches!(role(&el).as_str(), "AXTextField" | "AXSearchField" | "AXComboBox");
                }
            }
        }

        unsafe fn find_host(app: &CFType, first: bool, deadline: Instant) -> Option<String> {
            loop {
                if let Some(h) = from_focus(app, deadline).or_else(|| from_window(app, deadline)) {
                    return Some(h);
                }
                if !first || Instant::now() + RETRY >= deadline {
                    return None;
                }
                std::thread::sleep(RETRY);
            }
        }

        /// The host alone, for the live test.
        #[cfg(test)]
        pub fn page_host(pid: i32) -> Option<String> {
            if !crate::paste::accessibility_ok() {
                return None;
            }
            unsafe {
                let (app, first) = open_app(pid)?;
                find_host(&app, first, Instant::now() + if first { FIRST_BUDGET } else { BUDGET })
            }
        }

        /// Walks up from the focused element (e.g. the message box) to the outermost web area, so
        /// a focused iframe still gives the page's own host.
        unsafe fn from_focus(app: &CFType, deadline: Instant) -> Option<String> {
            let mut el = attr(app, "AXFocusedUIElement")?;
            let mut top: Option<CFType> = None;
            for _ in 0..MAX_PARENTS {
                if Instant::now() > deadline {
                    break;
                }
                match role(&el).as_str() {
                    "AXWebArea" => top = Some(el.clone()),
                    "AXWindow" | "AXApplication" => break,
                    _ => {}
                }
                match attr(&el, "AXParent") {
                    Some(p) => el = p,
                    None => break,
                }
            }
            url_host(&top?)
        }

        /// Breadth-first search of the front window, for when focus is in the browser's own UI
        /// (address bar, tab strip) or the page's tree isn't exposed: the first of the outermost
        /// web area's address or the toolbar's address field (Chrome only builds the page's tree
        /// for screen readers, but its address bar is always there).
        unsafe fn from_window(app: &CFType, deadline: Instant) -> Option<String> {
            let win = attr(app, "AXFocusedWindow").or_else(|| attr(app, "AXMainWindow"))?;
            let mut queue = VecDeque::from([(win, 0usize, false)]);
            let mut seen = 0usize;
            while let Some((el, depth, in_toolbar)) = queue.pop_front() {
                seen += 1;
                if seen > MAX_NODES || Instant::now() > deadline {
                    break;
                }
                let r = role(&el);
                match r.as_str() {
                    "AXWebArea" => {
                        if let Some(h) = url_host(&el) {
                            return Some(h);
                        }
                        continue; // don't search inside a page
                    }
                    "AXTextField" | "AXComboBox" if in_toolbar => {
                        let text = attr(&el, "AXValue").and_then(|v| v.downcast::<CFString>()).map(|s| s.to_string()).unwrap_or_default();
                        let h = super::super::host_of_address(&text);
                        if !h.is_empty() {
                            return Some(h);
                        }
                        continue;
                    }
                    _ => {}
                }
                if depth >= MAX_DEPTH {
                    continue;
                }
                let toolbar = in_toolbar || r == "AXToolbar";
                let Some(kids) = attr(&el, "AXChildren").and_then(|v| v.downcast::<CFArray>()) else { continue };
                for k in kids.get_all_values() {
                    if !k.is_null() {
                        queue.push_back((bounded(CFType::wrap_under_get_rule(k as CFTypeRef)), depth + 1, toolbar));
                    }
                }
            }
            None
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Frontmost;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

    pub fn frontmost() -> Frontmost {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return Frontmost::default();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 || pid == std::process::id() {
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
            let mut f = Frontmost { id: exe, name, pid: pid as i32, window: hwnd as isize, ..Default::default() };
            if super::context_of(&f) == Some("code") {
                let mut title = [0u16; 512];
                let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
                f.assistant = super::title_shows_assistant(&f.id, &String::from_utf16_lossy(&title[..n]));
            }
            (f.host, f.single_line) = uia::read(hwnd as isize, pid, super::is_browser(&f.id));
            f
        }
    }

    /// The browser's site and the focused field's kind, through UI Automation. Those calls go to
    /// the other app and can stall, so they run on their own thread (as in selection.rs) and we
    /// stop waiting after a short time.
    mod uia {
        use std::collections::VecDeque;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
            UIA_EditControlTypeId, UIA_ToolBarControlTypeId, UIA_ValuePatternId,
        };

        const BUDGET: Duration = Duration::from_millis(200);
        const MAX_NODES: usize = 200;
        /// Taller than this (physical pixels) is a text area, not a one-line field.
        const LINE_HEIGHT: i32 = 72;

        /// (host, single_line); each stays empty / false if it isn't known in time.
        pub fn read(window: isize, pid: u32, browser: bool) -> (String, bool) {
            let (tx, rx) = mpsc::channel();
            let spawned = std::thread::Builder::new().name("murmur-front".into()).spawn(move || unsafe {
                let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                if let Ok(auto) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) {
                    let _ = tx.send((String::new(), single_line(&auto, pid)));
                    if browser {
                        if let Some(h) = host(&auto, window) {
                            let _ = tx.send((h, false));
                        }
                    }
                }
                drop(tx);
                if inited {
                    CoUninitialize();
                }
            });
            let mut out = (String::new(), false);
            if spawned.is_err() {
                return out;
            }
            let deadline = Instant::now() + BUDGET;
            while let Ok((h, line)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                out.1 |= line;
                if !h.is_empty() {
                    out.0 = h;
                }
            }
            out
        }

        /// A short edit or combo box. Web editors (Gmail's body) are "edit" controls too, hence the
        /// height check.
        unsafe fn single_line(auto: &IUIAutomation, pid: u32) -> bool {
            (|| {
                let el = auto.GetFocusedElement().ok()?;
                if el.CurrentProcessId().ok()? as u32 != pid {
                    return None;
                }
                let kind = el.CurrentControlType().ok()?;
                let r = el.CurrentBoundingRectangle().ok()?;
                Some((kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId) && r.bottom - r.top <= LINE_HEIGHT)
            })()
            .unwrap_or(false)
        }

        /// The address bar: the first edit field inside a toolbar. Pages are never searched.
        unsafe fn host(auto: &IUIAutomation, window: isize) -> Option<String> {
            let root = auto.ElementFromHandle(HWND(window as *mut _)).ok()?;
            let walker = auto.ControlViewWalker().ok()?;
            let mut queue: VecDeque<(IUIAutomationElement, bool)> = VecDeque::from([(root, false)]);
            let mut seen = 0usize;
            while let Some((el, in_toolbar)) = queue.pop_front() {
                let mut child = walker.GetFirstChildElement(&el).ok();
                while let Some(c) = child {
                    seen += 1;
                    if seen > MAX_NODES {
                        return None;
                    }
                    let kind = c.CurrentControlType().ok()?;
                    if in_toolbar && (kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId) {
                        if let Ok(value) = c.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).and_then(|p| p.CurrentValue()) {
                            let h = super::super::host_of_address(&value.to_string());
                            if !h.is_empty() {
                                return Some(h);
                            }
                        }
                    }
                    child = walker.GetNextSiblingElement(&c).ok();
                    if kind != UIA_DocumentControlTypeId {
                        queue.push_back((c, in_toolbar || kind == UIA_ToolBarControlTypeId));
                    }
                }
            }
            None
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
        Frontmost { id: id.into(), ..Default::default() }
    }

    fn browser(id: &str, host: &str) -> Frontmost {
        Frontmost { id: id.into(), host: host.into(), ..Default::default() }
    }

    /// The foreground window lookup opens other processes and asks UI Automation: it must come back
    /// quickly (its own budget is 200 ms) and never name Murmur itself.
    #[cfg(windows)]
    #[test]
    fn windows_frontmost_answers_quickly() {
        let t = std::time::Instant::now();
        let f = frontmost();
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "took {:?}", t.elapsed());
        assert_ne!(f.pid, std::process::id() as i32);
        assert!(f.name.is_empty() == f.id.is_empty(), "name and id come together: {:?} {:?}", f.name, f.id);
    }

    #[test]
    fn maps_hosts() {
        assert_eq!(context_of_host("mail.google.com"), Some("email"));
        assert_eq!(context_of_host("outlook.office.com"), Some("email"));
        assert_eq!(context_of_host("outlook.live.com"), Some("email"));
        assert_eq!(context_of_host("app.slack.com"), Some("chat"));
        assert_eq!(context_of_host("acme.slack.com"), Some("chat"));
        assert_eq!(context_of_host("discord.com"), Some("chat"));
        assert_eq!(context_of_host("ptb.discord.com"), Some("chat"));
        assert_eq!(context_of_host("web.whatsapp.com"), Some("chat"));
        assert_eq!(context_of_host("www.messenger.com"), Some("chat"));
        assert_eq!(context_of_host("teams.microsoft.com"), Some("chat"));
        assert_eq!(context_of_host("chatgpt.com"), Some("ai"));
        assert_eq!(context_of_host("claude.ai"), Some("ai"));
        assert_eq!(context_of_host("www.perplexity.ai"), Some("ai"));
        assert_eq!(context_of_host("gemini.google.com"), Some("ai"));
        assert_eq!(context_of_host("docs.google.com"), Some("docs"));
        assert_eq!(context_of_host("www.notion.so"), Some("docs"));
        assert_eq!(context_of_host("acme.notion.site"), Some("docs"));
        assert_eq!(context_of_host("github.com"), Some("code"));
        assert_eq!(context_of_host("gist.github.com"), Some("code"));
        assert_eq!(context_of_host("fuzzy-space-xyz.github.dev"), Some("code"));
        assert_eq!(context_of_host("vscode.dev"), Some("code"));
        assert_eq!(context_of_host("linear.app"), Some("code"));
        // case, trailing dot
        assert_eq!(context_of_host("Mail.Google.COM."), Some("email"));
        // suffix must sit on a dot boundary; unrelated Google/other sites are unknown
        assert_eq!(context_of_host("notslack.com"), None);
        assert_eq!(context_of_host("myclaude.ai"), None);
        assert_eq!(context_of_host("google.com"), None);
        assert_eq!(context_of_host("www.google.com"), None);
        assert_eq!(context_of_host("news.ycombinator.com"), None);
        assert_eq!(context_of_host(""), None);
    }

    #[test]
    fn parses_only_the_host() {
        assert_eq!(host_of_url("https://mail.google.com/mail/u/0/#inbox"), "mail.google.com");
        assert_eq!(host_of_url("https://WWW.Notion.so/acme/Page-123?pvs=4"), "notion.so");
        assert_eq!(host_of_url("http://user:pw@app.slack.com:8443/client/T1"), "app.slack.com");
        assert_eq!(host_of_url("https://claude.ai?x=1"), "claude.ai");
        assert_eq!(host_of_url("file:///Users/me/a.html"), "");
        assert_eq!(host_of_url("about:blank"), "");
        assert_eq!(host_of_url("chrome://newtab/"), "");
        assert_eq!(host_of_url("https://[::1]:3000/"), "");
        assert_eq!(host_of_url(""), "");
        // address-bar text, scheme often hidden
        assert_eq!(host_of_address("mail.google.com/mail/u/0/#inbox"), "mail.google.com");
        assert_eq!(host_of_address("https://app.slack.com/client"), "app.slack.com");
        assert_eq!(host_of_address("claude.ai"), "claude.ai");
        assert_eq!(host_of_address("how to write an email"), "");
        assert_eq!(host_of_address("localhost:3000"), "");
        assert_eq!(host_of_address("chrome://settings"), "");
        assert_eq!(host_of_address(""), "");
    }

    #[test]
    fn browsers_use_the_site() {
        assert!(is_browser("com.google.Chrome"));
        assert!(is_browser("com.google.Chrome.canary"));
        assert!(is_browser("com.apple.Safari"));
        assert!(is_browser("company.thebrowser.Browser"));
        assert!(is_browser("com.openai.atlas"));
        assert!(is_browser("msedge.exe"));
        assert!(is_browser("Chrome.EXE"));
        assert!(!is_browser("com.google.Chromecast"));
        assert!(!is_browser("com.tinyspeck.slackmacgap"));
        assert_eq!(context_of(&browser("com.google.Chrome", "mail.google.com")), Some("email"));
        assert_eq!(context_of(&browser("com.apple.Safari", "app.slack.com")), Some("chat"));
        assert_eq!(context_of(&browser("company.thebrowser.Browser", "claude.ai")), Some("ai"));
        assert_eq!(context_of(&browser("org.mozilla.firefox", "docs.google.com")), Some("docs"));
        assert_eq!(context_of(&browser("msedge.exe", "github.com")), Some("code"));
        assert_eq!(context_of(&browser("com.google.Chrome", "example.com")), None);
        assert_eq!(context_of(&browser("com.google.Chrome", "")), None);
        // a host on a non-browser doesn't change the app's own context
        assert_eq!(context_of(&browser("com.apple.mail", "claude.ai")), Some("email"));
        let s = Settings { style: "clean".into(), ..Default::default() };
        assert_eq!(style_for(&s, &browser("com.google.Chrome", "mail.google.com")), "email");
        assert_eq!(style_for(&s, &browser("com.google.Chrome", "web.whatsapp.com")), "casual");
        assert_eq!(style_for(&s, &browser("com.google.Chrome", "example.com")), "clean");
    }

    #[test]
    fn ids_are_case_insensitive() {
        assert_eq!(context_of(&app("com.TinySpeck.SlackMacGap")), Some("chat"));
        assert_eq!(context_of(&app("COM.APPLE.MAIL")), Some("email"));
        assert_eq!(context_of(&app("com.JetBrains.PyCharm")), Some("code"));
        assert_eq!(context_of(&app("  com.microsoft.VSCode ")), Some("code"));
        assert_eq!(context_of(&app("us.zoom.xos")), Some("chat"));
        assert_eq!(context_of(&app("com.linear")), Some("code"));
        assert_eq!(context_of(&app("com.mailspring.mailspring")), Some("email"));
        // a bare prefix isn't an app
        assert_eq!(context_of(&app("com.jetbrains.")), None);
        // Murmur itself
        assert_eq!(context_of(&app("app.murmur.dictation")), None);
        assert_eq!(context_of(&app("Murmur.exe")), None);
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
    fn knows_the_newer_apps_and_sites() {
        for id in ["com.automattic.beeper.desktop", "com.tencent.xinWeChat", "Mattermost.Desktop"] {
            assert_eq!(context_of(&app(id)), Some("chat"), "{id}");
        }
        for id in ["ch.protonmail.desktop", "notion.mail.id", "com.superhuman.mail"] {
            assert_eq!(context_of(&app(id)), Some("email"), "{id}");
        }
        for id in ["com.t3tools.t3code", "ai.perplexity.macv3", "com.openai.codex", "com.electron.ollama"] {
            assert_eq!(context_of(&app(id)), Some("ai"), "{id}");
        }
        assert!(is_browser("ai.perplexity.comet"));
        assert_eq!(context_of_host("mail.notion.so"), Some("email"));
        assert_eq!(context_of_host("notion.so"), Some("docs"));
        assert_eq!(context_of_host("www.instagram.com"), Some("chat"));
    }

    #[test]
    fn judges_unknown_apps_by_their_plist() {
        let c = |schemes: &[&str], cat: &str| {
            let cat = if cat.is_empty() { String::new() } else { format!("public.app-category.{cat}") };
            context_from_info(&schemes.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &cat)
        };
        assert_eq!(c(&["mailto"], "productivity"), Some("email"));
        assert_eq!(c(&["MailTo"], ""), Some("email"));
        assert_eq!(c(&["sms", "imessage"], ""), Some("chat"));
        assert_eq!(c(&["slack"], "social-networking"), Some("chat"));
        assert_eq!(c(&[], "developer-tools"), Some("code"));
        // browsers
        assert_eq!(c(&["http", "https", "mailto"], "productivity"), None);
        assert_eq!(c(&["https", "sms"], ""), None);
        // phone, ordinary apps
        assert_eq!(c(&["tel"], ""), None);
        assert_eq!(c(&[], "productivity"), None);
        assert_eq!(c(&["slack"], "business"), None);
    }

    #[test]
    fn spots_assistants_in_titles() {
        let terminal = |t| title_shows_assistant("com.apple.Terminal", t);
        let editor = |t| title_shows_assistant("com.microsoft.VSCode", t);
        for t in ["\u{2733} Fix the login bug", "me \u{2014} \u{2733} Claude Code \u{2014} 80\u{00d7}24", "project \u{2014} claude \u{2014} 120x40", "repo \u{2014} node \u{25c2} claude --resume \u{2014} 80x24", "~/code (codex)", "aider", "Gemini CLI", "zsh | codex"] {
            assert!(terminal(t), "{t}");
        }
        for t in ["me \u{2014} -zsh \u{2014} 80\u{00d7}24", "vim claude.md", "~/claude-notes", "cd claude", "git commit: add claude support", "npm run dev", ""] {
            assert!(!terminal(t), "{t}");
        }
        assert!(editor("Claude Code \u{2014} murmur"));
        for t in ["CLAUDE.md \u{2014} murmur", "main.rs \u{2014} claude", "codex \u{2014} src", "Claude Code setup.md \u{2014} docs"] {
            assert!(!editor(t), "{t}");
        }
        let f = Frontmost { id: "com.apple.Terminal".into(), assistant: true, ..Default::default() };
        assert_eq!(context_of(&f), Some("ai"));
        assert_eq!(style_for(&Settings::default(), &f), "prompt");
    }

    #[test]
    fn one_line_fields_in_mail_are_not_emails() {
        let mut s = Settings { style: "polished".into(), ..Default::default() };
        let subject = Frontmost { single_line: true, ..app("com.apple.mail") };
        assert_eq!(style_for(&s, &subject), "clean");
        assert_eq!(style_for(&s, &Frontmost { single_line: true, ..browser("com.google.Chrome", "mail.google.com") }), "clean");
        // other apps and a style the user picked are left alone
        assert_eq!(style_for(&s, &Frontmost { single_line: true, ..app("com.tinyspeck.slackmacgap") }), "casual");
        s.context_styles.insert("email".into(), "polished".into());
        assert_eq!(style_for(&s, &subject), "polished");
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

    /// What the Info.plist rule says about every app installed here that isn't in the tables:
    /// `cargo test --lib apps::mac_tests::classifies_installed_apps -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn classifies_installed_apps() {
        let home = std::env::var("HOME").unwrap_or_default();
        let mut dirs: Vec<std::path::PathBuf> = ["/Applications", "/Applications/Utilities", "/System/Applications", "/System/Applications/Utilities", "/System/Library/CoreServices"].iter().map(Into::into).collect();
        dirs.push(format!("{home}/Applications").into());
        let (mut total, mut hits) = (0, 0);
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "app")) {
                total += 1;
                let url = objc2_foundation::NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(&path.to_string_lossy()));
                if let Some(ctx) = super::imp::bundle_context(&url) {
                    hits += 1;
                    println!("{ctx:<6} {}", path.display());
                }
            }
        }
        println!("{hits} of {total} apps classified");
    }

    /// Switches apps under one long-lived process and prints what is detected each time:
    /// `cargo test --lib apps::mac_tests::follows_app_switches -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn follows_app_switches() {
        let open = |a: &str| std::process::Command::new("open").args(["-a", a]).status().unwrap();
        let before = super::frontmost();
        let mut wrong = Vec::new();
        for _ in 0..2 {
            for (app, want) in [("Mail", "com.apple.mail"), ("Messages", "com.apple.MobileSMS"), ("Notes", "com.apple.Notes")] {
                open(app);
                std::thread::sleep(std::time::Duration::from_millis(2500));
                let t = std::time::Instant::now();
                let f = std::thread::spawn(super::frontmost).join().unwrap();
                println!("opened {app:<8} detected {:<24} pid {:<6} context {:?} in {:?}", f.id, f.pid, super::context_of(&f), t.elapsed());
                if f.id != want {
                    wrong.push((app, f.id));
                }
            }
        }
        if !before.id.is_empty() && !before.id.contains("loginwindow") && !before.id.contains("accessibility") {
            std::process::Command::new("open").args(["-b", &before.id]).status().unwrap();
        }
        assert!(wrong.is_empty(), "stale or wrong: {wrong:?}");
    }

    /// Live check against a running browser (needs Accessibility for the test runner's terminal):
    /// `cargo test --lib apps::mac_tests::reads_browser_host -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reads_browser_host() {
        for (id, bin) in [("com.google.Chrome", "Google Chrome"), ("com.apple.Safari", "Safari"), ("company.thebrowser.Browser", "Arc")] {
            let out = std::process::Command::new("pgrep").args(["-x", bin]).output().unwrap();
            let Some(pid) = String::from_utf8_lossy(&out.stdout).lines().next().and_then(|l| l.trim().parse::<i32>().ok()) else { continue };
            println!("ax trusted: {}", crate::paste::accessibility_ok());
            for press in ["first", "second"] {
                let t = std::time::Instant::now();
                let host = super::imp::web::page_host(pid);
                println!("{id} pid {pid} {press}: {host:?} ({:?}) in {:?}", host.as_deref().and_then(super::context_of_host), t.elapsed());
            }
        }
    }
}
