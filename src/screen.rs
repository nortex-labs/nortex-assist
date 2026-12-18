//! What can be clicked in the window in front, through UI Automation (the accessibility interface
//! of Windows): buttons, links, tabs, fields with their names and places. And the clicks themselves.

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, SetCursorPos};

/// More than this is not useful to read out or to number on the screen.
const MAX: usize = 300;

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

/// The window in front.
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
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
    std::thread::spawn(move || {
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
        if out.len() < 8 {
            std::thread::sleep(std::time::Duration::from_millis(400));
            out = read(h).unwrap_or(out);
        }
        if inited {
            CoUninitialize();
        }
        out
    }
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
    ] {
        cache.AddProperty(p)?;
    }
    let found = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)?;
    let mut out: Vec<Elem> = Vec::new();
    for i in 0..found.Length().unwrap_or(0) {
        let Ok(el) = found.GetElement(i) else { continue };
        let Some(role) = el.CachedControlType().ok().and_then(role_of) else { continue };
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
        let name: String = name.chars().take(80).collect();
        let on = if role == "check" || role == "item" { chosen(&el) } else { None };
        let e = Elem { name, role, x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, w: r.right - r.left, h: r.bottom - r.top, on };
        if !out.iter().any(|o| o.name == e.name && (o.x - e.x).abs() < 6 && (o.y - e.y).abs() < 6) {
            out.push(e);
        }
        if out.len() >= MAX {
            break;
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

/// What can be done to an element without the mouse.
#[derive(Clone, Copy, PartialEq)]
pub enum Uia {
    /// the page scrolled so that it shows
    ScrollIntoView,
    /// pressed, selected or ticked: Invoke, Select, Toggle, or the keyboard's focus and Space
    Press,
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
            let el = uia.GetFocusedElement()?;
            let t = el.CurrentControlType()?;
            // a page's text box in Chromium is often a Document or a Group that can be edited
            let editable = t == UIA_EditControlTypeId
                || t == UIA_ComboBoxControlTypeId
                || ((t == UIA_DocumentControlTypeId || t == UIA_GroupControlTypeId || t == UIA_CustomControlTypeId)
                    && el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).is_ok_and(|v| v.CurrentIsReadOnly().is_ok_and(|r| !r.as_bool())));
            if !editable {
                return Ok(None);
            }
            let r = el.CurrentBoundingRectangle()?;
            let name = el.CurrentName().map(|n| n.to_string()).unwrap_or_default();
            let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
            Ok(Some(Elem { name, role: "field", x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, w: r.right - r.left, h: r.bottom - r.top, on: None }))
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
/// front, its title, the picture of the monitor (the assistant's own windows blanked out).
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub fg: isize,
    pub title: String,
    /// the window in front, on the monitor's picture
    win: (i32, i32, i32, i32),
    mon: (i32, i32, u32, u32),
    rgba: Vec<u8>,
}

/// `ours`: the rectangles of the assistant's own little windows (the card, the "N").
pub fn seen(ours: &[(i32, i32, u32, u32)]) -> Seen {
    let fg = foreground();
    let title = crate::wintext::title(fg);
    let Some((mx, my, mw, mh, mut rgba)) = crate::native::capture_cursor_monitor_rect() else {
        return Seen { fg, title, ..Default::default() };
    };
    for &(ox, oy, ow, oh) in ours {
        for y in oy.max(my)..(oy + oh as i32).min(my + mh as i32) {
            let row = ((y - my) as usize) * mw as usize;
            for x in ox.max(mx)..(ox + ow as i32).min(mx + mw as i32) {
                let i = (row + (x - mx) as usize) * 4;
                rgba[i..i + 3].fill(0);
            }
        }
    }
    let win = crate::native::window_rect(fg).map_or((mx, my, mx + mw as i32, my + mh as i32), |(x, y, w, h)| (x.max(mx), y.max(my), (x + w as i32).min(mx + mw as i32), (y + h as i32).min(my + mh as i32)));
    Seen { fg, title, win, mon: (mx, my, mw, mh), rgba }
}

impl Seen {
    /// How many of the points in (l, t)–(r, b), every `step` pixels, differ.
    fn differ(&self, after: &Seen, (l, t, r, b): (i32, i32, i32, i32), step: usize) -> (usize, usize) {
        let (mx, my, mw, mh) = self.mon;
        let (l, t, r, b) = (l.max(mx), t.max(my), r.min(mx + mw as i32), b.min(my + mh as i32));
        let (mut all, mut diff) = (0, 0);
        for y in (t..b).step_by(step) {
            let row = ((y - my) as usize) * mw as usize;
            for x in (l..r).step_by(step) {
                let i = (row + (x - mx) as usize) * 4;
                all += 1;
                if self.rgba[i..i + 3].iter().zip(after.rgba[i..i + 3].iter()).any(|(p, q)| p.abs_diff(*q) > 24) {
                    diff += 1;
                }
            }
        }
        (diff, all)
    }

    /// Something happened: another window in front, another title, a change near the place of
    /// the action (`at`: where the mouse was left), or a big change anywhere in the window.
    /// A clock, a blinking cursor or an animation in a corner is not a change.
    pub fn changed(&self, after: &Seen, at: (i32, i32)) -> bool {
        if self.fg != after.fg || self.title != after.title {
            return true;
        }
        if self.rgba.len() != after.rgba.len() || self.mon != after.mon || self.rgba.is_empty() {
            return true;
        }
        let (near, _) = self.differ(after, (at.0 - 260, at.1 - 150, at.0 + 260, at.1 + 150), 3);
        let (far, all) = self.differ(after, self.win, 7);
        #[cfg(test)]
        println!("    near {near}, whole window {far} of {all}");
        near > 25 || far * 100 > all * 2
    }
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
    const RISKY: [&str; 22] = [
        "удал", "отправ", "купить", "куплю", "оплат", "плат", "заказ", "подтверд", "перевест", "стереть", "очист", "выйти",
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

/// The list as the AI sees it.
pub fn listing(elems: &[Elem]) -> String {
    elems
        .iter()
        .take(150)
        .enumerate()
        .map(|(i, e)| format!("{}. [{}{}] {}", i + 1, e.role, if e.on == Some(true) { " ✓" } else { "" }, if e.name.is_empty() { "(без названия)" } else { &e.name }))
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

    fn el(name: &str, role: &'static str) -> Elem {
        Elem { name: name.into(), role, x: 0, y: 0, w: 0, h: 0, on: None }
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
