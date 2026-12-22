//! Whatever plays music or video (YouTube or SoundCloud in a browser, Spotify, a player): Windows
//! knows it and lets it be controlled ("системные элементы управления мультимедиа"). Pause pauses
//! and does not start again, "что играет" reads the title, "перемотай на 1:30" goes there.
//! Every call runs off the caller's thread and gives up after a moment.

use std::sync::mpsc;
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    #[allow(dead_code)]
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    /// seconds forward (negative: back)
    SeekBy(i32),
    /// to that second from the start
    SeekTo(u32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub title: String,
    pub artist: String,
    /// "msedge", "Spotify.exe", …
    pub app: String,
    pub playing: bool,
    pub position: u32,
    pub length: u32,
}

impl Now {
    /// What to look the song up by: "SOURCE MUSIC red flag".
    pub fn query(&self) -> String {
        if self.artist.is_empty() || self.title.contains(&self.artist) { self.title.clone() } else { format!("{} {}", self.artist, self.title) }
    }

    /// "Bato — Miura · 1:05 из 3:12 · Edge"
    pub fn say(&self) -> String {
        let mut s = match (self.artist.trim(), self.title.trim()) {
            ("", t) => t.to_string(),
            (a, t) if t.contains(a) => t.to_string(),
            (a, t) => format!("{a} — {t}"),
        };
        if self.length > 0 {
            s += &format!(" · {} из {}", clock(self.position), clock(self.length));
        }
        if !self.playing {
            s += " · на паузе";
        }
        let app = app_name(&self.app);
        if !app.is_empty() {
            s += &format!(" · {app}");
        }
        s
    }
}

fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// "MSEdge" → "Edge", "Spotify.exe" → "Spotify", "Chrome" → "Chrome".
fn app_name(id: &str) -> String {
    let l = id.to_lowercase();
    // Firefox tells Windows only a number made of its folder
    if l == "308046b0af4a39cb" {
        return "Firefox".into();
    }
    for (k, v) in [("msedge", "Edge"), ("chrome", "Chrome"), ("firefox", "Firefox"), ("opera", "Opera"), ("yandex", "Яндекс Браузер"), ("spotify", "Spotify"), ("brave", "Brave")] {
        if l.contains(k) {
            return v.into();
        }
    }
    id.rsplit(['\\', '!']).next().unwrap_or("").trim_end_matches(".exe").to_string()
}

/// Runs `f` on its own thread; None if it fails or takes longer than 2 s.
fn off<T: Send + 'static>(f: impl FnOnce() -> windows::core::Result<T> + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(2)).ok()?.ok()
}

/// The player that sounds now; when none does, the one Windows calls current (a paused video stays
/// "current" for a while after a song started elsewhere).
fn session() -> windows::core::Result<Session> {
    let m = Manager::RequestAsync()?.get()?;
    let current = m.GetCurrentSession();
    let plays = |s: &Session| s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|p| p == Status::Playing);
    if current.as_ref().is_ok_and(plays) {
        return current;
    }
    m.GetSessions()?.into_iter().find(plays).map_or(current, Ok)
}

/// Where it is now, in 100 ns: browsers tell the place only when it changes (play, pause, seek),
/// so while it plays the time since then is added.
fn position(tl: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionTimelineProperties, playing: bool) -> windows::core::Result<i64> {
    let at = tl.Position()?.Duration;
    if !playing {
        return Ok(at);
    }
    // both counted from 1601 in 100 ns
    let told = tl.LastUpdatedTime()?.UniversalTime;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64 / 100).unwrap_or(0) + 116_444_736_000_000_000;
    let end = tl.EndTime()?.Duration;
    let p = at + (now - told).clamp(0, 24 * 3600 * 10_000_000);
    Ok(if end > 0 { p.min(end) } else { p })
}

/// What plays (or stands paused) now; None when nothing does.
pub fn now() -> Option<Now> {
    off(|| {
        let s = session()?;
        let props = s.TryGetMediaPropertiesAsync()?.get()?;
        let status = s.GetPlaybackInfo()?.PlaybackStatus()?;
        let tl = s.GetTimelineProperties()?;
        let secs = |t: i64| (t.max(0) / 10_000_000) as u32;
        let playing = status == Status::Playing;
        Ok(Now {
            title: props.Title()?.to_string(),
            artist: props.Artist()?.to_string(),
            app: s.SourceAppUserModelId()?.to_string(),
            playing,
            position: secs(position(&tl, playing)?),
            length: secs(tl.EndTime()?.Duration),
        })
    })
    .filter(|n| !n.title.trim().is_empty())
}

/// Everything that plays now is paused: a new video or song is about to start, and two at once are
/// a mess. true: something was playing.
pub fn hush() -> bool {
    // a blind check: the player that sounds is the user's own
    if crate::native::dry() {
        return false;
    }
    off(|| {
        let mut any = false;
        for s in Manager::RequestAsync()?.get()?.GetSessions()? {
            if s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing {
                any |= s.TryPauseAsync()?.get()?;
            }
        }
        Ok(any)
    })
    .unwrap_or(false)
}

/// Done through Windows; false: nothing plays there or the player does not take it (then the
/// caller falls back to the media keys).
pub fn act(a: Act) -> bool {
    // a blind check: the player that sounds is the user's own
    if crate::native::dry() {
        return false;
    }
    off(move || {
        let s = session()?;
        let ok = match a {
            Act::Toggle => s.TryTogglePlayPauseAsync()?.get()?,
            Act::Play => s.TryPlayAsync()?.get()?,
            Act::Pause => s.TryPauseAsync()?.get()?,
            Act::Next => s.TrySkipNextAsync()?.get()?,
            Act::Prev => s.TrySkipPreviousAsync()?.get()?,
            Act::SeekBy(_) | Act::SeekTo(_) => {
                let tl = s.GetTimelineProperties()?;
                let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
                let now = position(&tl, playing)?;
                let end = tl.EndTime()?.Duration;
                let to = match a {
                    Act::SeekBy(d) => now + d as i64 * 10_000_000,
                    Act::SeekTo(t) => t as i64 * 10_000_000,
                    _ => now,
                };
                let to = if end > 0 { to.clamp(0, end - 10_000_000) } else { to.max(0) };
                s.TryChangePlaybackPositionAsync(to)?.get()?
            }
        };
        Ok(ok)
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_plays() {
        let n = Now { title: "Miura".into(), artist: "Bato".into(), app: "MSEdge".into(), playing: true, position: 65, length: 192 };
        assert_eq!(n.say(), "Bato — Miura · 1:05 из 3:12 · Edge");
        let n = Now { title: "Bato - Miura (Official Video)".into(), artist: "Bato".into(), app: "Spotify.exe".into(), playing: false, ..Default::default() };
        assert_eq!(n.say(), "Bato - Miura (Official Video) · на паузе · Spotify");
    }
}

#[cfg(test)]
mod live {
    use super::*;

    fn edge(url: &str) -> std::process::Child {
        crate::study::close_test_edge();
        // Chrome in an empty folder of its own: signed in nowhere, and unlike Edge InPrivate it
        // tells Windows the title and the time
        let dir = std::env::temp_dir().join("nortex-quiz-edge-chrome");
        let chrome = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Google\Chrome\Application\chrome.exe");
        std::process::Command::new(chrome)
            .args(["--disable-sync", "--no-first-run", "--no-default-browser-check", "--new-window", "--mute-audio", "--autoplay-policy=no-user-gesture-required", "--window-size=1100,800", "--window-position=80,60"])
            .arg(format!("--user-data-dir={}", dir.display()))
            .arg(url)
            .spawn()
            .unwrap()
    }

    fn wait_now(secs: u64, want: impl Fn(&Now) -> bool) -> Option<Now> {
        for _ in 0..secs * 2 {
            if let Some(n) = now().filter(|n| n.app.to_lowercase().contains("chrome") && want(n)) {
                return Some(n);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        now()
    }

    /// YouTube and SoundCloud in a muted Edge: "что играет", pause, play, seek.
    /// `cargo test music_live -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn music_live() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        // YouTube: the first video found, as "включи песню" does
        let page = ureq::get("https://www.youtube.com/results?search_query=bato+miura").call().unwrap().into_string().unwrap();
        let id = page.split("\"videoRenderer\":{\"videoId\":\"").nth(1).unwrap()[..11].to_string();
        let mut child = edge(&format!("https://www.youtube.com/watch?v={id}"));
        // a fresh profile: YouTube reloads the page once (themeRefresh) — after that it stays
        let _ = wait_now(15, |n| n.playing && n.length > 0);
        std::thread::sleep(Duration::from_secs(6));
        let yt = wait_now(15, |n| n.playing && n.length > 0);
        println!("YouTube: {:?}", yt.as_ref().map(|n| n.say()));
        assert!(act(Act::Pause));
        let paused = wait_now(3, |n| !n.playing);
        println!("  pause → playing = {:?}", paused.as_ref().map(|n| n.playing));
        // as the command does it: through Windows, or by YouTube's keys
        println!("  windows seek: {}", act(Act::SeekTo(60)));
        std::thread::sleep(Duration::from_millis(800));
        println!("  after windows seek: {:?}", now().map(|n| n.position));
        println!("  {:?}", crate::command::media(Act::SeekTo(60)));
        std::thread::sleep(Duration::from_millis(800));
        println!("  after command seek: {:?}, window in front: «{}»", now().map(|n| n.position), crate::wintext::title(crate::screen::foreground()));
        println!("  {:?}", crate::command::media(Act::Play));
        let at = wait_now(4, |n| n.playing && n.position >= 55);
        println!("  seek 1:00 + play → {:?}", at.as_ref().map(|n| (n.playing, n.position)));
        let _ = child.kill();
        // SoundCloud: the first track, and its Play button pressed
        let url = crate::command::sc_track("bato miura").expect("no SoundCloud track");
        println!("SoundCloud track: {url}");
        child = edge(&url);
        std::thread::sleep(Duration::from_secs(3));
        crate::command::sc_start();
        let sc = wait_now(10, |n| n.playing);
        println!("SoundCloud: {:?}", sc.as_ref().map(|n| n.say()));
        assert!(act(Act::Pause));
        let sc_paused = wait_now(3, |n| !n.playing);
        let _ = child.kill();
        crate::study::close_test_edge();
        assert!(yt.is_some_and(|n| n.playing));
        assert!(paused.is_some_and(|n| !n.playing));
        assert!(at.is_some_and(|n| n.playing && n.position >= 55));
        assert!(sc.is_some_and(|n| n.playing));
        assert!(sc_paused.is_some_and(|n| !n.playing));
    }
}

#[cfg(test)]
mod live_play {
    use super::*;

    /// A browser in an empty folder of its own, muted: Chrome, or Firefox with a fresh profile.
    pub fn open(firefox: bool, url: &str) -> std::process::Child {
        crate::study::close_test_edge();
        let dir = std::env::temp_dir().join(if firefox { "nortex-quiz-edge-firefox" } else { "nortex-quiz-edge-chrome" });
        if firefox {
            let _ = std::fs::create_dir_all(&dir);
            // silent, and no first-run pages
            let _ = std::fs::write(dir.join("user.js"), "user_pref(\"media.volume_scale\", \"0.0\");\nuser_pref(\"browser.shell.checkDefaultBrowser\", false);\nuser_pref(\"datareporting.policy.firstRunURL\", \"\");\nuser_pref(\"browser.aboutwelcome.enabled\", false);\nuser_pref(\"trailhead.firstrun.didSeeAboutWelcome\", true);\n");
            std::process::Command::new(r"C:\Program Files\Mozilla Firefox\firefox.exe")
                .args(["-no-remote", "-new-instance", "-width", "1100", "-height", "800", "-profile"])
                .arg(&dir)
                .arg(url)
                .spawn()
                .unwrap()
        } else {
            let chrome = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Google\Chrome\Application\chrome.exe");
            std::process::Command::new(chrome)
                .args(["--disable-sync", "--no-first-run", "--no-default-browser-check", "--new-window", "--mute-audio", "--window-size=1100,800", "--window-position=80,60"])
                .arg(format!("--user-data-dir={}", dir.display()))
                .arg(url)
                .spawn()
                .unwrap()
        }
    }

    /// "Пуск" on a SoundCloud track page with nothing started (Windows does not know it yet):
    /// it must really play. `cargo test play_now_live -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn play_now_live() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let url = crate::command::sc_track("bato debo").expect("no track");
        let mut child = open(false, &url);
        std::thread::sleep(Duration::from_secs(8));
        let t = std::time::Instant::now();
        let res = crate::command::play_now();
        println!("play_now → {res:?} in {} ms", t.elapsed().as_millis());
        let _ = act(Act::Pause);
        let _ = child.kill();
        crate::study::close_test_edge();
        assert!(res.is_ok());
    }
}

#[cfg(test)]
pub(crate) mod test_browser {
    pub use super::live_play::open;
}
