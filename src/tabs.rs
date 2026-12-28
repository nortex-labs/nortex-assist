//! The browser's own tabs, through UI Automation: which sites are open and where, going to a page in
//! the tab its site is open in already (YouTube, SoundCloud) instead of one more tab, closing tabs.
//! Only the browser's own part of the window is read, never the page: pages have "tabs" of their own.
//! Everything here is called off the window's thread.

use crate::command::{press, type_text};
use crate::phrases::VK_CTRL;
use crate::proof::{in_browser, CHAIN_ID};
use crate::screen::{foreground, is_address};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;

/// The user asked for a new tab by name: the one that is open is left alone.
pub static NEW_TAB: AtomicBool = AtomicBool::new(false);

struct Tab {
    name: String,
    /// the one shown now
    on: bool,
    w: i32,
    el: IUIAutomationElement,
}

#[derive(Default)]
struct Strip {
    tabs: Vec<Tab>,
    /// what the address line says
    address: Option<String>,
    /// the address the page itself gives (not every browser tells it)
    url: Option<String>,
    /// where the page is on the screen (left, top, right, bottom)
    page: Option<(i32, i32, i32, i32)>,
}

fn com<T>(f: impl FnOnce(&IUIAutomation) -> T) -> Option<T> {
    unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let uia: windows::core::Result<IUIAutomation> = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
        let out = uia.ok().map(|u| f(&u));
        if inited {
            CoUninitialize();
        }
        out
    }
}

// ---------- which site ----------

/// "https://www.youtube.com/watch?v=1" → "youtube.com"; "" for what is no address.
fn host(address: &str) -> String {
    let a = address.trim().to_lowercase();
    let a = a.strip_prefix("https://").or_else(|| a.strip_prefix("http://")).unwrap_or(&a);
    let h = a.split(['/', '?', '#', ':']).next().unwrap_or("");
    if h.contains(char::is_whitespace) || !h.contains('.') {
        return String::new();
    }
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

/// "youtube", "soundcloud" or "" by the address.
pub fn site_of_address(address: &str) -> &'static str {
    match host(address).as_str() {
        "youtube.com" | "m.youtube.com" | "youtu.be" => "youtube",
        "soundcloud.com" | "m.soundcloud.com" => "soundcloud",
        _ => "",
    }
}

/// The same by the name of a tab. `playing`: SoundCloud calls its tab after the track while it
/// plays ("red flag by SOURCE MUSIC"), with no word of itself.
fn site_of_name(name: &str, playing: Option<&crate::media::Now>) -> &'static str {
    let n = name.trim().to_lowercase();
    // "(1398) YouTube"
    let n = match n.strip_prefix('(').and_then(|r| r.split_once(") ")) {
        Some((num, rest)) if num.chars().all(|c| c.is_ascii_digit() || c == '+') => rest.to_string(),
        _ => n,
    };
    if n == "youtube" || n.starts_with("youtube - ") && !elsewhere(&n) {
        return "youtube";
    }
    if let Some(i) = n.rfind(" - youtube") {
        let rest = &n[i + " - youtube".len()..];
        if !rest.starts_with(" music") && !rest.starts_with(" studio") && !elsewhere(rest) {
            return "youtube";
        }
    }
    if n.contains("soundcloud") && !elsewhere(&n) {
        return "soundcloud";
    }
    if let Some(p) = playing.filter(|p| !p.title.trim().is_empty() && !p.artist.trim().is_empty()) {
        if n.starts_with(&format!("{} by {}", p.title.trim().to_lowercase(), p.artist.trim().to_lowercase())) {
            return "soundcloud";
        }
    }
    ""
}

/// A page about the site, not the site: a search for its name, an article.
fn elsewhere(name: &str) -> bool {
    ["google", "поиск", "яндекс", "yandex", "bing", "duckduckgo", "википедия", "wikipedia", "reddit", "github", " - youtube"].iter().any(|w| name.contains(w))
}

// ---------- the strip ----------

fn is_address_line(id: &str, class: &str, name: &str) -> bool {
    id == "urlbar-input" || class == "OmniboxViewViews" || is_address(name)
}

/// Reads the browser's own part of the window. The page itself is not gone into.
unsafe fn read(uia: &IUIAutomation, h: isize) -> windows::core::Result<Strip> {
    // the checks: the tabs of the user's own browser are neither read nor closed
    #[cfg(feature = "lab")]
    if crate::native::dry() || crate::lab::strange(h) {
        return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
    }
    let cache = uia.CreateCacheRequest()?;
    for p in [
        UIA_NamePropertyId,
        UIA_ControlTypePropertyId,
        UIA_BoundingRectanglePropertyId,
        UIA_AutomationIdPropertyId,
        UIA_ClassNamePropertyId,
        UIA_SelectionItemIsSelectedPropertyId,
        UIA_ValueValuePropertyId,
    ] {
        cache.AddProperty(p)?;
    }
    let walker = uia.ControlViewWalker()?;
    let mut out = Strip::default();
    let mut left = 1500;
    let mut todo = vec![(uia.ElementFromHandleBuildCache(HWND(h as _), &cache)?, 0)];
    while let Some((el, depth)) = todo.pop() {
        let mut inside = Vec::new();
        let mut next = walker.GetFirstChildElementBuildCache(&el, &cache).ok();
        while let Some(c) = next {
            left -= 1;
            if left == 0 {
                return Ok(out);
            }
            next = walker.GetNextSiblingElementBuildCache(&c, &cache).ok();
            let kind = c.CachedControlType().unwrap_or_default();
            let r = c.CachedBoundingRectangle().unwrap_or_default();
            if kind == UIA_DocumentControlTypeId {
                let area = |p: (i32, i32, i32, i32)| (p.2 - p.0) as i64 * (p.3 - p.1) as i64;
                let p = (r.left, r.top, r.right, r.bottom);
                if out.page.is_none_or(|was| area(p) > area(was)) {
                    out.page = Some(p);
                    let v = c.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| windows::core::BSTR::try_from(&v).ok()).map(|b| b.to_string());
                    out.url = v.filter(|v| !host(v).is_empty());
                }
                continue;
            }
            let name = c.CachedName().map(|n| n.to_string()).unwrap_or_default();
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if kind == UIA_TabItemControlTypeId {
                let on = c.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId).ok().and_then(|v| bool::try_from(&v).ok()).unwrap_or(false);
                out.tabs.push(Tab { name, on, w: r.right - r.left, el: c });
                continue;
            }
            if kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId {
                let id = c.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default();
                let class = c.CachedClassName().map(|s| s.to_string()).unwrap_or_default();
                if out.address.is_none() && is_address_line(&id, &class, &name) {
                    let v = c.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| windows::core::BSTR::try_from(&v).ok()).map(|b| b.to_string()).unwrap_or_default();
                    if !v.trim().is_empty() {
                        out.address = Some(v);
                        continue;
                    }
                }
            }
            if depth < 18 {
                inside.push((c, depth + 1));
            }
        }
        todo.extend(inside.into_iter().rev());
    }
    Ok(out)
}

/// The browsers' windows, the one in front first.
fn browsers() -> Vec<isize> {
    let fg = foreground();
    let mut all: Vec<isize> = crate::system::windows().into_iter().map(|w| w.0).filter(|h| in_browser(*h)).collect();
    all.sort_by_key(|h| *h != fg);
    all
}

impl Strip {
    /// The address of the page shown: its own word first, then what the address line says (the user
    /// may be typing there).
    fn at(&self) -> Option<&str> {
        self.url.as_deref().or(self.address.as_deref()).filter(|a| !host(a).is_empty())
    }
}

/// The site of a tab: the one shown is told by its address, the others only by their names.
fn site_of(s: &Strip, i: usize, playing: Option<&crate::media::Now>) -> &'static str {
    match s.at().filter(|_| s.tabs[i].on) {
        Some(a) => site_of_address(a),
        None => site_of_name(&s.tabs[i].name, playing),
    }
}

/// The address of the page in this window.
fn address_of(h: isize) -> Option<String> {
    com(|uia| unsafe { read(uia, h) }.ok().and_then(|s| s.at().map(String::from))).flatten()
}

/// The site in the browser in front: "youtube", "soundcloud" or "".
pub fn front_site() -> &'static str {
    let h = foreground();
    if !in_browser(h) {
        return "";
    }
    match address_of(h) {
        Some(a) => site_of_address(&a),
        // the whole screen is the page's: no address line to be seen
        None => crate::command::site_in_front(&crate::wintext::title(h)),
    }
}

/// The title of the window in front and the site in it, as `note_front` saw it.
static FRONT: Mutex<(String, &'static str)> = Mutex::new((String::new(), ""));

/// Which site is in front, found out while the user is still speaking: the window's thread has no
/// time to ask the browser. Call off the UI thread.
pub fn note_front() {
    let title = crate::wintext::title(foreground());
    let site = front_site();
    *FRONT.lock().unwrap_or_else(|e| e.into_inner()) = (title, site);
}

/// The site noted for a window with this title.
pub fn noted(title: &str) -> &'static str {
    let f = FRONT.lock().unwrap_or_else(|e| e.into_inner());
    if !title.is_empty() && f.0 == title { f.1 } else { "" }
}

/// The site whose tab plays this now, wherever it is open; "" when it cannot be told.
pub fn site_playing(now: &crate::media::Now) -> &'static str {
    let title = now.title.trim().to_lowercase();
    if title.is_empty() {
        return "";
    }
    com(|uia| {
        for h in browsers() {
            let Ok(s) = (unsafe { read(uia, h) }) else { continue };
            let named = (0..s.tabs.len()).filter(|&i| s.tabs[i].name.to_lowercase().contains(&title));
            if let Some(site) = named.map(|i| site_of(&s, i, Some(now))).find(|site| !site.is_empty()) {
                return site;
            }
        }
        ""
    })
    .unwrap_or("")
}

/// Where the page is on the screen, without the tabs and the address line.
pub fn page_area(h: isize) -> Option<(i32, i32, i32, i32)> {
    com(|uia| unsafe { read(uia, h) }.ok().and_then(|s| s.page)).flatten().filter(|p| p.2 - p.0 > 80 && p.3 - p.1 > 80)
}

/// Shows the tab. true: it is seen to be the one shown now.
unsafe fn select(h: isize, s: &Strip, i: usize) -> bool {
    let t = &s.tabs[i];
    let shown = || {
        t.el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).and_then(|p| p.CurrentIsSelected()).is_ok_and(|b| b.as_bool())
            || (!t.name.is_empty() && crate::wintext::title(h).starts_with(&t.name) && s.tabs.iter().filter(|o| o.name == t.name).count() == 1)
    };
    let wait = || {
        (0..10).any(|_| {
            std::thread::sleep(Duration::from_millis(80));
            shown()
        })
    };
    if shown() {
        return true;
    }
    if let Ok(p) = t.el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
        if p.Select().is_ok() && wait() {
            return true;
        }
    }
    if let Ok(p) = t.el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
        if p.Invoke().is_ok() && wait() {
            return true;
        }
    }
    // Ctrl+1…8 is the tab of that number, Ctrl+9 the last one
    let key = if i < 8 { 0x31 + i as u8 } else if i + 1 == s.tabs.len() { 0x39 } else { return false };
    if foreground() != h {
        return false;
    }
    press(&[VK_CTRL, key], 1);
    wait()
}

fn to_front(h: isize) -> bool {
    if foreground() == h {
        return true;
    }
    crate::native::focus_window(h);
    (0..10).any(|_| {
        std::thread::sleep(Duration::from_millis(60));
        foreground() == h
    })
}

// ---------- a page in the tab of its site ----------

/// What was opened in a tab that was there before: the title may stay the same, so the usual check
/// ("a browser's title changed") does not tell.
#[derive(Clone)]
struct Landing {
    chain: u64,
    h: isize,
    site: &'static str,
    /// the address asked for; "": only switched to
    url: String,
    /// the title and the page's address before
    was: String,
    was_at: String,
    at: Instant,
}

static LANDING: Mutex<Option<Landing>> = Mutex::new(None);
/// The chain whose tab is closed, seen in the strip.
static CLOSED: Mutex<Option<u64>> = Mutex::new(None);

/// A new step begins: what the one before it did says nothing about it.
pub fn forget() {
    *LANDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *CLOSED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn closed() -> bool {
    *CLOSED.lock().unwrap_or_else(|e| e.into_inner()) == Some(CHAIN_ID.load(SeqCst))
}

/// The page asked for was open in that tab already: nothing loads, and nothing starts by itself.
pub fn stayed() -> bool {
    LANDING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|l| l.url.is_empty() && l.chain == CHAIN_ID.load(SeqCst))
}

fn is_error_page(title: &str) -> bool {
    let t = title.to_lowercase();
    ["проблема при загрузке", "problem loading", "сервер не найден", "server not found"].iter().any(|w| t.contains(w))
}

/// Whether the page asked for is there; None: nothing was opened in an open tab in this chain.
pub fn landed() -> Option<bool> {
    let l = LANDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let l = l.filter(|l| l.chain == CHAIN_ID.load(SeqCst))?;
    if foreground() != l.h {
        return Some(false);
    }
    if l.url.is_empty() {
        return Some(true);
    }
    let title = crate::wintext::title(l.h);
    if is_error_page(&title) || crate::proof::blank(&title) {
        return Some(false);
    }
    let strip = com(|uia| unsafe { read(uia, l.h) }.ok()).flatten().unwrap_or_default();
    // the page gives its own address: it is the new one once the new page is there
    if let Some(url) = &strip.url {
        return Some(site_of_address(url) == l.site && (bare(url) == bare(&l.url) || bare(url) != bare(&l.was_at)));
    }
    if title != l.was {
        return Some(true);
    }
    // the same title before and after (a search on SoundCloud): the address line tells, once the
    // page had time to load
    Some(l.at.elapsed() > Duration::from_millis(2500) && strip.at().is_some_and(|a| site_of_address(a) == l.site))
}

/// Without "https://", "www." and the last slash: the way browsers show an address.
fn bare(url: &str) -> &str {
    let u = url.trim();
    let u = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).unwrap_or(u);
    u.strip_prefix("www.").unwrap_or(u).trim_end_matches('/')
}

/// The same address with its Russian letters as letters: three times shorter to type, and the browser
/// encodes them itself. The rest ("%20", "%26") stays as it is.
fn readable(url: &str) -> String {
    let b = url.as_bytes();
    let hex = |i: usize| b.get(i..i + 3).filter(|p| p[0] == b'%').and_then(|p| std::str::from_utf8(&p[1..]).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()).filter(|x| *x >= 0x80);
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let mut run = Vec::new();
        while let Some(x) = hex(i + run.len() * 3) {
            run.push(x);
        }
        if run.is_empty() {
            out.push(b[i]);
            i += 1;
        } else {
            // not letters after all: as it was
            let len = run.len() * 3;
            out.extend(if std::str::from_utf8(&run).is_ok() { run } else { b[i..i + len].to_vec() });
            i += len;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| url.into())
}

/// Only the site itself, no page of it.
fn is_home(url: &str) -> bool {
    !bare(url).contains(['/', '?', '#'])
}

/// The keyboard is in the browser's address line: that field.
unsafe fn address_focused(uia: &IUIAutomation) -> Option<IUIAutomationElement> {
    let el = uia.GetFocusedElement().ok()?;
    let id = el.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default();
    let class = el.CurrentClassName().map(|s| s.to_string()).unwrap_or_default();
    let name = el.CurrentName().map(|s| s.to_string()).unwrap_or_default();
    is_address_line(&id, &class, &name).then_some(el)
}

/// Opens the page in the tab where its site is open already: switched to for the site itself, gone to
/// by the address line for a page of it. false: no such tab (or it did not take it), open it as usual.
pub fn reuse(url: &str) -> bool {
    let site = site_of_address(url);
    if site.is_empty() || crate::native::dry() || NEW_TAB.load(SeqCst) {
        return false;
    }
    let playing = crate::media::now();
    com(|uia| unsafe {
        let id = CHAIN_ID.load(SeqCst);
        // the tab shown in some window first, then any other
        let strips: Vec<(isize, Strip)> = browsers().into_iter().filter_map(|h| read(uia, h).ok().map(|s| (h, s))).collect();
        let found = |shown: bool| strips.iter().find_map(|(h, s)| (0..s.tabs.len()).find(|&i| s.tabs[i].on == shown && site_of(s, i, playing.as_ref()) == site).map(|i| (*h, s, i)));
        let Some((h, s, i)) = found(true).or_else(|| found(false)) else { return false };
        if !to_front(h) || !select(h, s, i) {
            crate::logging::trace(&format!("  вкладка {site} есть, но переключиться не вышло"));
            return false;
        }
        crate::logging::trace(&format!("  {site} уже открыт: вкладка «{}»", s.tabs[i].name));
        let land = |url: &str| {
            let was_at = read(uia, h).ok().and_then(|s| s.url).unwrap_or_default();
            *LANDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Landing { chain: id, h, site, url: url.into(), was: crate::wintext::title(h), was_at, at: Instant::now() });
        };
        let there = s.tabs[i].on && s.at().is_some_and(|a| bare(a) == bare(url));
        if is_home(url) || there {
            land("");
            return true;
        }
        let mut line = None;
        for again in [false, true] {
            // a video over the whole screen hides the address line
            if again {
                press(&[0x1B], 1);
                std::thread::sleep(Duration::from_millis(400));
            }
            if foreground() != h {
                break;
            }
            press(&[VK_CTRL, 0x4C], 1);
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(60));
                line = address_focused(uia);
                if line.is_some() {
                    break;
                }
            }
            if line.is_some() {
                break;
            }
        }
        // never typed anywhere but into the address line: it may be somebody's message box
        let Some(line) = line.filter(|_| foreground() == h) else {
            crate::logging::trace("  адресная строка не открылась, открываю новой вкладкой");
            return false;
        };
        let text = readable(url);
        type_text(&text);
        std::thread::sleep(Duration::from_millis(90));
        // what the browser completed by itself is taken away
        press(&[0x2E], 1);
        let typed = || line.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).and_then(|p| p.CurrentValue()).map(|v| v.to_string()).unwrap_or_default();
        // Edge and Chrome think over every letter: a long address is in the line only after a while
        let right = (0..45).any(|_| {
            std::thread::sleep(Duration::from_millis(60));
            bare(&typed()) == bare(&text) || foreground() != h
        });
        if !right || foreground() != h {
            crate::logging::trace(&format!("  в адресной строке не тот адрес ({} знаков вместо {}), открываю новой вкладкой", typed().chars().count(), text.chars().count()));
            press(&[0x1B], 2);
            return false;
        }
        // Esc or another request meanwhile: nothing is opened at all
        if CHAIN_ID.load(SeqCst) != id {
            press(&[0x1B], 2);
            return true;
        }
        // noted before Enter: the page may be there in no time
        land(url);
        press(&[0x0D], 1);
        true
    })
    .unwrap_or(false)
}

// ---------- closing ----------

/// The tab's own cross.
unsafe fn cross(uia: &IUIAutomation, tab: &IUIAutomationElement) -> Option<IUIAutomationElement> {
    let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0)).ok()?;
    let all = tab.FindAll(TreeScope_Descendants, &cond).ok()?;
    (0..all.Length().unwrap_or(0)).filter_map(|i| all.GetElement(i).ok()).find(|b| {
        let n = b.CurrentName().map(|n| n.to_string().to_lowercase()).unwrap_or_default();
        ["закры", "close", "închid", "inchid"].iter().any(|w| n.contains(w))
    })
}

unsafe fn invoke(el: &IUIAutomationElement) -> bool {
    el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok()
}

/// Closes one tab: by its cross, or shown first and closed by Ctrl+W.
unsafe fn close_one(uia: &IUIAutomation, h: isize, s: &Strip, i: usize) -> bool {
    if cross(uia, &s.tabs[i].el).is_some_and(|b| invoke(&b)) {
        return true;
    }
    if !to_front(h) || !select(h, s, i) || foreground() != h {
        return false;
    }
    press(&[VK_CTRL, 0x57], 1);
    true
}

unsafe fn count(uia: &IUIAutomation, h: isize) -> usize {
    read(uia, h).map(|s| s.tabs.len()).unwrap_or(0)
}

/// The tab of the site named by `word` ("youtube"). None: the browser does not tell of its tabs.
pub fn close(word: &str) -> Option<Result<String, String>> {
    let w = word.to_lowercase();
    let playing = crate::media::now();
    com(|uia| unsafe {
        let mut read_any = false;
        for h in browsers() {
            let Ok(s) = read(uia, h) else { continue };
            if s.tabs.iter().filter(|t| t.on).count() != 1 {
                continue;
            }
            read_any = true;
            let is = |i: usize| {
                let site = site_of(&s, i, playing.as_ref());
                if ["youtube", "soundcloud"].contains(&w.as_str()) {
                    return site == w;
                }
                // a video or a search about the site is not the site
                let name = s.tabs[i].name.to_lowercase();
                let address = s.at().filter(|_| s.tabs[i].on).map(host).unwrap_or_default();
                site.is_empty() && (address.contains(&w) || (name.contains(&w) && (!elsewhere(&name) || elsewhere(&w))))
            };
            let on = s.tabs.iter().position(|t| t.on).filter(|&i| is(i));
            let Some(i) = on.or_else(|| (0..s.tabs.len()).find(|&i| is(i))) else { continue };
            let (before, title) = (s.tabs.len(), crate::wintext::title(h));
            if close_one(uia, h, &s, i) {
                for _ in 0..12 {
                    std::thread::sleep(Duration::from_millis(120));
                    let now = count(uia, h);
                    if now < before || (now == 0 && crate::wintext::title(h) != title) {
                        *CLOSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(CHAIN_ID.load(SeqCst));
                        return Some(Ok(format!("Закрыл вкладку {word}")));
                    }
                }
            }
            return Some(Err("Вкладка не закрылась, возможно, страница о чём-то спрашивает".into()));
        }
        read_any.then(|| Err(format!("Не нашёл вкладку {word}")))
    })
    .flatten()
}

/// Which tabs are pinned, by their widths: a pinned one is much narrower than the usual ones.
/// `shown` is the width of the tab shown now. None: cannot be told.
fn pinned(widths: &[i32], shown: i32, crosses: bool) -> Option<Vec<bool>> {
    let widest = widths.iter().copied().max()?;
    // all of them narrow, none with a cross: pinned, or squeezed by their number
    if widest * 4 < shown * 3 && !crosses {
        return None;
    }
    Some(widths.iter().map(|w| w * 4 < widest * 3).collect())
}

/// The tabs meant by "первой", "второй и третьей", "последней", "ютуба", "вкладки про капибару".
/// `sites`: what site is open in each, when it is known. None: no such tab, or it cannot be told.
fn meant(said: &str, names: &[String], sites: &[&str]) -> Option<Vec<usize>> {
    let words: Vec<&str> = said.split(' ').filter(|w| !w.is_empty()).collect();
    if let &[w] = words.as_slice() {
        let nth = crate::quick::ordinal(w).or_else(|| w.parse().ok());
        if let Some(n) = nth {
            return (n as usize).checked_sub(1).filter(|i| *i < names.len()).map(|i| vec![i]);
        }
        if w.starts_with("последн") {
            return names.len().checked_sub(1).map(|i| vec![i]);
        }
        if w.starts_with("предпоследн") {
            return names.len().checked_sub(2).map(|i| vec![i]);
        }
    }
    // "ютуба", "ютубом" → youtube
    let stem = |w: &str| w.trim_end_matches(['а', 'у', 'е', 'ы', 'и', 'о', 'й', 'м', 'я', 'ю', 'ь']).to_string();
    let site = [said.to_string(), words.iter().map(|w| stem(w)).collect::<Vec<_>>().join(" ")].iter().find_map(|n| crate::command::site_word(n));
    let low: Vec<String> = names.iter().map(|n| n.to_lowercase().replace('ё', "е")).collect();
    if let Some(site) = site {
        let known = ["youtube", "soundcloud"].contains(&site.as_str());
        let of_site: Vec<usize> = (0..names.len()).filter(|&i| sites.get(i).is_some_and(|s| *s == site) || !known && low[i].contains(&site)).collect();
        if !of_site.is_empty() {
            return Some(of_site);
        }
    }
    // every word said is in the name of the tab, whatever its ending or alphabet
    let has = |name: &str, w: &str| {
        let (s, sk) = (stem(w), crate::command::skeleton(w));
        name.split(|c: char| !c.is_alphanumeric()).any(|n| n == w || s.chars().count() >= 3 && n.starts_with(&s) || sk.len() >= 3 && n.is_ascii() != w.is_ascii() && crate::command::skeleton(n) == sk)
    };
    let about: Vec<&str> = words.iter().copied().filter(|w| !["про", "и", "на", "в", "о", "об"].contains(w)).collect();
    let named: Vec<usize> = (0..names.len()).filter(|&i| !about.is_empty() && about.iter().all(|w| has(&low[i], w))).collect();
    if !named.is_empty() {
        return Some(named);
    }
    // "первой и ютуба": all of them have to be there
    let (a, b) = said.split_once(" и ")?;
    let mut both = meant(a, names, sites)?;
    both.extend(meant(b, names, sites)?);
    both.sort_unstable();
    both.dedup();
    Some(both)
}

/// All the tabs of the window in front but those named by `keep` ("": the one shown); the pinned ones stay.
pub fn close_others(keep: &str) -> Result<String, String> {
    let h = foreground();
    if !in_browser(h) {
        return Err("Впереди не браузер. Открой его и скажи ещё раз".into());
    }
    com(|uia| unsafe {
        let id = CHAIN_ID.load(SeqCst);
        let s = read(uia, h).map_err(|_| "Не вижу вкладки браузера, ничего не закрыл".to_string())?;
        let shown: Vec<usize> = (0..s.tabs.len()).filter(|&i| s.tabs[i].on).collect();
        let &[me] = shown.as_slice() else { return Err("Не вижу вкладки браузера, ничего не закрыл".into()) };
        let stay = if keep.is_empty() {
            vec![me]
        } else {
            let names: Vec<String> = s.tabs.iter().map(|t| t.name.clone()).collect();
            let playing = crate::media::now();
            let sites: Vec<&str> = (0..s.tabs.len()).map(|i| site_of(&s, i, playing.as_ref())).collect();
            meant(keep, &names, &sites).ok_or_else(|| format!("Не нашёл вкладку «{keep}», ничего не закрыл"))?
        };
        let others: Vec<usize> = (0..s.tabs.len()).filter(|i| !stay.contains(i)).collect();
        if others.is_empty() {
            return Ok("Других вкладок нет".into());
        }
        let widths: Vec<i32> = others.iter().map(|&i| s.tabs[i].w).collect();
        let crosses = others.iter().any(|&i| cross(uia, &s.tabs[i].el).is_some());
        let Some(pins) = pinned(&widths, s.tabs[me].w, crosses) else {
            return Err("Не пойму, какие вкладки закреплены, поэтому ничего не закрыл".into());
        };
        // a tab that stays is shown first: the one shown may be among those to close
        let show = if stay.contains(&me) { me } else { stay[0] };
        if show != me && !select(h, &s, show) {
            return Err("Не вышло перейти на вкладку, которая остаётся, поэтому ничего не закрыл".into());
        }
        // from the last one: the places of the rest stay as they were read
        for (&i, _) in others.iter().zip(&pins).rev().filter(|(_, pin)| !**pin) {
            if CHAIN_ID.load(SeqCst) != id {
                break;
            }
            close_one(uia, h, &s, i);
            std::thread::sleep(Duration::from_millis(70));
        }
        std::thread::sleep(Duration::from_millis(350));
        select(h, &s, show);
        let left = count(uia, h);
        let closed = s.tabs.len().saturating_sub(left.max(1));
        let kept = pins.iter().filter(|p| **p).count();
        if closed == 0 {
            return Err(if kept == others.len() { "Остальные вкладки закреплены, их не трогаю".into() } else { "Вкладки не закрылись".into() });
        }
        Ok(if kept > 0 { format!("Закрыл вкладок: {closed}. Закреплённые оставил") } else { format!("Закрыл вкладок: {closed}") })
    })
    .unwrap_or_else(|| Err("Не вижу вкладки браузера, ничего не закрыл".into()))
}

/// The checks: the tabs of their own browser window (name, shown now, site).
#[cfg(feature = "lab")]
pub fn list() -> Vec<(String, bool, String)> {
    com(|uia| unsafe {
        let s = browsers().into_iter().find_map(|h| read(uia, h).ok())?;
        Some((0..s.tabs.len()).map(|i| (s.tabs[i].name.clone(), s.tabs[i].on, site_of(&s, i, None).to_string())).collect())
    })
    .flatten()
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_to_type() {
        assert_eq!(readable("https://www.youtube.com/results?search_query=%D0%BE%D0%B1%D0%B7%D0%BE%D1%80%20%D0%B0%26b&sp=EgIIAw%253D"), "https://www.youtube.com/results?search_query=обзор%20а%26b&sp=EgIIAw%253D");
        assert_eq!(readable("https://soundcloud.com/a/b"), "https://soundcloud.com/a/b");
        assert_eq!(readable("x%FF%zz%"), "x%FF%zz%");
        assert_eq!(readable("%D0"), "%D0");
    }

    #[test]
    fn sites_by_address() {
        for (a, want) in [
            ("https://www.youtube.com/watch?v=1", "youtube"),
            ("youtube.com", "youtube"),
            ("soundcloud.com/discover", "soundcloud"),
            ("https://soundcloud.com/a/b?si=http://youtube.com", "soundcloud"),
            ("music.youtube.com/x", ""),
            ("studio.youtube.com", ""),
            ("youtube.com.example.org", ""),
            ("как скачать с youtube.com", ""),
            ("", ""),
        ] {
            assert_eq!(site_of_address(a), want, "{a}");
        }
        assert!(is_home("https://www.youtube.com") && is_home("https://soundcloud.com/") && !is_home("https://soundcloud.com/a/b") && !is_home("https://youtube.com?x=1"));
        assert_eq!(bare("https://www.youtube.com/"), bare("youtube.com"));
    }

    #[test]
    fn sites_by_the_name_of_a_tab() {
        let now = crate::media::Now { title: "red flag".into(), artist: "SOURCE MUSIC".into(), playing: true, ..Default::default() };
        for (n, want) in [
            ("(1398) YouTube", "youtube"),
            ("(3) Обзор ноутбука - YouTube", "youtube"),
            ("Обзор - YouTube - Audio playing", "youtube"),
            ("youtube - Поиск в Google", ""),
            ("Канал - YouTube Studio", ""),
            ("Плейлист - YouTube Music", ""),
            ("Discover the top streamed music and songs online on Soundcloud", "soundcloud"),
            ("Stream red flag by SOURCE MUSIC | Listen online for free on SoundCloud", "soundcloud"),
            ("soundcloud - Поиск в Google", ""),
            ("SoundCloud — Википедия", ""),
            ("red flag by SOURCE MUSIC", "soundcloud"),
            ("Stand by Me", ""),
        ] {
            assert_eq!(site_of_name(n, Some(&now)), want, "{n}");
        }
        // nothing plays: a name alone does not tell
        assert_eq!(site_of_name("red flag by SOURCE MUSIC", None), "");
    }

    #[test]
    fn tabs_that_stay() {
        let names: Vec<String> = ["Капибара — Википедия", "Обзор ноутбука - YouTube", "капибара — Яндекс Картинки", "Новая вкладка", "Discord | Друзья"].map(String::from).to_vec();
        let sites = ["", "youtube", "", "", ""];
        for (said, want) in [
            ("первой", Some(vec![0])),
            ("2", Some(vec![1])),
            ("последней", Some(vec![4])),
            ("десятой", None),
            ("ютуба", Some(vec![1])),
            ("ютубом", Some(vec![1])),
            ("капибары", Some(vec![0, 2])),
            ("яндекс картинки", Some(vec![2])),
            ("википедии", Some(vec![0])),
            ("дискорда", Some(vec![4])),
            ("первой и второй", Some(vec![0, 1])),
            ("первой и ютуба", Some(vec![0, 1])),
            ("первой и бурундука", None),
            ("бурундука", None),
            ("саундклауда", None),
        ] {
            assert_eq!(meant(said, &names, &sites), want, "{said}");
        }
    }

    #[test]
    fn pinned_tabs_stay() {
        assert_eq!(pinned(&[40, 40, 220, 220], 220, true), Some(vec![true, true, false, false]));
        assert_eq!(pinned(&[220, 218], 220, true), Some(vec![false, false]));
        // squeezed, but with crosses of their own: usual ones
        assert_eq!(pinned(&[60, 60], 160, true), Some(vec![false, false]));
        // narrow and without crosses: pinned or squeezed, nobody knows
        assert_eq!(pinned(&[40, 40], 220, false), None);
        assert_eq!(pinned(&[], 220, false), None);
    }
}
