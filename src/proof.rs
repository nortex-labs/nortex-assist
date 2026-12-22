//! Did a step do what it was for? Told by the screen and not by words: the windows and their
//! titles, the text in the field, the player, and the picture (a video playing in the window is
//! told from a change made by the step). Everything here runs off the window's thread.

use crate::command::{self, Cmd};
use crate::screen::{self, Seen};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Steps still at work on threads of their own (a page being looked for, a button on the screen):
/// the chain each belongs to. What an older request still does must not hold up a newer one.
static BUSY: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// The chain of steps that counts now: a newer request or Esc makes the older ones stop.
pub static CHAIN_ID: AtomicU64 = AtomicU64::new(0);
/// Why the step did not work, told by the step itself; with its chain.
static WHY: Mutex<Option<(u64, String)>> = Mutex::new(None);

/// Held while a step is at work; the chain waits for it.
pub struct Busy(u64);

impl Busy {
    pub fn new() -> Busy {
        let id = CHAIN_ID.load(SeqCst);
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).push(id);
        Busy(id)
    }

    /// The step this is for did not work. Said too late (another request goes on): nobody's business.
    pub fn fail(&self, why: &str) {
        fail_of(self.0, why);
    }

    /// Another request came, or Esc: no use going on.
    pub fn stale(&self) -> bool {
        CHAIN_ID.load(SeqCst) != self.0
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut all = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = all.iter().position(|id| *id == self.0) {
            all.swap_remove(i);
        }
    }
}

fn busy(id: u64) -> bool {
    BUSY.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

fn fail_of(id: u64, why: &str) {
    *WHY.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, why.to_string()));
}

/// The step going on now did not work.
pub fn fail(why: &str) {
    fail_of(CHAIN_ID.load(SeqCst), why);
}

fn take_why(id: u64) -> Option<String> {
    WHY.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|(of, _)| *of == id).map(|(_, why)| why)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// seen to have worked
    Came,
    /// worked or not cannot be told (a video fills the whole window): not called a failure
    Unsure,
    /// nothing changed
    Nothing,
    /// another video opened: the list moved under the mouse
    Other,
    /// the step says itself why it did not work
    Failed(String),
    /// the user took the mouse
    Mouse,
    /// stopped, or another request came
    Gone,
}

/// The screen before a step.
pub struct Mark {
    wins: Vec<(isize, String, String)>,
    seen: Seen,
    /// parts of the picture that move by themselves
    moving: Vec<bool>,
    media: Option<(String, bool)>,
    /// the radio button or check box about to be clicked: (a radio button, whether it is on)
    tick: Option<(bool, bool)>,
}

fn clicks(c: &Cmd) -> bool {
    matches!(c, Cmd::Click { .. } | Cmd::ClickAt { .. } | Cmd::ClickNumber(_) | Cmd::ClickMark)
}

/// The text a step types.
fn typed(c: &Cmd) -> Option<&str> {
    match c {
        Cmd::TypeAt { text, .. } | Cmd::TypeInto { text, .. } => Some(text),
        _ => None,
    }
}

/// Opens a page in the browser.
fn page(c: &Cmd) -> bool {
    matches!(c, Cmd::Url(_) | Cmd::Search { .. } | Cmd::Play(_) | Cmd::PlaySc(_) | Cmd::Similar | Cmd::SimilarTo { .. })
}

/// It must be seen on the screen, or the step did not work.
pub fn checked(c: &Cmd) -> bool {
    clicks(c) || typed(c).is_some() || page(c) || matches!(c, Cmd::Open(_) | Cmd::Focus(_) | Cmd::CloseTab(_) | Cmd::Close(_) | Cmd::Project { .. })
}

/// Needs the user's hands off the mouse.
pub fn by_hand(c: &Cmd) -> bool {
    clicks(c) || matches!(c, Cmd::TypeAt { .. } | Cmd::Scroll(_))
}

/// How long to wait for it to show, once the step itself is done.
fn limit(c: &Cmd) -> Duration {
    Duration::from_millis(match c {
        _ if page(c) => 10_000,
        Cmd::Open(_) | Cmd::Project { .. } => 12_000,
        Cmd::Focus(_) => 8_000,
        Cmd::Close(_) => 4_000,
        _ if clicks(c) || typed(c).is_some() => 2_200,
        Cmd::CloseTab(_) => 2_500,
        _ => 0,
    })
}

const BROWSERS: [&str; 7] = ["chrome", "msedge", "firefox", "opera", "browser", "brave", "vivaldi"];

pub fn in_browser(h: isize) -> bool {
    is_browser(&crate::native::process_name(h).to_lowercase())
}

fn is_browser(exe: &str) -> bool {
    BROWSERS.contains(&exe.trim_end_matches(".exe"))
}

pub fn mark(c: &Cmd) -> Mark {
    take_why(0);
    crate::tabs::forget();
    let wins = crate::system::windows();
    let (seen, moving) = if clicks(c) || typed(c).is_some() {
        let now = screen::seen();
        let moving = screen::earlier(&now).unwrap_or_else(|| {
            std::thread::sleep(Duration::from_millis(90));
            now.moving(&screen::seen())
        });
        (now, moving)
    } else {
        (Seen::title_only(), Vec::new())
    };
    let media = clicks(c).then(crate::media::now).flatten().map(|n| (n.title, n.playing));
    let tick = if let Cmd::ClickAt { x, y, .. } = c { screen::tick_at(*x, *y) } else { None };
    Mark { wins, seen, moving, media, tick }
}

/// The title of a browser's window whose tab has no page yet.
pub fn blank(title: &str) -> bool {
    let t = title.trim_start().to_lowercase();
    ["без имени", "новая вкладка", "загрузка…", "загрузка...", "about:blank", "untitled", "new tab", "loading…", "loading...", "fără titlu", "filă nouă"]
        .iter()
        .any(|b| t.strip_prefix(b).is_some_and(|rest| rest.is_empty() || rest.starts_with(" и ещё") || rest.starts_with(" и еще") || rest.starts_with(" and ") || rest.starts_with(" și ") || rest.starts_with(" - ") || rest.starts_with(" – ") || rest.starts_with(" — ")))
}

/// Letters and digits only: a field may add spaces, quotes or a full stop of its own.
fn plain(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

impl Mark {
    /// A window that was not there, or (`browser`) a browser window whose page changed.
    fn new_window(&self, browser: bool) -> Option<isize> {
        let now = crate::system::windows();
        let fresh = now.iter().find(|w| !self.wins.iter().any(|o| o.0 == w.0) && (!browser || is_browser(&w.1)));
        let other = || now.iter().find(|w| is_browser(&w.1) && self.wins.iter().any(|o| o.0 == w.0 && o.2 != w.2));
        fresh.or_else(|| browser.then(other).flatten()).map(|w| w.0)
    }

    fn came(&self, c: &Cmd) -> Option<bool> {
        let fg = screen::foreground();
        // in a tab that was there before: its title may stay the same
        if page(c) || matches!(c, Cmd::Open(_) | Cmd::Focus(_)) {
            if let Some(there) = crate::tabs::landed() {
                return Some(there);
            }
        }
        if page(c) {
            // the page opened in a window behind the others: brought forward, or nobody sees it
            return Some(self.new_window(true).is_some_and(|h| {
                if h != fg {
                    crate::native::focus_window(h);
                }
                // an empty tab so far: the page is still on its way
                !blank(&crate::wintext::title(h))
            }));
        }
        match c {
            Cmd::Open(name) | Cmd::Focus(name) => {
                if fg != self.seen.fg && fg != 0 {
                    return Some(true);
                }
                // a site by its name
                if let Some(h) = self.new_window(false).or_else(|| command::is_site(name).then(|| self.new_window(true)).flatten()) {
                    crate::native::focus_window(h);
                    return Some(true);
                }
                // already open and in front
                return Some(command::in_front(name));
            }
            Cmd::Project { .. } => return Some(fg != self.seen.fg || self.new_window(false).is_some()),
            Cmd::Close(name) => return Some(command::open_windows(name).iter().all(|h| !self.wins.iter().any(|w| w.0 == *h))),
            Cmd::CloseTab(_) => {
                // a tab behind the shown one leaves the window's title as it is
                if crate::tabs::closed() {
                    return Some(true);
                }
                let now = crate::system::windows();
                return Some(self.wins.iter().filter(|w| is_browser(&w.1)).any(|o| !now.iter().any(|w| w.0 == o.0 && w.2 == o.2)));
            }
            _ => {}
        }
        if let Some(text) = typed(c) {
            let sent = matches!(c, Cmd::TypeAt { enter: true, .. });
            if let Some(value) = screen::field_text() {
                if plain(&value).contains(&plain(text)) {
                    return Some(true);
                }
                // Enter clears a search field or leaves it: then the page is what tells
                if !sent && !value.trim().is_empty() {
                    return Some(false);
                }
            }
        }
        // a tick is too small a change for the picture: it is asked for itself
        if let (Some((radio, on)), Cmd::ClickAt { x, y, .. }) = (self.tick, c) {
            match screen::tick_at(*x, *y) {
                Some((_, now)) if now != on || (radio && now) => return Some(true),
                _ => {}
            }
        }
        let after = screen::seen();
        // a video: its own page has to open, not the one of a neighbour that took its place
        if let Some(name) = video_name(c).filter(|_| in_browser(fg) && fg == self.seen.fg) {
            return Some(after.title != self.seen.title && same_video(&name, &after.title));
        }
        if fg != self.seen.fg || after.title != self.seen.title || self.new_window(false).is_some() {
            return Some(true);
        }
        if clicks(c) && self.media.as_ref().is_some_and(|(t, p)| crate::media::now().is_some_and(|n| n.title != *t || n.playing != *p)) {
            return Some(true);
        }
        self.seen.changed(&after, screen::cursor(), &self.moving)
    }
}

/// Waits until the step shows on the screen, or it is clear that it does not. `settle`: more steps
/// follow, so the page must stop moving first.
pub fn watch(c: &Cmd, before: &Mark, id: u64, settle: bool) -> Outcome {
    let start = Instant::now();
    let mut free = Instant::now();
    let must = checked(c);
    let mut last = None;
    loop {
        std::thread::sleep(Duration::from_millis(if must { 90 } else { 60 }));
        if CHAIN_ID.load(SeqCst) != id {
            return Outcome::Gone;
        }
        let busy = busy(id);
        if let Some(why) = take_why(id) {
            return Outcome::Failed(why);
        }
        if busy {
            free = Instant::now();
            if start.elapsed() > Duration::from_secs(60) {
                return Outcome::Nothing;
            }
            continue;
        }
        if !must {
            // nothing to look for: a moment for the program to take it
            if free.elapsed() < Duration::from_millis(250) {
                continue;
            }
            break;
        }
        last = before.came(c);
        if last == Some(true) {
            break;
        }
        if by_hand(c) && screen::user_moved() {
            return Outcome::Mouse;
        }
        let video = video_name(c);
        if free.elapsed() > if video.is_some() { Duration::from_secs(7) } else { limit(c) } {
            let title = crate::wintext::title(screen::foreground());
            if video.is_some() && title != before.seen.title && title.contains("YouTube") && last == Some(false) {
                return Outcome::Other;
            }
            return if last.is_none() { Outcome::Unsure } else { Outcome::Nothing };
        }
    }
    // "включи": the page is there, now it has to play
    if matches!(c, Cmd::Play(_)) && !plays(id) && !command::play_now().is_ok() {
        if CHAIN_ID.load(SeqCst) != id {
            return Outcome::Gone;
        }
        return Outcome::Failed("страница открылась, но видео не играет".into());
    }
    if settle && must {
        quiet(if clicks(c) || typed(c).is_some() { 1500 } else { 4000 }, id);
    }
    if must && last.is_none() { Outcome::Unsure } else { Outcome::Came }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_tab_is_not_a_page() {
        for t in ["Без имени и еще 7 страниц — Личный: Microsoft Edge", "New tab - Google Chrome", "Новая вкладка — Личный: Microsoft Edge", "about:blank"] {
            assert!(super::blank(t), "{t}");
        }
        for t in ["Наполеон I — Википедия и еще 8 страниц — Личный: Microsoft Edge", "Без имени 2 (фильм) - YouTube", "Untitled Goose Game - YouTube", "Google - Google Chrome"] {
            assert!(!super::blank(t), "{t}");
        }
    }

    #[test]
    fn an_old_step_does_not_blame_a_new_one() {
        CHAIN_ID.store(7, SeqCst);
        let old = Busy::new();
        CHAIN_ID.store(8, SeqCst);
        assert!(old.stale() && !busy(8));
        old.fail("поздно");
        assert_eq!(take_why(8), None);
        let new = Busy::new();
        assert!(busy(8) && !new.stale());
        drop(old);
        assert!(busy(8) && !busy(7));
        new.fail("вовремя");
        assert_eq!(take_why(8).as_deref(), Some("вовремя"));
        drop(new);
        assert!(!busy(8));
    }
}

/// Something plays by itself (what played before was paused when the page opened).
fn plays(id: u64) -> bool {
    let playing = || crate::media::now().is_some_and(|n| n.playing);
    for k in 0..32 {
        std::thread::sleep(Duration::from_millis(250));
        if CHAIN_ID.load(SeqCst) != id {
            return false;
        }
        if playing() {
            return true;
        }
        // only the search opened: the first video of it
        if k >= 4 && k % 4 == 0 && command::SEARCH_OPENED.load(SeqCst) {
            let fg = screen::foreground();
            let elems = screen::elements(fg);
            if let Some(e) = crate::quick::choose(&elems, &crate::quick::Pick::Nth(1)) {
                command::SEARCH_OPENED.store(false, SeqCst);
                crate::logging::trace(&format!("  включаю первое из найденного: «{}»", e.name));
                screen::uia_do(fg, &e.name, e.role, (e.x, e.y), screen::Uia::Press);
            }
        }
    }
    false
}

/// Whether the page that opened is the video whose link was pressed.
fn same_video(link: &str, title: &str) -> bool {
    let words = |s: &str| -> Vec<String> { s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 2).map(String::from).collect() };
    let (link, title) = (words(link), words(title));
    let first: Vec<&String> = link.iter().take(5).collect();
    first.is_empty() || first.iter().filter(|w| title.contains(w)).count() * 2 >= first.len()
}

/// The name of a video as its link tells it, with the length cut off; None: not a video's link.
fn video_name(c: &Cmd) -> Option<String> {
    match c {
        Cmd::ClickAt { name, .. } => crate::quick::video_title(name),
        _ => None,
    }
}

/// Waits until the picture and the title stop changing (`max` ms at most).
pub fn quiet(max: u64, id: u64) {
    let start = Instant::now();
    let mut prev = screen::seen();
    let mut calm = 0;
    while start.elapsed() < Duration::from_millis(max) && CHAIN_ID.load(SeqCst) == id {
        std::thread::sleep(Duration::from_millis(130));
        let now = screen::seen();
        calm = if now.title == prev.title && now.fg == prev.fg && prev.share(&now) < 0.015 { calm + 1 } else { 0 };
        prev = now;
        if calm >= 2 {
            break;
        }
    }
    screen::remember(Arc::new(prev));
}

/// A step in words, with why it failed: for the card and for the AI.
pub fn nothing_came(c: &Cmd) -> String {
    match c {
        _ if page(c) => "страница не открылась за 10 секунд".into(),
        Cmd::Open(_) | Cmd::Focus(_) | Cmd::Project { .. } => "окно не появилось".into(),
        Cmd::Close(_) => "окно ещё открыто, возможно, спрашивает про сохранение".into(),
        Cmd::CloseTab(_) => "вкладка не закрылась".into(),
        _ if typed(c).is_some() => "текст не появился в поле".into(),
        _ => "на экране ничего не поменялось".into(),
    }
}
