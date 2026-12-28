//! Reads the text the user has selected in the app in front, for voice editing ("make this
//! shorter", "translate to Spanish"). One interface, `selected_text()`; the platform code sits
//! behind it: macOS asks the Accessibility API, Windows asks UI Automation.
//!
//! Deliberately no copy-to-clipboard fallback: some apps (VS Code, terminals) copy the whole line
//! when nothing is selected, which would turn a normal dictation into an edit of that line.

/// Longest selection Murmur will edit. Anything bigger is treated as no selection (normal
/// dictation): it would be slow to rewrite and is more likely a stray Select All.
pub const MAX_CHARS: usize = 8_000;

/// The selected text in the focused field of another app, or `None` if there is no selection,
/// the field is a password field, it is Murmur's own window, or the platform can't tell.
pub fn selected_text() -> Option<String> {
    let t = platform::selected_text()?;
    usable(t)
}

fn usable(t: String) -> Option<String> {
    if t.trim().is_empty() || t.chars().count() > MAX_CHARS {
        return None;
    }
    Some(t)
}

#[cfg(target_os = "macos")]
mod platform {
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use std::time::Duration;

    type AXError = i32;
    const AX_OK: AXError = 0;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> CFTypeRef;
        fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFStringRef, out: *mut CFTypeRef) -> AXError;
        fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> AXError;
        fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> AXError;
    }

    unsafe fn copy_attr(el: CFTypeRef, name: &str) -> Option<CFType> {
        let attr = CFString::new(name);
        let mut out: CFTypeRef = std::ptr::null();
        if AXUIElementCopyAttributeValue(el, attr.as_concrete_TypeRef(), &mut out) == AX_OK && !out.is_null() {
            Some(CFType::wrap_under_create_rule(out))
        } else {
            None
        }
    }

    unsafe fn string_attr(el: CFTypeRef, name: &str) -> Option<String> {
        copy_attr(el, name)?.downcast::<CFString>().map(|s| s.to_string())
    }

    pub fn selected_text() -> Option<String> {
        unsafe {
            if !crate::paste::accessibility_ok() {
                return None;
            }
            let sys_ptr = AXUIElementCreateSystemWide();
            if sys_ptr.is_null() {
                return None;
            }
            let sys = CFType::wrap_under_create_rule(sys_ptr);
            AXUIElementSetMessagingTimeout(sys.as_CFTypeRef(), 0.25);
            let app = copy_attr(sys.as_CFTypeRef(), "AXFocusedApplication")?;
            let app_r = app.as_CFTypeRef();
            AXUIElementSetMessagingTimeout(app_r, 0.25);
            let mut pid = 0i32;
            if AXUIElementGetPid(app_r, &mut pid) != AX_OK || pid == std::process::id() as i32 {
                return None;
            }
            // Electron apps only build their accessibility tree when asked; the first time, give it a
            // moment. Kept short: recording starts after this.
            let first = crate::paste::ask_for_tree(app_r, pid);
            let budget = Duration::from_millis(if first { 50 } else { 0 });
            crate::paste::poll(budget, Duration::from_millis(10), || read(app_r)).flatten()
        }
    }

    /// None: nothing readable yet. Some(None): readable, and nothing to edit (password field).
    unsafe fn read(app: CFTypeRef) -> Option<Option<String>> {
        let el = copy_attr(app, "AXFocusedUIElement")?;
        let r = el.as_CFTypeRef();
        AXUIElementSetMessagingTimeout(r, 0.25);
        let role = string_attr(r, "AXRole").unwrap_or_default();
        let subrole = string_attr(r, "AXSubrole").unwrap_or_default();
        if role == "AXSecureTextField" || subrole == "AXSecureTextField" {
            return Some(None);
        }
        string_attr(r, "AXSelectedText").map(Some)
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId};

    /// UI Automation calls go to the other app and can stall if it's busy, so they run on their own
    /// thread (with its own COM apartment) and we stop waiting after a short time.
    pub fn selected_text() -> Option<String> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("murmur-selection".into())
            .spawn(move || {
                let r = unsafe { read() };
                let _ = tx.send(r);
            })
            .ok()?;
        rx.recv_timeout(Duration::from_millis(400)).ok().flatten()
    }

    unsafe fn read() -> Option<String> {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let out = (|| {
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let el = auto.GetFocusedElement().ok()?;
            if el.CurrentProcessId().ok()? as u32 == std::process::id() {
                return None;
            }
            if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true) {
                return None;
            }
            let pattern: IUIAutomationTextPattern = el.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let ranges = pattern.GetSelection().ok()?;
            let mut text = String::new();
            for i in 0..ranges.Length().ok()? {
                let range = ranges.GetElement(i).ok()?;
                // one more than the limit, so an oversized selection is recognised as such
                text.push_str(&range.GetText(super::MAX_CHARS as i32 + 1).ok()?.to_string());
            }
            Some(text)
        })();
        if inited {
            CoUninitialize();
        }
        out
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub fn selected_text() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_empty_and_huge_selections() {
        assert_eq!(usable("  \n".into()), None);
        assert_eq!(usable("x".repeat(MAX_CHARS + 1)), None);
        assert_eq!(usable("make this shorter".into()).as_deref(), Some("make this shorter"));
    }

    /// UI Automation talks to other apps and can stall: it must answer (None is fine) within its budget.
    #[cfg(windows)]
    #[test]
    fn windows_selection_read_answers_quickly_without_a_selection() {
        let t = std::time::Instant::now();
        let _ = selected_text();
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "took {:?}", t.elapsed());
    }
}
