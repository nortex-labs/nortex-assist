//! The whole text of a window through UI Automation (the accessibility interface of Windows):
//! a web page, a document, a PDF in the browser, including what is scrolled out of sight.

use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, TreeScope_Descendants, TreeScope_Subtree,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_IsTextPatternAvailablePropertyId, UIA_NamePropertyId, UIA_TextControlTypeId, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};

/// More than this is not read: the question takes at most this much anyway.
pub const MAX_CHARS: usize = 60_000;

/// The window's caption ("Статья — Mozilla Firefox").
pub fn title(h: isize) -> String {
    unsafe {
        let hwnd = HWND(h as _);
        let n = GetWindowTextLengthW(hwnd);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }
}

/// The text of the window; empty when it has none that Windows can give out.
pub fn read(h: isize) -> String {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let text = match read_inner(h) {
            Ok(t) => t,
            Err(e) => {
                crate::logging::log_err(&format!("window text: {e}"));
                String::new()
            }
        };
        if inited {
            CoUninitialize();
        }
        tidy(&text)
    }
}

unsafe fn read_inner(h: isize) -> windows::core::Result<String> {
    let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let root = uia.ElementFromHandle(HWND(h as _))?;
    // 1. documents: a web page, an editor, a PDF give their whole text at once. A browser builds
    // its page tree only after the first question to it, so it is asked again a few times.
    let cond = uia.CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true))?;
    let mut best = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(350));
        }
        let mut doc = String::new();
        let mut other = String::new();
        if let Ok(found) = root.FindAll(TreeScope_Subtree, &cond) {
            for i in 0..found.Length().unwrap_or(0) {
                let Ok(el) = found.GetElement(i) else { continue };
                let Some(t) = document_text(&el) else { continue };
                // the page itself, not the address bar or a search field
                let is_doc = el.CurrentControlType().map(|c| c == UIA_DocumentControlTypeId).unwrap_or(false);
                let slot = if is_doc { &mut doc } else { &mut other };
                if t.chars().count() > slot.chars().count() {
                    *slot = t;
                }
            }
        }
        if doc.trim().chars().count() >= 20 {
            return Ok(doc);
        }
        if other.chars().count() > best.chars().count() {
            best = other;
        }
        // a plain editor (Notepad) has its text in an edit field and no document: no need to wait
        if best.trim().chars().count() >= 200 {
            break;
        }
    }
    // 2. otherwise the captions of all text pieces in the window
    let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TextControlTypeId.0))?;
    let cache = uia.CreateCacheRequest()?;
    cache.AddProperty(UIA_NamePropertyId)?;
    let found = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)?;
    let mut parts: Vec<String> = Vec::new();
    let mut total = 0;
    for i in 0..found.Length().unwrap_or(0) {
        let Ok(el) = found.GetElement(i) else { continue };
        let Ok(name) = el.CachedName() else { continue };
        let name = name.to_string();
        let name = name.trim();
        if name.is_empty() || parts.last().is_some_and(|p| p == name) {
            continue;
        }
        total += name.len();
        parts.push(name.to_string());
        if total > MAX_CHARS * 2 {
            break;
        }
    }
    let joined = parts.join("\n");
    Ok(if joined.chars().count() > best.chars().count() { joined } else { best })
}

unsafe fn document_text(el: &IUIAutomationElement) -> Option<String> {
    let pattern = el.GetCurrentPattern(UIA_TextPatternId).ok()?;
    let tp: IUIAutomationTextPattern = pattern.cast().ok()?;
    let range = tp.DocumentRange().ok()?;
    let text = range.GetText((MAX_CHARS * 2) as i32).ok()?;
    Some(text.to_string())
}

/// No runs of empty lines and spaces; at most MAX_CHARS.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    // editors such as Notepad end lines with a lone \r
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(&line);
        out.push('\n');
        if out.len() > MAX_CHARS * 4 {
            break;
        }
    }
    let out = out.trim();
    if out.chars().count() > MAX_CHARS { out.chars().take(MAX_CHARS).collect() } else { out.to_string() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tidy_squeezes_blank_lines_and_spaces() {
        assert_eq!(super::tidy("a   b\n\n\n\nc\r\n  d  "), "a b\n\nc\nd");
    }
}
