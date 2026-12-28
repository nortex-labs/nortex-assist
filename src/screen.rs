//! What can be clicked in the window in front, through UI Automation (the accessibility interface
//! of Windows): buttons, links, tabs, fields with their names and places. And the clicks themselves.

use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetCursorPos, WindowFromPoint, GA_ROOT, GA_ROOTOWNER,
};

/// More than this is not useful to read out or to number on the screen.
const MAX: usize = 600;

#[derive(Clone, Debug, PartialEq)]
pub struct Elem {
    pub name: String,
    /// "button", "link", "field", "tab", "item", "check", "menu"
    pub role: &'static str,
    /// the centre, in screen pixels
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// a radio button, check box or list item: whether it is chosen now (None: cannot tell)
    pub on: Option<bool>,
    /// what stands under a video's name: "1,4 млн просмотров, 11 мес. назад"
    pub more: String,
}

/// Not longer than `n` letters, for a list or a card.
pub fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>().trim_end()) }
}

/// "1,4 млн" and "11 мес. назад" under a video; None: some other text.
fn about_video(text: &str) -> Option<String> {
    if text.chars().count() > 40 {
        return None;
    }
    let t = text.to_lowercase();
    if t.ends_with("назад") || t.ends_with(" ago") || t.contains("просмотр") || t.ends_with(" views") || t.ends_with(" plays") {
        return Some(text.to_string());
    }
    let unit = t.trim_start_matches(|c: char| c.is_ascii_digit() || c.is_whitespace() || c == ',' || c == '.');
    let digits = t.starts_with(|c: char| c.is_ascii_digit());
    (digits && ["тыс.", "тыс", "млн", "млрд", "k", "m", "b"].contains(&unit)).then(|| format!("{text} просмотров"))
}

impl Elem {
    pub fn is_field(&self) -> bool {
        self.role == "field"
    }
}

fn role_of(t: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    Some(match t {
        x if x == UIA_ButtonControlTypeId || x == UIA_SplitButtonControlTypeId => "button",
        x if x == UIA_HyperlinkControlTypeId => "link",
        x if x == UIA_EditControlTypeId || x == UIA_ComboBoxControlTypeId => "field",
        x if x == UIA_TabItemControlTypeId => "tab",
        x if x == UIA_ListItemControlTypeId || x == UIA_TreeItemControlTypeId || x == UIA_DataItemControlTypeId => "item",
        x if x == UIA_CheckBoxControlTypeId || x == UIA_RadioButtonControlTypeId => "check",
        x if x == UIA_MenuItemControlTypeId => "menu",
        _ => return None,
    })
}

/// A place to type that does not call itself a field: the box of Claude, ChatGPT, Notion is a group
/// or a document that can be edited. `prop` gives a property of the element.
unsafe fn writable(t: UIA_CONTROLTYPE_ID, prop: impl Fn(UIA_PROPERTY_ID) -> Option<VARIANT>) -> bool {
    let yes = |p| prop(p).and_then(|v| bool::try_from(&v).ok());
    // with no Value pattern "read only" is only the default answer (a plain contenteditable in Chromium)
    let valued = yes(UIA_IsValuePatternAvailablePropertyId) == Some(true);
    let read_only = yes(UIA_ValueIsReadOnlyPropertyId).filter(|_| valued);
    if t == UIA_EditControlTypeId || t == UIA_ComboBoxControlTypeId {
        return true;
    }
    if ![UIA_DocumentControlTypeId, UIA_GroupControlTypeId, UIA_CustomControlTypeId, UIA_PaneControlTypeId, UIA_TextControlTypeId].contains(&t) {
        return false;
    }
    let word = |p| prop(p).and_then(|v| windows::core::BSTR::try_from(&v).ok()).map(|b| b.to_string()).unwrap_or_default();
    let role = word(UIA_AriaRolePropertyId);
    // Firefox says "text" of a block only when it can be edited (an ordinary one has it on the words inside)
    if t == UIA_GroupControlTypeId && yes(UIA_IsTextPatternAvailablePropertyId) == Some(true) && word(UIA_FrameworkIdPropertyId) == "Gecko" {
        return true;
    }
    read_only == Some(false) || yes(UIA_IsTextEditPatternAvailablePropertyId) == Some(true) && read_only != Some(true) || ["textbox", "searchbox"].contains(&role.as_str())
}

/// A browser or a program made of one (Claude, ChatGPT, Discord, VS Code): it tells of its page only
/// after it is asked, and forgets it again when nobody asks for a while.
fn of_web(h: isize) -> bool {
    let class = crate::native::window_class(h);
    class.starts_with("Chrome_WidgetWin") || class.starts_with("Mozilla")
}

/// The window in front. A browser sometimes puts a nameless helper of its own there (a menu, a tip,
/// a notice about the full screen), which has no page to read: then its main window.
pub fn foreground() -> isize {
    let h = unsafe { GetForegroundWindow() };
    if h.is_invalid() || unsafe { GetWindowTextLengthW(h) } > 0 || !of_web(h.0 as isize) {
        return h.0 as isize;
    }
    main_window(h).unwrap_or(h.0 as isize)
}

/// The window the nameless one belongs to, or the topmost named one of the same program.
fn main_window(h: HWND) -> Option<isize> {
    struct Look {
        pid: u32,
        found: isize,
    }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let look = unsafe { &mut *(lp.0 as *mut Look) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        let named = pid == look.pid && unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && GetWindowTextLengthW(h) > 0 };
        if named {
            look.found = h.0 as isize;
        }
        // stops at the first one: they come from the top down
        windows::core::BOOL(!named as i32)
    }
    unsafe {
        let owner = GetAncestor(h, GA_ROOTOWNER);
        if owner != h && IsWindowVisible(owner).as_bool() && GetWindowTextLengthW(owner) > 0 {
            return Some(owner.0 as isize);
        }
        let mut look = Look { pid: 0, found: 0 };
        GetWindowThreadProcessId(h, Some(&mut look.pid));
        let _ = EnumWindows(Some(each), LPARAM(&mut look as *mut _ as isize));
        (look.found != 0).then_some(look.found)
    }
}

/// What a voice command needs to know about the window in front.
pub struct Snap {
    pub elems: Vec<Elem>,
    /// the field with the text cursor: «name», "без названия" or ""
    pub focused: String,
    pub title: String,
    pub exe: String,
}

/// Reads the window. Call off the UI thread.
pub fn snap(h: isize) -> Snap {
    let elems = elements(h);
    let focused = focused().map(|f| if f.name.is_empty() { "без названия".to_string() } else { format!("«{}»", f.name) }).unwrap_or_default();
    Snap { elems, focused, title: crate::wintext::title(h), exe: crate::native::process_name(h) }
}

type Pending = (isize, std::time::Instant, std::sync::mpsc::Receiver<Snap>);
static PREFETCH: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

/// Starts reading the window while the user is still speaking, so that it is ready (or nearly)
/// when the phrase is.
pub fn prefetch(h: isize) {
    let (tx, rx) = std::sync::mpsc::channel();
    *PREFETCH.lock().unwrap_or_else(|e| e.into_inner()) = Some((h, std::time::Instant::now(), rx));
    // which site it is: "найди …" is looked for there
    if crate::proof::in_browser(h) {
        std::thread::spawn(crate::tabs::note_front);
    }
    std::thread::spawn(move || {
        // what the screen looks like before anything is done: a video in it moves by itself
        remember(std::sync::Arc::new(seen()));
        let _ = tx.send(snap(h));
    });
}

/// The window as read by `prefetch`, when it is the same window and read lately; otherwise now.
pub fn snap_now_or_prefetched(h: isize) -> Snap {
    let pending = PREFETCH.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((ph, at, rx)) = pending {
        if ph == h && at.elapsed() < std::time::Duration::from_secs(20) {
            if let Ok(s) = rx.recv_timeout(std::time::Duration::from_secs(4)) {
                return s;
            }
        }
    }
    snap(h)
}

/// The visible clickable things of a window, top to bottom. Call off the UI thread.
pub fn elements(h: isize) -> Vec<Elem> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        // a browser builds the tree of its page only after it is first asked: ask once more
        let mut out = read(h).unwrap_or_default();
        if first_look(h) || out.len() < 8 {
            std::thread::sleep(std::time::Duration::from_millis(if out.len() < 8 { 400 } else { 700 }));
            out = read(h).unwrap_or(out);
        }
        // still nothing of the page itself (a long talk in Claude takes a second or two)
        let t0 = std::time::Instant::now();
        while of_web(h) && !silent(h) && !page_told(h) {
            if t0.elapsed().as_millis() > 2500 {
                SILENT.lock().unwrap_or_else(|e| e.into_inner()).push((h, std::time::Instant::now()));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            out = read(h).unwrap_or(out);
        }
        if inited {
            CoUninitialize();
        }
        out
    }
}

/// Windows whose page has nothing to tell (a game drawn on a canvas): not waited for again for a minute.
static SILENT: std::sync::Mutex<Vec<(isize, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

fn silent(h: isize) -> bool {
    let mut s = SILENT.lock().unwrap_or_else(|e| e.into_inner());
    s.retain(|x| x.1.elapsed().as_secs() < 60);
    s.iter().any(|x| x.0 == h)
}

/// Whether the window has told of its page: a document with something in it.
unsafe fn page_told(h: isize) -> bool {
    (|| -> windows::core::Result<bool> {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = uia.ElementFromHandle(HWND(h as _))?;
        let docs = root.FindAll(TreeScope_Descendants, &uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0))?)?;
        let walker = uia.RawViewWalker()?;
        for i in 0..docs.Length()? {
            if walker.GetFirstChildElement(&docs.GetElement(i)?).is_ok() {
                return Ok(true);
            }
        }
        Ok(false)
    })()
    .unwrap_or(false)
}

/// A browser's window (or a program made of one) read for the first time: its page is not there yet,
/// only its own buttons.
fn first_look(h: isize) -> bool {
    static KNOWN: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
    if !of_web(h) {
        return false;
    }
    let mut k = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if k.contains(&h) {
        return false;
    }
    if k.len() > 200 {
        k.clear();
    }
    k.push(h);
    true
}

/// The browser's own line for addresses, not a field of the page.
pub fn is_address(name: &str) -> bool {
    let n = name.to_lowercase();
    ["адресная строка", "или адрес", "введите адрес", "address and search", "or enter address", "enter address", "address bar"].iter().any(|w| n.contains(w))
}

/// Which field was meant, and the text for it: "в поиске" finds "Введите запрос", "в поле имя Вася"
/// finds the field "Имя" and leaves "Вася".
pub fn field_for<'a>(elems: &'a [Elem], field: &str, text: &str) -> Option<(&'a Elem, String)> {
    let fields: Vec<&Elem> = elems.iter().filter(|e| e.is_field()).collect();
    let of_page: Vec<&Elem> = fields.iter().copied().filter(|e| !is_address(&e.name)).collect();
    let field = crate::command::normalize(field);
    let any = ["поле", "поля", "строку", "строке", "чат", "чате", "сообщение", "сообщении", "сообщения", "текст", "окно", "окне"].contains(&field.as_str());
    let words: Vec<&str> = text.split_whitespace().collect();
    if any {
        for n in (1..=words.len().saturating_sub(1).min(3)).rev() {
            let said = crate::command::normalize(&words[..n].join(" "));
            if let Some(e) = of_page.iter().find(|e| !said.is_empty() && crate::command::normalize(&e.name) == said) {
                return Some((e, words[n..].join(" ")));
            }
        }
    }
    let text = text.to_string();
    if field.starts_with("поиск") || field.starts_with("адрес") {
        let own = if field.starts_with("поиск") { of_page.iter().find(|e| is_search(&e.name)) } else { None };
        return own.copied().or_else(|| fields.iter().copied().find(|e| is_address(&e.name) || is_search(&e.name))).map(|e| (e, text));
    }
    if let Some(e) = find(elems, &field, true) {
        return Some((e, text));
    }
    // never the address line of the browser: a message typed there would go to a search engine
    (any || field.is_empty() || of_page.len() == 1).then(|| of_page.first().copied()).flatten().map(|e| (e, text))
}

unsafe fn read(h: isize) -> windows::core::Result<Vec<Elem>> {
    let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let root = uia.ElementFromHandle(HWND(h as _))?;
    let cond = uia.CreateAndCondition(
        &uia.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?,
        &uia.CreatePropertyCondition(UIA_IsEnabledPropertyId, &VARIANT::from(true))?,
    )?;
    let cache = uia.CreateCacheRequest()?;
    for p in [
        UIA_NamePropertyId,
        UIA_ControlTypePropertyId,
        UIA_BoundingRectanglePropertyId,
        UIA_IsPasswordPropertyId,
        UIA_SelectionItemIsSelectedPropertyId,
        UIA_ToggleToggleStatePropertyId,
        UIA_ValueIsReadOnlyPropertyId,
        UIA_IsValuePatternAvailablePropertyId,
        UIA_IsTextEditPatternAvailablePropertyId,
        UIA_AriaRolePropertyId,
        UIA_IsKeyboardFocusablePropertyId,
        UIA_IsTextPatternAvailablePropertyId,
        UIA_FrameworkIdPropertyId,
    ] {
        cache.AddProperty(p)?;
    }
    let found = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)?;
    let mut out: Vec<Elem> = Vec::new();
    let mut notes: Vec<(i32, i32, String)> = Vec::new();
    for i in 0..found.Length().unwrap_or(0) {
        let Ok(el) = found.GetElement(i) else { continue };
        let kind = el.CachedControlType().unwrap_or_default();
        let own = |p| el.GetCachedPropertyValue(p).ok();
        let editable = role_of(kind).is_none() && own(UIA_IsKeyboardFocusablePropertyId).is_some_and(|v| bool::try_from(&v).unwrap_or(false)) && writable(kind, own);
        if kind == UIA_TextControlTypeId && !editable {
            if let (Some(n), Ok(r)) = (el.CachedName().ok().and_then(|n| about_video(n.to_string().trim())), el.CachedBoundingRectangle()) {
                notes.push((r.left, r.top, n));
            }
            continue;
        }
        let Some(role) = role_of(kind).or(editable.then_some("field")) else { continue };
        let Ok(r) = el.CachedBoundingRectangle() else { continue };
        if r.right - r.left < 4 || r.bottom - r.top < 4 {
            continue;
        }
        let name = el.CachedName().map(|n| n.to_string()).unwrap_or_default();
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        // unnamed buttons say nothing to the user or to the AI; a field without a name is still useful
        if name.is_empty() && role != "field" {
            continue;
        }
        // the menu behind the window's icon: "where are the settings" was answered with it
        if role == "menu" && ["Система", "System"].contains(&name.as_str()) {
            continue;
        }
        let name: String = name.chars().take(300).collect();
        let on = match role {
            "check" | "item" => chosen(&el),
            // a like: pressed in or not. The other buttons have no such state
            "button" => el.GetCachedPropertyValue(UIA_ToggleToggleStatePropertyId).ok().and_then(|v| i32::try_from(&v).ok()).and_then(|s| [Some(false), Some(true)].get(s as usize).copied().flatten()),
            _ => None,
        };
        let e = Elem { name, role, x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, w: r.right - r.left, h: r.bottom - r.top, on, more: String::new() };
        if !out.iter().any(|o| o.name == e.name && (o.x - e.x).abs() < 6 && (o.y - e.y).abs() < 6) {
            out.push(e);
        }
        if out.len() >= MAX {
            break;
        }
    }
    // the views and the age stand under the name of the video they belong to
    for (x, y, note) in notes {
        let above = |e: &&mut Elem| {
            let (left, bottom) = (e.x - e.w / 2, e.y + e.h / 2);
            e.role == "link" && e.name.chars().count() > 12 && x >= left - 12 && x <= left + e.w.max(200) && y >= bottom - 8 && y <= bottom + 130
        };
        if let Some(e) = out.iter_mut().filter(above).max_by_key(|e| e.y + e.h / 2) {
            if !e.more.contains(&note) {
                e.more = if e.more.is_empty() { note } else { format!("{}, {note}", e.more) };
            }
        }
    }
    out.sort_by_key(|e| (e.y / 12, e.x));
    Ok(out)
}

/// A radio button or a list item tells whether it is selected, a check box whether it is ticked;
/// an element that does neither gives back a "not supported" value, which is no bool or number.
/// A radio button tells whether it is selected, a check box whether it is ticked; a browser
/// answers both for both (a radio button "not ticked", a check box "not selected"): either "yes" is yes.
/// An element that does neither gives back a "not supported" value, which is no bool or number.
unsafe fn chosen(el: &IUIAutomationElement) -> Option<bool> {
    let tick = el.GetCachedPropertyValue(UIA_ToggleToggleStatePropertyId).ok().and_then(|v| i32::try_from(&v).ok()).map(|s| s == ToggleState_On.0);
    let sel = el.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId).ok().and_then(|v| bool::try_from(&v).ok());
    match (tick, sel) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (None, None) => None,
        _ => Some(false),
    }
}

/// A radio button or a check box at this place: (a radio button, whether it is on). Off the UI thread.
pub fn tick_at(x: i32, y: i32) -> Option<(bool, bool)> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> windows::core::Result<Option<(bool, bool)>> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let mut el = uia.ElementFromPoint(POINT { x, y })?;
            // the picture inside a button is asked for: the button around it
            let walker = uia.RawViewWalker()?;
            for _ in 0..4 {
                if role_of(el.CurrentControlType()?).is_some() {
                    break;
                }
                el = walker.GetParentElement(&el)?;
            }
            let t = el.CurrentControlType()?;
            if t == UIA_RadioButtonControlTypeId {
                let p: IUIAutomationSelectionItemPattern = el.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
                return Ok(Some((true, p.CurrentIsSelected()?.as_bool())));
            }
            if t == UIA_CheckBoxControlTypeId || t == UIA_ButtonControlTypeId {
                let p: IUIAutomationTogglePattern = el.GetCurrentPatternAs(UIA_TogglePatternId)?;
                return Ok(Some((false, p.CurrentToggleState()? == ToggleState_On)));
            }
            Ok(None)
        })();
        if inited {
            CoUninitialize();
        }
        res.ok().flatten()
    }
}

/// What can be done to an element without the mouse.
#[derive(Clone, Copy, PartialEq)]
pub enum Uia {
    /// the page scrolled so that it shows
    ScrollIntoView,
    /// pressed, selected or ticked: Invoke, Select, Toggle, or the keyboard's focus and Space
    Press,
}

/// Whether the thing with this name is what stands at the point now: a page still loading moves
/// under the mouse. None: cannot tell. Call off the UI thread.
pub fn under(x: i32, y: i32, name: &str) -> Option<bool> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> windows::core::Result<Option<bool>> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let walker = uia.RawViewWalker()?;
            let mut el = uia.ElementFromPoint(POINT { x, y })?;
            let mut any = false;
            for _ in 0..9 {
                let n = el.CurrentName().map(|n| n.to_string()).unwrap_or_default();
                let n: String = n.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                if n == name {
                    return Ok(Some(true));
                }
                any |= !n.is_empty();
                match walker.GetParentElement(&el) {
                    Ok(p) => el = p,
                    Err(_) => break,
                }
            }
            Ok(any.then_some(false))
        })();
        if inited {
            CoUninitialize();
        }
        res.ok().flatten()
    }
}

/// Finds the element by its name and role, nearest to (x, y), and does `what` to it through UI
/// Automation: for a button under the taskbar or below the screen's edge. Call off the UI thread.
pub fn uia_do(h: isize, name: &str, role: &str, near: (i32, i32), what: Uia) -> bool {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> windows::core::Result<bool> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let root = uia.ElementFromHandle(HWND(h as _))?;
            let cond = uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(windows::core::BSTR::from(name)))?;
            let found = root.FindAll(TreeScope_Descendants, &cond)?;
            let mut best: Option<(i32, IUIAutomationElement)> = None;
            for i in 0..found.Length()? {
                let el = found.GetElement(i)?;
                if role_of(el.CurrentControlType()?) != Some(role) && role != "" {
                    continue;
                }
                let r = el.CurrentBoundingRectangle()?;
                let d = ((r.left + r.right) / 2 - near.0).abs() + ((r.top + r.bottom) / 2 - near.1).abs();
                if best.as_ref().map_or(true, |b| d < b.0) {
                    best = Some((d, el));
                }
            }
            let Some((_, el)) = best else { return Ok(false) };
            if what == Uia::ScrollIntoView {
                let p: IUIAutomationScrollItemPattern = el.GetCurrentPatternAs(UIA_ScrollItemPatternId)?;
                p.ScrollIntoView()?;
                return Ok(true);
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                p.Invoke()?;
                return Ok(true);
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
                p.Select()?;
                return Ok(true);
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
                p.Toggle()?;
                return Ok(true);
            }
            el.SetFocus()?;
            std::thread::sleep(std::time::Duration::from_millis(60));
            crate::command::press(&[0x20], 1);
            Ok(true)
        })();
        if inited {
            CoUninitialize();
        }
        res.unwrap_or(false)
    }
}

/// The field the keyboard is in now ("поле «Поиск»"), or "" when it is not a place to type.
/// Call off the UI thread.
pub fn focused() -> Option<Elem> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> windows::core::Result<Option<Elem>> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let fg = foreground();
            let web = of_web(fg);
            let t0 = std::time::Instant::now();
            // a page asked for the first time answers "the window" at once and the field a moment later
            let el = loop {
                let el = uia.GetFocusedElement()?;
                let t = el.CurrentControlType()?;
                if writable(t, |p| el.GetCurrentPropertyValue(p).ok()) {
                    break el;
                }
                // a button or a link is an answer too; "the window" or an empty page is not yet
                let vague = [UIA_PaneControlTypeId, UIA_WindowControlTypeId, UIA_DocumentControlTypeId, UIA_GroupControlTypeId, UIA_CustomControlTypeId].contains(&t);
                if !web || !vague || silent(fg) || t0.elapsed().as_millis() > 2500 || (t0.elapsed().as_millis() > 350 && page_told(fg)) {
                    // an old program tells of no field but has a blinking text cursor
                    return Ok(crate::native::caret_in(fg).map(|(x, y, w, h)| Elem { name: String::new(), role: "field", x, y, w, h, on: None, more: String::new() }));
                }
                std::thread::sleep(std::time::Duration::from_millis(90));
            };
            let r = el.CurrentBoundingRectangle()?;
            let name = el.CurrentName().map(|n| n.to_string()).unwrap_or_default();
            let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
            Ok(Some(Elem { name, role: "field", x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, w: r.right - r.left, h: r.bottom - r.top, on: None, more: String::new() }))
        })();
        if inited {
            CoUninitialize();
        }
        res.ok().flatten()
    }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// 0 left, 1 double, 2 right. The mouse first goes there the way a hand moves it (`glide`).
/// false: the user took the mouse on the way, and nothing was clicked.
pub fn click(x: i32, y: i32, how: u8) -> bool {
    if crate::native::dry() || crate::native::not_ours_at(x, y) {
        return true;
    }
    if !glide(x, y) {
        return false;
    }
    unsafe {
        let _ = SetCursorPos(x, y);
        std::thread::sleep(std::time::Duration::from_millis(25));
        let (down, up) = if how == 2 { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
        for _ in 0..if how == 1 { 2 } else { 1 } {
            mouse_event(down, 0, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(30));
            mouse_event(up, 0, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
    true
}

/// Moves the mouse to (x, y) smoothly: speeding up and slowing down, on a slight arc, longer for a
/// longer way (0.16–0.42 s). false: the user moved it meanwhile — their hand wins, it stops there.
pub fn glide(x: i32, y: i32) -> bool {
    if crate::native::dry() {
        return true;
    }
    let ok = glide_inner(x, y);
    if ok {
        put_mouse(x, y);
    }
    ok
}

/// Where the assistant itself last left the mouse: anything far from it was the user's hand.
static OURS: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

fn put_mouse(x: i32, y: i32) {
    if let Ok(mut o) = OURS.lock() {
        *o = Some((x, y));
    }
}

/// A chain of actions begins (or goes on after a pause): the mouse is where the user left it.
pub fn mark_mouse() {
    let (x, y) = cursor();
    put_mouse(x, y);
}

/// F9 while a chain runs: the next step waits, as if the user had taken the mouse.
pub fn ask_pause() {
    if let Ok(mut o) = OURS.lock() {
        *o = Some((i32::MIN / 4, i32::MIN / 4));
    }
}

/// The user moved the mouse since the assistant last placed it (by more than a jitter).
pub fn user_moved() -> bool {
    let (x, y) = cursor();
    OURS.lock().ok().and_then(|o| *o).is_some_and(|(ox, oy)| (x - ox).abs() > 40 || (y - oy).abs() > 40)
}

/// A chain of actions is under way: Esc stops it.
pub static CHAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the screen looks like, enough to tell that an action did something: the window in
/// front, its title, the picture of the monitor, and where the assistant's own little windows are.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub fg: isize,
    pub title: String,
    /// the window in front, on the monitor's picture
    win: (i32, i32, i32, i32),
    mon: (i32, i32, u32, u32),
    rgba: Vec<u8>,
    /// the assistant's own card, mascot…: not looked at (left, top, right, bottom)
    ours: Vec<(i32, i32, i32, i32)>,
}

/// The picture is compared by squares of this size.
const BLOCK: i32 = 40;

pub fn seen() -> Seen {
    let ours = crate::native::own_small_windows();
    let mut s = Seen::title_only();
    let Some((mx, my, mw, mh, rgba)) = crate::native::capture_cursor_monitor_rect() else { return s };
    s.win = crate::native::window_rect(s.fg)
        .map_or((mx, my, mx + mw as i32, my + mh as i32), |(x, y, w, h)| (x.max(mx), y.max(my), (x + w as i32).min(mx + mw as i32), (y + h as i32).min(my + mh as i32)));
    s.mon = (mx, my, mw, mh);
    s.rgba = rgba;
    s.ours = ours;
    s
}

/// The last picture taken when nothing was being done, to tell what moves by itself.
static EARLIER: std::sync::Mutex<Option<(std::sync::Arc<Seen>, std::time::Instant)>> = std::sync::Mutex::new(None);

pub fn remember(s: std::sync::Arc<Seen>) {
    *EARLIER.lock().unwrap_or_else(|e| e.into_inner()) = Some((s, std::time::Instant::now()));
}

/// What moves by itself in the same window, by an earlier picture of it; None: there is none that fits.
pub fn earlier(now: &Seen) -> Option<Vec<bool>> {
    let (was, at) = EARLIER.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let age = at.elapsed().as_millis();
    if was.fg != now.fg || was.title != now.title || !(80..15_000).contains(&age) {
        return None;
    }
    let m = was.moving(now);
    // more than a video: the user scrolled the page while speaking
    (m.iter().filter(|b| **b).count() * 10 < m.len() * 6).then_some(m)
}

impl Seen {
    pub fn title_only() -> Seen {
        let fg = foreground();
        Seen { fg, title: crate::wintext::title(fg), ..Default::default() }
    }

    fn same_place(&self, after: &Seen) -> bool {
        self.rgba.len() == after.rgba.len() && self.mon == after.mon && !self.rgba.is_empty()
    }

    fn cols(&self) -> i32 {
        (self.mon.2 as i32 + BLOCK - 1) / BLOCK
    }

    /// Goes over the points in (l, t)–(r, b), every `step` pixels; (block, differs).
    fn compare(&self, after: &Seen, (l, t, r, b): (i32, i32, i32, i32), step: usize, mut each: impl FnMut(usize, bool)) {
        let (mx, my, mw, mh) = self.mon;
        let (l, t, r, b) = (l.max(mx), t.max(my), r.min(mx + mw as i32), b.min(my + mh as i32));
        let ours: Vec<_> = self.ours.iter().chain(&after.ours).copied().collect();
        for y in (t..b).step_by(step) {
            let row = ((y - my) as usize) * mw as usize;
            for x in (l..r).step_by(step) {
                if ours.iter().any(|o| x >= o.0 && x < o.2 && y >= o.1 && y < o.3) {
                    continue;
                }
                let i = (row + (x - mx) as usize) * 4;
                let differs = self.rgba[i..i + 3].iter().zip(after.rgba[i..i + 3].iter()).any(|(p, q)| p.abs_diff(*q) > 24);
                each(((y - my) / BLOCK * self.cols() + (x - mx) / BLOCK) as usize, differs);
            }
        }
    }

    /// The squares that differ between two pictures with nothing done between them (a video, an
    /// advert), and their neighbours.
    pub fn moving(&self, later: &Seen) -> Vec<bool> {
        let (cols, rows) = (self.cols(), (self.mon.3 as i32 + BLOCK - 1) / BLOCK);
        let mut out = vec![false; (cols * rows) as usize];
        if !self.same_place(later) {
            return out;
        }
        let mut hot = vec![0u16; out.len()];
        self.compare(later, self.win, 5, |b, d| hot[b] += d as u16);
        for r in 0..rows {
            for c in 0..cols {
                let near = (r - 1..=r + 1).any(|y| (c - 1..=c + 1).any(|x| x >= 0 && y >= 0 && x < cols && y < rows && hot[(y * cols + x) as usize] >= 2));
                out[(r * cols + c) as usize] = near;
            }
        }
        out
    }

    /// The part of the window that differs, 0–1.
    pub fn share(&self, after: &Seen) -> f32 {
        if !self.same_place(after) {
            return 1.0;
        }
        let (mut all, mut diff) = (0, 0);
        self.compare(after, self.win, 9, |_, d| {
            all += 1;
            diff += d as usize;
        });
        diff as f32 / all.max(1) as f32
    }

    /// Something happened: another window in front, another title, a change near the place of the
    /// action (`at`: where the mouse was left), or a big change anywhere in the window. A clock, a
    /// blinking cursor or what moves by itself (`moving`) is not a change. None: cannot be told, a
    /// video takes the whole window.
    pub fn changed(&self, after: &Seen, at: (i32, i32), moving: &[bool]) -> Option<bool> {
        if self.fg != after.fg || self.title != after.title || !self.same_place(after) {
            return Some(true);
        }
        let still = |b: usize| !moving.get(b).copied().unwrap_or(false);
        let (mut near, mut far, mut all, mut every) = (0, 0, 0, 0);
        self.compare(after, (at.0 - 260, at.1 - 150, at.0 + 260, at.1 + 150), 3, |b, d| near += (d && still(b)) as usize);
        self.compare(after, self.win, 7, |b, d| {
            every += 1;
            if still(b) {
                all += 1;
                far += d as usize;
            }
        });
        if near > 25 || (all > 0 && far * 100 > all * 2) {
            return Some(true);
        }
        (all * 100 > every * 15).then_some(false)
    }
}

/// The text in the field the keyboard is in; None: Windows does not tell (or it is a password).
/// Call off the UI thread.
pub fn field_text() -> Option<String> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> windows::core::Result<Option<String>> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let el = uia.GetFocusedElement()?;
            if el.CurrentIsPassword()?.as_bool() {
                return Ok(None);
            }
            if let Ok(v) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                return Ok(Some(v.CurrentValue()?.to_string()));
            }
            let t: IUIAutomationTextPattern = el.GetCurrentPatternAs(UIA_TextPatternId)?;
            Ok(Some(t.DocumentRange()?.GetText(20_000)?.to_string()))
        })();
        if inited {
            CoUninitialize();
        }
        res.ok().flatten()
    }
}

/// The window at this point of the screen (the whole one, not a part of it).
fn window_at(x: i32, y: i32) -> isize {
    unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT).0 as isize }
}

/// Turns the wheel over the page in front, `notches` up (minus: down), and sees that it moved: the
/// mouse may stand on the tabs, where the wheel does nothing. Call off the UI thread.
pub fn scroll(notches: i32) -> Result<String, String> {
    let fg = foreground();
    let place = if crate::proof::in_browser(fg) { crate::tabs::page_area(fg) } else { None };
    let place = place.or_else(|| crate::native::window_rect(fg).map(|(x, y, w, h)| (x, y, x + w as i32, y + h as i32)));
    let Some((l, t, r, b)) = place.filter(|_| fg != 0) else { return Err("Не вижу окна, которое листать".into()) };
    let (cx, cy) = cursor();
    if !(cx > l && cx < r && cy > t && cy < b && window_at(cx, cy) == fg) {
        // the middle, or beside it when something lies over it
        let (w, h) = (r - l, b - t);
        let spots = [(l + w / 2, t + h / 2), (l + w / 3, t + h / 2), (l + w * 2 / 3, t + h / 2), (l + w / 2, t + h / 4)];
        let (x, y) = spots.into_iter().find(|p| window_at(p.0, p.1) == fg).unwrap_or(spots[0]);
        if !glide(x, y) {
            return Err("Ты взял мышь — не листаю".into());
        }
        // what lights up under the mouse is not the page moving
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    let before = seen();
    let moving = earlier(&before).unwrap_or_else(|| {
        std::thread::sleep(std::time::Duration::from_millis(80));
        before.moving(&seen())
    });
    // a page fades its bars in and out: only a change of the page itself counts, not one near the mouse
    let moved = || {
        (0..8).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(80));
            before.changed(&seen(), (i32::MIN / 4, i32::MIN / 4), &moving) != Some(false)
        })
    };
    unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, notches * 120, 0) };
    if moved() {
        return Ok("Готово".into());
    }
    crate::logging::trace("  колесо не сдвинуло страницу, пробую Page Down / Page Up");
    if foreground() == fg {
        crate::command::press(&[if notches < 0 { 0x22 } else { 0x21 }], 1);
        if moved() {
            return Ok("Готово".into());
        }
    }
    Err(if notches < 0 { "Не листается: похоже, дальше некуда" } else { "Не листается: похоже, это самый верх" }.into())
}

/// "Поставь курсор на центр": of the screen the mouse is on.
pub fn mouse_to_center() -> Result<String, String> {
    let (cx, cy) = cursor();
    let (x, y, w, h) = crate::native::monitor_at(cx, cy);
    if glide(x + w / 2, y + h / 2) { Ok("Курсор в центре".into()) } else { Err("Ты взял мышь — не двигаю".into()) }
}

fn glide_inner(x: i32, y: i32) -> bool {
    let (sx, sy) = cursor();
    let (dx, dy) = ((x - sx) as f64, (y - sy) as f64);
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 4.0 {
        unsafe {
            let _ = SetCursorPos(x, y);
        }
        return true;
    }
    let total = (140.0 + dist * 0.22).clamp(160.0, 420.0);
    let start = std::time::Instant::now();
    // the middle of the way bends sideways a little, now one way, now the other
    let bend = (dist * 0.06).min(36.0) * if (sx + sy) % 2 == 0 { 1.0 } else { -1.0 };
    let (nx, ny) = (-dy / dist, dx / dist);
    let mut last = (sx, sy);
    loop {
        let now = cursor();
        if (now.0 - last.0).abs() > 12 || (now.1 - last.1).abs() > 12 {
            return false;
        }
        let t = (start.elapsed().as_secs_f64() * 1000.0 / total).min(1.0);
        let e = ease(t);
        let arc = (std::f64::consts::PI * e).sin() * bend;
        let p = ((sx as f64 + dx * e + nx * arc).round() as i32, (sy as f64 + dy * e + ny * arc).round() as i32);
        unsafe {
            let _ = SetCursorPos(p.0, p.1);
        }
        last = p;
        if t >= 1.0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(7));
    }
}

/// Slow start, fast middle, slow end.
fn ease(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Words that mean the click cannot be taken back.
pub fn is_risky(name: &str) -> bool {
    const RISKY: [&str; 30] = [
        "удал", "отправ", "купить", "куплю", "оплат", "плат", "заказ", "подтверд", "перевест", "стереть", "очист", "выйти",
        "заверш", "сдать", "оформить", "опубликов", "submit", "finish", "publish", "checkout",
        "delete", "remove", "send", "buy", "pay", "order", "confirm", "purchase", "erase", "sign out",
    ];
    let n = name.to_lowercase();
    RISKY.iter().any(|r| n.contains(r))
}

/// The element the spoken words point at, without asking anyone: the same name, a name that starts
/// with them, contains them, or sounds the same in the other alphabet ("сабскрайб" — "Subscribe").
pub fn find<'a>(elems: &'a [Elem], said: &str, fields_only: bool) -> Option<&'a Elem> {
    let want = crate::command::normalize(said);
    let sound = crate::command::skeleton(&want);
    if want.is_empty() {
        return None;
    }
    elems
        .iter()
        .filter(|e| !fields_only || e.is_field())
        .filter_map(|e| {
            let name = crate::command::normalize(&e.name);
            if name.is_empty() {
                return None;
            }
            let other = crate::command::skeleton(&name);
            let rank = if name == want {
                0
            } else if sound.len() >= 3 && other == sound {
                1
            } else if name.starts_with(&want) {
                2
            } else if want.chars().count() >= 3 && name.split(' ').any(|w| w.starts_with(&want)) {
                3
            } else if want.chars().count() >= 4 && name.contains(&want) {
                4
            } else if sound.len() >= 4 && other.starts_with(&sound) {
                5
            } else {
                // "поиск" matches "Поиск в Google"; "поиске" matches it too: the word's start
                let stem: String = want.chars().take(want.chars().count().saturating_sub(1).max(4)).collect();
                if want.chars().count() >= 5 && name.split(' ').any(|w| w.starts_with(&stem)) {
                    6
                } else {
                    return None;
                }
            };
            Some(((rank, name.len()), e))
        })
        .min_by_key(|(r, _)| *r)
        .map(|(_, e)| e)
}

/// Words of a field where Enter only looks something up and sends nothing to anybody.
pub fn is_search(name: &str) -> bool {
    let n = name.to_lowercase();
    ["поиск", "иска", "найти", "найд", "запрос", "адрес", "фильтр", "search", "find", "address", "url", "query", "filter", "omnibox"].iter().any(|w| n.contains(w))
}

/// A name for the list: the shorter it is, the more requests the free limit is enough for. How long
/// a video plays stands at the end of its name and is kept.
fn brief(name: &str) -> String {
    const MOST: usize = 60;
    if name.chars().count() <= MOST {
        return name.to_string();
    }
    match crate::quick::video_title(name) {
        Some(title) if title.chars().count() < name.chars().count() => {
            let tail: String = name.chars().skip(title.chars().count()).collect();
            let tail = short(tail.trim(), 24);
            format!("{} {tail}", short(&title, MOST - tail.chars().count().min(24)))
        }
        _ => short(name, MOST),
    }
}

/// The list as the AI sees it.
pub fn listing(elems: &[Elem]) -> String {
    elems
        .iter()
        .take(150)
        .enumerate()
        .map(|(i, e)| format!("{}. [{}{}] {}", i + 1, e.role, if e.on == Some(true) { " ✓" } else { "" }, if e.name.is_empty() { "(без названия)".to_string() } else if e.more.is_empty() { brief(&e.name) } else { format!("{} ({})", brief(&e.name), e.more) }))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn pick_prompt(elems: &[Elem], said: &str) -> String {
    format!(
        "Элементы окна, которые можно нажать (номер, тип, название):\n{}\n\nГолосом (с ошибками распознавания) попросили: «{said}». \
         Какой элемент нажать? Ответь только его номером, или 0, если подходящего нет.",
        listing(elems)
    )
}

pub fn vision_prompt(said: &str) -> String {
    format!(
        "На снимке экран компьютера. Голосом попросили: «{said}». Куда нажать мышью? Ответь только JSON \
         {{\"x\": число, \"y\": число}} — координаты центра нужного места в долях экрана от 0 до 1000 \
         (0,0 — левый верхний угол), или {{\"none\": true}}, если такого на экране нет."
    )
}

/// {"x": 512, "y": 300} → a point on the captured area.
pub fn vision_point(reply: &str, area: (i32, i32, u32, u32)) -> Option<(i32, i32)> {
    let json = reply.get(reply.find('{')?..)?;
    let v: serde_json::Value = serde_json::Deserializer::from_str(json).into_iter().next()?.ok()?;
    let (x, y) = (v["x"].as_f64()?, v["y"].as_f64()?);
    if !(0.0..=1000.0).contains(&x) || !(0.0..=1000.0).contains(&y) {
        return None;
    }
    Some((area.0 + (x / 1000.0 * area.2 as f64) as i32, area.1 + (y / 1000.0 * area.3 as f64) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up screen 800×600 with a square of another colour.
    fn picture(boxes: &[(i32, i32, i32, i32, u8)]) -> Seen {
        let mut rgba = vec![200u8; 800 * 600 * 4];
        for &(l, t, r, b, v) in boxes {
            for y in t..b {
                for x in l..r {
                    let i = ((y * 800 + x) * 4) as usize;
                    rgba[i..i + 3].fill(v);
                }
            }
        }
        Seen { fg: 1, title: "t".into(), win: (0, 0, 800, 600), mon: (0, 0, 800, 600), rgba, ours: Vec::new() }
    }

    #[test]
    fn which_field_was_meant() {
        let f = |name: &str, x| Elem { name: name.into(), role: "field", x, y: 5, w: 9, h: 9, on: None, more: String::new() };
        let page = [f("Адресная строка и строка поиска", 1), f("Введите запрос", 2), f("Имя", 3), f("Сообщение", 4)];
        let got = |field: &str, text: &str| field_for(&page, field, text).map(|(e, t)| (e.x, t));
        assert_eq!(got("поиске", "котики"), Some((2, "котики".into())));
        assert_eq!(got("поле", "имя Василий"), Some((3, "Василий".into())));
        assert_eq!(got("сообщении", "привет"), Some((4, "привет".into())));
        assert_eq!(got("адресной", "habr.com"), Some((1, "habr.com".into())));
        // no search on the page: the browser's own line
        assert_eq!(field_for(&page[..1], "поиске", "котики").map(|(e, _)| e.x), Some(1));
        assert!(field_for(&[], "поле", "привет").is_none());
    }

    #[test]
    fn a_video_in_the_window_is_not_a_result() {
        let a = picture(&[(100, 100, 500, 400, 10)]);
        let b = picture(&[(100, 100, 500, 400, 90)]);
        // nothing told about the video: taken for a change; told: not a change
        assert_eq!(a.changed(&b, (700, 500), &[]), Some(true));
        let moving = a.moving(&b);
        let c = picture(&[(100, 100, 500, 400, 160)]);
        assert_eq!(b.changed(&c, (700, 500), &moving), Some(false));
        // a menu opened under the mouse meanwhile
        let d = picture(&[(100, 100, 500, 400, 160), (650, 450, 760, 560, 0)]);
        assert_eq!(b.changed(&d, (700, 500), &moving), Some(true));
        // the video takes the whole window: cannot be told
        let (e, f) = (picture(&[(0, 0, 800, 600, 10)]), picture(&[(0, 0, 800, 600, 90)]));
        assert_eq!(e.changed(&f, (700, 500), &e.moving(&f)), None);
        // the assistant's own card is not looked at
        let mut g = picture(&[(600, 500, 780, 590, 0)]);
        g.ours = vec![(600, 500, 780, 590)];
        assert_eq!(picture(&[]).changed(&g, (700, 500), &[]), Some(false));
    }

    fn el(name: &str, role: &'static str) -> Elem {
        Elem { name: name.into(), role, x: 0, y: 0, w: 0, h: 0, on: None, more: String::new() }
    }

    #[test]
    fn short_names_keep_the_length() {
        assert_eq!(brief("Настройки"), "Настройки");
        let long = "Как выбрать ноутбук и не пожалеть: большой разбор всех моделей до ста тысяч рублей 27 минут 14 секунд";
        let got = brief(long);
        assert!(got.starts_with("Как выбрать ноутбук") && got.ends_with("27 минут 14 секунд"), "{got}");
        assert!(got.chars().count() <= 63, "{got}");
        assert!(brief(&"слово ".repeat(40)).chars().count() <= 61);
    }

    #[test]
    fn finding_by_voice() {
        let list = vec![el("Subscribe", "button"), el("Поиск в Google или введите URL", "field"), el("Настройки", "button"), el("Like this video", "button")];
        assert_eq!(find(&list, "сабскрайб", false).map(|e| e.name.as_str()), Some("Subscribe"));
        assert_eq!(find(&list, "настройки", false).map(|e| e.name.as_str()), Some("Настройки"));
        assert_eq!(find(&list, "поиске", true).map(|e| e.name.as_str()), Some("Поиск в Google или введите URL"));
        assert_eq!(find(&list, "корзина", false), None);
    }

    #[test]
    fn vision_answer() {
        assert_eq!(vision_point("```json\n{\"x\": 500, \"y\": 250}\n```", (100, 0, 2000, 1000)), Some((1100, 250)));
        assert_eq!(vision_point("{\"none\": true}", (0, 0, 10, 10)), None);
    }

    #[test]
    fn easing() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!((ease(0.5) - 0.5).abs() < 1e-9);
        assert!(ease(0.1) < 0.1 && ease(0.9) > 0.9);
    }

    #[test]
    fn risky_buttons() {
        assert!(is_risky("Удалить чат"));
        assert!(is_risky("Send"));
        assert!(!is_risky("Подписаться"));
    }

    /// Lists the clickable things of the window in front (nothing is clicked).
    #[test]
    #[ignore]
    fn live_elements() {
        let list = elements(foreground());
        println!("{} elements\n{}", list.len(), listing(&list));
    }
}
