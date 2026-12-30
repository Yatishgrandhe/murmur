//! Typing the result into whatever app has focus: clipboard + simulated ⌘V / Ctrl+V,
//! then the user's previous clipboard is put back.

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Retries a clipboard call while another app holds the clipboard (up to 5 tries, 40 ms apart).
fn with_retry<T, E: std::fmt::Display>(mut f: impl FnMut() -> Result<T, E>) -> Result<T, String> {
    let mut last = String::new();
    for attempt in 0..5 {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => last = e.to_string(),
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    Err(last)
}

/// How long the dictation stays on the clipboard before the old contents come back. Apps (Electron,
/// Chrome, remote desktops) read the pasteboard some time after the keystroke; restoring too early
/// pastes the old clipboard instead.
const RESTORE_AFTER: Duration = Duration::from_millis(1500);

/// A restore that hasn't happened yet: what to put back, and the clipboard's change stamp right
/// after our own write. A different stamp later means someone copied something since.
struct Pending {
    id: u64,
    stamp: u64,
    saved: clip::Saved,
}
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static PASTES: AtomicU64 = AtomicU64::new(0);

fn untouched(stamp_after_our_write: u64, stamp_now: u64) -> bool {
    stamp_after_our_write == stamp_now
}

/// Pastes `text` into the app in front. With `restore`, the previous clipboard comes back a moment
/// later (on a background thread), unless something else was copied in the meantime. On macOS every
/// pasteboard item and type is kept (images, files, rich text); on Windows only plain text or an
/// image survives, other formats (file lists, rich text) are replaced by the dictation or its text.
pub fn paste(text: &str, restore: bool) -> Result<(), String> {
    let mut cb = with_retry(arboard::Clipboard::new)?;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    // Two pastes in a row: the clipboard still holds our last dictation, so the thing to bring back
    // is what was there before that one.
    let saved = match pending.take() {
        _ if !restore => None,
        Some(p) if untouched(p.stamp, clip::stamp(&mut cb)) => Some(p.saved),
        _ => clip::save(&mut cb),
    };
    with_retry(|| cb.set_text(text.to_string()))?;
    let stamp = clip::stamp(&mut cb);
    std::thread::sleep(Duration::from_millis(30));
    press_paste()?; // on failure the dictation stays on the clipboard
    if let Some(saved) = saved {
        let id = PASTES.fetch_add(1, Ordering::Relaxed);
        *pending = Some(Pending { id, stamp, saved });
        std::thread::spawn(move || restore_later(id));
    }
    Ok(())
}

/// Puts text on the clipboard; another app may hold it for a moment, so this retries.
pub fn copy(text: &str) -> Result<(), String> {
    let mut cb = with_retry(arboard::Clipboard::new)?;
    with_retry(|| cb.set_text(text.to_string()))
}

fn restore_later(id: u64) {
    std::thread::sleep(RESTORE_AFTER);
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if pending.as_ref().map(|p| p.id) != Some(id) {
        return; // a newer paste took over
    }
    let Some(p) = pending.take() else { return };
    let Ok(mut cb) = with_retry(arboard::Clipboard::new) else { return };
    if untouched(p.stamp, clip::stamp(&mut cb)) {
        clip::restore(&mut cb, p.saved);
    }
}

/// The whole general pasteboard: every item with every type, so restoring loses nothing.
#[cfg(target_os = "macos")]
mod clip {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::ffi::c_void;

    /// Items, each a list of (type, data).
    pub type Saved = Vec<Vec<(String, Vec<u8>)>>;

    unsafe fn general() -> Option<Retained<AnyObject>> {
        msg_send![class!(NSPasteboard), generalPasteboard]
    }

    pub fn stamp(_: &mut arboard::Clipboard) -> u64 {
        autoreleasepool(|_| unsafe {
            let Some(pb) = general() else { return 0 };
            let n: isize = msg_send![&*pb, changeCount];
            n as u64
        })
    }

    pub fn save(_: &mut arboard::Clipboard) -> Option<Saved> {
        autoreleasepool(|_| unsafe { read(&*general()?) })
    }

    pub fn restore(_: &mut arboard::Clipboard, saved: Saved) {
        autoreleasepool(|_| unsafe {
            if let Some(pb) = general() {
                write(&pb, &saved);
            }
        })
    }

    /// `None` if there are items but nothing in them could be read (then nothing is restored).
    pub(super) unsafe fn read(pb: &AnyObject) -> Option<Saved> {
        let items: Option<Retained<AnyObject>> = msg_send![pb, pasteboardItems];
        let items = items?;
        let n: usize = msg_send![&*items, count];
        let mut out = Saved::new();
        for i in 0..n {
            let item: Retained<AnyObject> = msg_send![&*items, objectAtIndex: i];
            let types: Retained<AnyObject> = msg_send![&*item, types];
            let count: usize = msg_send![&*types, count];
            let mut entry = Vec::new();
            for j in 0..count {
                let t: Retained<NSString> = msg_send![&*types, objectAtIndex: j];
                let data: Option<Retained<AnyObject>> = msg_send![&*item, dataForType: &*t];
                let Some(data) = data else { continue };
                let len: usize = msg_send![&*data, length];
                let ptr: *const c_void = msg_send![&*data, bytes];
                let bytes = if len == 0 || ptr.is_null() { Vec::new() } else { std::slice::from_raw_parts(ptr as *const u8, len).to_vec() };
                entry.push((t.to_string(), bytes));
            }
            if !entry.is_empty() {
                out.push(entry);
            }
        }
        (n == 0 || !out.is_empty()).then_some(out)
    }

    pub(super) unsafe fn write(pb: &AnyObject, saved: &Saved) {
        let _: isize = msg_send![pb, clearContents];
        if saved.is_empty() {
            return;
        }
        let items: Retained<AnyObject> = msg_send![class!(NSMutableArray), array];
        for entry in saved {
            let item: Retained<AnyObject> = msg_send![class!(NSPasteboardItem), new];
            for (t, bytes) in entry {
                let data: Retained<AnyObject> = msg_send![class!(NSData), dataWithBytes: bytes.as_ptr() as *const c_void, length: bytes.len()];
                let _: bool = msg_send![&*item, setData: &*data, forType: &*NSString::from_str(t)];
            }
            let _: () = msg_send![&*items, addObject: &*item];
        }
        let _: bool = msg_send![pb, writeObjects: &*items];
    }
}

#[cfg(not(target_os = "macos"))]
mod clip {
    pub enum Saved {
        Text(String),
        Image(arboard::ImageData<'static>),
    }

    #[cfg(windows)]
    pub fn stamp(_: &mut arboard::Clipboard) -> u64 {
        #[link(name = "user32")]
        extern "system" {
            fn GetClipboardSequenceNumber() -> u32;
        }
        unsafe { GetClipboardSequenceNumber() as u64 }
    }

    #[cfg(not(windows))]
    pub fn stamp(cb: &mut arboard::Clipboard) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cb.get_text().ok().hash(&mut h);
        h.finish()
    }

    pub fn save(cb: &mut arboard::Clipboard) -> Option<Saved> {
        match cb.get_text() {
            Ok(t) => Some(Saved::Text(t)),
            Err(_) => cb.get_image().ok().map(Saved::Image),
        }
    }

    pub fn restore(cb: &mut arboard::Clipboard, saved: Saved) {
        let _ = match saved {
            Saved::Text(t) => super::with_retry(|| cb.set_text(t.clone())),
            Saved::Image(i) => super::with_retry(|| cb.set_image(i.clone())),
        };
    }
}

/// Shift, Control or Option among a CGEventFlags value (Command is what paste uses anyway).
#[cfg(any(target_os = "macos", test))]
fn other_modifiers_held(flags: u64) -> bool {
    const SHIFT: u64 = 0x2_0000;
    const CONTROL: u64 = 0x4_0000;
    const OPTION: u64 = 0x8_0000;
    flags & (SHIFT | CONTROL | OPTION) != 0
}

/// The shortcut (Option+Space) may still be held. The keystroke carries only the Command flag
/// (enigo sets its events' flags explicitly), but some apps look at the keyboard itself, so give
/// the keys a moment to come up.
#[cfg(target_os = "macos")]
fn wait_for_modifiers() {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }
    const HID_SYSTEM_STATE: i32 = 1; // the physical keyboard
    let _ = poll(Duration::from_millis(400), Duration::from_millis(15), || {
        (!other_modifiers_held(unsafe { CGEventSourceFlagsState(HID_SYSTEM_STATE) })).then_some(())
    });
}

fn press_paste() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    wait_for_modifiers();
    let mut e = Enigo::new(&Settings::default()).map_err(|e| format!("Keyboard access unavailable: {e}"))?;
    #[cfg(target_os = "macos")]
    let (modifier, v) = (Key::Meta, Key::Other(9)); // kVK_ANSI_V: layout-independent, no main-thread lookups
    // VK_V as a raw virtual-key code (enigo passes Key::Other straight through on Windows), so
    // Ctrl+V still works on non-Latin keyboard layouts where 'v' is a different key.
    #[cfg(windows)]
    let (modifier, v) = (Key::Control, Key::Other(0x56));
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    let (modifier, v) = (Key::Control, Key::Unicode('v'));
    #[cfg(windows)]
    {
        // The Ctrl+Shift+Space shortcut may still be physically held; release leftover modifiers
        // so they don't turn the paste into Ctrl+Shift+V or Win+V. Errors are ignored on purpose.
        for m in [Key::Shift, Key::Alt, Key::Meta] {
            let _ = e.key(m, Direction::Release);
        }
    }
    e.key(modifier, Direction::Press).map_err(|e| e.to_string())?;
    let r = e.key(v, Direction::Click).map_err(|e| e.to_string());
    e.key(modifier, Direction::Release).map_err(|e| e.to_string())?;
    r
}

/// Presses Return, for a message that ended with "send it".
pub fn press_return() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    wait_for_modifiers();
    let mut e = Enigo::new(&Settings::default()).map_err(|e| format!("Keyboard access unavailable: {e}"))?;
    e.key(Key::Return, Direction::Click).map_err(|e| e.to_string())
}

/// macOS needs permission to send the paste keystroke. Posting key events is its own check
/// (PostEvent, granted through the Accessibility list); on some macOS versions it and
/// AXIsProcessTrusted disagree, so either one is enough.
pub fn accessibility_ok() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXIsProcessTrusted() -> bool;
        }
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGPreflightPostEventAccess() -> bool;
        }
        unsafe { CGPreflightPostEventAccess() || AXIsProcessTrusted() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Shows macOS's own "Murmur would like to control this computer" prompt, which also adds
/// Murmur to the Accessibility list with the right identity. Returns the current trust state.
pub fn request_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    {
        use core_foundation::base::TCFType;
        use core_foundation::boolean::CFBoolean;
        use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
        use core_foundation::string::{CFString, CFStringRef};
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            static kAXTrustedCheckOptionPrompt: CFStringRef;
            fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
        }
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGRequestPostEventAccess() -> bool;
        }
        unsafe {
            if CGRequestPostEventAccess() {
                return true;
            }
            let key = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
            let opts = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
            AXIsProcessTrustedWithOptions(opts.as_concrete_TypeRef())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

pub fn open_privacy_pane(which: &str) {
    #[cfg(target_os = "macos")]
    {
        let anchor = match which { "mic" => "Privacy_Microphone", "speech" => "Privacy_SpeechRecognition", _ => "Privacy_Accessibility" };
        let _ = std::process::Command::new("open")
            .arg(format!("x-apple.systempreferences:com.apple.preference.security?{anchor}"))
            .spawn();
    }
    #[cfg(windows)]
    {
        let page = match which {
            "mic" => Some("ms-settings:privacy-microphone"),
            "speech" => Some("ms-settings:privacy-speech"),
            _ => None,
        };
        if let Some(page) = page {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("explorer").arg(page).creation_flags(CREATE_NO_WINDOW).spawn();
        }
    }
    let _ = which;
}

/// What the accessibility tree says has the keyboard.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug)]
enum Focus {
    /// The app answered: nothing is focused.
    Nothing,
    /// No answer (busy app, tree not built).
    Unreadable,
    Element { role: String, editable: Option<bool>, selection_settable: bool },
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
enum AppKind {
    Finder,
    /// Browser, Electron/Chromium or Catalyst: their trees are late or approximate.
    Web,
    Native,
}

/// Some(false) only when there is certainly nowhere to type: the Finder (desktop, file list) or a
/// native app with a control such as a button focused. Anything doubtful is None, which pastes.
#[cfg(any(target_os = "macos", test))]
fn verdict(app: AppKind, focus: &Focus) -> Option<bool> {
    const TEXT: [&str; 4] = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];
    // not lists, tables or cells: pasting into a spreadsheet's selected cell works
    const CONTROLS: [&str; 9] = [
        "AXButton", "AXCheckBox", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXImage", "AXMenuItem", "AXLink", "AXSlider",
    ];
    let nowhere = (app != AppKind::Web).then_some(false);
    match focus {
        Focus::Nothing if app == AppKind::Finder => Some(false),
        Focus::Nothing | Focus::Unreadable => None,
        Focus::Element { role, editable, selection_settable } => {
            if *editable == Some(true) {
                Some(true)
            } else if TEXT.contains(&role.as_str()) {
                if *editable == Some(false) { nowhere } else { Some(true) }
            } else if *selection_settable {
                Some(true)
            } else if app == AppKind::Finder || CONTROLS.contains(&role.as_str()) {
                nowhere
            } else {
                None
            }
        }
    }
}

/// `bundle` is the app's folder ("/Applications/Slack.app").
#[cfg(any(target_os = "macos", test))]
fn app_kind(id: &str, bundle: &std::path::Path) -> AppKind {
    if id.eq_ignore_ascii_case("com.apple.finder") {
        return AppKind::Finder;
    }
    let frameworks = bundle.join("Contents/Frameworks");
    let web = id.is_empty()
        || crate::apps::is_browser(id)
        || id.starts_with("com.apple.Safari.WebApp")
        || id == "com.apple.MobileSMS"
        || ["Electron Framework.framework", "Chromium Embedded Framework.framework"].iter().any(|f| frameworks.join(f).exists())
        // iPad apps running on the Mac (Catalyst) declare a device family
        || std::fs::read(bundle.join("Contents/Info.plist")).is_ok_and(|b| b.windows(14).any(|w| w == b"UIDeviceFamily"));
    if web { AppKind::Web } else { AppKind::Native }
}

/// Electron apps (Slack, VS Code, Claude…) only build their accessibility tree when asked. True the
/// first time a process is asked, when the tree may not be there yet. (The call's result is not
/// used: Electron can report "unsupported" and still do it.)
#[cfg(target_os = "macos")]
pub(crate) fn ask_for_tree(app: core_foundation::base::CFTypeRef, pid: i32) -> bool {
    use core_foundation::base::{CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::string::{CFString, CFStringRef};
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFStringRef, value: CFTypeRef) -> i32;
    }
    static ASKED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    let flag = CFString::new("AXManualAccessibility");
    unsafe {
        let _ = AXUIElementSetAttributeValue(app, flag.as_concrete_TypeRef(), CFBoolean::true_value().as_CFTypeRef());
    }
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let first = !asked.contains(&pid);
    if first {
        asked.push(pid);
    }
    first
}

/// Is there somewhere to type? Checked right before pasting.
/// Some(true): a text field has focus. Some(false): certainly nowhere to type. None: can't tell
/// (paste as usual).
#[cfg(target_os = "macos")]
pub fn focused_accepts_text() -> Option<bool> {
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::string::{CFString, CFStringRef};

    type AXError = i32;
    const AX_OK: AXError = 0;
    const AX_NO_VALUE: AXError = -25212; // nothing focused in that app

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> CFTypeRef;
        fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFStringRef, out: *mut CFTypeRef) -> AXError;
        fn AXUIElementIsAttributeSettable(el: CFTypeRef, attr: CFStringRef, settable: *mut u8) -> AXError;
        fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> AXError;
        fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> AXError;
    }
    unsafe fn copy_attr(el: CFTypeRef, name: &str) -> Result<CFType, AXError> {
        let attr = CFString::new(name);
        let mut out: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(el, attr.as_concrete_TypeRef(), &mut out);
        if err == AX_OK && !out.is_null() {
            Ok(CFType::wrap_under_create_rule(out))
        } else {
            Err(err)
        }
    }
    unsafe fn read_focus(app: CFTypeRef) -> Focus {
        let el = match copy_attr(app, "AXFocusedUIElement") {
            Ok(e) => e,
            Err(AX_NO_VALUE) => return Focus::Nothing,
            Err(_) => return Focus::Unreadable,
        };
        let r = el.as_CFTypeRef();
        AXUIElementSetMessagingTimeout(r, 0.25);
        let role = copy_attr(r, "AXRole").ok().and_then(|v| v.downcast::<CFString>()).map(|s| s.to_string()).unwrap_or_default();
        let editable = copy_attr(r, "AXEditable").ok().and_then(|v| v.downcast::<CFBoolean>()).map(bool::from);
        let range = CFString::new("AXSelectedTextRange");
        let mut settable: u8 = 0;
        let selection_settable = AXUIElementIsAttributeSettable(r, range.as_concrete_TypeRef(), &mut settable) == AX_OK && settable != 0;
        Focus::Element { role, editable, selection_settable }
    }
    fn kind_of(pid: i32) -> AppKind {
        use objc2::msg_send;
        use objc2::rc::{autoreleasepool, Retained};
        use objc2::runtime::AnyObject;
        use objc2_foundation::NSString;
        autoreleasepool(|_| unsafe {
            let Some(app) = focus::running_app(pid) else { return AppKind::Web };
            let id: Option<Retained<NSString>> = msg_send![&*app, bundleIdentifier];
            let url: Option<Retained<AnyObject>> = msg_send![&*app, bundleURL];
            let path: Option<Retained<NSString>> = url.and_then(|u| msg_send![&*u, path]);
            let path = path.map(|s| s.to_string()).unwrap_or_default();
            app_kind(&id.map(|s| s.to_string()).unwrap_or_default(), std::path::Path::new(&path))
        })
    }

    unsafe {
        let sys_ptr = AXUIElementCreateSystemWide();
        if sys_ptr.is_null() {
            return None;
        }
        let sys = CFType::wrap_under_create_rule(sys_ptr);
        AXUIElementSetMessagingTimeout(sys.as_CFTypeRef(), 0.25);
        let app = copy_attr(sys.as_CFTypeRef(), "AXFocusedApplication").ok()?;
        let app_r = app.as_CFTypeRef();
        AXUIElementSetMessagingTimeout(app_r, 0.25);
        let mut pid = 0i32;
        if AXUIElementGetPid(app_r, &mut pid) != AX_OK || pid == std::process::id() as i32 {
            return None;
        }
        let first = ask_for_tree(app_r, pid);
        let mut focus = read_focus(app_r);
        if verdict(AppKind::Native, &focus) == Some(true) {
            return Some(true);
        }
        let kind = kind_of(pid);
        // A tree that was only just asked for may still be building: before saying "nowhere to
        // type" (or giving up on an app not recognised as Electron), look again for a moment.
        // Web apps get None either way, which pastes, so there is nothing to wait for.
        let doubtful = verdict(kind, &focus) == Some(false) || matches!(focus, Focus::Unreadable);
        if first && kind == AppKind::Native && doubtful {
            let found = poll(Duration::from_millis(400), Duration::from_millis(40), || {
                focus = read_focus(app_r);
                (verdict(kind, &focus) == Some(true)).then_some(())
            });
            if found.is_some() {
                return Some(true);
            }
        }
        verdict(kind, &focus)
    }
}

/// Windows: a classic caret means a text field; the desktop/taskbar means nowhere to type.
/// Browsers, Electron and UWP draw their own caret, so those stay "unknown" (paste as usual).
#[cfg(windows)]
pub fn focused_accepts_text() -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return Some(false);
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return Some(false);
        }
        let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let mut gi: GUITHREADINFO = std::mem::zeroed();
        gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gi) != 0 && !gi.hwndCaret.is_null() {
            return Some(true);
        }
        None
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn focused_accepts_text() -> Option<bool> {
    None
}

/// Tries `f` now and then every `step` until it gives a value or `budget` has passed.
pub(crate) fn poll<T>(budget: Duration, step: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let start = std::time::Instant::now();
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if start.elapsed() >= budget {
            return None;
        }
        std::thread::sleep(step);
    }
}

/// Brings the app the dictation began in back to the front, if the user (or a popup) moved away
/// while it was being written. True if it is in front now (or the target is unknown: paste as
/// usual); false if it has quit or wouldn't come forward within ~700 ms.
pub fn refocus(target: &crate::apps::Frontmost) -> bool {
    if target.pid <= 0 {
        return true;
    }
    focus::refocus(target)
}

/// Windows drops synthesised keys aimed at a window that runs as administrator when Murmur doesn't
/// (UIPI), and says nothing: SendInput reports success and the paste never happens. So the text is
/// left on the clipboard instead. `None` for either side means unknown, which pastes as before.
fn uipi_blocks(ours_elevated: Option<bool>, theirs_elevated: Option<bool>) -> bool {
    ours_elevated == Some(false) && theirs_elevated == Some(true)
}

/// True when the paste would be swallowed by Windows (see `uipi_blocks`). Always false elsewhere.
pub fn blocked_by_elevation(target: &crate::apps::Frontmost) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe fn elevated(process: HANDLE) -> Option<bool> {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut info = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(token, TokenElevation, (&mut info as *mut TOKEN_ELEVATION).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
            CloseHandle(token);
            (ok != 0).then_some(info.TokenIsElevated != 0)
        }
        if target.pid <= 0 {
            return false;
        }
        unsafe {
            let ours = elevated(GetCurrentProcess());
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, target.pid as u32);
            if process.is_null() {
                return false;
            }
            let theirs = elevated(process);
            CloseHandle(process);
            uipi_blocks(ours, theirs)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (target, uipi_blocks(None, None));
        false
    }
}

const REFOCUS_BUDGET: Duration = Duration::from_millis(700);
const REFOCUS_STEP: Duration = Duration::from_millis(20);
/// After switching, the app needs a moment to give its window the keyboard again.
const REFOCUS_SETTLE: Duration = Duration::from_millis(60);

#[cfg(target_os = "macos")]
mod focus {
    use super::{poll, REFOCUS_BUDGET, REFOCUS_SETTLE, REFOCUS_STEP};
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::string::{CFString, CFStringRef};
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
        fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFStringRef, value: CFTypeRef) -> i32;
        fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> i32;
    }

    pub(super) fn front_pid() -> i32 {
        // the same sources the take's own app was found with, so the two can't disagree
        autoreleasepool(|_| crate::apps::front_pid().unwrap_or(0))
    }

    pub(super) fn running_app(pid: i32) -> Option<Retained<AnyObject>> {
        unsafe { msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid] }
    }

    pub fn refocus(target: &crate::apps::Frontmost) -> bool {
        autoreleasepool(|_| {
            let pid = target.pid;
            let Some(app) = running_app(pid) else { return false };
            let quit: bool = unsafe { msg_send![&*app, isTerminated] };
            if quit {
                return false;
            }
            if front_pid() == pid {
                return true;
            }
            unsafe {
                let ptr = AXUIElementCreateApplication(pid);
                if !ptr.is_null() {
                    let ax = CFType::wrap_under_create_rule(ptr);
                    AXUIElementSetMessagingTimeout(ax.as_CFTypeRef(), 0.25);
                    let front = CFString::new("AXFrontmost");
                    let _ = AXUIElementSetAttributeValue(ax.as_CFTypeRef(), front.as_concrete_TypeRef(), CFBoolean::true_value().as_CFTypeRef());
                }
                // NSApplicationActivateIgnoringOtherApps; newer macOS may refuse this from a background app
                let _: bool = msg_send![&*app, activateWithOptions: 2usize];
            }
            let front = poll(REFOCUS_BUDGET, REFOCUS_STEP, || (front_pid() == pid).then_some(())).is_some();
            if front {
                std::thread::sleep(REFOCUS_SETTLE);
            }
            front
        })
    }
}

#[cfg(windows)]
mod focus {
    use super::{poll, REFOCUS_BUDGET, REFOCUS_SETTLE, REFOCUS_STEP};
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow,
        SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
    };

    pub fn refocus(target: &crate::apps::Frontmost) -> bool {
        let hwnd = target.window as windows_sys::Win32::Foundation::HWND;
        if hwnd.is_null() {
            return true;
        }
        unsafe {
            // window handles are reused, so it must still belong to the same process
            let mut pid = 0u32;
            if IsWindow(hwnd) == 0 || GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid != target.pid as u32 {
                return false;
            }
            if GetForegroundWindow() == hwnd {
                return true;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            // Windows only lets the thread that owns the input hand the foreground over, so share
            // its input queue for the call. Never with a hung window: that would hang us too.
            let fg = GetForegroundWindow();
            let me = GetCurrentThreadId();
            let other = if fg.is_null() || IsHungAppWindow(fg) != 0 { 0 } else { GetWindowThreadProcessId(fg, std::ptr::null_mut()) };
            let attached = other != 0 && other != me && AttachThreadInput(me, other, 1) != 0;
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if attached {
                AttachThreadInput(me, other, 0);
            }
            let front = poll(REFOCUS_BUDGET, REFOCUS_STEP, || (GetForegroundWindow() == hwnd).then_some(())).is_some();
            if front {
                std::thread::sleep(REFOCUS_SETTLE);
            }
            front
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod focus {
    pub fn refocus(_: &crate::apps::Frontmost) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn el(role: &str, editable: Option<bool>, selection_settable: bool) -> Focus {
        Focus::Element { role: role.into(), editable, selection_settable }
    }

    #[test]
    fn nowhere_to_type_only_when_certain() {
        use AppKind::{Finder, Native, Web};
        // text goes in
        for app in [Finder, Web, Native] {
            assert_eq!(verdict(app, &el("AXTextArea", None, false)), Some(true));
            assert_eq!(verdict(app, &el("AXGroup", Some(true), false)), Some(true));
            assert_eq!(verdict(app, &el("AXWebArea", None, true)), Some(true));
            assert_eq!(verdict(app, &Focus::Unreadable), None);
        }
        // certain
        assert_eq!(verdict(Finder, &Focus::Nothing), Some(false));
        assert_eq!(verdict(Finder, &el("AXList", None, false)), Some(false));
        assert_eq!(verdict(Native, &el("AXButton", None, false)), Some(false));
        // doubtful: paste
        assert_eq!(verdict(Web, &el("AXButton", None, false)), None);
        assert_eq!(verdict(Web, &el("AXTextField", Some(false), false)), None);
        assert_eq!(verdict(Web, &Focus::Nothing), None);
        assert_eq!(verdict(Native, &Focus::Nothing), None);
        assert_eq!(verdict(Native, &el("AXCell", None, false)), None);
        assert_eq!(verdict(Native, &el("AXGroup", None, false)), None);
    }

    #[test]
    fn web_apps_are_recognised() {
        let none = Path::new("/nonexistent.app");
        assert_eq!(app_kind("com.apple.finder", none), AppKind::Finder);
        assert_eq!(app_kind("com.google.Chrome", none), AppKind::Web);
        assert_eq!(app_kind("com.apple.MobileSMS", none), AppKind::Web);
        assert_eq!(app_kind("", none), AppKind::Web);
        assert_eq!(app_kind("com.apple.TextEdit", none), AppKind::Native);
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Contents/Frameworks/Electron Framework.framework")).unwrap();
        assert_eq!(app_kind("com.example.chat", dir.path()), AppKind::Web);
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Contents")).unwrap();
        std::fs::write(dir.path().join("Contents/Info.plist"), "<key>UIDeviceFamily</key>").unwrap();
        assert_eq!(app_kind("com.example.ipad", dir.path()), AppKind::Web);
    }

    #[test]
    fn held_modifiers() {
        assert!(!other_modifiers_held(0));
        assert!(!other_modifiers_held(0x10_0000 | 0x100)); // Command, non-coalesced
        assert!(other_modifiers_held(0x8_0000)); // Option
        assert!(other_modifiers_held(0x2_0000 | 0x10_0000));
        assert!(other_modifiers_held(0x4_0000));
    }

    #[test]
    fn restores_only_an_untouched_clipboard() {
        assert!(untouched(7, 7));
        assert!(!untouched(7, 8));
    }

    #[test]
    fn polling_is_bounded() {
        let mut n = 0;
        assert_eq!(poll(Duration::from_secs(1), Duration::from_millis(1), || { n += 1; (n == 3).then_some(n) }), Some(3));
        assert_eq!(poll(Duration::ZERO, Duration::from_millis(1), || None::<()>), None);
        let t = Instant::now();
        assert_eq!(poll(Duration::from_millis(30), Duration::from_millis(5), || None::<()>), None);
        assert!(t.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn unknown_target_is_left_alone() {
        assert!(refocus(&crate::apps::Frontmost::default()));
    }

    #[test]
    fn only_a_higher_privilege_target_blocks_the_paste() {
        assert!(uipi_blocks(Some(false), Some(true)));
        assert!(!uipi_blocks(Some(true), Some(true))); // Murmur is elevated too
        assert!(!uipi_blocks(Some(false), Some(false)));
        assert!(!uipi_blocks(Some(true), Some(false)));
        // can't tell: paste as before
        assert!(!uipi_blocks(None, Some(true)));
        assert!(!uipi_blocks(Some(false), None));
        assert!(!blocked_by_elevation(&crate::apps::Frontmost::default()));
    }

    /// The runner's desktop clipboard is its own; nothing else in the test run touches it.
    #[cfg(windows)]
    #[test]
    fn windows_clipboard_keeps_text_exactly_and_the_stamp_follows_changes() {
        let mut cb = with_retry(arboard::Clipboard::new).unwrap();
        // accents, a dash, CJK and an emoji (a UTF-16 surrogate pair)
        let text = "naïve – 日本語 😀 done";
        copy(text).unwrap();
        assert_eq!(with_retry(|| cb.get_text()).unwrap(), text);
        let stamp = clip::stamp(&mut cb);
        assert_ne!(stamp, 0);
        assert_eq!(clip::stamp(&mut cb), stamp, "reading must not change the stamp");
        let saved = clip::save(&mut cb).expect("text is saved");
        copy("something else").unwrap();
        assert!(!untouched(stamp, clip::stamp(&mut cb)));
        clip::restore(&mut cb, saved);
        assert_eq!(with_retry(|| cb.get_text()).unwrap(), text);
    }

    #[cfg(windows)]
    #[test]
    fn windows_refocus_refuses_a_window_that_is_gone() {
        // a handle that is no window (or was reused by another process) must not be "brought forward"
        let gone = crate::apps::Frontmost { pid: 4_242, window: 0x7FFF_FFF0, ..Default::default() };
        assert!(!refocus(&gone));
        let wrong_owner = crate::apps::Frontmost { pid: 4_242, window: unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow() } as isize, ..Default::default() };
        assert!(!refocus(&wrong_owner));
    }

    #[cfg(windows)]
    #[test]
    fn windows_focus_and_elevation_checks_run_on_a_desktop() {
        let _ = focused_accepts_text(); // any answer, but no crash
        let me = crate::apps::Frontmost { pid: std::process::id() as i32, ..Default::default() };
        assert!(!blocked_by_elevation(&me), "a process is never blocked from itself");
    }

    /// Uses a private pasteboard, never the user's clipboard.
    #[cfg(target_os = "macos")]
    #[test]
    fn pasteboard_keeps_every_item_and_type() {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        unsafe {
            let pb: Retained<AnyObject> = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
            let saved: clip::Saved = vec![
                vec![("public.utf8-plain-text".into(), b"hello".to_vec()), ("public.png".into(), vec![0x89, b'P', 0, 255])],
                vec![("public.utf8-plain-text".into(), b"second".to_vec())],
            ];
            clip::write(&pb, &saved);
            let back = clip::read(&pb).expect("readable");
            assert_eq!(back.len(), 2);
            for (want, got) in saved.iter().zip(&back) {
                for pair in want {
                    assert!(got.contains(pair), "lost {}", pair.0);
                }
            }
            clip::write(&pb, &Vec::new());
            assert_eq!(clip::read(&pb), Some(Vec::new()));
            let _: () = msg_send![&*pb, releaseGlobally];
        }
    }
}
