//! App-aware writing: which app is in front when the shortcut is pressed, and the writing style
//! that fits it (casual in chat apps, email format in mail apps, exact text in code editors...).
//!
//! Only the app's identifier (macOS bundle id / Windows exe name) is read, plus, when that app is a
//! web browser, the host name of the page in front ("mail.google.com") so Gmail gets the email
//! style and Slack in a tab gets the chat style. The host is read on macOS through the
//! Accessibility API Murmur already has permission for (no AppleScript, no new prompt); the rest
//! of the address (path, query), the page title and its contents are never kept, and nothing is
//! stored, logged or sent.

use serde::Serialize;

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
/// context of the site in front (`None` when the site is unknown or couldn't be read).
pub fn context_of(app: &Frontmost) -> Option<&'static str> {
    let id = app.id.trim();
    if id.is_empty() || is_own(id) {
        return None;
    }
    if is_browser(id) {
        return context_of_host(&app.host);
    }
    APPS.iter().find(|(_, mac, win)| id_matches(id, mac) || id_matches(id, win)).map(|(ctx, _, _)| *ctx)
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
    match chosen {
        "" | "main" => s.style.clone(),
        "custom" if s.custom_prompt.trim().is_empty() => s.style.clone(),
        other => other.to_string(),
    }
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
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    pub fn frontmost() -> Frontmost {
        // AppKit is already linked by Tauri; NSWorkspace is safe to query from any thread.
        let (id, name, pid) = unsafe {
            let ws: Option<Retained<AnyObject>> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let Some(ws) = ws else { return Frontmost::default() };
            let app: Option<Retained<AnyObject>> = msg_send![&*ws, frontmostApplication];
            let Some(app) = app else { return Frontmost::default() };
            let id: Option<Retained<NSString>> = msg_send![&*app, bundleIdentifier];
            let name: Option<Retained<NSString>> = msg_send![&*app, localizedName];
            let pid: i32 = msg_send![&*app, processIdentifier];
            (id.map(|s| s.to_string()).unwrap_or_default(), name.map(|s| s.to_string()).unwrap_or_default(), pid)
        };
        if pid <= 0 || pid == std::process::id() as i32 {
            return Frontmost::default();
        }
        let host = if super::is_browser(&id) { web::page_host(pid).unwrap_or_default() } else { String::new() };
        Frontmost { id, name, host }
    }

    /// The host of the page in a browser's front window, through the Accessibility API. Only the
    /// host leaves this module; the address is dropped as soon as it is parsed.
    pub(super) mod web {
        use core_foundation::array::CFArray;
        use core_foundation::base::{CFType, CFTypeID, CFTypeRef, TCFType};
        use core_foundation::boolean::CFBoolean;
        use core_foundation::string::{CFString, CFStringRef};
        use core_foundation::url::CFURL;
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicI32, Ordering};
        use std::time::{Duration, Instant};

        type AXError = i32;
        const AX_OK: AXError = 0;
        /// Runs on every shortcut press: the whole lookup gives up after this.
        const BUDGET: Duration = Duration::from_millis(50);
        /// Per-call timeout for a busy browser (seconds).
        const CALL_TIMEOUT: f32 = 0.05;
        const MAX_PARENTS: usize = 48;
        const MAX_NODES: usize = 400;
        const MAX_DEPTH: usize = 14;
        /// Last browser process asked to turn its accessibility tree on.
        static ASKED: AtomicI32 = AtomicI32::new(0);

        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
            fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFStringRef, out: *mut CFTypeRef) -> AXError;
            fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFStringRef, value: CFTypeRef) -> AXError;
            fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> AXError;
            fn AXUIElementGetTypeID() -> CFTypeID;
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

        pub fn page_host(pid: i32) -> Option<String> {
            if !crate::paste::accessibility_ok() {
                return None;
            }
            unsafe {
                let app_ptr = AXUIElementCreateApplication(pid);
                if app_ptr.is_null() {
                    return None;
                }
                let app = CFType::wrap_under_create_rule(app_ptr);
                AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), CALL_TIMEOUT);
                // Chromium-based browsers may only build the page's tree when asked. Asking is slow
                // (Chrome stalls ~50 ms on it), so it's done once per browser process.
                if ASKED.swap(pid, Ordering::Relaxed) != pid {
                    let flag = CFString::new("AXManualAccessibility");
                    let _ = AXUIElementSetAttributeValue(app.as_CFTypeRef(), flag.as_concrete_TypeRef(), CFBoolean::true_value().as_CFTypeRef());
                }
                let deadline = Instant::now() + BUDGET;
                from_focus(&app, deadline).or_else(|| from_window(&app, deadline))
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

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
            // Browser pages aren't read on Windows yet: a browser gets the main style.
            Frontmost { id: exe, name, host: String::new() }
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

    /// Live check against a running browser (needs Accessibility for the test runner's terminal):
    /// `cargo test --lib apps::mac_tests::reads_browser_host -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reads_browser_host() {
        for (id, bin) in [("com.google.Chrome", "Google Chrome"), ("com.apple.Safari", "Safari"), ("company.thebrowser.Browser", "Arc")] {
            let out = std::process::Command::new("pgrep").args(["-x", bin]).output().unwrap();
            let Some(pid) = String::from_utf8_lossy(&out.stdout).lines().next().and_then(|l| l.trim().parse::<i32>().ok()) else { continue };
            println!("ax trusted: {}", crate::paste::accessibility_ok());
            let _ = super::imp::web::page_host(pid); // first call pays the one-time setup
            let t = std::time::Instant::now();
            let host = super::imp::web::page_host(pid);
            println!("{id} pid {pid}: {host:?} ({:?}) in {:?}", host.as_deref().and_then(super::context_of_host), t.elapsed());
        }
    }
}
