//! Only in builds with `--features lab` (never in a release or a test copy given to anybody): a door
//! for checks. A made-up microphone (WAV files instead of the real one), a phrase as if it was
//! recognised, the voice key, and what is really on the screen now. One JSON answer per line, on
//! 127.0.0.1 only.

use super::{command, hwnd_of, native, study, system, with_app, App, EarState, VoiceRun};
use slint::ComponentHandle;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the made-up microphone will hear next (16 kHz mono); silence when it is empty.
pub static MIC: Mutex<VecDeque<i16>> = Mutex::new(VecDeque::new());
/// What the speakers play meanwhile, sample by sample with `MIC`.
pub static REF: Mutex<VecDeque<i16>> = Mutex::new(VecDeque::new());
/// The speakers play something (as `system::output_recent` would notice).
pub static PLAYING: AtomicBool = AtomicBool::new(false);
/// The voice key is held, as Windows would see it (`key lost`: let go, but no event about it came).
pub static KEY: AtomicBool = AtomicBool::new(false);
/// Recognition hangs for so many milliseconds before it answers.
pub static SLOW: AtomicU64 = AtomicU64::new(0);

/// Several copies at once: only the one at the main port is on the screen and may press anything.
pub fn dry() -> bool {
    std::env::var("NORTEX_LAB_PORT").is_ok_and(|p| p != "8790")
}

/// The window is not of the checks: the script marks its own browsers (`SetProp`), everything else is
/// the user's, and there nothing is typed or clicked.
pub fn strange(h: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetPropW, GetWindowThreadProcessId, GA_ROOT};
    unsafe {
        let root = GetAncestor(HWND(h as _), GA_ROOT);
        let mut pid = 0;
        GetWindowThreadProcessId(root, Some(&mut pid));
        pid != std::process::id() && GetPropW(root, windows::core::w!("nortex-lab")).0.is_null()
    }
}

/// The next 50 ms of the made-up microphone, a quiet room when nothing is played into it.
pub fn mic_piece(n: usize) -> Vec<i16> {
    static SEED: AtomicU64 = AtomicU64::new(1);
    let mut q = MIC.lock().unwrap();
    (0..n)
        .map(|_| {
            let r = SEED.fetch_add(1, SeqCst).wrapping_mul(6364136223846793005) >> 48;
            q.pop_front().unwrap_or(((r % 41) as i16) - 20)
        })
        .collect()
}

pub fn ref_piece(n: usize) -> Vec<i16> {
    let mut q = REF.lock().unwrap();
    (0..n).map(|_| q.pop_front().unwrap_or(0)).collect()
}

pub fn wav_samples(path: &str) -> Option<Vec<i16>> {
    let b = std::fs::read(path).ok()?;
    let at = b.windows(4).position(|w| w == b"data")? + 8;
    Some(b.get(at..)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
}

/// NORTEX_LAB_BROWSER: the browser's path and its arguments, one per line; the address goes last.
pub fn open_page(url: &str) -> bool {
    let spec = std::env::var("NORTEX_LAB_BROWSER").unwrap_or_default();
    let mut parts = spec.lines();
    let Some(exe) = parts.next().filter(|e| !e.is_empty()) else { return false };
    std::process::Command::new(exe).args(parts).arg(url).spawn().is_ok()
}

fn window(name: &str, w: &slint::Window, spots: Option<&[(i32, i32, i32, i32)]>) -> serde_json::Value {
    let h = hwnd_of(w);
    let on = w.is_visible();
    serde_json::json!({
        "name": name,
        "visible": on,
        "hwnd": h,
        "rect": h.and_then(native::window_rect).map(|r| vec![r.0 as i64, r.1 as i64, r.2 as i64, r.3 as i64]),
        "exstyle": h.map(|h| format!("{:X}", native::ex_style(h))),
        "really": h.map(native::really_visible),
        "above": h.filter(|_| on).map(|h| native::windows_over(h, spots)),
    })
}

fn state(a: &App) -> serde_json::Value {
    let mut wins = vec![window("chat", a.ui().window(), None)];
    if let Some(w) = &a.ear_dot {
        wins.push(window("mascot", w.window(), None));
    }
    if let Some(w) = &a.pill {
        wins.push(window("card", w.window(), None));
    }
    if let Some(w) = &a.ink_win {
        let spots: Vec<_> = a.ink_area.iter().flat_map(|r| a.ink.iter().filter_map(|d| super::ink::drawing_box(d, r))).collect();
        wins.push(window("ink", w.window(), Some(&spots)));
    }
    if let Some(w) = &a.ink_clear {
        wins.push(window("clear-all", w.window(), None));
    }
    for w in &a.ink_closes {
        wins.push(window("cross", w.window(), None));
    }
    if let Some(w) = &a.labels_win {
        wins.push(window("labels", w.window(), None));
    }
    if let Some(w) = &a.task_win {
        wins.push(window("task", w.window(), None));
    }
    let (text, st, heard) = &a.last_card;
    serde_json::json!({
        "voice": a.voice.as_ref().map(|v| serde_json::json!({"transcribing": v.transcribing, "ms": v.started.elapsed().as_millis() as u64, "by_key": v.by_key})),
        "voice_id": a.voice_id,
        "phase": format!("{:?}", a.facts().phase()),
        "guard": a.guard_timer.running(),
        "ear": a.ear.as_ref().map(|e| match e.state { EarState::Learning { .. } => "learning", EarState::Waiting(_) => "waiting", EarState::Request(..) => "request", EarState::Open => "open" }),
        "named": a.facts().named,
        "speaking": a.ear.as_ref().map(|e| e.cut.speaking()),
        "ear_busy": a.ear_busy.is_some(),
        "card": {"text": text, "state": st, "heard": heard},
        "confirm": a.confirm.is_some(),
        "asked": a.asked.is_some(),
        "chain": a.chain_active(),
        "study": study::running(),
        "ink": a.ink.len(),
        "labels": a.labels.is_some(),
        "timers": a.timers.len(),
        "task": a.task_bg.is_some(),
        "gaming": command::GAMING.load(SeqCst),
        "volume": system::volume(),
        "mic_left": MIC.lock().map(|q| q.len()).unwrap_or(0),
        "windows": wins,
    })
}

fn cloak_own() {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId};
    unsafe extern "system" fn each(h: HWND, me: LPARAM) -> BOOL {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid as isize == me.0 {
                let on = BOOL(1);
                let _ = DwmSetWindowAttribute(h, DWMWA_CLOAK, &on as *const _ as *const _, 4);
            }
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(std::process::id() as isize));
    }
}

fn plan(json: &str) -> serde_json::Value {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return serde_json::json!({"error": "json"}) };
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let (said, title, exe, focused) = (s("said"), s("title"), s("exe"), s("focused"));
    let unaddressed = v["unaddressed"].as_bool() == Some(true);
    let t0 = Instant::now();
    let done = |how: &str, what: String| serde_json::json!({"how": how, "cmds": what, "ms": t0.elapsed().as_millis() as u64});
    let role = |r: &str| ["button", "link", "field", "tab", "item", "check", "menu"].into_iter().find(|k| *k == r).unwrap_or("button");
    let elems: Vec<super::screen::Elem> = v["elems"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, e)| super::screen::Elem { name: e[1].as_str().unwrap_or("").into(), role: role(e[0].as_str().unwrap_or("")), x: 100, y: 40 + i as i32 * 30, w: 80, h: 24, on: None, more: String::new() })
        .collect();
    if command::is_wrong(&said) {
        return done("слова", "WRONG".into());
    }
    if study::is_stop_word(&said) && !unaddressed && command::parse_all(&said).is_none() {
        return done("слова", "STOP".into());
    }
    if command::is_drop(&said) {
        return done("слова", "STOP".into());
    }
    if command::is_screen_task(&said) {
        return done("слова", "SCREEN".into());
    }
    let ready = command::parse_all(&said).filter(|c| !command::unheard(c)).or_else(|| if unaddressed { None } else { command::here(&said, &title) }).or_else(|| command::parse_all(&said));
    // no such program, no such video on the page: the AI
    let real = |c: &command::Cmd| match c {
        command::Cmd::Open(n) | command::Cmd::Focus(n) | command::Cmd::Close(n) => command::known(n),
        command::Cmd::Pick(how) => super::quick::choose(&elems, how).is_some(),
        _ => true,
    };
    if let Some(c) = ready.filter(|c| c.len() > 1 || real(&c[0])) {
        let what = match c.as_slice() {
            [command::Cmd::Pick(how)] => format!("[ClickAt {{ name: {:?} }}]", super::quick::choose(&elems, how).map(|e| e.name.as_str()).unwrap_or("")),
            _ => format!("{c:?}"),
        };
        return done("готовая", what);
    }
    if unaddressed && !command::looks_addressed(&said) {
        return done("слова", "IGNORE".into());
    }
    let scr = command::Screen { title: &title, exe: &exe, focused: &focused, elems: &elems, drawn: "" };
    let prompt = command::ai_prompt(&said, None, unaddressed, "", &scr);
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = slint::invoke_from_event_loop(move || with_app(move |a| drop(tx.send(a.cfg.clone()))));
    let Ok(cfg) = rx.recv_timeout(Duration::from_secs(5)) else { return serde_json::json!({"error": "busy"}) };
    let reply = match super::llm::ask_agent(&cfg, prompt, Vec::new()) {
        Ok(r) => r,
        Err(e) => return serde_json::json!({"error": e}),
    };
    let cmds = command::from_ai_all(&reply, &elems).map(|mut c| {
        command::steam_in_app(&mut c, &said);
        let mut c = command::ask_before_enter(c, &elems, &focused, None).0;
        if unaddressed {
            command::for_room(&mut c);
        }
        c
    });
    let mut what = match &cmds {
        Some(c) if matches!(c.as_slice(), [command::Cmd::Ignore]) => "IGNORE".to_string(),
        Some(c) if matches!(c.as_slice(), [command::Cmd::OnScreen]) => "SCREEN".into(),
        Some(c) if matches!(c.as_slice(), [command::Cmd::Wrong]) => "WRONG".into(),
        Some(c) => format!("{c:?}"),
        None if command::is_unknown_action(&reply) => format!("UNKNOWN {reply}"),
        None => "QUESTION".into(),
    };
    if command::ai_more(&reply) {
        what += " MORE";
    }
    let mut r = done("нейросеть", what);
    r["reply"] = reply.into();
    r
}

/// A phrase as if the microphone heard it and it was recognised so.
fn say(a: &mut App, text: String) {
    a.voice_id += 1;
    let id = a.voice_id;
    a.voice = Some(VoiceRun { rec: None, started: Instant::now(), popup: true, by_key: false, command: true, selection: Default::default(), transcribing: true, id });
    a.voice_done(id, Ok(text));
}

fn on_ui(f: impl FnOnce(&mut App) -> serde_json::Value + Send + 'static) -> serde_json::Value {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = slint::invoke_from_event_loop(move || {
        with_app(move |a| {
            let _ = tx.send(f(a));
        })
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| serde_json::json!({"error": "the window thread does not answer"}))
}

fn ok() -> serde_json::Value {
    serde_json::json!({"ok": true})
}

fn answer(line: &str) -> serde_json::Value {
    let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim().to_string();
    match cmd {
        "state" => on_ui(|a| state(a)),
        // the elements of the window in front, and what plays
        "elems" => {
            let e = super::screen::elements(super::screen::foreground());
            serde_json::json!(e.iter().map(|e| serde_json::json!([e.role, e.name, e.x, e.y, e.more, e.on])).collect::<Vec<_>>())
        }
        // is the keyboard in a field, and which field "в поле" means; how long each took
        "field" => {
            let t = Instant::now();
            let f = super::screen::focused().map(|e| e.name);
            let ms = t.elapsed().as_millis() as u64;
            let e = super::screen::elements(super::screen::foreground());
            let to = super::screen::field_for(&e, "поле", "").map(|(e, _)| (e.name.clone(), e.w, e.h));
            serde_json::json!({"focused": f, "ms": ms, "field": to, "ms2": t.elapsed().as_millis() as u64 - ms, "n": e.len()})
        }
        "tabs" => serde_json::json!(super::tabs::list()),
        "media" => super::media::now().map_or(serde_json::json!(null), |n| serde_json::json!({"title": n.title, "playing": n.playing, "app": n.app, "pos": n.position, "len": n.length, "text": n.say()})),
        "say" => on_ui(move |a| {
            say(a, rest);
            ok()
        }),
        "key" => on_ui(move |a| {
            KEY.store(rest == "down", SeqCst);
            if rest == "lost" {
                return ok();
            }
            let k = match rest.as_str() {
                "down" => command::Key::Down,
                "up" => command::Key::Up,
                "tap" => command::Key::Tap,
                "study" => command::Key::Study,
                _ => command::Key::Abort,
            };
            a.command_key(k);
            ok()
        }),
        "esc" => on_ui(|a| {
            a.esc_step();
            ok()
        }),
        "mic" => match wav_samples(&rest) {
            Some(s) => {
                let secs = s.len() as f32 / 16000.0;
                MIC.lock().unwrap().extend(s);
                serde_json::json!({"ok": true, "seconds": secs})
            }
            None => serde_json::json!({"error": "no such sound"}),
        },
        // the microphone and the speakers together: "a.wav|b.wav"
        // what would be done for a phrase at a made-up window, nothing carried out:
        // {"said","title","exe","focused","elems":[["link","…"],…],"unaddressed":false}
        "plan" => plan(&rest),
        "both" => match rest.split_once('|').map(|(m, r)| (wav_samples(m.trim()), wav_samples(r.trim()))) {
            Some((Some(m), Some(mut r))) => {
                r.resize(m.len(), 0);
                let secs = m.len() as f32 / 16000.0;
                let (mut mic, mut refs) = (MIC.lock().unwrap(), REF.lock().unwrap());
                mic.extend(m);
                refs.extend(r);
                serde_json::json!({"ok": true, "seconds": secs})
            }
            _ => serde_json::json!({"error": "no such sound"}),
        },
        // the real speakers' copy (nothing is played by this)
        "loopback" => {
            let (secs, rms, alive) = super::echo::probe(rest.parse().unwrap_or(3));
            serde_json::json!({"seconds": secs, "rms": rms, "alive": alive})
        }
        "hush" => {
            MIC.lock().unwrap().clear();
            REF.lock().unwrap().clear();
            ok()
        }
        "playing" => {
            PLAYING.store(rest == "1", SeqCst);
            ok()
        }
        "slow" => {
            SLOW.store(rest.parse().unwrap_or(0), SeqCst);
            ok()
        }
        "ink" => on_ui(|a| {
            let (x, y) = native::cursor_pos();
            let area = App::screen_at(x, y);
            let at = area.to_canvas(x, y);
            a.ink_add(area, super::ink::mark(&area, at, "Здесь"));
            ok()
        }),
        "drawing" => on_ui(move |a| {
            let (x, y) = native::cursor_pos();
            let area = App::screen_at(x, y);
            match super::ink::from_ai(&rest, (1366.0, 768.0)) {
                Some((d, _)) => {
                    a.ink_add(area, d);
                    ok()
                }
                None => serde_json::json!({"error": "nothing drawn"}),
            }
        }),
        "quit" => {
            let _ = slint::invoke_from_event_loop(|| {
                let _ = slint::quit_event_loop();
            });
            ok()
        }
        _ => serde_json::json!({"error": "unknown"}),
    }
}

pub fn serve() {
    let port: u16 = std::env::var("NORTEX_LAB_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8790);
    std::thread::spawn(move || {
        let Ok(l) = std::net::TcpListener::bind(("127.0.0.1", port)) else { return super::log_err("lab: the port is taken") };
        // several copies at once: only the main one is seen, the rest work with their windows hidden
        // (cloaked: open for the program, not on the screen and not under the mouse)
        if port != 8790 {
            std::thread::spawn(|| loop {
                cloak_own();
                std::thread::sleep(Duration::from_millis(40));
            });
        }
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let Ok(mut out) = s.try_clone() else { return };
                for line in BufReader::new(s).lines().map_while(Result::ok) {
                    let r = answer(line.trim_start_matches('\u{feff}').trim());
                    if out.write_all(format!("{r}\n").as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
}
