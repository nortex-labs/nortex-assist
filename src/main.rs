#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod attach;
mod changelog;
mod clip;
mod config;
mod crypto;
mod history;
mod i18n;
mod llm;
mod logging;
mod md;
mod native;
mod ocr;
mod update;
mod wintext;
mod voice;
mod wake;
mod command;
mod phrases;
mod screen;
mod system;
mod claudewatch;
mod pics;
mod ink;
mod memory;
mod files;
mod flow;
mod study;
mod media;
mod name;
mod proof;
mod quick;
mod tabs;
mod local_stt;

#[cfg(debug_assertions)]
mod demo;
mod echo;
#[cfg(feature = "lab")]
mod lab;

use config::{Config, Hotkeys, Provider, Rect, ACCENTS, HK_ASK, HK_CHAT, HK_NOTE, HK_RETRY, HK_SHOT, HK_SMART, HK_VOICE, SHOT_MODES};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use history::History;
use llm::{Request, Turn};
use logging::log_err;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

slint::include_modules!();

/// The voice card's text at zoom 1 (ui/main.slint, VoicePill), and how far it may go.
const CARD_FONT: f32 = 14.0;
const ZOOM_MIN: f32 = 0.6;
const ZOOM_MAX: f32 = 6.0;
const MAX_SHOTS: usize = 4;
/// The chat window: one width, the height follows what is in it, down to this (logical px).
const CHAT_W: f32 = 380.0;
const CHAT_MAX_H: f32 = 480.0;
const BLUR_GRACE: Duration = Duration::from_millis(400);
const OVERLAY_TIMEOUT: Duration = Duration::from_secs(20);
const TOAST_TIME: Duration = Duration::from_millis(4000);
/// Alt+E brings the last dialog back if it is younger than this; otherwise a fresh one starts.
const CHAT_KEEP: Duration = Duration::from_secs(15 * 60);
/// How long a smart Alt+Q waits for the app to copy the selection before taking a screenshot.
const SMART_COPY_WAIT: Duration = Duration::from_millis(450);
const CLASSIC_COPY_WAIT: Duration = Duration::from_millis(2000);
/// Hotkey ids that are not settings slots.
const SLOT_UNINSTALL: usize = 99;
const SLOT_ESCAPE: usize = 98;

// A saved model that is not in this list shows up as "own model" with its id filled in.
const GEMINI_IDS: [&str; 4] = ["gemini-3.5-flash-lite", "gemini-3.8-flash", "gemini-3.1-pro-preview", "gemini-2.5-flash"];
const GEMINI_LABELS: [&str; 4] = ["Gemini 3.5 Flash-Lite · быстрая", "Gemini 3.8 Flash · умнее", "Gemini 3.1 Pro · самая умная", "Gemini 2.5 Flash · запасная"];

/// One question and its answer in the dialog on screen.
#[derive(Default)]
struct Answer {
    text: String,
    /// what was sent (to ask again); None for answers opened from the history
    req: Option<Request>,
    is_error: bool,
    /// the question as remembered in the dialog for the model
    record_q: Option<String>,
    /// what was asked, shown in the chip above the answer
    question: String,
    /// the pictures sent with the question, small
    shots: Vec<Image>,
    /// small grey line under the answer ("Gemini answered ...")
    note: String,
    /// a button under an error: "other-key", "mic", "settings"
    action: String,
    open: bool,
    waiting: bool,
    /// names of the attached files, shown under the question
    files: String,
    /// asked with a button under the answer ("Объясни"...): the history names it after the dialog's question
    quick: bool,
    /// the history entry of this answer: "another answer" replaces it instead of adding a second one
    hist_id: Option<i64>,
    /// the list of web pages under the answer is open
    sources_open: bool,
    /// the pictures, once they are found
    pics: Option<Vec<PicItem>>,
    /// 1 liked, -1 not
    rate: i8,
    /// just asked: its bubble pops in
    fresh: bool,
}

/// What the mascot says in the chat, with up to two buttons; the first that applies is shown.
#[derive(Clone, Copy, PartialEq)]
enum Notice {
    None,
    Update,
    News,
    /// the one-key mode, offered once to those who come from 1.3
    Keys,
}

/// Files of a request as one short line: "q1.txt, notes.md and 3 more".
fn files_line(files: &[llm::Attachment]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = files.iter().take(3).map(|f| f.name.rsplit(['\\', '/']).next().unwrap_or(&f.name)).collect();
    let list = names.join(", ");
    if files.len() > 3 {
        i18n::trf("{names} и ещё {n}", &[("names", &list), ("n", &(files.len() - 3).to_string())])
    } else {
        list
    }
}

/// A saved question as people read it: "[скриншот]" (the form kept in the history) becomes "Снимок экрана".
fn pretty_question(q: &str) -> String {
    let re = regex::Regex::new(r"^\[(?:скриншот|screenshot)(?: x(\d+))?\]").unwrap();
    match re.captures(q) {
        Some(c) => {
            let name = match c.get(1) {
                Some(n) => i18n::trf("Снимки экрана ({n})", &[("n", n.as_str())]),
                None => i18n::tr("Снимок экрана"),
            };
            format!("{name}{}", &q[c.get(0).unwrap().end()..])
        }
        None => q.to_string(),
    }
}

struct DragState {
    cursor: (i32, i32),
    rect: Rect,
}

#[derive(Clone)]
enum Composer {
    Free,
    Selection(String),
    /// "Спросить про всё окно": its caption and its whole text
    Window(String, String),
    /// screenshots live in `pending` like pasted images, so they get thumbnails
    Shot,
    FollowUp,
}

/// A voice recording in progress (or being turned into text).
struct VoiceRun {
    rec: Option<voice::Recorder>,
    started: Instant,
    /// true: the window was closed, the pill shows the recording and the question is sent at once
    popup: bool,
    /// started by holding the voice key (released = done); false: the microphone button
    by_key: bool,
    /// the right Shift: what was said is a command first, a question only if it is not one
    command: bool,
    /// text selected in the other app when the key was pressed (the speech becomes a note to it)
    selection: Arc<Mutex<Option<String>>>,
    transcribing: bool,
    id: u64,
}

/// What "верни обратно" puts back.
#[derive(Clone, Debug)]
enum Change {
    Zoom(f32),
    Color(String),
    Place((i8, i8)),
    Volume(u8),
    Typed(usize),
}

/// What the two buttons of the card do.
enum CardButtons {
    None,
    /// a test being solved waits: «Продолжить» / «Стоп»
    Pause,
    /// a click to confirm (handing a test in): yes / no
    Do(command::Cmd, String),
    /// a chain of actions paused: «Продолжить» / «Стоп»
    Chain,
}

/// A request of several parts, each planned by what the screen shows after the one before.
#[derive(Clone)]
struct Goal {
    said: String,
    /// done and seen to have worked, in words
    done: Vec<String>,
    rounds: u32,
    since: Instant,
    /// the AI asked to see the screen after these steps
    more: bool,
    /// what was tried at what screen: the same again means going in circles
    tried: Vec<u64>,
    /// a text written and not sent yet: false, a message to somebody
    wrote: Option<bool>,
}

const GOAL_ROUNDS: u32 = 8;
const GOAL_SECS: u64 = 150;

struct App {
    ui: slint::Weak<MainWindow>,
    cfg: Config,
    store: Arc<crypto::Store>,
    history: History,

    turns: Vec<Answer>,
    feed: Rc<VecModel<FeedItem>>,
    status: String,
    last_activity: Instant,
    req_id: u64,
    /// id of the request whose answer is still awaited (0: none); the worker thread stops when it changes
    live_req: Arc<AtomicU64>,
    busy: bool,
    in_flight: Option<(Request, Option<String>)>,
    update: Option<update::Release>,
    update_dismissed: bool,
    updating: bool,
    update_error: String,
    notice: Notice,
    /// the saved talks listed in the history and in the empty window (their ids)
    hist_ids: Vec<i64>,
    hist_sel: Option<i64>,
    copied_gen: u64,
    ask_gen: u64,
    /// read by the background update thread
    auto_update: Arc<AtomicBool>,
    chat: Vec<Turn>,
    composer: Option<Composer>,
    pending: Vec<(String, Image)>,
    /// text files and folders attached with the paperclip: (chip label, is a folder, files)
    attached: Vec<(String, bool, Vec<llm::Attachment>)>,
    /// the file dialog is open: the window must not hide because it lost focus
    dialog_open: Arc<AtomicBool>,
    uninstall_left: u32,
    uninstall_timer: Timer,
    /// after the next screenshot the question is sent at once (smart Alt+Q)
    shot_auto: bool,

    visible: bool,
    overlay_view: bool,
    auto_hide: Option<Instant>,
    last_hide: Instant,
    /// housekeeping timer (blur-hide, auto-hide, geometry saving): runs only while the window is visible
    tick_timer: Timer,
    ticks: u32,
    placed: bool,
    pinned: bool,
    hist_open: bool,
    shown_at: Instant,
    drag: Option<DragState>,
    snip_token: Arc<AtomicU64>,
    /// own area picker while it is open, with the full screenshot it shows and (token, was_visible)
    picker: Option<SnipWindow>,
    picker_src: Option<(u32, u32, Vec<u8>)>,
    /// where the picker's monitor is on the screen
    picker_at: (i32, i32),
    picker_ctx: (u64, bool),
    /// the window that was in front when Alt+W opened the area picker: "Спросить про всё окно"
    win_target: Option<(isize, String)>,
    toast_gen: u64,
    save_gen: u64,
    tray: Option<tray_icon::TrayIcon>,
    dark: bool,

    hot_mgr: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    hot_ids: HashMap<u32, usize>,
    /// slots whose key could not be registered (another program has it)
    hot_failed: Vec<usize>,
    /// a game is on the whole screen: the hotkeys are given back to it
    keys_off_for_game: bool,
    game_checks: u32,
    esc_hotkey: Option<HotKey>,

    // settings
    key_check_id: u64,
    key_edit_gen: u64,
    /// keys that passed the check this session (failures are not remembered: the network may be back)
    key_checks: HashMap<String, bool>,
    /// the models of the own service, from its last check
    custom_models: Vec<String>,
    /// the settings wait for a new key combination: the hotkeys are switched off meanwhile
    capturing: bool,
    /// a problem with the combination just pressed, shown under that key's row
    key_note: Option<(usize, String)>,
    smart_explain: bool,
    /// "check on the web" next to the field: every question is looked up before answering
    web_check: bool,
    /// the update strip shows "updated to X" with "what's new"
    news_pending: bool,
    /// the window has had the keyboard focus since it was shown
    had_focus: bool,

    // voice
    voice: Option<VoiceRun>,
    voice_id: u64,
    /// waiting for the assistant's name (switched by a tap on the right Shift)
    ear: Option<Ear>,
    ear_timer: Timer,
    /// every 2 s: is a game on the whole screen?
    game_timer: Timer,
    /// the icon by the clock: the state it shows and its size step (see `dot_apply`)
    tray_look: (i32, u8),
    menu_win: Option<MenuWindow>,
    /// the last thing went well: the dot is green for a moment
    done_at: Option<Instant>,
    /// watches over the rules of `flow` while anything is going on or shown
    guard_timer: Timer,
    /// the voice key is up by Windows' word, but its release has not come: since when
    key_up: Option<Instant>,
    /// "Думаю…" is on the card: since when nothing new was heard of the work
    work_since: Option<Instant>,
    /// something of ours stays covered however often it is raised: then raised less often
    raise_tries: u32,
    /// the card on the screen tells of the background task, not of the last phrase
    card_task: bool,
    /// a request being thought over when the key was pressed: its voice_id and its card
    interrupted: Option<(u64, String)>,
    /// another program puts its window over ours again and again: since the last time, looked at more often
    contested: Option<Instant>,
    /// counts the phrases said to the assistant; the one the drawings and the numbers came from
    phrase: u64,
    ink_by: u64,
    labels_by: u64,
    /// about the last recording: was there a voice in it, how long the key was held (ms)
    rec_note: (bool, u64),
    /// the newest drawing has room for the mascot by it; it is new: drawn stroke by stroke
    ink_guide: bool,
    ink_fresh: bool,
    /// the last thing done by voice (what was asked, what was done, when): a correction refers to it
    last_action: Option<(String, String, Instant)>,
    /// how many letters were typed by voice last, and when: "сотри" takes them back
    last_typed: Option<(usize, Instant)>,
    /// a button's place is being looked up again before the next step presses it
    /// asked "да или нет?" about this command (what was said, when)
    confirm: Option<(command::Cmd, String, Instant)>,
    /// what the two buttons on the card do now
    card_buttons: CardButtons,
    /// a phrase heard without the key is being turned into words: the "N" shows it (no window)
    ear_busy: Option<Instant>,
    /// the chain of actions under way: its number (a stop or a new request makes the old timers idle)
    chain_id: u64,
    /// a request carried out part by part: the AI looks at the screen after each
    goal: Option<Goal>,
    /// the steps left for after the "да", and whether it was said for the step to come
    after_yes: Vec<command::Cmd>,
    sure: usize,
    /// what the last step says once it is seen to have worked
    note: Option<String>,
    /// the chain is one ready phrase: an unknown program then goes to the AI
    chain_list: bool,
    /// a chain stopped because the user took the mouse: what is left of it
    chain_paused: Option<(Vec<command::Cmd>, String)>,
    /// "не то": what was asked and done, until the user says what was meant
    correcting: Option<(String, Instant)>,
    /// the last phrase came with the key held: surely said to the assistant
    voice_by_key: bool,
    /// what the voice did last ("повтори")
    /// the last voice commands and when: "ещё / повтори" repeats them only for a while
    last_cmds: Vec<command::Cmd>,
    last_cmds_at: Option<Instant>,
    /// running timers: id, when it rings, what to remind of
    timers: Vec<(u64, Instant, String)>,
    /// what a timer does when it rings, by its number
    later: std::collections::HashMap<u64, Vec<command::Cmd>>,
    timer_seq: u64,
    /// numbers on the clickable things of a window (and when they were put up)
    labels: Option<(Vec<screen::Elem>, Instant)>,
    labels_win: Option<LabelsOverlay>,
    labels_seq: u64,
    /// what the user asked to remember, and how the card looks
    memory: memory::Memory,
    /// the last minutes of the voice conversation
    recent: memory::Recent,
    /// the phrase being worked on: shown on the card above what is done about it
    live_heard: Option<(String, Instant)>,
    card_pinned: bool,
    /// the card's last text, its state and the phrase above it ("покажи ещё раз", a pinned card)
    last_card: (String, i32, String),
    /// drawings over the screen, the screen they are on, their window
    ink: Vec<ink::Drawing>,
    ink_area: Option<ink::Area>,
    ink_win: Option<InkOverlay>,
    /// a cross in the corner of every drawing
    ink_closes: Vec<InkClose>,
    ink_clear: Option<InkClear>,
    ink_seq: u64,
    /// the last ring: where "нажми туда" clicks, and what is there
    mark_at: Option<(i32, i32, String)>,
    /// the session of the background task
    task_id: Option<String>,
    /// a task Claude Code does in the background: what was said; the files it wrote
    task_bg: Option<String>,
    /// files made or opened by voice lately, the newest first ("открой его")
    files: Vec<std::path::PathBuf>,
    /// the last change of the assistant's own, for "верни обратно"
    undo: Option<(Change, Instant)>,
    /// a question was put to the user: the next phrase is most likely the answer
    asked: Option<Instant>,
    /// watching for a click on the ring ("вот тут жми"): it goes then
    mark_timer: Timer,
    mark_down: bool,
    wake_setup: Option<WakeSetup>,
    /// counts the answer cards, so an old timer does not close a newer one
    card_id: u64,
    voice_timer: Timer,
    pill: Option<VoicePill>,
}

thread_local! {
    /// tray menu entries, kept to retitle them when the language changes
    static TRAY_ITEMS: RefCell<Option<(MenuItem, MenuItem, MenuItem)>> = const { RefCell::new(None) };
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&mut App) + 'static) {
    let rc = APP.with(|a| a.borrow().clone());
    if let Some(rc) = rc {
        match rc.try_borrow_mut() {
            Ok(mut app) => f(&mut app),
            // busy with something that runs Windows' own loop inside: a moment later, never dropped —
            // the result of a phrase used to disappear here, and "Думаю…" stayed for ever
            Err(_) => Timer::single_shot(Duration::from_millis(20), move || with_app(f)),
        }
    }
}

/// The same, when the answer is needed at once: None while the app is busy.
fn ask_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    let rc = APP.with(|a| a.borrow().clone())?;
    let mut app = rc.try_borrow_mut().ok()?;
    Some(f(&mut app))
}

fn record_turn(chat: &mut Vec<Turn>, q: &str, a: &str) {
    let n = chat.len();
    if n >= 2 && chat[n - 1].model && !chat[n - 2].model && chat[n - 2].text == q {
        chat[n - 1].text = a.to_string();
    } else {
        chat.push(Turn { model: false, text: q.to_string() });
        chat.push(Turn { model: true, text: a.to_string() });
    }
    if chat.len() > 20 {
        let extra = chat.len() - 20;
        chat.drain(..extra);
    }
}

/// "1 файл", "3 файла", "12 файлов"
fn files_word(n: usize) -> String {
    if i18n::is_en() {
        return format!("{n} {}", if n == 1 { "file" } else { "files" });
    }
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => "файлов",
        (1, _) => "файл",
        (2..=4, _) => "файла",
        _ => "файлов",
    };
    format!("{n} {word}")
}

/// The first paragraph is highlighted as the answer itself; a long one is cut after its first
/// sentence, so that only that sentence is highlighted and the rest reads as usual.
fn lead_split(mut blocks: Vec<md::Block>) -> (Vec<md::Block>, bool) {
    let Some(first) = blocks.first() else { return (blocks, false) };
    if first.kind != md::Kind::Para {
        return (blocks, false);
    }
    if first.text.chars().count() <= 160 {
        return (blocks, true);
    }
    let text = first.text.clone();
    let cut = text
        .char_indices()
        .filter(|(i, c)| matches!(c, '.' | '!' | '?') && text[i + c.len_utf8()..].starts_with(|n: char| n == ' ' || n == '\n'))
        .map(|(i, c)| i + c.len_utf8())
        .find(|&i| text[..i].chars().count() >= 20);
    match cut {
        Some(i) if text[..i].chars().count() <= 220 && i < text.len() => {
            let rest = text[i..].trim().to_string();
            blocks[0].text = text[..i].trim().to_string();
            blocks.insert(1, md::Block { kind: md::Kind::Para, text: rest, label: String::new() });
            (blocks, true)
        }
        // one very long sentence: not highlighted at all
        _ => (blocks, false),
    }
}

/// Where the line goes between the answer itself (with its formula) and the rest; None: too short to divide.
fn line_at(blocks: &[BlockItem]) -> Option<usize> {
    let formula = md::Kind::Formula as i32;
    let keep = 1 + blocks.iter().skip(1).take_while(|b| b.kind == formula).count();
    let rest = blocks.get(keep..)?;
    let letters: usize = rest.iter().map(|b| b.text.chars().count()).sum();
    (letters > 60 || rest.len() > 1 || rest.iter().any(|b| b.kind == md::Kind::Code as i32)).then_some(keep)
}

/// "поверх окон · 70 % · текст 110 %": what the own mode sets, in a few words.
fn mode_desc(m: &config::ModeSet) -> String {
    let mut parts = vec![if m.overlay_mode { i18n::tr("поверх окон") } else { i18n::tr("обычное окно") }];
    parts.push(format!("{} %", (m.opacity * 100.0).round() as i32));
    if m.text_scale != 100 {
        parts.push(i18n::trf("текст {n} %", &[("n", &m.text_scale.to_string())]));
    }
    match m.theme.as_str() {
        "dark" => parts.push(i18n::tr("тёмная")),
        "light" => parts.push(i18n::tr("светлая")),
        _ => {}
    }
    parts.join(" · ")
}

/// A window caption without the program's name ("Статья — Mozilla Firefox" → "Статья"), at most 40 letters.
fn short_title(t: &str) -> String {
    const APP_WORDS: [&str; 18] = [
        "Edge", "Chrome", "Firefox", "InPrivate", "Opera", "Brave", "Yandex", "Яндекс", "Notepad", "Блокнот",
        "Word", "Excel", "PowerPoint", "Acrobat", "Профиль", "Личный", "Profile", "Personal",
    ];
    let mut t = t.trim().replace('\u{200b}', "");
    for round in 0..4 {
        // the last " — tail" or ": tail"; a dash tail goes always the first time, the rest only
        // when it names a program or a browser profile
        let cut = [" — ", " - ", " – ", ": "]
            .iter()
            .filter_map(|sep| t.rfind(sep).map(|i| (i, sep.len(), *sep == ": ")))
            .max_by_key(|(i, _, _)| *i);
        let Some((i, len, colon)) = cut else { break };
        let tail = &t[i + len..];
        let names_app = APP_WORDS.iter().any(|w| tail.contains(w));
        if i == 0 || tail.chars().count() > 40 || !(names_app || (round == 0 && !colon)) {
            break;
        }
        t.truncate(i);
    }
    let t = t.trim();
    if t.chars().count() > 40 { t.chars().take(39).collect::<String>() + "…" } else { t.to_string() }
}

fn make_image(w: u32, h: u32, rgba: &[u8]) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba, w, h))
}

/// The icon by the clock, 32×32: the program's own, with a small dot while it listens; a big dot while
/// it hears, works (the accent) or has just finished (green). `step` 0–3 makes the big one grow.
fn tray_icon(state: i32, step: u8, tint: (u8, u8, u8)) -> Result<tray_icon::Icon, String> {
    static LOGO: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let logo = LOGO.get_or_init(|| {
        let i = image::load_from_memory(include_bytes!("../ui/icon.png")).expect("embedded icon decodes");
        image::imageops::resize(&i.to_rgba8(), 32, 32, image::imageops::FilterType::Lanczos3).into_raw()
    });
    let mut px = if state <= 1 { logo.clone() } else { vec![0; 32 * 32 * 4] };
    let mut disc = |cx: f32, cy: f32, r: f32, (cr, cg, cb): (u8, u8, u8)| {
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i % 32) as f32 + 0.5 - cx, (i / 32) as f32 + 0.5 - cy);
            // a soft edge one pixel wide
            let a = (r + 0.5 - (x * x + y * y).sqrt()).clamp(0.0, 1.0);
            for (v, c) in p.iter_mut().zip([cr, cg, cb, 255]) {
                *v = (*v as f32 * (1.0 - a) + c as f32 * a).round() as u8;
            }
        }
    };
    match state {
        0 => {}
        1 => {
            disc(24.0, 24.0, 8.0, (20, 20, 26));
            disc(24.0, 24.0, 6.0, (235, 235, 245));
        }
        4 => disc(16.0, 16.0, 12.0, (65, 208, 122)),
        _ => disc(16.0, 16.0, 9.0 + step as f32 * 2.0, tint),
    }
    tray_icon::Icon::from_rgba(px, 32, 32).map_err(|e| e.to_string())
}

/// One-line, length-limited form of a question for the chip above the answer.
fn question_line(q: &str) -> String {
    let flat = q.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 160 { flat.chars().take(160).collect::<String>() + "…" } else { flat }
}

fn hwnd_of(w: &slint::Window) -> Option<isize> {
    match w.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// The user's own accent colour, with dark or white ink depending on how light it is.
fn set_custom_theme(theme: &Theme, (r, g, b): (u8, u8, u8)) {
    theme.set_custom_accent(slint::Color::from_rgb_u8(r, g, b));
    let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
    theme.set_custom_ink(if lum > 150.0 { slint::Color::from_rgb_u8(0x15, 0x15, 0x18) } else { slint::Color::from_rgb_u8(0xff, 0xff, 0xff) });
}

/// Hue in degrees, saturation and value 0..1 (the palette's coordinates).
fn rgb_to_hsv((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

/// "сегодня, 14:05", "вчера, 09:30", "28.10, 18:00" or "28.10.2025".
fn when_text(ms: i64) -> String {
    use chrono::Datelike;
    let Some(d) = chrono::DateTime::from_timestamp_millis(ms) else { return String::new() };
    let d = d.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let day = d.date_naive();
    let hm = d.format("%H:%M");
    if day == today {
        i18n::trf("сегодня, {hm}", &[("hm", &hm.to_string())])
    } else if Some(day) == today.pred_opt() {
        i18n::trf("вчера, {hm}", &[("hm", &hm.to_string())])
    } else if day.year() == today.year() {
        d.format("%d.%m, %H:%M").to_string()
    } else {
        d.format("%d.%m.%Y").to_string()
    }
}

/// "14:05", "вчера", "28.10": next to a talk in the empty window.
fn short_when(ms: i64) -> String {
    let Some(d) = chrono::DateTime::from_timestamp_millis(ms) else { return String::new() };
    let d = d.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    if d.date_naive() == today {
        d.format("%H:%M").to_string()
    } else if Some(d.date_naive()) == today.pred_opt() {
        i18n::tr("вчера")
    } else {
        d.format("%d.%m").to_string()
    }
}

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("")
}

fn clamp_rect(r: Rect, wa: (i32, i32, i32, i32)) -> Rect {
    let w = r.w.min(wa.2.max(1) as u32).max(1);
    let h = r.h.min(wa.3.max(1) as u32).max(1);
    let x = r.x.min(wa.0 + wa.2 - w as i32).max(wa.0);
    let y = r.y.min(wa.1 + wa.3 - h as i32).max(wa.1);
    Rect { x, y, w, h }
}

/// Maps the text of a Slint key event to a global-hotkey key name.
fn key_name(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    // Russian layout letters map to the physical QWERTY keys.
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    let lc = c.to_lowercase().next().unwrap_or(c);
    let c = RU.chars().position(|r| r == lc).and_then(|i| EN.chars().nth(i)).unwrap_or(c);
    let named = match c as u32 {
        0x7f => Some("Delete"),
        0x08 => Some("Backspace"),
        0x09 => Some("Tab"),
        0x0a | 0x0d => Some("Enter"),
        0x20 => Some("Space"),
        0xF700 => Some("Up"),
        0xF701 => Some("Down"),
        0xF702 => Some("Left"),
        0xF703 => Some("Right"),
        0xF727 => Some("Insert"),
        0xF729 => Some("Home"),
        0xF72B => Some("End"),
        0xF72C => Some("PageUp"),
        0xF72D => Some("PageDown"),
        _ => None,
    };
    if let Some(n) = named {
        return Some(n.to_string());
    }
    if (0xF704..=0xF71B).contains(&(c as u32)) {
        return Some(format!("F{}", c as u32 - 0xF703));
    }
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase().to_string());
    }
    if "`-=,./;'[]".contains(c) {
        return Some(c.to_string());
    }
    None
}

/// "Alt+Q" → ["Alt", "Q"]; keypad keys read "Num 5".
fn key_caps(accel: &str) -> ModelRc<SharedString> {
    let caps: Vec<SharedString> = accel
        .split('+')
        .filter(|p| !p.is_empty())
        .map(|p| {
            if let Some(d) = p.strip_prefix("Numpad") {
                format!("Num {d}").into()
            } else if p == "Super" {
                "Win".into()
            } else if p == "Space" && !i18n::is_en() {
                "Пробел".into()
            } else {
                p.into()
            }
        })
        .collect();
    ModelRc::new(VecModel::from(caps))
}

/// What a hotkey slot does, as the settings call it.
fn slot_label(slot: usize, smart: bool) -> String {
    i18n::tr(match slot {
        HK_SMART => "Выделенное или экран",
        HK_ASK => "Выделенный текст",
        HK_SHOT => "Скриншот",
        HK_CHAT if smart => "Открыть чат",
        HK_CHAT => "Чат",
        HK_VOICE => "Голос — зажми",
        HK_NOTE => "Спросить с пометкой",
        _ => "Повторить запрос",
    })
}

fn is_f_key(k: &str) -> bool {
    k.len() > 1 && k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit())
}

/// A single key without Ctrl/Alt/Shift/Win that also types something (a letter, digit, space...).
fn types_text(accel: &str) -> bool {
    !accel.contains('+') && !is_f_key(accel) && !accel.starts_with("Numpad")
}

impl App {
    fn ui(&self) -> MainWindow {
        self.ui.upgrade().expect("main window is alive")
    }

    fn hwnd(&self) -> Option<isize> {
        let ui = self.ui.upgrade()?;
        hwnd_of(ui.window())
    }

    fn window_rect(&self) -> Rect {
        let (x, y, w, h) = self.hwnd().and_then(native::window_rect).unwrap_or((0, 0, 0, 0));
        Rect { x, y, w, h }
    }

    fn apply_rect(&self, r: Rect) {
        if let Some(h) = self.hwnd() {
            native::set_window_rect(h, r.x, r.y, r.w, r.h);
        }
    }

    // ---------- window ----------

    /// Shows the regular, focus-taking window.
    fn show_window(&mut self) {
        self.present(false);
    }

    /// Shows the compact "on top" window: it never takes focus and lets clicks through.
    fn show_overlay(&mut self) {
        self.present(true);
    }

    fn present(&mut self, overlay: bool) {
        if overlay {
            // the compact window shows the answer only: no settings or history behind it
            if self.ui().get_settings_open() {
                self.close_settings();
            }
            self.hide_hist();
        }
        let ui = self.ui();
        self.shown_at = Instant::now();
        self.had_focus = false;
        self.follow_windows_theme();
        llm::warm_chat(&self.cfg);
        let mode_changed = self.overlay_view != overlay;
        self.overlay_view = overlay;
        ui.set_overlay_view(overlay);
        if !self.visible {
            // fade in: start from transparent, switch on a moment later so the change animates
            ui.set_appear_on(false);
            let weak = self.ui.clone();
            Timer::single_shot(Duration::from_millis(20), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_appear_on(true);
                }
            });
        }
        let _ = ui.show();
        if !self.tick_timer.running() {
            self.tick_timer.start(TimerMode::Repeated, Duration::from_millis(120), || with_app(move |a| a.tick()));
        }
        self.apply_window_mode(overlay);
        self.apply_alpha();
        if !self.visible {
            self.visible = true;
            if self.placed {
                self.place_window();
            } else {
                // Right after the first show() Slint still assumes a scale factor of 1.0 and only
                // learns the real one once the event loop has run, so physical sizes set now would
                // be rescaled. Keep the window invisible and place it a moment later.
                self.placed = true;
                ui.set_win_opacity(0.0);
                Timer::single_shot(Duration::from_millis(80), || with_app(move |a| a.place_window()));
            }
        } else if mode_changed || overlay {
            self.place_window();
        }
        if !overlay && self.news_pending && self.cfg.seen_version != update::VERSION {
            self.cfg.seen_version = update::VERSION.into();
            self.save_now();
        }
        if overlay {
            self.auto_hide = Some(Instant::now() + OVERLAY_TIMEOUT);
        } else {
            self.auto_hide = None;
            self.force_focus();
            for ms in [40u64, 250, 600] {
                Timer::single_shot(Duration::from_millis(ms), || with_app(move |a| a.force_focus_if_lost()));
            }
        }
    }

    /// Overlay: no activation, mouse passes through. Regular: normal interactive window.
    fn apply_window_mode(&self, overlay: bool) {
        let ui = self.ui();
        if let Some(h) = self.hwnd() {
            native::set_no_activate(h, overlay);
            native::block_menu_mode(h);
        }
        ui.window().with_winit_window(|w| {
            let _ = w.set_cursor_hittest(!overlay);
        });
    }

    fn place_window(&mut self) {
        let ui = self.ui();
        if self.overlay_view {
            ui.set_ov_font(self.cfg.overlay_font() as f32);
            ui.set_ov_visible(self.cfg.overlay_visible());
            self.overlay_ink();
            self.fit_overlay();
            ui.set_win_opacity(1.0);
            return;
        }
        let wa = native::work_area(self.hwnd());
        ui.set_max_h(CHAT_MAX_H.min(wa.3 as f32 / ui.window().scale_factor() - 32.0));
        self.fit_window();
        ui.set_win_opacity(1.0);
    }

    /// As big as what is in it (`want-w`, `want-h`), growing down from where the user put it. Low on the
    /// screen it moves up for as long as it has to; its place is remembered only when it is dragged.
    fn fit_window(&self) {
        if self.overlay_view || !self.visible {
            return;
        }
        let ui = self.ui();
        let scale = ui.window().scale_factor();
        let a = self.anchor();
        let (w, h) = ((ui.get_want_w() * scale).round() as u32, (ui.get_want_h() * scale).ceil() as u32);
        // the settings are wider: around the same middle
        let x = a.x - (w as i32 - (CHAT_W * scale).round() as i32) / 2;
        let r = clamp_rect(Rect { x, y: a.y, w, h }, native::work_area_at(a.x, a.y));
        if self.window_rect() != r {
            self.apply_rect(r);
        }
    }

    /// The list of services: shown under its button while `menu-open`, over the other windows.
    fn menu_sync(&mut self) {
        let ui = self.ui();
        if !ui.get_menu_open() || !self.visible || self.overlay_view {
            if let Some(m) = &self.menu_win {
                let _ = m.hide();
            }
            return;
        }
        if self.menu_win.is_none() {
            let Ok(m) = MenuWindow::new() else { return log_err("menu window") };
            m.on_picked(|i| {
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(move |a| {
                        a.ui().set_menu_open(false);
                        a.menu_sync();
                        a.model_row_picked(i.max(0) as usize)
                    })
                });
            });
            m.on_mode_picked(|i| {
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(move |a| {
                        a.ui().set_menu_open(false);
                        a.menu_sync();
                        a.ui().invoke_mode_picked(i)
                    })
                });
            });
            self.menu_win = Some(m);
        }
        let Some(m) = &self.menu_win else { return };
        let t = m.global::<Theme>();
        t.set_dark(self.dark);
        set_custom_theme(&t, self.cfg.custom_rgb());
        t.set_accent_name(self.cfg.accent().into());
        m.set_rows(ui.get_model_rows());
        m.set_current(ui.get_provider_index());
        m.set_mode(ui.get_mode_index());
        let scale = ui.window().scale_factor();
        let r = self.window_rect();
        let wa = native::work_area_at(r.x, r.y);
        let (w, h) = ((216.0 * scale).round() as i32, (m.get_want_h() * scale).ceil() as i32);
        let x = r.x + (ui.get_menu_x() * scale) as i32;
        // above the button when there is no room under it
        let below = r.y + (32.0 * scale) as i32;
        let y = if below + h > wa.1 + wa.3 { (r.y - h).max(wa.1) } else { below };
        m.window().set_position(slint::PhysicalPosition::new(x, y));
        let _ = m.show();
        match hwnd_of(m.window()) {
            Some(hw) => {
                native::overlay_style(hw, false);
                native::set_window_rect(hw, x, y, w as u32, h as u32);
                native::raise(hw);
                // the chat keeps the keyboard (Esc closes the list)
                self.force_focus_if_lost();
            }
            // shown for the first time: Windows has no window for it yet
            None => Timer::single_shot(Duration::from_millis(25), || with_app(move |a| a.menu_sync())),
        }
    }

    /// The list of services has the focus: it is still our window.
    fn menu_focused(&self) -> bool {
        self.menu_win.as_ref().filter(|m| m.window().is_visible()).and_then(|m| hwnd_of(m.window())).is_some_and(|h| h == native::foreground())
    }

    /// The place chosen by the user.
    fn anchor(&self) -> Rect {
        let d = self.default_rect();
        self.cfg.chat_at.map_or(d, |(x, y)| Rect { x, y, ..d })
    }

    /// Where the window opens when it has never been moved: in the middle, near the top.
    fn default_rect(&self) -> Rect {
        let scale = self.ui().window().scale_factor();
        let wa = native::work_area(self.hwnd());
        let (w, h) = ((CHAT_W * scale).round() as u32, (105.0 * scale) as u32);
        Rect { x: wa.0 + (wa.2 - w as i32) / 2, y: wa.1 + wa.3 / 8, w, h }
    }

    /// The overlay opens at the top left corner of the regular chat window (wherever the user
    /// left it) and is exactly as big as its text: it grows right and down while the answer streams in.
    fn fit_overlay(&self) {
        if !self.overlay_view || !self.visible {
            return;
        }
        let ui = self.ui();
        let scale = ui.window().scale_factor();
        let anchor = self.anchor();
        let wa = native::work_area_at(anchor.x, anchor.y);
        let (w, h) = ((ui.get_ov_want_w() * scale).ceil() as u32, (ui.get_ov_want_h() * scale).ceil() as u32);
        let r = clamp_rect(Rect { x: anchor.x, y: anchor.y, w, h }, wa);
        if self.window_rect() != r {
            self.apply_rect(r);
        }
    }

    /// Light letters over a dark page, dark ones over a light page.
    fn overlay_ink(&self) {
        let anchor = self.anchor();
        let now = self.window_rect();
        let (w, h) = (now.w.clamp(60, 700), now.h.clamp(24, 200));
        if let Some(dark) = native::screen_is_dark(anchor.x, anchor.y, w as i32, h as i32) {
            self.ui().set_ov_on_dark(dark);
        }
    }

    fn set_overlay_visible(&mut self, pct: f32) {
        let v = (pct.round() / 100.0).clamp(0.2, 1.0);
        if self.cfg.overlay_visible() == v {
            return;
        }
        self.cfg.overlay_visible = Some(v);
        self.ui().set_ov_visible(v);
        self.save_soon();
    }

    fn apply_tray(&self) {
        if let Some(t) = &self.tray {
            if let Err(e) = t.set_visible(!self.cfg.hide_tray) {
                log_err(&format!("tray: {e}"));
            }
        }
    }

    /// The opacity setting is applied to the window as a whole (see native::set_window_alpha).
    fn apply_alpha(&self) {
        if let Some(h) = self.hwnd() {
            native::set_window_alpha(h, if self.overlay_view { 1.0 } else { self.cfg.opacity() });
        }
    }

    /// Light or dark from the setting, or from Windows ("Как в Windows"); applied to every window.
    fn apply_theme(&mut self) {
        let dark = self.cfg.dark();
        self.dark = dark;
        let ui = self.ui();
        ui.global::<Theme>().set_dark(dark);
        ui.invoke_sync_palette();
        if let Some(p) = &self.pill {
            p.global::<Theme>().set_dark(dark);
        }
        if let Some(w) = &self.picker {
            w.global::<Theme>().set_dark(dark);
        }
    }

    /// "Как в Windows": picks up a change of the Windows colour mode.
    fn follow_windows_theme(&mut self) {
        if self.cfg.theme_mode() == "system" && native::windows_dark() != self.dark {
            self.apply_theme();
        }
    }

    fn set_opacity(&mut self, pct: f32) {
        let v = (pct.round() / 100.0).clamp(config::MIN_OPACITY, 1.0);
        if self.cfg.opacity == Some(v) {
            return;
        }
        self.cfg.opacity = Some(v);
        self.apply_alpha();
        self.save_soon();
    }

    /// Saves the settings once the user stops dragging a slider or typing, not on every step.
    fn save_soon(&mut self) {
        self.save_gen += 1;
        let gen = self.save_gen;
        Timer::single_shot(Duration::from_millis(400), move || {
            with_app(move |a| {
                if a.save_gen == gen {
                    a.save_now();
                }
            })
        });
    }

    fn save_now(&mut self) {
        if !config::save(&self.store, &self.cfg) {
            self.ui().set_settings_note(i18n::tr("Не удалось сохранить настройки. Проверь доступ к папке данных.").into());
        }
        self.refresh_mode();
    }

    /// Which mode the current look is, for the switch in the title bar and in the settings.
    fn refresh_mode(&self) {
        let ui = self.ui();
        ui.set_mode_index(self.cfg.mode_index());
        ui.set_own_saved(self.cfg.own_mode.is_some());
        self.refresh_model();
        ui.set_own_desc(self.cfg.own_mode.as_ref().map(mode_desc).unwrap_or_default().into());
    }

    /// A mode picked in the title bar or in the settings: applied at once.
    fn pick_mode(&mut self, i: i32) {
        match i {
            0 => {
                self.cfg.overlay_mode = false;
                self.cfg.opacity = Some(1.0);
            }
            1 => {
                self.cfg.overlay_mode = true;
                self.cfg.opacity = Some(1.0);
                self.cfg.overlay_visible = None;
            }
            _ => {
                let Some(m) = self.cfg.own_mode.clone() else {
                    // nothing saved yet: the current look becomes "Свой"
                    return self.save_own_mode();
                };
                self.cfg.overlay_mode = m.overlay_mode;
                self.cfg.opacity = Some(m.opacity.clamp(config::MIN_OPACITY, 1.0));
                if config::OVERLAY_FONTS.contains(&m.overlay_font) {
                    self.cfg.overlay_font = Some(m.overlay_font);
                }
                if config::TEXT_SCALES.contains(&m.text_scale) {
                    self.cfg.text_scale = Some(m.text_scale);
                }
                if m.overlay_visible.is_some() {
                    self.cfg.overlay_visible = m.overlay_visible;
                }
                self.cfg.theme = m.theme.clone();
            }
        }
        self.apply_alpha();
        self.apply_theme();
        let ui = self.ui();
        ui.set_overlay_mode(self.cfg.overlay_mode);
        ui.set_opacity_pct((self.cfg.opacity() * 100.0).round());
        ui.set_ov_visible_pct((self.cfg.overlay_visible() * 100.0).round());
        ui.set_overlay_font_index(self.cfg.overlay_font_index() as i32);
        ui.set_text_scale(self.cfg.text_scale() as f32 / 100.0);
        ui.set_text_scale_index(config::TEXT_SCALES.iter().position(|&x| x == self.cfg.text_scale()).unwrap_or(1) as i32);
        ui.set_theme_index(match self.cfg.theme_mode() {
            "dark" => 1,
            "light" => 2,
            _ => 0,
        });
        self.save_now();
        self.render();
    }

    /// "Запомнить как «Свой»": the current look is kept as the own mode.
    fn save_own_mode(&mut self) {
        self.cfg.own_mode = Some(self.cfg.mode_set());
        self.save_now();
        self.note_card(3, &i18n::tr("Запомнено как режим «Свой»"));
    }

    /// A colour from the palette: becomes the accent, and the HEX field shows it.
    fn custom_color_picked(&mut self, c: slint::Color) {
        let rgb = (c.red(), c.green(), c.blue());
        self.ui().set_custom_text(config::hex_color(rgb).into());
        self.use_custom(rgb);
    }

    /// Typed into the HEX/RGB field: applied as soon as it reads as a colour.
    fn custom_text_edited(&mut self, text: &str) {
        let Some(rgb) = config::parse_color(text) else { return };
        let ui = self.ui();
        let (h, s, v) = rgb_to_hsv(rgb);
        if s > 0.0 && v > 0.0 {
            ui.set_custom_h(h); // grey has no hue: the strip keeps its place
        }
        if v > 0.0 {
            ui.set_custom_s(s);
        }
        ui.set_custom_v(v);
        self.use_custom(rgb);
    }

    fn use_custom(&mut self, rgb: (u8, u8, u8)) {
        self.cfg.accent_custom = config::hex_color(rgb);
        self.cfg.accent = "custom".into();
        let ui = self.ui();
        set_custom_theme(&ui.global::<Theme>(), rgb);
        ui.global::<Theme>().set_accent_name("custom".into());
        self.save_soon();
    }

    fn force_focus(&self) {
        #[cfg(debug_assertions)]
        if std::env::var("NORTEX_DEMO_OUT").is_ok() {
            return; // screenshot runs must not take the keyboard from the user
        }
        if let Some(h) = self.hwnd() {
            native::focus_window(h);
        }
    }

    fn force_focus_if_lost(&self) {
        if self.visible && !self.overlay_view && self.hwnd().is_some_and(|h| native::foreground() != h) {
            self.force_focus();
        }
    }

    fn is_foreground(&self) -> bool {
        self.visible && !self.overlay_view && self.hwnd().is_some_and(|h| native::foreground() == h)
    }

    fn hide_window(&mut self) {
        if self.ui().get_settings_open() {
            self.close_settings();
        }
        if self.voice.as_ref().is_some_and(|v| !v.popup) {
            self.voice_cancel();
        }
        self.hide_hist();
        self.ui().global::<Tip>().set_text("".into());
        let _ = self.ui().hide();
        self.visible = false;
        self.overlay_view = false;
        self.auto_hide = None;
        self.ui().set_menu_open(false);
        self.menu_sync();
        llm::claude_chat_spare_stop();
        self.esc_sync();
        self.last_hide = Instant::now();
        self.tick_timer.stop();
        Self::trim_memory_soon();
    }

    /// While the app only waits for a hotkey, hand its memory back to Windows.
    fn trim_memory_soon() {
        Timer::single_shot(Duration::from_secs(3), || {
            with_app(move |a| {
                if !a.visible && a.voice.is_none() {
                    native::trim_memory();
                }
            })
        });
    }

    fn drag_start(&mut self) {
        self.drag = Some(DragState { cursor: native::cursor_pos(), rect: self.window_rect() });
    }

    fn drag_move(&mut self) {
        let Some(d) = &self.drag else { return };
        let (cx, cy) = native::cursor_pos();
        let r = Rect { x: d.rect.x + cx - d.cursor.0, y: d.rect.y + cy - d.cursor.1, ..d.rect };
        // the size may have changed since the drag began
        let now = self.window_rect();
        self.apply_rect(Rect { w: now.w, h: now.h, ..r });
        let w = (CHAT_W * self.ui().window().scale_factor()).round() as u32;
        self.cfg.chat_at = Some((r.x + (now.w as i32 - w as i32) / 2, r.y));
        self.save_soon();
    }

    /// Called from a 120 ms timer: hides on focus loss.
    fn tick(&mut self) {
        if !self.visible {
            return;
        }
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks % 16 == 0 {
            self.follow_windows_theme();
        }
        if self.overlay_view {
            self.fit_overlay();
            if self.ticks % 10 == 0 {
                self.overlay_ink(); // the page under the words may have been scrolled
            }
            // the overlay never has focus, so it leaves on a timer (or when the hotkey is pressed again)
            if let Some(t) = self.auto_hide {
                if Instant::now() >= t {
                    self.hide_window();
                }
            }
            return;
        }
        let Some(h) = self.hwnd() else { return };
        if native::foreground() == h {
            self.had_focus = true;
        }
        // hides when the user goes to another window; if Windows never gave the window the focus
        // (it may refuse), it stays instead of vanishing right after it appeared
        if !self.pinned
            && self.had_focus
            && !self.dialog_open.load(Ordering::SeqCst)
            && !self.ui().get_uninstall_open()
            && self.voice.is_none()
            && self.shown_at.elapsed() > BLUR_GRACE
            && native::foreground() != h
            && !self.menu_focused()
        {
            self.hide_window();
            return;
        }
        // a pinned window stays when the user goes elsewhere, its list does not
        if self.ui().get_menu_open() && self.had_focus && native::foreground() != h && !self.menu_focused() {
            self.ui().set_menu_open(false);
            self.menu_sync();
        }
    }

    // ---------- the dialog ----------

    /// Short notice at the bottom of the window that goes away by itself.
    fn toast(&mut self, text: &str) {
        self.toast_gen += 1;
        let gen = self.toast_gen;
        self.ui().set_toast_text(text.into());
        Timer::single_shot(TOAST_TIME, move || {
            with_app(move |a| {
                if a.toast_gen == gen {
                    a.ui().set_toast_text("".into());
                }
            })
        });
    }

    /// The answer's pieces for the screen: the answer itself, a line, the rest.
    fn blocks_of(text: &str, accent: &str) -> Vec<BlockItem> {
        let (parts, lead) = lead_split(md::parse(text));
        let mut list: Vec<BlockItem> = parts
            .into_iter()
            .enumerate()
            .map(|(i, b)| {
                let plain = !matches!(b.kind, md::Kind::Code | md::Kind::Formula);
                let rich = if plain {
                    slint::StyledText::from_markdown(&md::inline_markdown(&b.text, accent)).unwrap_or_else(|_| slint::StyledText::from_plain_text(&md::plain_inline(&b.text)))
                } else {
                    slint::StyledText::default()
                };
                let txt = if b.kind == md::Kind::Heading { md::plain_inline(&b.text) } else { b.text };
                // the first paragraph is the answer itself
                let kind = if i == 0 && lead && b.kind == md::Kind::Para { 7 } else { b.kind as i32 };
                BlockItem { kind, text: txt.into(), rich, label: b.label.into() }
            })
            .collect();
        if let Some(i) = line_at(&list).filter(|_| lead) {
            list.insert(i, BlockItem { kind: 8, ..Default::default() });
        }
        list
    }

    fn feed_item(&self, t: &Answer, accent: &str) -> FeedItem {
        let text = md::without_mark(&t.text);
        let blocks = if t.is_error {
            vec![BlockItem { kind: 0, text: text.as_str().into(), rich: slint::StyledText::from_plain_text(&text), label: "".into() }]
        } else {
            Self::blocks_of(&text, accent)
        };
        let action_text = match t.action.as_str() {
            "other-key" => i18n::tr("Добавить нейросеть"),
            "mic" => i18n::tr("Открыть настройки микрофона"),
            "settings" => i18n::tr("Открыть настройки"),
            _ => String::new(),
        };
        let next: Vec<SharedString> = if t.is_error || t.waiting { Vec::new() } else { md::split_next(&t.text).1.into_iter().map(Into::into).collect() };
        // the web pages the answer was taken from (only once it is complete)
        let found = if t.is_error || t.waiting { None } else { md::split_sources(&t.text).1 };
        let sources: Vec<SourceItem> = found
            .iter()
            .flatten()
            .map(|s| SourceItem { title: if s.title.is_empty() { s.site() } else { s.title.clone() }.into(), site: s.site().into(), url: s.url.as_str().into() })
            .collect();
        // which service answered is told only when something went wrong
        let note = if t.is_error { t.note.as_str() } else { "" };
        FeedItem {
            web: found.is_some() && !(t.waiting && t.text.is_empty()),
            sources: ModelRc::new(VecModel::from(sources)),
            sources_open: t.sources_open,
            pics: ModelRc::new(VecModel::from(t.pics.clone().unwrap_or_default())),
            // told when the search is over, so that the answer does not jump twice
            pics_more: t.pics.as_ref().and_then(|_| md::split_pics(&t.text).1).map(|(_, local)| pics::google(&local)).unwrap_or_default().into(),
            next: ModelRc::new(VecModel::from(next)),
            q: question_line(&t.question).into(),
            shots: ModelRc::new(VecModel::from(t.shots.iter().map(|img| ThumbItem { img: img.clone() }).collect::<Vec<_>>())),
            files: t.files.as_str().into(),
            blocks: ModelRc::new(VecModel::from(blocks)),
            note: note.into(),
            error: t.is_error,
            action: t.action.as_str().into(),
            action_text: action_text.into(),
            open: t.open,
            preview: first_line(&md::plain(&text)).into(),
            waiting: t.waiting,
            rate: t.rate as i32,
            fresh: t.fresh,
        }
    }

    /// The newest answer is about something worth seeing: its pictures, in a second or two.
    fn find_pics(&mut self) {
        let Some(t) = self.turns.last_mut() else { return };
        t.pics = None;
        let Some((en, local)) = md::split_pics(&t.text).1.filter(|_| !t.is_error) else { return };
        let text = t.text.clone();
        std::thread::spawn(move || {
            let found = pics::find(&en, &local);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // the same answer still here: the dialog may have gone on, or a new one begun
                    let Some(t) = a.turns.iter_mut().rev().find(|t| t.text == text) else { return };
                    t.pics = Some(found.into_iter().map(|p| PicItem { title: p.title.into(), url: p.page.into(), img: make_image(p.w, p.h, &p.rgba) }).collect());
                    a.render();
                })
            });
        });
    }

    /// The accent as "#rrggbb" for the inline Markdown of the answers (links, code).
    fn accent_hex(&self) -> String {
        let c = self.ui().global::<Theme>().get_accent_text();
        format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())
    }

    /// Rebuilds the whole dialog on screen.
    fn render(&mut self) {
        let accent = self.accent_hex();
        let items: Vec<FeedItem> = self.turns.iter().map(|t| self.feed_item(t, &accent)).collect();
        self.feed.set_vec(items);
        self.after_feed_change();
    }

    /// Redraws only the newest answer (while it streams in).
    fn render_last(&mut self) {
        let Some(t) = self.turns.last() else { return self.render() };
        let accent = self.accent_hex();
        let item = self.feed_item(t, &accent);
        let n = self.feed.row_count();
        if n == self.turns.len() && n > 0 {
            self.feed.set_row_data(n - 1, item);
        } else {
            return self.render();
        }
        self.after_feed_change();
    }

    fn after_feed_change(&mut self) {
        let ui = self.ui();
        ui.set_status_text(self.status.as_str().into());
        ui.set_text_scale(self.cfg.text_scale() as f32 / 100.0);
        ui.set_web_can(llm::can_search(&self.cfg, self.cfg.provider()));
        ui.set_web_check(self.web_check);
        self.refresh_mode();
        let last = self.turns.last();
        // the "on top" window shows the newest answer as plain text
        let body = match last {
            Some(t) if !t.waiting => if t.is_error { t.text.clone() } else { md::plain(&t.text) },
            _ => self.status.clone(),
        };
        ui.set_body_text(body.into());
        ui.set_thinking(last.is_some_and(|t| t.waiting));
        self.fit_overlay();
    }

    fn set_status(&mut self, text: &str) {
        self.status = text.to_string();
        self.ui().set_status_text(text.into());
        self.after_feed_change();
    }

    fn show_status(&mut self, text: &str) {
        self.hide_hist();
        self.set_status(text);
    }

    /// "Источники" under an answer: the list of pages opens and closes.
    fn toggle_sources(&mut self, i: usize) {
        if let Some(t) = self.turns.get_mut(i) {
            t.sources_open = !t.sources_open;
            self.render();
        }
    }

    /// "Проверить в интернете" next to the field: on until clicked again.
    fn toggle_web(&mut self) {
        self.web_check = !self.web_check;
        self.ui().set_web_check(self.web_check);
        self.update_placeholder();
    }

    fn toggle_language(&mut self) {
        let en = !self.cfg.is_en();
        self.cfg.lang = if en { "en".into() } else { "ru".into() };
        self.apply_language();
        self.save_now();
    }

    fn apply_language(&mut self) {
        let en = self.cfg.is_en();
        i18n::set_en(en);
        let _ = slint::select_bundled_translation(if en { "en-US" } else { "" });
        let ui = self.ui();
        ui.set_lang_en(en);
        TRAY_ITEMS.with(|t| {
            if let Some((open, settings, quit)) = t.borrow().as_ref() {
                open.set_text(i18n::tr("Открыть"));
                settings.set_text(i18n::tr("Настройки"));
                quit.set_text(i18n::tr("Выход"));
            }
        });
        self.refresh_keys_ui();
        self.fill_news();
        self.refresh_notice();
        self.refresh_model();
        if ui.get_settings_open() {
            self.fill_settings();
        }
        if self.hist_open {
            self.refresh_history();
        }
        self.update_placeholder();
    }

    /// "Копировать" over an answer; -2 is the one open in the history.
    fn mark_copied(&mut self, i: i32) {
        self.copied_gen += 1;
        let gen = self.copied_gen;
        self.ui().set_copied(i);
        Timer::single_shot(Duration::from_millis(1400), move || {
            with_app(move |a| {
                if a.copied_gen == gen {
                    a.ui().set_copied(-1);
                }
            })
        });
    }

    fn copy_turn(&mut self, i: usize) {
        let Some(t) = self.turns.get(i) else { return };
        clip::set_text(&md::plain(&t.text));
        self.mark_copied(i as i32);
    }

    /// Like / dislike. A dislike of the newest answer asks for another one; the mark stays in the history.
    fn rate_answer(&mut self, i: usize, v: i8) {
        if self.busy {
            return;
        }
        if v < 0 && i + 1 == self.turns.len() {
            return self.retry();
        }
        let Some(t) = self.turns.get_mut(i) else { return };
        t.rate = if t.rate == v { 0 } else { v };
        if let Some(id) = t.hist_id {
            self.history.rate(id, t.rate);
        }
        self.render();
    }

    /// "Groq · Qwen" in the header, and the list of those who can answer.
    fn refresh_model(&self) {
        let ui = self.ui();
        let short = |s: &str| s.split(" · ").next().unwrap_or(s).to_string();
        let label = |p: Provider| match p {
            Provider::Gemini => {
                let i = GEMINI_IDS.iter().position(|m| *m == self.cfg.model.trim()).or(if self.cfg.model.trim().is_empty() { Some(0) } else { None });
                i.map(|i| short(GEMINI_LABELS[i]).replace("Gemini ", "Gemini · ")).unwrap_or_else(|| "Gemini".into())
            }
            Provider::Groq => "Groq · Qwen".into(),
            Provider::Claude => {
                let m = self.cfg.claude_model();
                format!("Claude · {}{}", m[..1].to_uppercase(), &m[1..])
            }
            p => self.cfg.name_of(p),
        };
        let now = self.cfg.provider();
        ui.set_model_text(label(now).into());
        ui.set_model_short(if now == Provider::Groq { label(now) } else { self.cfg.name_of(now) }.into());
        let sub = |p: Provider, ready: bool| {
            i18n::tr(match p {
                _ if !ready => "нужен ключ — нажми, чтобы добавить",
                Provider::Gemini => "лучше видит фото",
                Provider::Groq => "быстрее всех",
                Provider::Custom => "по твоему ключу",
                _ => "по подписке, без ключа",
            })
        };
        let rows: Vec<ModelRow> = [Provider::Groq, Provider::Gemini, Provider::Custom, Provider::Claude, Provider::Codex, Provider::Agy]
            .into_iter()
            .filter(|&p| p == now || if Config::is_local_cli(p) { config::CLAUDE_ON && llm::cli_installed(p) } else { p != Provider::Custom || !self.cfg.key_of(p).is_empty() })
            .map(|p| {
                let ready = !self.cfg.key_of(p).is_empty();
                ModelRow { index: p.index(), name: label(p).into(), sub: sub(p, ready).into(), ready }
            })
            .collect();
        ui.set_model_rows(ModelRc::new(VecModel::from(rows)));
    }

    /// Picked in the header's list; without a key the settings open at the key.
    fn model_row_picked(&mut self, i: usize) {
        let p = Provider::from_index(i);
        if self.cfg.provider() != p {
            self.choose_provider(p);
            self.after_feed_change();
        }
        if !self.cfg.has_key() {
            self.open_settings();
            self.settings_show("key");
        }
    }

    // ---------- uninstall ----------

    /// Opens the confirmation: the "Удалить" button becomes available after five seconds.
    fn uninstall_ask(&mut self) {
        if !self.visible || self.overlay_view {
            self.show_window();
        }
        self.uninstall_left = 5;
        let ui = self.ui();
        ui.set_uninstall_left(5);
        ui.set_uninstall_open(true);
        self.uninstall_timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
            with_app(move |a| {
                a.uninstall_left = a.uninstall_left.saturating_sub(1);
                a.ui().set_uninstall_left(a.uninstall_left as i32);
                if a.uninstall_left == 0 {
                    a.uninstall_timer.stop();
                }
            })
        });
    }

    fn uninstall_cancel(&mut self) {
        self.uninstall_timer.stop();
        self.uninstall_left = 0;
        let ui = self.ui();
        ui.set_uninstall_open(false);
        ui.set_uninstall_left(0);
    }

    fn uninstall_confirmed(&mut self) {
        if self.uninstall_left != 0 || !self.ui().get_uninstall_open() {
            return;
        }
        self.uninstall_now();
    }

    /// Removes the autostart entry and, after this process has quit, the program and its data.
    /// Alt+Shift+Delete calls it directly, without asking (kept on purpose).
    fn uninstall_now(&mut self) {
        let _ = native::set_autostart(false);
        let exe = std::env::current_exe().unwrap_or_default();
        let data = config::data_dir();
        let wait = "ping -n 3 127.0.0.1 >nul";
        let script = if update::is_installed() {
            let unins = exe.parent().map(|d| d.join("unins000.exe")).unwrap_or_default();
            format!("{wait} & \"{}\" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART & rmdir /s /q \"{}\"", unins.display(), data.display())
        } else {
            format!("{wait} & del /f /q \"{}\" & rmdir /s /q \"{}\"", exe.display(), data.display())
        };
        native::run_detached(&script);
        let _ = slint::quit_event_loop();
    }

    fn set_text_scale_index(&mut self, i: usize) {
        let scales = config::TEXT_SCALES;
        let v = scales[i.min(scales.len() - 1)];
        if self.cfg.text_scale == Some(v) {
            return;
        }
        self.cfg.text_scale = Some(v);
        let ui = self.ui();
        ui.set_text_scale(v as f32 / 100.0);
        ui.set_text_scale_index(i.min(scales.len() - 1) as i32);
        self.save_soon();
    }

    // ---------- paperclip ----------

    fn refresh_files(&self) {
        let items: Vec<FileItem> = self
            .attached
            .iter()
            .map(|(label, folder, files)| FileItem {
                name: label.as_str().into(),
                info: if *folder { format!("· {}", files_word(files.len())) } else { String::new() }.into(),
                folder: *folder,
            })
            .collect();
        self.ui().set_files(ModelRc::new(VecModel::from(items)));
    }

    fn all_files(&self) -> Vec<llm::Attachment> {
        self.attached.iter().flat_map(|(_, _, f)| f.iter().cloned()).collect()
    }

    fn take_files(&mut self) -> Vec<llm::Attachment> {
        let f = self.all_files();
        self.attached.clear();
        self.refresh_files();
        f
    }

    fn remove_file(&mut self, i: usize) {
        if i < self.attached.len() {
            self.attached.remove(i);
            self.refresh_files();
        }
    }

    /// Opens the system dialog on a helper thread (it blocks) and attaches what was picked.
    fn attach_pick(&mut self, folder: bool) {
        if self.dialog_open.swap(true, Ordering::SeqCst) {
            return;
        }
        let owner = self.hwnd().unwrap_or(0);
        let flag = self.dialog_open.clone();
        std::thread::spawn(move || {
            let picked = native::pick_paths(folder, owner);
            let _ = slint::invoke_from_event_loop(move || {
                flag.store(false, Ordering::SeqCst);
                with_app(move |a| a.files_picked(picked));
            });
        });
    }

    fn files_dropped(&mut self, path: std::path::PathBuf) {
        if self.composer.is_none() || self.ui().get_settings_open() {
            return;
        }
        self.files_picked(vec![path]);
    }

    fn files_picked(&mut self, paths: Vec<std::path::PathBuf>) {
        if let Some(h) = self.hwnd() {
            native::focus_window(h);
        }
        self.ui().invoke_focus_input();
        if paths.is_empty() {
            return;
        }
        let already = self.all_files();
        let loaded = attach::load(&paths, &already);
        for g in loaded.groups {
            self.attached.push((g.label, g.folder, g.files));
        }
        self.refresh_files();
        if !loaded.skipped.is_empty() {
            let note = i18n::trf("Пропущено: {list}", &[("list", &loaded.skipped.join("; "))]);
            self.toast(&note);
        }
    }

    fn set_busy(&mut self, on: bool) {
        self.busy = on;
        let ui = self.ui();
        ui.set_busy(on);
        // the send / stop button changes under the pointer: its old tooltip must not stay
        ui.global::<Tip>().set_text("".into());
    }

    fn focus_input_soon(&self) {
        for ms in [0u64, 60, 300] {
            let weak = self.ui.clone();
            Timer::single_shot(Duration::from_millis(ms), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_focus_input();
                }
            });
        }
    }

    fn update_placeholder(&self) {
        let ui = self.ui();
        let p = match &self.composer {
            Some(Composer::Selection(_)) => i18n::tr("Что сделать? Enter — спросить"),
            Some(Composer::Window(..)) => i18n::tr("Что сделать? Enter — перескажу коротко"),
            Some(Composer::Shot) => i18n::tr("Что сделать? Enter — решить"),
            _ if self.turns.is_empty() => i18n::tr("Задай вопрос"),
            _ => i18n::tr("Уточни ответ"),
        };
        let p = if self.web_check && llm::can_search(&self.cfg, self.cfg.provider()) && matches!(self.composer, None | Some(Composer::FollowUp)) {
            i18n::tr("Спроси — проверю в интернете")
        } else {
            p
        };
        ui.set_composer_placeholder(p.into());
    }

    /// Opens the input field in a mode; `keep` leaves pictures and files that are already attached.
    fn show_composer(&mut self, status: &str, comp: Composer, keep: bool) {
        if self.ui().get_settings_open() {
            self.close_settings();
        }
        self.hide_hist();
        let ui = self.ui();
        if !keep {
            ui.set_composer_text("".into());
            self.pending.clear();
            self.refresh_thumbs();
            self.attached.clear();
            self.refresh_files();
        }
        self.composer = Some(comp);
        ui.set_composer_on(true);
        self.update_placeholder();
        self.set_status(status);
        self.focus_input_soon();
    }

    fn refresh_thumbs(&self) {
        let items: Vec<ThumbItem> = self.pending.iter().map(|(_, img)| ThumbItem { img: img.clone() }).collect();
        self.ui().set_thumbs(ModelRc::new(VecModel::from(items)));
    }

    /// How many pictures one question may carry: Groq takes three, the others four.
    fn max_shots(&self) -> usize {
        if self.cfg.provider() == Provider::Groq { 3 } else { MAX_SHOTS }
    }

    fn take_pending(&mut self) -> Vec<String> {
        let imgs = self.pending.drain(..).map(|(b, _)| b).collect();
        self.refresh_thumbs();
        imgs
    }

    /// A fresh dialog: the old one stays in the history.
    fn new_chat(&mut self) {
        self.chat.clear();
        self.turns.clear();
        self.status.clear();
        self.render();
    }

    /// "Новый чат" in the top bar (Ctrl+N): the dialog goes to the history, the field is empty.
    fn new_chat_clicked(&mut self) {
        if self.busy || self.voice.is_some() {
            return;
        }
        self.new_chat();
        self.show_composer("", Composer::Free, false);
        self.focus_input_soon();
    }

    // ---------- asking ----------

    fn submit(&mut self, extra: String) {
        if self.busy || self.voice.is_some() {
            return;
        }
        let extra = extra.trim().to_string();
        let Some(comp) = self.composer.clone() else { return };
        match comp {
            Composer::Free | Composer::FollowUp => {
                if extra.is_empty() && self.pending.is_empty() && self.attached.is_empty() {
                    return;
                }
                self.ask_in_chat(extra, None, false);
            }
            Composer::Selection(text) => {
                let imgs = self.take_pending();
                let files = self.take_files();
                self.new_chat();
                if imgs.is_empty() {
                    let q = if extra.is_empty() { text.clone() } else { format!("{text} — {extra}") };
                    self.send(Request { text: text.clone(), extra, files, ..Default::default() }, Some(text), q, false);
                } else {
                    let combined = if extra.is_empty() { text.clone() } else { format!("{text}\n{extra}") };
                    self.send(Request { extra: combined, images: imgs, files, ..Default::default() }, Some(text.clone()), text, false);
                }
            }
            Composer::Window(title, text) => {
                let imgs = self.take_pending();
                let mut files = self.take_files();
                files.insert(0, llm::Attachment { name: title.clone(), text });
                self.new_chat();
                let q = if extra.is_empty() { llm::WINDOW_SUMMARY.to_string() } else { extra.clone() };
                let shown = if extra.is_empty() { i18n::trf("Коротко: «{title}»", &[("title", &title)]) } else { extra.clone() };
                let record = format!("[{title}] {shown}");
                if imgs.is_empty() {
                    self.send(Request { text: q, files, ..Default::default() }, Some(record), shown, false);
                } else {
                    self.send(Request { extra: q, images: imgs, files, ..Default::default() }, Some(record), shown, false);
                }
            }
            Composer::Shot => {
                if self.pending.is_empty() {
                    // every snapshot was removed: what is left is an ordinary question
                    if !extra.is_empty() || !self.attached.is_empty() {
                        self.new_chat();
                        self.ask_in_chat(extra, None, false);
                    }
                    return;
                }
                let all = self.take_pending();
                let files = self.take_files();
                self.new_chat();
                let q = if extra.is_empty() { i18n::tr("[скриншот]") } else { extra.clone() };
                let shown = if extra.is_empty() { i18n::tr("Снимок экрана") } else { extra.clone() };
                self.send(Request { extra, images: all, files, ..Default::default() }, Some(q), shown, false);
            }
        }
        self.ui().set_composer_text("".into());
    }

    /// A question in the current dialog (typed, or a button under the answer). `shown` replaces
    /// the question in the chip (the button's caption instead of its long request).
    fn ask_in_chat(&mut self, q: String, shown: Option<String>, voice: bool) {
        let imgs = self.take_pending();
        let files = self.take_files();
        let history = self.chat.clone();
        if imgs.is_empty() {
            let rq = if q.is_empty() { i18n::tr("[файлы]") } else { q.clone() };
            let show = shown.unwrap_or_else(|| rq.clone());
            self.send(Request { text: q, history, files, voice, ..Default::default() }, Some(rq), show, false);
        } else {
            let rq = if q.is_empty() { i18n::tr("[скриншот]") } else { q.clone() };
            let show = shown.unwrap_or_else(|| if q.is_empty() { i18n::tr("Снимок экрана") } else { q.clone() });
            self.send(Request { extra: q, images: imgs, history, files, voice, ..Default::default() }, Some(rq), show, false);
        }
    }

    /// A suggestion under the answer: asked as the next question of the dialog.
    fn ask_next(&mut self, q: String) {
        if self.busy || q.trim().is_empty() {
            return;
        }
        self.ask_in_chat(q.trim().to_string(), None, false);
    }

    /// "Перевести" under the answer: Russian into English, anything else into Russian.
    fn translate_answer(&mut self) {
        if self.busy || self.turns.is_empty() {
            return;
        }
        self.ask_in_chat(llm::TRANSLATE_ANSWER.to_string(), Some(i18n::tr("Перевести")), false);
        if let Some(t) = self.turns.last_mut() {
            t.quick = true;
        }
    }

    /// Sends a request; the answer is added to the dialog (or replaces the newest one: "another answer").
    fn send(&mut self, mut req: Request, record_q: Option<String>, question: String, replace_last: bool) {
        // reading or translating a picture, translating the answer: nothing to look up
        let service_task = [llm::OCR_NOTE, llm::TRANSLATE_NOTE].contains(&req.extra.as_str()) || req.text == llm::TRANSLATE_ANSWER;
        req.web = self.web_check && !service_task && llm::can_search(&self.cfg, self.cfg.provider());
        self.req_id += 1;
        let id = self.req_id;
        self.status.clear();
        self.last_activity = Instant::now();
        // older answers fold to one line, the new one is open
        for t in self.turns.iter_mut() {
            t.open = false;
        }
        let turn = Answer {
            text: String::new(),
            req: None,
            is_error: false,
            record_q: record_q.clone(),
            question,
            note: String::new(),
            action: String::new(),
            open: true,
            waiting: true,
            ..Default::default()
        };
        let mut turn = turn;
        turn.files = files_line(&req.files);
        if replace_last && !self.turns.is_empty() {
            let old = self.turns.last().unwrap();
            turn.quick = old.quick;
            turn.hist_id = old.hist_id;
            *self.turns.last_mut().unwrap() = turn;
        } else {
            turn.fresh = true;
            self.turns.push(turn);
            // only the first time it is drawn
            Timer::single_shot(Duration::from_millis(350), || {
                with_app(move |a| a.turns.iter_mut().for_each(|t| t.fresh = false))
            });
        }
        if self.turns.len() > 30 {
            self.turns.remove(0);
        }
        // the field stays: the next message is a follow-up to this answer
        if !self.overlay_view {
            self.composer = Some(Composer::FollowUp);
            self.ui().set_composer_on(true);
            self.update_placeholder();
        }
        self.render();
        self.live_req.store(id, Ordering::SeqCst);
        self.in_flight = Some((req.clone(), record_q.clone()));
        self.set_busy(true);
        let cfg = self.cfg.clone();
        let live = self.live_req.clone();
        let pictures = req.images.clone();
        if !pictures.is_empty() {
            std::thread::spawn(move || {
                let small: Vec<_> = pictures.iter().filter_map(|b| clip::small(b, 420)).collect();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(move |a| {
                        if let Some(t) = a.turns.last_mut().filter(|_| a.req_id == id) {
                            t.shots = small.iter().map(|(w, h, px)| make_image(*w, *h, px)).collect();
                            a.render();
                        }
                    })
                });
            });
        }
        std::thread::spawn(move || {
            let on_chunk = |t: &str| {
                let t = t.to_string();
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.on_chunk(id, &t)));
            };
            let result = llm::ask(&cfg, &req, &on_chunk, &|| live.load(Ordering::SeqCst) != id);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.on_done(id, req, result, record_q)));
        });
    }

    fn on_chunk(&mut self, id: u64, text: &str) {
        if id != self.req_id {
            return;
        }
        if let Some(t) = self.turns.last_mut() {
            t.text = text.to_string();
            t.waiting = false;
        }
        self.render_last();
    }

    /// Stop: drop the running request, keep whatever part of the answer already arrived.
    fn stop(&mut self) {
        if !self.busy {
            return;
        }
        self.req_id += 1; // late chunks and the final result of the old request are ignored
        self.live_req.store(0, Ordering::SeqCst);
        self.set_busy(false);
        let Some((req, record_q)) = self.in_flight.take() else { return self.render() };
        if let Some(t) = self.turns.last_mut() {
            let partial = t.text.trim().to_string();
            t.text = if partial.is_empty() { i18n::tr("Запрос остановлен.") } else { format!("{partial}{}", i18n::tr("\n\n[остановлено]")) };
            // marked as an error so that "again" simply resends it instead of treating it as a rejected answer
            t.is_error = true;
            t.waiting = false;
            t.req = Some(req);
            t.record_q = record_q;
        }
        self.render();
    }

    fn on_done(&mut self, id: u64, req: Request, result: Result<llm::Reply, String>, record_q: Option<String>) {
        if id != self.req_id {
            return;
        }
        self.in_flight = None;
        self.live_req.store(0, Ordering::SeqCst);
        self.set_busy(false);
        self.last_activity = Instant::now();
        let overlay = self.overlay_view;
        let retry_key = self.cfg.hotkeys().retry;
        let Some(t) = self.turns.last_mut() else { return };
        t.waiting = false;
        t.req = Some(req.clone());
        t.record_q = record_q.clone();
        match result {
            Ok(reply) => {
                // a button under the answer is saved as "Короче · <the dialog's question>"
                let title = if t.quick {
                    let first = self.chat.first().map(|c| c.text.clone()).unwrap_or_default();
                    format!("{} · {}", t.question, pretty_question(first_line(&first)))
                } else {
                    history::describe(&req)
                };
                t.hist_id = match t.hist_id {
                    Some(id) if self.history.replace(id, &title, &reply.text) => Some(id),
                    _ => self.history.add(self.cfg.history_on(), &title, &reply.text),
                };
                if let Some(q) = &record_q {
                    // the sources stay out of what the model sees of the dialog
                    record_turn(&mut self.chat, q, &md::split_sources(&reply.text).0);
                }
                t.text = reply.text;
                t.is_error = false;
                t.note = match reply.fallback {
                    Some(h) => {
                        let names = [("by", h.by.as_str()), ("from", h.from.as_str())];
                        i18n::trf(
                            match h.why {
                                llm::Fallback::Limit => "Ответила {by} — у {from} кончился лимит",
                                llm::Fallback::Busy => "Ответила {by} — {from} сейчас перегружена",
                                llm::Fallback::Images => "Ответила {by} — {from} берёт не больше трёх снимков",
                                llm::Fallback::Slow => "Ответила {by} — {from} не ответила вовремя",
                                llm::Fallback::Error => "Ответила {by} — у {from} ошибка",
                            },
                            &names,
                        )
                    }
                    None => String::new(),
                };
                t.action.clear();
            }
            Err(e) => {
                let (e, action) = match e.strip_suffix(llm::NEED_OTHER_KEY) {
                    Some(rest) => (rest.to_string(), "other-key"),
                    None if e.contains("API-ключ") || e.contains("API key") => (e.clone(), "settings"),
                    None => (e.clone(), ""),
                };
                let mut text = i18n::trf("Ошибка: {e}", &[("e", &e)]);
                if overlay {
                    // the overlay cannot be clicked, so point at the hotkey that resends the request
                    text.push_str(&i18n::trf("\n\n{key} — повторить запрос", &[("key", &retry_key)]));
                }
                t.text = text;
                t.is_error = true;
                t.note.clear();
                t.action = action.to_string();
            }
        }
        self.find_pics();
        self.render();
    }

    /// "Другой вариант" / "Повторить": the newest question again; a real answer counts as rejected.
    fn retry(&mut self) {
        if self.busy {
            return;
        }
        let Some(t) = self.turns.last() else { return };
        let Some(mut req) = t.req.clone() else {
            // an answer from the history: ask its question again in this dialog
            let q = t.question.clone();
            let mut history = self.chat.clone();
            history.truncate(history.len().saturating_sub(2));
            let req = Request { text: q.clone(), history, rejected: vec![md::without_mark(&t.text)], ..Default::default() };
            return self.send(req, Some(q.clone()), q, true);
        };
        if !t.is_error {
            req.rejected.push(md::without_mark(&t.text));
        }
        let keep = req.rejected.len().saturating_sub(3);
        req.rejected.drain(..keep);
        let (record_q, question) = (t.record_q.clone(), t.question.clone());
        self.send(req, record_q, question, true);
    }

    /// Hotkey: send the last request again (after a limit error, or when the answer was wrong).
    fn retry_last(&mut self) {
        let has_request = self.turns.last().is_some_and(|a| a.req.is_some() || !a.text.is_empty());
        let overlay = self.cfg.overlay_mode && !(self.visible && !self.overlay_view);
        if !has_request {
            self.show_status(&i18n::tr("Нет запроса для повтора. Сначала задай вопрос или сделай снимок."));
        } else {
            self.retry();
        }
        if overlay {
            self.show_overlay();
        } else if !self.visible {
            self.show_window();
        }
    }

    /// Esc or the close button: stop a running request or recording, otherwise hide.
    fn close_pressed(&mut self) {
        if self.ui().get_uninstall_open() {
            self.uninstall_cancel();
            return;
        }
        if self.voice.is_some() {
            self.voice_cancel();
            return;
        }
        let was_busy = self.busy;
        self.stop();
        if was_busy {
            return;
        }
        // one step at a time: the settings, the history, the answer, the window itself
        if self.ui().get_settings_open() {
            return self.close_settings();
        }
        if self.hist_open {
            return self.hide_hist();
        }
        if !self.turns.is_empty() {
            return self.new_chat_clicked();
        }
        self.hide_window();
    }

    /// Up in the empty field: what was asked last.
    fn last_question(&mut self) {
        let here = self.turns.last().map(|t| t.question.clone());
        // "[скриншот]" and the like are not words of the user
        let q = here.or_else(|| self.history.all().iter().map(|e| pretty_question(&e.q)).find(|q| !q.starts_with('[')));
        if let Some(q) = q {
            self.ui().set_composer_text(q.into());
        }
    }

    fn tray_open(&mut self) {
        if self.visible && !self.overlay_view {
            self.hide_window();
        } else if !self.visible && self.last_hide.elapsed() < Duration::from_millis(600) {
            // the click that took focus from the window already hid it: treat this click as "close"
        } else {
            self.open_chat();
        }
    }

    fn tray_settings(&mut self) {
        self.open_chat();
        if !self.ui().get_settings_open() {
            self.open_settings();
        }
    }

    // ---------- history ----------

    fn hide_hist(&mut self) {
        if !self.hist_open {
            return;
        }
        self.hist_open = false;
        self.ui().set_history_open(false);
        self.ui().set_history_blocks(ModelRc::default());
    }

    /// One line of a saved talk for the lists.
    fn hist_item(e: &history::Entry, short_time: bool) -> HistItem {
        HistItem {
            title: pretty_question(first_line(&e.q)).into(),
            sub: first_line(&md::plain(&md::without_mark(&e.a))).into(),
            when: if short_time { short_when(e.t) } else { when_text(e.t) }.into(),
            kind: if e.q.starts_with("[скриншот") || e.q.starts_with("[screenshot") { 1 } else { 0 },
            rate: e.r as i32,
            id: 0,
        }
    }

    /// The list of the history (what matches the search), and the talk shown next to it.
    fn refresh_history(&mut self) {
        let ui = self.ui();
        let query = ui.get_history_query().trim().to_lowercase();
        let found: Vec<(i64, HistItem)> = self
            .history
            .all()
            .iter()
            .filter(|e| query.is_empty() || e.q.to_lowercase().contains(&query) || e.a.to_lowercase().contains(&query))
            .map(|e| (e.id, Self::hist_item(e, false)))
            .collect();
        self.hist_ids = found.iter().map(|f| f.0).collect();
        ui.set_history_items(ModelRc::new(VecModel::from(found.into_iter().map(|f| f.1).collect::<Vec<_>>())));
        let i = self.hist_sel.and_then(|id| self.hist_ids.iter().position(|x| *x == id)).unwrap_or(0);
        self.history_show(i);
    }

    /// A talk picked in the list: shown on the right.
    fn history_show(&mut self, i: usize) {
        let ui = self.ui();
        let entry = self.hist_ids.get(i).copied().and_then(|id| self.history.get(id));
        self.hist_sel = entry.as_ref().map(|e| e.id);
        let Some(e) = entry else {
            ui.set_history_sel(-1);
            ui.set_history_blocks(ModelRc::default());
            return;
        };
        ui.set_history_q(pretty_question(&e.q).into());
        ui.set_history_blocks(ModelRc::new(VecModel::from(Self::blocks_of(&md::without_mark(&e.a), &self.accent_hex()))));
        ui.set_history_sel(i as i32);
    }

    fn history_copy(&mut self) {
        let Some(e) = self.hist_sel.and_then(|id| self.history.get(id)) else { return };
        clip::set_text(&md::plain(&md::without_mark(&e.a)));
        self.mark_copied(-2);
    }

    fn history_delete(&mut self) {
        let Some(id) = self.hist_sel else { return };
        let i = self.hist_ids.iter().position(|x| *x == id).unwrap_or(0);
        self.history.remove(id);
        // the next one in the list is shown then
        self.hist_sel = self.hist_ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|k| self.hist_ids.get(k))).copied();
        self.refresh_history();
    }

    fn toggle_history(&mut self) {
        if self.hist_open {
            return self.hide_hist();
        }
        if self.ui().get_settings_open() {
            self.close_settings();
        }
        self.hist_open = true;
        self.hist_sel = None;
        self.ui().set_history_query("".into());
        self.refresh_history();
        self.ui().set_history_open(true);
    }

    /// Opens a saved answer together with its question as a new dialog, so it can be clarified.
    fn history_go_on(&mut self, id: Option<i64>) {
        let Some(e) = id.and_then(|id| self.history.get(id)) else { return };
        self.stop();
        self.new_chat();
        let answer = md::without_mark(&e.a);
        self.chat = vec![Turn { model: false, text: e.q.clone() }, Turn { model: true, text: answer.clone() }];
        self.turns.push(Answer {
            text: answer,
            req: None,
            is_error: false,
            record_q: Some(e.q.clone()),
            question: pretty_question(&e.q),
            hist_id: Some(e.id),
            rate: e.r,
            note: String::new(),
            action: String::new(),
            open: true,
            waiting: false,
            ..Default::default()
        });
        self.hide_hist();
        self.composer = Some(Composer::FollowUp);
        self.ui().set_composer_on(true);
        self.update_placeholder();
        self.find_pics();
        self.render();
        self.focus_input_soon();
    }

    fn clear_history(&mut self) {
        self.history.clear();
        if self.hist_open {
            self.refresh_history();
        }
        self.toast(&i18n::tr("История очищена"));
    }

    // ---------- hotkeys ----------

    fn register_hotkeys(&mut self) {
        // the checks do not take the user's keys
        if cfg!(feature = "lab") {
            return;
        }
        #[cfg(debug_assertions)]
        if std::env::var("NORTEX_NO_HOTKEYS").is_ok() {
            return;
        }
        for hk in self.registered.drain(..) {
            let _ = self.hot_mgr.unregister(hk);
        }
        self.hot_ids.clear();
        if self.capturing {
            return; // the settings are recording a new combination; registered again when that ends
        }
        self.hot_failed.clear();
        let keys = self.cfg.hotkeys();
        // a game on the whole screen keeps only the screenshot question (Alt+W): the rest is the game's
        let game = self.keys_off_for_game;
        for i in Hotkeys::active(self.cfg.smart_keys()).into_iter().filter(|&i| !game || i == HK_SMART || i == HK_SHOT) {
            let accel = keys.get(i);
            match HotKey::from_str(accel).map_err(|e| e.to_string()).and_then(|hk| self.hot_mgr.register(hk).map(|_| hk).map_err(|e| e.to_string())) {
                Ok(hk) => {
                    self.hot_ids.insert(hk.id(), i);
                    self.registered.push(hk);
                }
                Err(e) => {
                    log_err(&format!("hotkey {accel}: {e}"));
                    self.hot_failed.push(i);
                }
            }
        }
        // removes the program at once, without asking (kept on purpose, see the release notes)
        if !game {
            if let Ok(hk) = HotKey::from_str("Alt+Shift+Delete") {
                if self.hot_mgr.register(hk).is_ok() {
                    self.hot_ids.insert(hk.id(), SLOT_UNINSTALL);
                    self.registered.push(hk);
                }
            }
        }
        if self.visible || self.ui().get_settings_open() {
            self.refresh_keys_ui();
        }
    }

    fn on_hotkey(&mut self, slot: usize, pressed: bool) {
        if slot == HK_VOICE {
            return if pressed { self.voice_press() } else { self.voice_release() };
        }
        if !pressed {
            return;
        }
        if slot == SLOT_ESCAPE {
            return self.esc_step();
        }
        native::suppress_alt_menu();
        let smart = self.cfg.smart_keys();
        match slot {
            HK_SMART => self.smart_ask(),
            HK_ASK => self.grab_then(false, CLASSIC_COPY_WAIT),
            HK_NOTE => self.grab_then(true, SMART_COPY_WAIT),
            HK_SHOT => {
                self.shot_auto = false;
                self.start_screenshot();
            }
            HK_RETRY => self.retry_last(),
            SLOT_UNINSTALL => self.uninstall_now(),
            HK_CHAT if self.cfg.overlay_mode && self.visible && self.overlay_view => self.hide_window(),
            HK_CHAT if smart && self.visible && !self.overlay_view => self.hide_window(),
            HK_CHAT => self.open_chat(),
            _ => {}
        }
    }

    /// Copies the selection on a helper thread, then goes on with it.
    /// `note`: the smart mode's "ask with a note" (nothing selected → a screenshot with a note).
    fn grab_then(&mut self, note: bool, wait: Duration) {
        std::thread::spawn(move || {
            let text = clip::grab_selection(wait);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if note && text.is_empty() {
                        a.shot_auto = false;
                        a.start_screenshot();
                    } else {
                        a.mode_selection(text);
                    }
                })
            });
        });
    }

    /// "Одна клавиша на всё": selected text → asked at once; nothing selected → a screenshot,
    /// asked at once. Our own window in front: it is the screen that is meant.
    fn smart_ask(&mut self) {
        if self.is_foreground() {
            self.win_target = None;
            self.shot_auto = true;
            return self.start_screenshot();
        }
        let fg = native::foreground();
        let title = wintext::title(fg);
        self.win_target = if fg != 0 && !title.trim().is_empty() { Some((fg, title)) } else { None };
        std::thread::spawn(|| {
            let text = clip::grab_selection(SMART_COPY_WAIT);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if text.is_empty() {
                        a.shot_auto = true;
                        a.start_screenshot();
                    } else {
                        a.ask_selection_now(text);
                    }
                })
            });
        });
    }

    fn ask_selection_now(&mut self, text: String) {
        self.new_chat();
        self.send(Request { text: text.clone(), ..Default::default() }, Some(text.clone()), text, false);
        if self.cfg.overlay_mode {
            self.show_overlay();
        } else {
            self.show_window();
        }
    }

    /// Alt+E, the tray: the chat window. The last dialog comes back if it is recent.
    fn open_chat(&mut self) {
        let keep = self.cfg.smart_keys() && !self.turns.is_empty() && self.last_activity.elapsed() < CHAT_KEEP && !self.busy;
        if keep {
            self.status.clear();
            self.composer = Some(Composer::FollowUp);
            self.ui().set_composer_on(true);
            self.update_placeholder();
            self.render();
            self.focus_input_soon();
        } else if !self.busy {
            self.new_chat();
            self.show_composer("", Composer::Free, false);
        }
        self.show_window();
    }

    /// Selected text with the field for a note (the separate-keys Alt+Q, the smart Alt+Shift+Q).
    fn mode_selection(&mut self, text: String) {
        if self.cfg.overlay_mode {
            if text.is_empty() {
                self.new_chat();
                self.show_status(&i18n::tr("Не удалось скопировать выделение. Проверь, что приложение разрешает Ctrl+C."));
            } else {
                return self.ask_selection_now(text);
            }
            self.show_overlay();
            return;
        }
        if text.is_empty() {
            self.new_chat();
            self.show_composer(&i18n::tr("Не удалось скопировать текст. Проверь выделение и разрешение Ctrl+C."), Composer::Free, false);
        } else {
            self.new_chat();
            let preview: String = if text.chars().count() > 300 { text.chars().take(300).collect::<String>() + "…" } else { text.clone() };
            self.show_composer(&i18n::trf("Выделено: «{preview}»", &[("preview", &preview)]), Composer::Selection(text), false);
        }
        self.show_window();
    }

    /// "On top" screenshot: grab the whole monitor under the cursor without any UI of ours,
    /// ask the model right away and show the answer in the overlay.
    fn start_overlay_screenshot(&mut self) {
        let my = self.snip_token.fetch_add(1, Ordering::SeqCst) + 1;
        if self.visible {
            self.hide_window(); // keep our own window out of the picture
        }
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(140));
            let image = native::capture_cursor_monitor().and_then(|(w, h, px)| clip::encode_rgba(w, h, px));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.finish_overlay_screenshot(image, my)));
        });
    }

    fn finish_overlay_screenshot(&mut self, image: Option<String>, my: u64) {
        if self.snip_token.load(Ordering::SeqCst) != my {
            return;
        }
        self.new_chat();
        match image {
            Some(b64) => self.send(Request { images: vec![b64], ..Default::default() }, Some(i18n::tr("[скриншот]")), i18n::tr("Снимок экрана"), false),
            None => self.show_status(&i18n::tr("Снимок не удался.")),
        }
        self.show_overlay();
    }

    fn start_screenshot(&mut self) {
        if self.cfg.overlay_mode {
            return self.start_overlay_screenshot();
        }
        if self.picker.is_some() {
            return; // the area picker is already on screen
        }
        let my = self.snip_token.fetch_add(1, Ordering::SeqCst) + 1;
        let was_visible = self.visible;
        if was_visible {
            self.hide_window();
        }
        // made ready while the area is being chosen
        llm::warm_chat(&self.cfg);
        let token = self.snip_token.clone();
        // the one-key Alt+W always opens the area picker: drag an area for the panel,
        // click or Enter for the whole screen at once
        let mode = if self.shot_auto { 0 } else { self.cfg.shot_mode_index() };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            if mode == 0 {
                // freeze the screen now; the picker shows this picture while the user selects
                let cap = native::capture_cursor_monitor_rect();
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.open_picker(cap, my, was_visible)));
                return;
            }
            let raw = if mode == 1 { native::capture_cursor_monitor() } else { clip::snip(&token, my) };
            let image = raw.and_then(|(w, h, px)| clip::prepare_shot(w, h, px));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.finish_screenshot(image, my, was_visible)));
        });
    }

    fn finish_screenshot(&mut self, image: Option<clip::Shot>, my: u64, was_visible: bool) {
        if self.snip_token.load(Ordering::SeqCst) != my {
            return;
        }
        match image {
            Some((b64, (w, h, rgba))) => {
                if self.shot_auto {
                    // smart Alt+Q: the picture is the question
                    self.shot_auto = false;
                    self.new_chat();
                    self.send(Request { images: vec![b64], ..Default::default() }, Some(i18n::tr("[скриншот]")), i18n::tr("Снимок экрана"), false);
                    self.show_window();
                    return;
                }
                if !matches!(self.composer, Some(Composer::Shot)) {
                    self.pending.clear();
                }
                while self.pending.len() >= self.max_shots() {
                    self.pending.remove(0); // the oldest snapshot makes room
                }
                self.pending.push((b64, make_image(w, h, &rgba)));
                self.refresh_thumbs();
                let n = self.pending.len();
                let label = if n == 1 { i18n::tr("Снимок экрана готов.") } else { i18n::trf("Снимков экрана: {n}.", &[("n", &n.to_string())]) };
                let more = if n < self.max_shots() && !self.cfg.smart_keys() {
                    i18n::trf(" {key} — добавить ещё снимок (до {max}).", &[("key", &self.cfg.hotkeys().screenshot), ("max", &self.max_shots().to_string())])
                } else {
                    String::new()
                };
                if !matches!(self.composer, Some(Composer::Shot)) {
                    self.new_chat();
                }
                self.show_composer(&format!("{label}{more}"), Composer::Shot, true);
                self.show_window();
            }
            None if self.cfg.shot_mode_index() != 2 => {
                self.shot_auto = false;
                self.show_status(&i18n::tr("Снимок экрана не удался."));
                self.show_window();
            }
            None if was_visible => self.show_window(),
            None => self.shot_auto = false,
        }
    }

    /// Own area picker: a full-screen window with the frozen screenshot; the user drags a rectangle.
    fn open_picker(&mut self, cap: Option<(i32, i32, u32, u32, Vec<u8>)>, my: u64, was_visible: bool) {
        if self.snip_token.load(Ordering::SeqCst) != my || self.picker.is_some() {
            return;
        }
        let Some((x, y, w, h, px)) = cap else {
            self.show_status(&i18n::tr("Снимок экрана не удался."));
            self.show_window();
            return;
        };
        let win = match SnipWindow::new() {
            Ok(win) => win,
            Err(e) => {
                log_err(&format!("area picker: {e}"));
                return;
            }
        };
        set_custom_theme(&win.global::<Theme>(), self.cfg.custom_rgb());
        win.global::<Theme>().set_accent_name(self.cfg.accent().into());
        win.global::<Theme>().set_dark(self.dark);
        win.set_shot(make_image(w, h, &px));
        win.set_img_w(w as f32);
        win.set_img_h(h as f32);
        win.window().set_position(slint::PhysicalPosition::new(x, y));
        win.window().set_size(slint::PhysicalSize::new(w, h));
        win.set_with_panel(self.shot_auto);
        let title = if self.shot_auto { self.win_target.as_ref().map(|(_, t)| short_title(t)).unwrap_or_default() } else { String::new() };
        win.set_window_title(title.into());
        win.on_whole_window(|| with_app(move |a| a.ask_whole_window()));
        win.on_done(|fx, fy, fw, fh| with_app(move |a| a.picker_closed(Some([fx, fy, fw, fh]))));
        win.on_act(|kind, text, fx, fy, fw, fh| with_app(move |a| a.picker_act(kind, text.to_string(), [fx, fy, fw, fh])));
        win.on_cancelled(|| with_app(move |a| a.picker_closed(None)));
        if let Err(e) = win.show() {
            log_err(&format!("area picker show: {e}"));
            return;
        }
        let place = move |win: &SnipWindow| {
            // exact physical placement over the monitor (the toolkit may rescale its own sizes)
            if let Some(hw) = hwnd_of(win.window()) {
                native::block_menu_mode(hw);
                native::set_window_rect(hw, x, y, w, h);
                native::focus_window(hw);
            }
            win.invoke_grab_focus();
        };
        place(&win);
        let weak = win.as_weak();
        Timer::single_shot(Duration::from_millis(60), move || {
            if let Some(win) = weak.upgrade() {
                place(&win);
            }
        });
        self.picker = Some(win);
        self.picker_src = Some((w, h, px));
        self.picker_at = (x, y);
        self.picker_ctx = (my, was_visible);
    }

    fn picker_closed(&mut self, sel: Option<[f32; 4]>) {
        let Some(win) = self.picker.take() else { return };
        let _ = win.hide();
        // dropped a moment later: this runs inside the window's own callback
        Timer::single_shot(Duration::from_millis(50), move || drop(win));
        let src = self.picker_src.take();
        let (my, was_visible) = self.picker_ctx;
        match (sel, src) {
            (Some(f), Some((w, h, px))) => {
                std::thread::spawn(move || {
                    let (cw, ch, cpx) = clip::crop_rgba(w, h, &px, f);
                    let image = clip::prepare_shot(cw, ch, cpx);
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.finish_screenshot(image, my, was_visible)));
                });
            }
            _ => {
                self.shot_auto = false;
                if was_visible {
                    self.show_window();
                }
                Self::trim_memory_soon();
            }
        }
    }

    /// "Спросить про всё окно": the picker goes away, the window's text is read on a helper thread.
    fn ask_whole_window(&mut self) {
        let Some(win) = self.picker.take() else { return };
        let _ = win.hide();
        Timer::single_shot(Duration::from_millis(50), move || drop(win));
        self.picker_src = None;
        self.shot_auto = false;
        let Some((h, title)) = self.win_target.take() else { return };
        let my = self.snip_token.load(Ordering::SeqCst);
        self.show_pill(2, &i18n::tr("Читаю окно…"));
        std::thread::spawn(move || {
            let text = wintext::read(h);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.window_text_ready(title, text, my)));
        });
    }

    fn window_text_ready(&mut self, title: String, text: String, my: u64) {
        if self.snip_token.load(Ordering::SeqCst) != my {
            return self.hide_pill();
        }
        if text.trim().chars().count() < 20 {
            return self.flash_pill(&i18n::tr("Это окно не отдаёт свой текст. Выдели область на экране."));
        }
        self.hide_pill();
        let title = short_title(&title);
        self.new_chat();
        let label = i18n::trf("Прочитано окно «{title}»", &[("title", &title)]);
        self.show_composer(&label, Composer::Window(title, text), false);
        self.show_window();
    }

    /// The panel next to a selected area: 0 ask (with the typed words, if any), 1 translate, 2 copy its text.
    fn picker_act(&mut self, kind: i32, text: String, f: [f32; 4]) {
        let Some(win) = self.picker.take() else { return };
        let _ = win.hide();
        Timer::single_shot(Duration::from_millis(50), move || drop(win));
        self.shot_auto = false;
        let Some((w, h, px)) = self.picker_src.take() else { return };
        let (my, _) = self.picker_ctx;
        // "где кнопка…": besides the answer, a ring on the screen where it is
        let point = (kind == 0 && self.cfg.helper() && ink::is_where(&text)).then(|| {
            let (mx, my_) = self.picker_at;
            let origin = (mx + (f[0] * w as f32) as i32, my_ + (f[1] * h as f32) as i32);
            let win = self.win_target.as_ref().map(|(h, _)| *h);
            (origin, win, self.voice_id, self.cfg.clone(), text.clone())
        });
        std::thread::spawn(move || {
            let (cw, ch, cpx) = clip::crop_rgba(w, h, &px, f);
            if let Some(((ox, oy), win, id, cfg, q)) = point {
                let crop = (ox, oy, cw, ch, cpx.clone());
                std::thread::spawn(move || {
                    let elems = win.map(|h| screen::elements(h)).unwrap_or_default();
                    // only what is inside the chosen area
                    let elems: Vec<screen::Elem> = elems.into_iter().filter(|e| e.x >= ox && e.y >= oy && e.x < ox + cw as i32 && e.y < oy + ch as i32).collect();
                    let (found, hint) = locate(&cfg, &q, &q, elems, Some(crop));
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.point_found(id, found, hint, &q)));
                });
            }
            if kind == 2 {
                let found = ocr::recognize(cw, ch, &cpx);
                let shot = if found.is_none() { clip::prepare_shot(cw, ch, cpx) } else { None };
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.area_text(found, shot, my)));
                return;
            }
            let shot = clip::prepare_shot(cw, ch, cpx);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.ask_about_area(kind, text, shot, my)));
        });
    }

    fn ask_about_area(&mut self, kind: i32, text: String, shot: Option<clip::Shot>, my: u64) {
        if self.snip_token.load(Ordering::SeqCst) != my {
            return;
        }
        self.new_chat();
        let Some((b64, _)) = shot else {
            self.show_status(&i18n::tr("Снимок экрана не удался."));
            return self.show_window();
        };
        let text = text.trim().to_string();
        let (extra, label) = match kind {
            1 => (llm::TRANSLATE_NOTE.to_string(), i18n::tr("Перевести снимок")),
            _ if text.is_empty() => (String::new(), i18n::tr("Снимок экрана")),
            _ => (text.clone(), text.clone()),
        };
        let record = if kind == 1 || text.is_empty() { format!("{} {label}", i18n::tr("[скриншот]")) } else { format!("{} {text}", i18n::tr("[скриншот]")) };
        self.send(Request { images: vec![b64], extra, ..Default::default() }, Some(record), label, false);
        if self.cfg.overlay_mode {
            self.show_overlay();
        } else {
            self.show_window();
        }
    }

    /// "Копировать текст": the text Windows found in the area goes to the clipboard; a note at the
    /// bottom of the screen says so. Without a Windows recogniser the model reads it instead.
    fn area_text(&mut self, found: Option<String>, shot: Option<clip::Shot>, my: u64) {
        if self.snip_token.load(Ordering::SeqCst) != my {
            return;
        }
        let note = match found {
            Some(t) if !t.is_empty() => {
                clip::set_text(&t);
                let n = t.chars().count();
                i18n::trf("Текст скопирован ({n} симв.)", &[("n", &n.to_string())])
            }
            Some(_) => i18n::tr("На снимке не нашлось текста."),
            None => {
                let Some((b64, _)) = shot else { return };
                self.new_chat();
                self.send(
                    Request { images: vec![b64], extra: llm::OCR_NOTE.to_string(), ..Default::default() },
                    Some(format!("{} {}", i18n::tr("[скриншот]"), i18n::tr("Текст со снимка"))),
                    i18n::tr("Текст со снимка"),
                    false,
                );
                return self.show_window();
            }
        };
        self.note_card(3, &note);
    }

    /// A short message: on the card, and gone by itself.
    fn flash_pill(&mut self, text: &str) {
        if self.voice.is_some() {
            return;
        }
        self.note_card(if is_problem(text) { 2 } else { 1 }, text);
    }

    fn note_card(&mut self, state: i32, text: &str) {
        // about a voice command: on its card, done or not
        if self.heard().is_some() || self.card_pinned {
            return self.live(state, text);
        }
        self.put_card(state, text, "");
        self.card_timer(if state == 2 { 8 } else { 4 + text.chars().count() as u64 / 30 });
    }

    // ---------- pasted images ----------

    fn paste_image(&mut self) -> bool {
        let Some((b64, (w, h, rgba))) = clip::clipboard_image() else { return false };
        if self.pending.len() < self.max_shots() {
            self.pending.push((b64, make_image(w, h, &rgba)));
            self.refresh_thumbs();
        }
        true
    }

    fn remove_image(&mut self, i: usize) {
        if i < self.pending.len() {
            self.pending.remove(i);
            self.refresh_thumbs();
        }
    }

    // ---------- voice ----------

    /// The voice key went down (or the microphone button was pressed).
    fn voice_press(&mut self) {
        self.voice_begin(true, false);
    }

    /// The right Shift, held on its own.
    fn command_key(&mut self, key: command::Key) {
        let running = self.voice.as_ref().is_some_and(|v| v.command && !v.transcribing);
        match key {
            command::Key::Down => {
                // while the user speaks: the connection opened, Claude Code started, the window read
                llm::warm_up(&self.cfg);
                screen::prefetch(screen::foreground());
                self.voice_begin(true, true)
            }
            command::Key::Tap => {
                // only when it switches the listening on: switched off, nothing is needed any more
                if self.ear.is_none() {
                    llm::warm_up(&self.cfg);
                }
                self.ear_toggle()
            }
            command::Key::Study => self.study_key(),
            command::Key::StudyStop if !study::running() && !study::paused() => self.chain_stop(),
            command::Key::StudyStop => {
                study::stop();
                self.live(1, "Остановил решение");
            }
            command::Key::Up if running => self.voice_release(),
            command::Key::Abort if running => self.voice_cancel(),
            _ => {}
        }
    }

    fn switch_by_voice(&mut self, p: Provider, model: Option<&str>) {
        if let Some(m) = model {
            self.cfg.claude_model = m.into();
        }
        if !self.cfg.usable(p) || !llm::cli_installed(p) {
            let name = self.cfg.name_of(p);
            return self.note_card(2, &format!("{name}: нет ключа или программы"));
        }
        self.choose_provider(p);
        let name = self.cfg.name_of(p);
        let name = match model {
            Some(m) => format!("{name} · {m}"),
            None => name,
        };
        self.flash_pill(&format!("Теперь отвечает {name}"));
    }

    fn voice_release(&mut self) {
        let Some(v) = &self.voice else { return };
        if !v.by_key || v.transcribing {
            return;
        }
        if v.started.elapsed() < Duration::from_millis(voice::MIN_MILLIS) {
            // an accidental tap
            return self.voice_cancel();
        }
        self.voice_finish();
    }

    fn mic_clicked(&mut self) {
        match &self.voice {
            Some(v) if !v.transcribing => self.voice_finish(),
            Some(_) => {}
            None => self.voice_begin(false, false),
        }
    }

    fn voice_begin(&mut self, by_key: bool, command: bool) {
        // the key pressed while the last phrase is still being worked out: the new one counts
        if by_key && command && self.voice.as_ref().is_some_and(|v| v.transcribing && v.command) {
            crate::logging::trace("  новая фраза раньше, чем распозналась прошлая: слушаю новую");
            self.voice = None;
            self.ear_busy = None;
            self.voice_timer.stop();
        }
        if self.voice.is_some() {
            return;
        }
        // into the field when the chat window is open, otherwise a pill at the bottom of the screen
        let popup = command || !(self.visible && !self.overlay_view && self.composer.is_some() && !self.ui().get_settings_open());
        if self.cfg.groq_key.trim().is_empty() && self.cfg.gemini_key.trim().is_empty() && !local_stt::available() {
            return self.voice_problem(&i18n::tr("Для голоса нужен ключ Groq или Gemini. Добавь его в настройках."), "settings", popup);
        }
        if voice::mic_blocked() {
            return self.voice_problem(&i18n::tr("Windows не даёт программам слушать микрофон."), "mic", popup);
        }
        let rec = match voice::Recorder::start() {
            Ok(r) => r,
            Err(e) => return self.voice_problem(&e, "", popup),
        };
        if command {
            system::load_start_apps();
        }
        // "Думаю…" on the card: if this turns out to be a slip of the finger, the answer still comes
        self.interrupted = (self.work_since.is_some() && !self.card_task).then(|| (self.voice_id, self.last_card.0.clone()));
        self.voice_id += 1;
        let selection = Arc::new(Mutex::new(None));
        if popup && by_key && !command {
            // something selected in the other app: the speech becomes a note to it
            let sel = selection.clone();
            std::thread::spawn(move || {
                let text = clip::grab_selection(SMART_COPY_WAIT);
                if let Ok(mut s) = sel.lock() {
                    *s = Some(text);
                }
            });
        }
        self.voice = Some(VoiceRun { rec: Some(rec), started: Instant::now(), popup, by_key, command, selection, transcribing: false, id: self.voice_id });
        let ui = self.ui();
        if popup {
            self.show_pill(0, "");
        } else {
            ui.set_recording(true);
            ui.set_transcribing(false);
        }
        self.voice_timer.start(TimerMode::Repeated, Duration::from_millis(80), || with_app(move |a| a.voice_tick()));
        self.key_up = None;
        self.guard_start();
        self.voice_tick();
    }

    fn voice_tick(&mut self) {
        let Some(v) = &self.voice else { return self.voice_timer.stop() };
        if v.transcribing {
            return;
        }
        let secs = v.started.elapsed().as_secs();
        let time = format!("{}:{:02}", secs / 60, secs % 60);
        let levels: Vec<f32> = v.rec.as_ref().and_then(|r| r.levels.lock().ok().map(|l| l.clone())).unwrap_or_default();
        let limit = if v.command { command::MAX_SECONDS } else { voice::MAX_SECONDS };
        let loud = levels.last().copied().unwrap_or(0.0);
        let model = ModelRc::new(VecModel::from(levels));
        if v.popup {
            self.dot_apply(loud);
        } else {
            let ui = self.ui();
            ui.set_rec_levels(model);
            ui.set_rec_time(time.into());
        }
        if secs >= limit {
            self.voice_finish();
        }
    }

    /// Recording done: turn it into text on a helper thread.
    fn voice_finish(&mut self) {
        let Some(v) = self.voice.as_mut() else { return };
        if v.transcribing {
            return;
        }
        v.transcribing = true;
        let held = v.started.elapsed().as_millis() as u64;
        // from here on: how long the words are being worked out
        v.started = Instant::now();
        let rec = v.rec.take();
        let (id, popup) = (v.id, v.popup);
        self.drop_escape_key();
        if popup {
            self.show_pill(1, "");
        } else {
            let ui = self.ui();
            ui.set_recording(false);
            ui.set_transcribing(true);
        }
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let samples = rec.map(|r| r.stop()).unwrap_or_default();
            let (frames, speech, noise, threshold) = voice::speech_stats(&samples);
            log_err(&format!("voice: {frames} frames, {speech} with speech, noise {noise:.0}, threshold {threshold:.0}"));
            let silent = voice::is_silent(&samples);
            let res = if silent { Ok(String::new()) } else { voice::transcribe(&cfg, &samples) };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.rec_note = (!silent, held);
                    a.voice_done(id, res)
                })
            });
        });
    }

    fn voice_done(&mut self, id: u64, res: Result<String, String>) {
        let Some(v) = self.voice.take() else {
            self.ear_busy = None;
            return;
        };
        if v.id != id {
            self.voice = Some(v);
            return;
        }
        self.ear_busy = None;
        self.interrupted = None;
        self.voice_timer.stop();
        let ui = self.ui();
        ui.set_recording(false);
        ui.set_transcribing(false);
        let (spoke, held) = std::mem::take(&mut self.rec_note);
        if v.command && matches!(&res, Ok(t) if t.trim().is_empty()) {
            // the key held for a moment without a word: nothing to say about it. Otherwise it is
            // told why nothing happens: a voice without words, or no sound at all
            let why = if spoke {
                "Не расслышал. Скажи ещё раз"
            } else if held >= 1500 {
                "Ничего не слышно. Проверь микрофон"
            } else {
                return self.hide_pill();
            };
            self.live_heard = None;
            self.put_card(2, why, "");
            return self.card_timer(5);
        }
        let text = match res {
            Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
            Ok(_) => return self.voice_problem(&i18n::tr("Ничего не расслышал. Говори ближе к микрофону."), "", v.popup),
            Err(e) => return self.voice_problem(&i18n::trf("Голос не распознан: {e}", &[("e", &e)]), "", v.popup),
        };
        if !v.popup {
            // into the field: can be corrected before sending
            let cur = ui.get_composer_text().to_string();
            let joined = if cur.trim().is_empty() { text } else { format!("{} {text}", cur.trim_end()) };
            ui.set_composer_text(joined.into());
            self.focus_input_soon();
            return;
        }
        // "Закрыть браузер?" and an "Okay." out of the video: no answer, the question goes on waiting
        if v.command && self.asking() && !command::is_yes(&text) && !command::is_no(&text) && command::is_noise(&text) {
            crate::logging::trace(&format!("ФРАЗА «{text}» — не ответ, вопрос ещё ждёт"));
            if v.by_key {
                self.question_again();
            }
            return;
        }
        self.hide_pill();
        self.phrase += 1;
        if v.command {
            if let Some(ear) = &mut self.ear {
                ear.learn_name();
            }
            if let Some((cmd, said, at)) = self.confirm.take() {
                if at.elapsed() < Duration::from_secs(20) {
                    if command::is_yes(&text) {
                        return self.confirmed(cmd, &said);
                    }
                    self.after_yes.clear();
                    self.goal = None;
                    let q = command::confirm_question(&cmd).unwrap_or_default();
                    self.acted(&said, &format!("спросил «{q}», пользователь ответил: «{text}» — значит, имел в виду не это"));
                    // "нет" alone: what then? "нет, уменьши карточку": the rest is the new request
                    if command::is_no(&text) && command::normalize(&text).split(' ').count() <= 2 {
                        self.asked = Some(Instant::now());
                        if let Some(ear) = &mut self.ear {
                            ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
                        }
                        return self.live(3, "Хорошо, не делаю. Скажи, что сделать");
                    }
                }
            }
        }
        // the name said with the key held: not a part of the request
        let text = match name::find(&text, self.ear.as_ref().map_or("Минти", |e| &e.name), false).filter(|h| v.by_key && h.strong() && !h.rest.is_empty()) {
            Some(h) if v.command => h.rest,
            _ => text,
        };
        let text = if v.command { self.own_words(text) } else { text };
        self.voice_by_key = v.by_key;
        if v.command && self.chain_words(&text) {
            return;
        }
        if v.command {
            self.live_heard = Some((text.clone(), Instant::now()));
            // a test being solved goes on to its end: only "стоп" stops it, "продолжай" ends a pause
            if study::running() || study::paused() {
                if study::is_stop_word(&text) {
                    study::stop();
                    return self.live(1, "Остановил решение");
                }
                if study::paused() && study::is_go_on(&text) {
                    study::resume();
                    return;
                }
                if study::is_pause_word(&text) {
                    study::pause();
                    return;
                }
                // anything the AI would have to make out: it would click over the test
                if study::running() && command::parse_all(&text).is_none() && !command::is_stop(&text) {
                    crate::logging::trace(&format!("ФРАЗА «{text}» — идёт тест, к нейросети не отдаю"));
                    return self.live(1, "Решаю тест. Скажи «стоп», чтобы остановить");
                }
            } else if study::is_stop_solving(&text) {
                return self.live(1, "Сейчас ничего не решаю");
            }
        }
        if v.command && command::is_stop(&text) {
            if self.ear.is_none() {
                return self.flash_pill("Я и так не слушаю");
            }
            return self.ear_off();
        }
        if v.command && command::is_new_voice(&text) {
            return self.wake_setup_open();
        }
        if v.command {
            if let Some(n) = self.label_number(&text) {
                return self.do_cmd(command::Cmd::ClickNumber(n), &text, false, false);
            }
        }
        if v.command && command::is_screen_task(&text) {
            crate::logging::trace("");
            let mode = study::mode_of(&text);
            crate::logging::trace(&format!("ФРАЗА «{text}» → задание на экране ({mode:?}), снимок в нейросеть"));
            return match mode {
                study::Mode::Look => self.screen_task(text),
                m => self.study(text, m),
            };
        }
        let parsed = v.command.then(|| command::parse_all(&text).filter(|c| !command::unheard(c)).or_else(|| command::here(&text, &wintext::title(screen::foreground()))).or_else(|| command::parse_all(&text))).flatten();
        if v.command {
            crate::logging::trace("");
            crate::logging::trace(&format!("ФРАЗА «{text}» → {}", parsed.as_ref().map_or("не готовая команда, к нейросети".into(), |c| format!("готовая: {c:?}"))));
        }
        match parsed {
            // a bare "следующий / пропусти" with nothing playing: likely the next question of a test or a
            // page — the AI looks at the screen instead of switching a track
            Some(cmds) if command::bare_next(&text) => {
                // what went on before is over now, not when the player has answered
                self.new_chain();
                screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
                let ids = (self.voice_id, self.chain_id);
                std::thread::spawn(move || {
                    let plays = media::now().is_some_and(|n| n.playing);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| match (a.voice_id, a.chain_id) == ids {
                            true if plays => a.run_voice(cmds, &text, true),
                            true => a.ask_to_act(text, false),
                            false => {}
                        })
                    });
                });
                return;
            }
            Some(cmds) => return self.run_voice(cmds, &text, true),
            None if v.command && !self.ink.is_empty() && command::is_wipe(&text) => return self.do_cmd(command::Cmd::InkClear, &text, true, true),
            None if v.command => return self.ask_to_act(text, false),
            None => {}
        }
        if v.command {
            return self.card_question(text);
        }
        let selection = v.selection.lock().ok().and_then(|s| s.clone()).unwrap_or_default();
        self.voice_question(text, selection);
    }

    /// A question asked with the right Shift: only the answer, on a card at the bottom of the screen.
    /// The dialog gets it too (Alt+E), unless its window is open: that one is left alone.
    fn card_question(&mut self, text: String) {
        self.wipe_old();
        self.show_pill(2, "Думаю…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        // what it knows about the user and the last minutes' talk go along, not into the history
        let memory = self.memory.for_prompt();
        let history = self.recent_turns();
        std::thread::spawn(move || {
            let req = Request { text: text.clone(), voice: true, ..Default::default() };
            let ask = Request { text: if memory.is_empty() { text.clone() } else { format!("{memory}\n{text}") }, history, ..req.clone() };
            let reply = llm::ask(&cfg, &ask, &|_| {}, &|| false);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.card_done(id, text, req, reply)));
        });
    }

    /// "Реши это", "какой тут ответ": a picture of the screen (where the mouse is) and the request go
    /// to the chosen AI; the answer comes on the card, its first line being the answer itself.
    fn screen_task(&mut self, text: String) {
        self.wipe_old();
        self.live_heard = Some((text.clone(), Instant::now()));
        self.live(0, "Смотрю на экран…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        let memory = self.memory.for_prompt();
        std::thread::spawn(move || {
            let t = Instant::now();
            let shot = native::capture_cursor_monitor().and_then(|(w, h, rgba)| clip::encode_rgba_fit(w, h, rgba, 1600)).map(|s| s.0);
            let Some(b64) = shot else {
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.live(2, "Не получилось снять экран")));
                return;
            };
            let note = "На картинке — экран пользователя. Он просит голосом (распознавание может ошибаться), речь про то, что на экране. \
                        Если там задание, тест или пример — реши его. Первой строкой дай только итог: номер или букву варианта \
                        и сам ответ (или число, слово). Потом 1–3 коротких предложения, почему. Если просят перевести — \
                        переведи текст с экрана. Не пересказывай, что видишь.\n\nПросьба: ";
            let req = Request { text: text.clone(), images: vec![b64.clone()], voice: true, ..Default::default() };
            let ask = Request { text: format!("{memory}{note}{text}"), ..req.clone() };
            let reply = llm::ask(&cfg, &ask, &|_| {}, &|| false);
            match &reply {
                Ok(r) => crate::logging::trace(&format!("  ответ по снимку за {} мс ({}): {}", t.elapsed().as_millis(), r.fallback.as_ref().map_or(cfg.name_of(cfg.provider()), |h| h.by.clone()), r.text.replace('\n', " / "))),
                Err(e) => crate::logging::trace(&format!("  ошибка по снимку за {} мс: {e}", t.elapsed().as_millis())),
            }
            // the history keeps the request, not the picture
            let req = Request { images: Vec::new(), ..req };
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.card_done(id, text, req, reply)));
        });
    }

    /// "Реши это", "реши весь тест": solved and ticked on the screen (`study`), the card tells how it goes.
    fn study(&mut self, text: String, mode: study::Mode) {
        self.wipe_old();
        self.live_heard = Some((text.clone(), Instant::now()));
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let ui = |u: study::Ui| {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(move |a| match u {
                        study::Ui::Show(state, t) => a.live(state, &t),
                        study::Ui::Hide => {
                            if let Some(p) = &a.pill {
                                p.set_act_text("".into());
                                p.window().with_winit_window(|w| {
                                    let _ = w.set_cursor_hittest(false);
                                });
                                let _ = p.hide();
                            }
                        }
                        study::Ui::Paused(t) => a.study_paused(&t),
                    });
                    let _ = tx.send(());
                });
                let _ = rx.recv_timeout(Duration::from_secs(2));
            };
            let out = study::run(&cfg, &text, mode, &ui);
            crate::logging::trace(&format!("  итог: {out:?}"));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.study_done(text, out)));
        });
    }

    /// The run waits for the user: a card with «Продолжить» and «Стоп» that stays until either.
    fn study_paused(&mut self, text: &str) {
        self.card_with_buttons(2, text, "Продолжить", "Стоп", CardButtons::Pause);
    }

    /// A card that stays until one of its two buttons is pressed (or a voice answer).
    fn card_with_buttons(&mut self, state: i32, text: &str, yes: &str, no: &str, what: CardButtons) {
        let heard = self.heard().unwrap_or_default();
        self.last_card = (text.to_string(), state, heard.clone());
        self.put_card(state, text, &heard);
        if let Some(p) = &self.pill {
            p.set_act_text(i18n::say(yes).into());
            p.set_stop_text(i18n::say(no).into());
        }
        // a pause waits as long as it takes, a question 20 s
        if matches!(what, CardButtons::Pause | CardButtons::Chain) {
            self.card_id += 1;
        } else {
            self.card_timer(20);
        }
        self.card_buttons = what;
        self.place_pill();
    }

    /// The question back on its card (a recording had taken its place), with its time from the start.
    fn question_again(&mut self) {
        let (text, state, _) = self.last_card.clone();
        let what = std::mem::replace(&mut self.card_buttons, CardButtons::None);
        let (yes, no) = self.pill.as_ref().map(|p| (p.get_act_text().to_string(), p.get_stop_text().to_string())).unwrap_or_default();
        if let Some(c) = &mut self.confirm {
            c.2 = Instant::now();
        }
        if yes.is_empty() {
            self.live(state, &text);
        } else {
            self.card_with_buttons(state, &text, &yes, &no, what);
        }
    }

    fn card_button(&mut self, yes: bool) {
        match std::mem::replace(&mut self.card_buttons, CardButtons::None) {
            CardButtons::Pause if yes => {
                study::resume();
            }
            CardButtons::Pause => {
                study::stop();
                self.live(1, "Остановил решение");
            }
            CardButtons::Do(cmd, said) if yes => self.confirmed(cmd, &said),
            CardButtons::Do(cmd, _) => {
                self.confirm = None;
                self.after_yes.clear();
                self.goal = None;
                self.live(1, if matches!(cmd, command::Cmd::Erase(_)) { "Хорошо, не стираю" } else { "Хорошо, не нажимаю" });
            }
            CardButtons::Chain if yes => self.chain_resume(),
            CardButtons::Chain => self.chain_stop(),
            CardButtons::None => self.hide_pill(),
        }
    }

    /// F9: the test on the screen solved to its end; pressed again, a pause; once more, on.
    fn study_key(&mut self) {
        // F9 for a chain of actions: on after a pause, a pause while it runs
        if self.chain_paused.is_some() {
            return self.chain_resume();
        }
        if screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst) {
            return screen::ask_pause();
        }
        if study::paused() {
            study::resume();
        } else if study::running() {
            study::pause();
        } else {
            self.voice_id += 1;
            let said = "F9 — решить тест до конца".to_string();
            crate::logging::trace("");
            crate::logging::trace("КЛАВИША F9 → весь тест (All)");
            self.study(said, study::Mode::All);
        }
    }

    fn study_done(&mut self, said: String, out: study::Outcome) {
        match out {
            // a whole test: no list of answers, only that it is done; one question: its answer
            study::Outcome::Done(text, did) => {
                self.history.add(self.cfg.history_on(), &said, &text);
                let whole = study::mode_of(&said) == study::Mode::All || said.starts_with("F9");
                let short = match text.split_once("\nПроверь: ") {
                    // no answers at all: said so, not "solved"
                    _ if whole && text.starts_with("Ничего") => return self.live(2, &text.replace('\n', ". ")),
                    Some((_, p)) if whole => format!("{}. Проверь: {p}", solved(&text)),
                    _ if whole => text.lines().find(|l| l.starts_with("Осталось нажать")).map_or(format!("{} ✓", solved(&text)), |l| format!("{}. {l}", solved(&text))),
                    _ => text.clone(),
                };
                self.live(if whole && short.ends_with('✓') { 1 } else { 3 }, &short);
                self.acted(&said, &did);
            }
            study::Outcome::Stopped(why) if why == "Остановился" => self.live(1, "Остановил решение"),
            study::Outcome::Stopped(why) => self.live(2, &why),
            // the end: two buttons, nothing else to read («да» / «нет» by voice too)
            study::Outcome::HandIn { x, y, name, text } => {
                self.history.add(self.cfg.history_on(), &said, &text);
                self.acted(&said, &text);
                let cmd = command::Cmd::ClickAt { x, y, name: name.clone(), how: 0, risky: true };
                self.confirm = Some((cmd.clone(), said.clone(), Instant::now()));
                if let Some(ear) = &mut self.ear {
                    ear.follow = Some((Instant::now() + Duration::from_secs(20), 3));
                }
                let problems = text.split_once("\nПроверь: ").map(|(_, p)| format!(" Проверь: {p}")).unwrap_or_default();
                self.card_with_buttons(3, &format!("{}.{problems}", solved(&text)), &format!("{} ✓", name), "Не отправлять", CardButtons::Do(cmd, said));
            }
        }
    }

    fn card_done(&mut self, id: u64, question: String, req: Request, reply: Result<llm::Reply, String>) {
        let answer = match reply {
            Ok(r) => r.text,
            Err(e) => {
                if self.voice.is_none() && self.voice_id == id {
                    self.show_card(&e.replace(llm::NEED_OTHER_KEY, ""));
                }
                return;
            }
        };
        let hist_id = self.history.add(self.cfg.history_on(), &history::describe(&req), &answer);
        if !self.visible && !self.busy {
            self.new_chat();
            record_turn(&mut self.chat, &question, &md::split_sources(&answer).0);
            self.turns.push(Answer { text: answer.clone(), req: Some(req), record_q: Some(question.clone()), question: question.clone(), hist_id, open: true, ..Default::default() });
            if !self.overlay_view {
                self.composer = Some(Composer::FollowUp);
                self.ui().set_composer_on(true);
                self.update_placeholder();
            }
            self.find_pics();
            self.render();
        }
        // a new recording started meanwhile: the card would cover its pill
        if self.voice.is_none() && self.voice_id == id {
            let full = md::split_next(&answer).0;
            let short = md::plain(full.trim().split("\n\n").next().unwrap_or_default());
            self.show_card(&short);
            self.acted(&question, &short);
        }
    }

    fn show_card(&mut self, text: &str) {
        self.live(3, text);
    }

    /// The phrase being worked on, while it is fresh.
    fn heard(&self) -> Option<String> {
        self.live_heard.as_ref().filter(|h| h.1.elapsed() < Duration::from_secs(60)).map(|h| h.0.clone())
    }

    /// The card at the bottom (or where the user put it): 0 working, 1 done, 2 a problem, 3 an answer.
    /// It leaves on its own once there was time to read it, unless pinned.
    fn live(&mut self, state: i32, text: &str) {
        // a step went wrong and said so: the AI tries another way, or the chain stops there with
        // no second message about it
        if state == 2 && screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst) {
            if self.goal.is_some() {
                crate::logging::trace(&format!("  шаг не вышел: {text}"));
                return proof::fail(text);
            }
            self.new_chain();
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        let heard = self.heard().unwrap_or_default();
        crate::logging::trace(&format!("  карточка [{}]: {}", ["работает", "готово", "проблема", "ответ"].get(state as usize).unwrap_or(&"?"), text.replace('\n', " / ")));
        self.last_card = (text.to_string(), state, heard.clone());
        self.put_card(state, text, &heard);
        if state == 0 {
            return self.still_working();
        }
        self.card_timer(match state {
            1 => 3,
            2 => 8,
            _ if text.chars().count() <= 90 => 12,
            _ => 25,
        });
    }

    /// Long work: whatever stood on the card must not go on its timer meanwhile.
    fn still_working(&mut self) {
        self.work_since = Some(Instant::now());
        self.card_id += 1;
    }

    fn put_card(&mut self, state: i32, text: &str, heard: &str) {
        self.card_task = false;
        self.card_buttons = CardButtons::None;
        if state == 0 {
            self.work_since.get_or_insert_with(Instant::now);
        } else {
            self.work_since = None;
        }
        self.guard_start();
        // all goes well: nothing on the screen but the dot on the taskbar
        if state <= 1 && !self.card_pinned {
            self.done_at = (state == 1).then(Instant::now);
            if let Some(p) = &self.pill {
                let _ = p.hide();
            }
            self.dot_apply(0.0);
            self.guide_sync();
            return self.esc_sync();
        }
        self.show_pill(3, text);
        let Some(p) = &self.pill else { return };
        p.set_kind(self.cfg.mascot() as i32);
        p.set_act_text("".into());
        p.set_stop_text("".into());
        p.set_state(state);
        p.set_heard(heard.into());
        // "поверх окон": only the words, as unnoticeable as the answers there
        p.set_plain(self.cfg.overlay_mode);
        p.set_plain_alpha(self.cfg.overlay_visible());
        // who answered (and what recognised the phrase): only about the phrase on the card now
        let by = self.live_heard.as_ref().filter(|_| !heard.is_empty() && state == 3).map(|h| llm::label_since(h.1)).unwrap_or_default();
        p.set_by(i18n::say(&by).into());
        p.set_pinned(self.card_pinned);
        let tint = parse_color(&self.memory.look.color);
        p.set_use_tint(tint.is_some());
        p.set_tint(tint.unwrap_or_default());
        let bg = parse_color(&self.memory.look.bg);
        p.set_use_bg(bg.is_some());
        p.set_bg(bg.unwrap_or_default());
        p.set_bg_alpha(self.memory.look.bg_alpha.clamp(0.15, 1.0));
        // bigger text, a wider card: "на весь экран" takes the screen's width
        let zoom = self.memory.look.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        let (cx, cy) = native::cursor_pos();
        let wa = native::work_area_at(cx, cy);
        let sw = wa.2 as f32 / p.window().scale_factor();
        let w = if zoom >= 2.9 { sw - 56.0 } else { (340.0 * zoom).min(sw - 56.0) };
        p.set_zoom(zoom);
        p.set_card_w(w.max(300.0));
        self.place_pill();
        self.dot_apply(0.0);
        self.raise_soon();
        self.guide_sync();
        self.esc_sync();
    }

    /// Ask the chosen AI which action the phrase means; when it is none, it is a question.
    /// `unaddressed`: said without the name, maybe not to us at all.
    fn ask_to_act(&mut self, text: String, unaddressed: bool) {
        // whatever chain was under way is over: a new request
        self.new_chain();
        screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        self.show_pill(2, "Думаю…");
        self.think(text, unaddressed, None, None);
    }

    /// The next part of a long request: what is done, what went wrong, and the screen as it is now.
    fn goal_next(&mut self, mut goal: Goal, trouble: Option<String>) {
        if goal.rounds >= GOAL_ROUNDS || goal.since.elapsed() > Duration::from_secs(GOAL_SECS) {
            let why = trouble.unwrap_or_else(|| "слишком много шагов".into());
            return self.goal_end(&goal, &why);
        }
        goal.rounds += 1;
        self.live(0, if trouble.is_some() { "Не вышло, пробую иначе…" } else { "Смотрю, что дальше…" });
        let said = goal.said.clone();
        self.think(said, false, Some(goal), trouble);
    }

    /// Told honestly: what was done and why the rest was not.
    fn goal_end(&mut self, goal: &Goal, why: &str) {
        screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        self.goal = None;
        let done = goal.done.iter().rev().take(2).rev().cloned().collect::<Vec<_>>().join(", ");
        self.acted(&goal.said, &format!("сделано: {}; не получилось: {why}", if done.is_empty() { "ничего" } else { &done }));
        self.asked = Some(Instant::now());
        if let Some(ear) = &mut self.ear {
            ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
        }
        let did = if done.is_empty() { String::new() } else { format!("Сделал: {done}. ") };
        self.live(2, &format!("{did}Не вышло: {why}. Скажи, как сделать иначе"));
    }

    fn think(&mut self, text: String, unaddressed: bool, goal: Option<Goal>, trouble: Option<String>) {
        let (id, chain, cfg) = (self.voice_id, self.chain_id, self.cfg.clone());
        let before = self.before().filter(|_| goal.is_none());
        let mut context = format!("{}{}", self.memory.for_prompt(), self.recent.for_prompt());
        if !self.files.is_empty() {
            let list: Vec<String> = self.files.iter().take(6).map(|p| p.display().to_string()).collect();
            context += &format!("Недавние файлы (новые первыми; «его / этот файл» — первый): {}\n", list.join(" | "));
        }
        if let Some((c, at)) = self.undo.as_ref().filter(|u| u.1.elapsed() < Duration::from_secs(300)) {
            let what = match c {
                Change::Zoom(_) => "размер текста карточки помощника",
                Change::Color(_) => "цвет текста карточки помощника",
                Change::Place(_) => "место карточки помощника",
                Change::Volume(_) => "громкость",
                Change::Typed(_) => "напечатал текст",
            };
            context += &format!("Последнее изменение помощника ({} с назад): {what}. «Ещё / больше / меньше / верни» без уточнений — про это.\n", at.elapsed().as_secs());
        }
        if self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90)) {
            context += "Помощник только что задал пользователю вопрос (см. ниже) — эта фраза, скорее всего, ответ на него.\n";
        }
        let drawn: String = self.ink.iter().flat_map(|d| d.labels.iter().map(|l| format!("надпись «{}»", l.text)).chain((!d.shapes.is_empty()).then(|| format!("фигуры ({})", d.shapes.len())))).collect::<Vec<_>>().join(", ");
        let fg = screen::foreground();
        std::thread::spawn(move || {
            // read while the user was speaking (prefetch), when it is the same window
            let screen::Snap { elems, focused, title, exe } = screen::snap_now_or_prefetched(fg);
            let scr = command::Screen { title: &title, exe: &exe, focused: &focused, elems: &elems, drawn: &drawn };
            // while a track plays, the window's title is the track and says nothing of the site
            let site = command::site_in_front(&title);
            if !site.is_empty() && !title.to_lowercase().contains(site) {
                context += &format!("В браузере открыт сайт {site}.com.\n");
            }
            if let Some(g) = &goal {
                context += "Просьба выполняется по частям, это её продолжение.\n";
                if !g.done.is_empty() {
                    context += &format!("Уже сделано и видно на экране: {}.\n", g.done.join("; "));
                }
                if let Some(t) = &trouble {
                    context += &format!("Последний шаг НЕ вышел: {t}. Не повторяй его так же, сделай другим способом.\n");
                }
                context += "Посмотри на окно и элементы ниже. Что-то осталось — сделай следующие шаги. Просьба уже выполнена — {\"do\":\"done\",\"text\":\"…\"}. Сделать нельзя — {\"do\":\"fail\",\"text\":\"почему\"}.\n";
            }
            let prompt = command::ai_prompt(&text, before.as_ref().map(|(a, d)| (a.as_str(), d.as_str())), unaddressed, &context, &scr);
            crate::logging::trace(&format!("  окно «{title}» ({exe}), элементов {}, поле: «{focused}», промпт {} знаков", elems.len(), prompt.chars().count()));
            let reply = llm::ask_agent(&cfg, prompt, Vec::new()).map(|text| llm::Reply { text, fallback: None });
            let mut cmds = reply.as_ref().ok().and_then(|r| command::from_ai_all(&r.text, &elems));
            let mut wrote = goal.as_ref().and_then(|g| g.wrote);
            if let Some(c) = cmds.as_mut() {
                command::steam_in_app(c, &text);
                (*c, wrote) = command::ask_before_enter(std::mem::take(c), &elems, &focused, wrote);
                if unaddressed {
                    command::for_room(c);
                }
            }
            let more = reply.as_ref().is_ok_and(|r| command::ai_more(&r.text));
            // the same steps at the same screen once more: going in circles
            let print = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (&title, elems.iter().map(|e| &e.name).collect::<Vec<_>>(), format!("{cmds:?}")).hash(&mut h);
                h.finish()
            };
            crate::logging::trace(&format!("  → {}", cmds.as_ref().map_or("не разобрал ответ — уходит вопросом".into(), |c| format!("{c:?}"))));
            // which actions were chosen (not the words): enough to see why something went wrong
            if let Some(c) = &cmds {
                let kinds: Vec<String> = c.iter().map(|c| format!("{c:?}").split(['(', ' ', '{']).next().unwrap_or("").to_string()).collect();
                log_err(&format!("agent chose: {}", kinds.join(", ")));
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // a new recording started meanwhile: this one is outdated
                    if a.voice.is_some() || a.voice_id != id || a.chain_id != chain {
                        return;
                    }
                    a.hide_pill();
                    if let (Some(g), Some(c)) = (&goal, &cmds) {
                        if g.tried.contains(&print) {
                            return a.goal_end(g, trouble.as_deref().unwrap_or("шаги ничего не меняют на экране"));
                        }
                        if !command::on_screen_only(c) {
                            return a.goal_end(g, "дальше нужно действие не на экране, скажи о нём отдельно");
                        }
                    }
                    let mut next = goal.unwrap_or_else(|| Goal { said: text.clone(), done: Vec::new(), rounds: 0, since: Instant::now(), more: false, tried: Vec::new(), wrote: None });
                    next.more = more;
                    next.wrote = wrote;
                    next.tried.push(print);
                    let first = next.rounds == 0;
                    match reply {
                        Ok(r) => match cmds {
                            Some(cmds) if matches!(cmds.as_slice(), [command::Cmd::Ignore]) => {
                                // talk in the room: no card about it; said to the assistant: told so
                                if unaddressed {
                                    a.live_heard = None;
                                } else {
                                    a.live(2, "Не понял, что сделать. Скажи иначе");
                                }
                            }
                            Some(cmds) => {
                                let talk = matches!(cmds.as_slice(), [command::Cmd::Ask(_)] | [command::Cmd::Confirm(..)] | [command::Cmd::Say(_)]);
                                if let Some(say) = command::ai_say(&r.text).filter(|_| !talk) {
                                    a.live(0, &say);
                                }
                                if first {
                                    a.remember_cmds(&cmds);
                                }
                                a.run_chain(cmds, &text, 0, Some(next))
                            }
                            // it meant to do something we cannot: said so, never answered as if it were done
                            // a phrase or an action we do not have: once more, told so
                            None if first && command::is_unknown_action(&r.text) => a.goal_next(next, Some("такого действия или готовой команды нет, выбери из списка".into())),
                            None if command::is_unknown_action(&r.text) => {
                                a.acted(&text, "не понял, как это сделать; ничего не сделано");
                                a.live(2, "Не понял, как это сделать. Скажи иначе или по шагам")
                            }
                            None if !first => a.goal_end(&next, "не понял, что делать дальше"),
                            None => a.card_question(text),
                        },
                        Err(e) if !first => a.goal_end(&next, &e),
                        Err(e) => a.live(2, &e.replace(llm::NEED_OTHER_KEY, "")),
                    }
                })
            });
        });
    }

    /// Carries out a voice command. `from_list`: matched by the ready phrases (an unknown program
    /// name then goes to the AI); `confirmed`: the user already said "да".
    fn do_cmd(&mut self, cmd: command::Cmd, said: &str, from_list: bool, confirmed: bool) {
        use command::Cmd;
        // "увеличь" / "мельче" alone right after the card's text was changed: the card again, not the page
        let card_fresh = matches!(&self.undo, Some((Change::Zoom(_), at)) if at.elapsed() < Duration::from_secs(120));
        let cmd = match cmd {
            Cmd::Task(t) if t.is_empty() => Cmd::Task(said.to_string()),
            Cmd::Keys(k, _) if from_list && card_fresh && (k == [phrases::VK_CTRL, 0xBB] || k == [phrases::VK_CTRL, 0xBD]) => {
                Cmd::CardSize(if k[1] == 0xBB { 1 } else { -1 })
            }
            // "сделай буквы крупнее" with no answer of ours on the screen: the page's own letters
            Cmd::CardSize(k @ (1 | -1)) if !card_fresh && !self.card_visible() && proof::in_browser(screen::foreground()) => {
                Cmd::Keys(if k == 1 { &[phrases::VK_CTRL, 0xBB] } else { &[phrases::VK_CTRL, 0xBD] }, 2)
            }
            c => c,
        };
        if !matches!(cmd, Cmd::Ask(_)) {
            self.asked = None;
        }
        tabs::NEW_TAB.store(quick::wants_new_tab(said), std::sync::atomic::Ordering::SeqCst);
        if !confirmed {
            if let Some(q) = command::confirm_question(&cmd) {
                return self.ask_confirm(cmd, said, &q);
            }
            // Claude Code works by itself, with files: asked first, unless switched off in the settings
            if matches!(cmd, Cmd::Task(_)) && !self.cfg.task_no_ask && llm::claude_exe().is_some() {
                return self.ask_confirm(cmd, said, "Отдать задачу Claude? Он сам создаст и изменит файлы");
            }
        }
        // a new request takes the old drawings and numbers away, unless it is about them
        if !matches!(
            cmd,
            Cmd::Ignore | Cmd::Draw(_) | Cmd::Point(_) | Cmd::InkUndo | Cmd::InkClear | Cmd::ClickMark | Cmd::Erase(_) | Cmd::Ask(_) | Cmd::Confirm(..) | Cmd::ShowLabels | Cmd::HideLabels | Cmd::ClickNumber(_)
        ) {
            self.wipe_old();
        }
        match cmd {
            Cmd::Ignore => {}
            Cmd::Switch(p, m) => {
                self.switch_by_voice(p, m);
                self.acted(said, "сменили нейросеть");
            }
            Cmd::Done(ok, text) => {
                let did = self.goal.take().map(|g| g.done.join(", ")).filter(|d| !d.is_empty());
                self.acted(said, &format!("{}{text}", did.map(|d| format!("{d}; ")).unwrap_or_default()));
                screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
                self.live(if ok { 1 } else { 2 }, &text);
            }
            Cmd::Question(q) => self.card_question(if q.is_empty() { said.to_string() } else { q }),
            Cmd::Say(answer) => {
                self.show_card(&answer);
                self.acted(said, &answer);
            }
            Cmd::Task(task) => self.run_task(said, &task),
            Cmd::Project { unity, claude, name } => self.open_project(said, unity, claude, name),
            Cmd::Repeat => {
                // an "ещё" in a talk long after the command must not do it again
                let fresh = self.last_cmds_at.is_some_and(|t| t.elapsed() < Duration::from_secs(300));
                let last = if fresh { self.last_cmds.clone() } else { Vec::new() };
                if last.is_empty() {
                    return self.flash_pill("Пока нечего повторять");
                }
                self.do_cmds(last, said);
            }
            Cmd::Timer { secs, label } => {
                self.cfg.reminders.push((chrono::Local::now().timestamp() + secs as i64, label.clone()));
                self.save_now();
                self.start_timer(secs, label);
            }
            Cmd::Later { secs, what } => {
                let words = command::later_words(&what);
                self.later.insert(self.timer_seq + 1, what);
                self.start_timer(secs, words.clone());
                let text = format!("{}{} через {}", words.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(), words.chars().skip(1).collect::<String>(), phrases::say_duration(secs));
                self.flash_pill(&text);
                self.acted(said, &text);
            }
            Cmd::TimerDrop(of) => {
                let Some(i) = self.timers.iter().position(|t| phrases::same_thing(&of, &t.2)) else {
                    return self.live(2, &format!("Не нашёл напоминание про «{of}»"));
                };
                let (id, _, label) = self.timers.remove(i);
                self.later.remove(&id);
                if let Some(k) = self.cfg.reminders.iter().position(|r| r.1 == label) {
                    self.cfg.reminders.remove(k);
                    self.save_now();
                }
                self.flash_pill(&format!("Убрал напоминание «{label}»"));
            }
            Cmd::TimerCancel => {
                let n = self.timers.len();
                self.timers.clear();
                self.later.clear();
                self.cfg.reminders.clear();
                self.save_now();
                self.flash_pill(if n == 0 { "Таймеров нет" } else { "Таймер отменён" });
            }
            Cmd::FollowSecs(n) => {
                self.cfg.voice_follow = Some(n);
                self.save_now();
                let text = if n == 0 { "Теперь после команды жду имя".to_string() } else { format!("После команды слушаю без имени {n} с") };
                self.live(1, &text);
                self.acted(said, &text);
            }
            Cmd::TimerLeft => {
                let now = Instant::now();
                let text = match self.timers.iter().min_by_key(|t| t.1) {
                    Some((_, end, _)) => format!("Осталось {}", phrases::say_duration(end.saturating_duration_since(now).as_secs().max(1))),
                    None => "Таймеров нет".into(),
                };
                self.note_card(3, &text);
            }
            // found on the screen first, then pressed and checked
            Cmd::Click { .. } | Cmd::Pick(_) | Cmd::Full(_) | Cmd::Skip => self.run_chain(vec![cmd], said, 0, None),
            Cmd::OnScreen => {
                self.new_chain();
                screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
                match study::mode_of(said) {
                    study::Mode::Look => self.screen_task(said.to_string()),
                    m => self.study(said.to_string(), m),
                }
            }
            Cmd::Wrong => {
                self.new_chain();
                if !self.chain_words("не то") {
                    self.live(3, "Понял, не то. Скажи, что нужно было сделать");
                }
            }
            Cmd::Point(what) => self.point_at(what, said),
            Cmd::ClickMark => {
                let Some((x, y, name)) = self.mark_at.clone() else { return self.flash_pill("Сначала спроси «где тут …»") };
                self.ink_drop_marks();
                let risky = screen::is_risky(&name);
                self.do_cmd(Cmd::ClickAt { x, y, name, how: 0, risky }, said, false, false);
            }
            Cmd::Draw(what) => self.draw(what),
            Cmd::InkUndo => {
                if self.ink.pop().is_none() {
                    return self.flash_pill("Нечего убирать");
                }
                self.ink_show();
                self.flash_pill("Убрал");
            }
            // "сотри всё" with no drawings: the text, but only after a "да"; "сотри рисунок" is never the text
            Cmd::InkClear if self.ink.is_empty() && command::normalize(said) == "сотри все" => {
                return self.do_cmd(Cmd::Erase(true), said, false, false);
            }
            Cmd::InkClear => {
                let had = !self.ink.is_empty();
                self.ink.clear();
                self.mark_at = None;
                self.ink_show();
                self.flash_pill(if had { "Экран чистый" } else { "Рисунков нет" });
            }
            Cmd::Look(c) => self.look_cmd(c, said),
            Cmd::CardColor(c) => {
                self.undo = Some((Change::Color(self.memory.look.color.clone()), Instant::now()));
                self.acted(said, "поменял цвет текста карточки");
                self.memory.look.color = c.clone();
                self.memory.save();
                self.reshow_card(if c.is_empty() { "Обычный цвет" } else { "Так?" });
            }
            Cmd::CardPlace(where_) => {
                // "" = back where it stands at first
                let to = if where_.is_empty() { Some((0, 1)) } else { memory::place_of(&where_, self.memory.look.place) };
                if let Some(p) = to {
                    self.undo = Some((Change::Place(self.memory.look.place), Instant::now()));
                    self.acted(said, "передвинул карточку");
                    self.memory.look.place = p;
                    self.memory.look.card_xy = None;
                    self.memory.save();
                }
                self.reshow_card(if where_.is_empty() { "Встала на место" } else { "Здесь?" });
            }
            Cmd::CardPin(on) => {
                self.card_pinned = on;
                if on {
                    self.reshow_card("Закрепил");
                } else {
                    self.flash_pill("Открепил");
                }
            }
            Cmd::CardHide => {
                self.card_pinned = false;
                self.live_heard = None;
                self.ink.clear();
                self.mark_at = None;
                self.ink_show();
                if let Some(p) = &self.pill {
                    let _ = p.hide();
                }
            }
            Cmd::CardShow => {
                let (text, ..) = self.last_card.clone();
                if text.is_empty() {
                    return self.flash_pill("Пока нечего показать");
                }
                self.live(3, &text);
            }
            Cmd::Remember(fact) => {
                self.memory.remember(&fact);
                self.flash_pill(&format!("Запомнил: {}", fact.trim().trim_end_matches('.')));
            }
            Cmd::ListMemory => {
                let list = self.memory.listing();
                self.live(3, &list);
            }
            Cmd::Forget(about) => {
                let n = self.memory.forget(&about);
                self.flash_pill(&if n == 0 { format!("Не нашёл в памяти «{about}»") } else { format!("Забыл ({n})") });
            }
            Cmd::ForgetLast => match self.memory.forget_last() {
                Some(f) => self.flash_pill(&format!("Забыл: {}", f.text)),
                None => self.flash_pill("Память и так пуста"),
            },
            Cmd::ForgetAll => {
                self.memory.forget_all();
                self.recent.clear();
                self.flash_pill("Всё забыл");
            }
            Cmd::ForgetTalk => {
                self.recent.clear();
                self.last_action = None;
                self.flash_pill("Начинаем с чистого листа");
            }
            Cmd::TypeInto { ref field, .. } if !field.is_empty() => self.run_chain(vec![cmd], said, 0, None),
            Cmd::TypeInto { text, .. } => self.type_into(text),
            Cmd::CloseTab(name) => {
                let word = command::site_word(&name).unwrap_or_else(|| name.clone());
                self.show_pill(2, "Ищу вкладку…");
                let (id, said) = (self.voice_id, said.to_string());
                let busy = proof::Busy::new();
                std::thread::spawn(move || {
                    let res = command::close_tab(&word);
                    drop(busy);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| {
                            if a.voice.is_some() || a.voice_id != id {
                                return;
                            }
                            match res {
                                Ok(t) => {
                                    a.flash_pill(&t);
                                    a.acted(&said, &t);
                                }
                                Err(t) => a.live(2, &t),
                            }
                        })
                    });
                });
            }
            Cmd::Erase(all) => {
                let fresh = self.last_typed.filter(|(_, at)| at.elapsed() < Duration::from_secs(180)).map(|(n, _)| n);
                match fresh.filter(|_| !all) {
                    Some(n) => command::press(&[0x08], n as u32),
                    // "сотри" with nothing typed by voice lately: never the whole document
                    // nothing typed by voice lately: the whole text only after a "да" (or the button)
                    None if !all => {
                        let what = Cmd::Erase(true);
                        self.confirm = Some((what.clone(), said.to_string(), Instant::now()));
                        if let Some(ear) = &mut self.ear {
                            ear.follow = Some((Instant::now() + Duration::from_secs(20), 3));
                        }
                        return self.card_with_buttons(3, "Голосом я ничего не печатал. Стереть весь текст в поле? Скажи «да» или «нет»", "Стереть", "Нет", CardButtons::Do(what, said.to_string()));
                    }
                    None => {
                        command::press(&[0x11, 0x41], 1);
                        std::thread::sleep(Duration::from_millis(60));
                        command::press(&[0x08], 1);
                    }
                }
                self.last_typed = None;
                self.flash_pill("Стёр");
                self.acted(said, "стёр написанное");
            }
            Cmd::CardSize(k) => {
                let was = self.memory.look.zoom;
                // "больше" again after "+20 px": the same step once more
                let step = match &self.undo {
                    Some((Change::Zoom(prev), at)) if at.elapsed() < Duration::from_secs(120) && (k == 1 || k == -1) && (was - prev).abs() > 0.05 => Some((was - prev).abs()),
                    _ => None,
                };
                let z = match (k, step) {
                    (9, _) => 3.0,
                    (0, _) => 1.0,
                    (1, Some(s)) => was + s,
                    (_, Some(s)) => was - s,
                    (1, None) => was * 1.35,
                    _ => was / 1.35,
                };
                self.set_zoom(z, said);
                let px = (CARD_FONT * self.memory.look.zoom).round();
                self.reshow_card(&if k == 9 { "Крупно, на весь экран".to_string() } else if k == 0 { "Обычный размер".to_string() } else { format!("Текст {px} px. Так?") });
            }
            Cmd::CardPx { px, set } => {
                let now = CARD_FONT * self.memory.look.zoom;
                let want = if set { px as f32 } else { now + px as f32 };
                self.set_zoom(want / CARD_FONT, said);
                let got = (CARD_FONT * self.memory.look.zoom).round();
                self.reshow_card(&format!("Текст {got} px («верни обратно» — как было)"));
            }
            Cmd::Undo => self.undo_last(said, from_list),
            Cmd::Ask(q) => {
                self.asked = Some(Instant::now());
                self.live(3, &q);
                self.acted(said, &format!("не понял и переспросил: «{q}»"));
                // the answer counts without the name, a little longer than usual
                if let Some(ear) = &mut self.ear {
                    ear.follow = Some((Instant::now() + Duration::from_secs(60), 4));
                }
            }
            Cmd::Confirm(_, cmds) => {
                let n = cmds.len();
                self.run_chain(cmds, said, n, None)
            }
            Cmd::OpenFile { name, ext, place, with } => self.open_file(name, ext, place, with, said),
            Cmd::NewFile { name, ext, place, with } => {
                let ext = if ext.is_empty() && name.is_empty() { "txt".to_string() } else { ext };
                match files::create(&name, &ext, &place) {
                    Ok(p) => {
                        self.remember_file(&p);
                        let fname = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                        let where_ = files::place_name(&place);
                        if ext == "dir" {
                            self.live(1, &format!("Создал папку «{fname}» {where_}"));
                            self.acted(said, &format!("создал папку {}", p.display()));
                            return;
                        }
                        // VS Code in front, or named: the file opens there
                        let fg = native::process_name(screen::foreground()).to_lowercase();
                        let with = if with.is_empty() && fg == "code.exe" { "code".to_string() } else { with };
                        let opened = files::open_with(&p, &with);
                        let note = match &opened {
                            Ok(_) => format!("Создал {fname} {where_} и открыл"),
                            Err(e) => format!("Создал {fname} {where_}. {e}"),
                        };
                        self.live(1, &note);
                        self.acted(said, &format!("создал пустой файл {}", p.display()));
                    }
                    Err(e) => self.live(2, &format!("Не получилось создать файл: {e}")),
                }
            }
            // a song asked for while SoundCloud is in front: from SoundCloud
            Cmd::Play(q) if command::site_in_front(&wintext::title(screen::foreground())) == "soundcloud" && !command::normalize(said).contains("ютуб") => self.do_cmd(Cmd::PlaySc(q), said, from_list, confirmed),
            Cmd::Like => self.like(said),
            // "включи": done off the window's thread, and only "играю" when it really plays
            Cmd::Media(media::Act::Play) => {
                self.live(0, "Включаю…");
                let said = said.to_string();
                let cfg = self.cfg.clone();
                let busy = proof::Busy::new();
                std::thread::spawn(move || {
                    let _busy = busy;
                    let res = command::play_now().or_else(|e| play_by_eye(&cfg).ok_or(e));
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| match res {
                            Ok(note) => {
                                a.live(1, &note);
                                a.acted(&said, &note);
                            }
                            Err(e) => {
                                a.acted(&said, &format!("не получилось включить: {e}"));
                                a.live(2, &e);
                            }
                        })
                    });
                });
            }
            // pause, next, seek: done, then the player is asked whether it took it
            Cmd::Media(act) => {
                let said = said.to_string();
                let busy = proof::Busy::new();
                std::thread::spawn(move || {
                    let res = command::media_sure(act);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| {
                            match res {
                                Ok(note) => {
                                    a.flash_pill(&note);
                                    a.acted(&said, &note);
                                }
                                Err(e) => {
                                    a.acted(&said, &format!("не получилось: {e}"));
                                    a.live(2, &e);
                                }
                            }
                            drop(busy);
                        })
                    });
                });
            }
            Cmd::ShowLabels => self.show_labels(),
            Cmd::HideLabels => self.hide_labels(),
            Cmd::ClickNumber(n) => {
                let Some((elems, _)) = &self.labels else { return self.flash_pill("Сначала скажи «покажи кнопки»") };
                let Some(e) = elems.get(n as usize - 1).cloned() else { return self.flash_pill(&format!("Номера {n} нет")) };
                // the number turns green for a moment, then the click
                if let Some(w) = &self.labels_win {
                    w.set_picked(n as i32);
                }
                let said = said.to_string();
                Timer::single_shot(Duration::from_millis(260), move || {
                    with_app(move |a| {
                        a.hide_labels();
                        let risky = screen::is_risky(&e.name);
                        a.do_cmd(Cmd::ClickAt { x: e.x, y: e.y, name: e.name, how: 0, risky }, &said, false, false);
                    })
                });
            }
            cmd => {
                // the volume before, for "верни как было"
                if let Cmd::Volume { set, by } = &cmd {
                    if set.is_some() || *by != 0 {
                        if let Some(v) = system::volume() {
                            self.undo = Some((Change::Volume(v), Instant::now()));
                        }
                    }
                }
                if !command::slow(&cmd) {
                    let res = command::run(&cmd);
                    return self.ran(cmd, res, said, from_list);
                }
                // a sleep inside, a program being started, a player that does not answer: the window lives on
                let (id, voice, said) = (self.chain_id, self.voice_id, said.to_string());
                let busy = proof::Busy::new();
                std::thread::spawn(move || {
                    let res = command::run_apart(&cmd);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| {
                            // another request came meanwhile, or is being said: its card is not to be covered
                            let free = a.voice.is_none() && a.voice_id == voice;
                            if a.chain_id == id && (free || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst)) {
                                a.ran(cmd, res, &said, from_list);
                            } else if let Ok(note) = res {
                                a.keep_typed(&cmd);
                                a.acted(&said, &format!("{note} ({cmd:?})"));
                            }
                            drop(busy);
                        })
                    });
                });
            }
        }
    }

    /// How much was typed, for "верни" and "сотри".
    fn keep_typed(&mut self, cmd: &command::Cmd) {
        if let command::Cmd::Type(t) | command::Cmd::TypeAt { text: t, .. } = cmd {
            self.last_typed = Some((t.chars().count(), Instant::now()));
            self.undo = Some((Change::Typed(t.chars().count()), Instant::now()));
        }
    }

    /// What `command::run` answered: to the card, for "верни" and for a correction.
    fn ran(&mut self, cmd: command::Cmd, res: Result<String, String>, said: &str, from_list: bool) {
        use command::Cmd;
        match res {
            Ok(note) => {
                self.keep_typed(&cmd);
                // a step that shows on the screen: "готово" only after it is seen there
                if proof::checked(&cmd) && screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst) {
                    self.live(0, &doing(&note));
                    self.note = Some(did(&note));
                } else if matches!(cmd, Cmd::Time | Cmd::Date | Cmd::Battery | Cmd::NowPlaying | Cmd::Volume { set: None, by: 0 }) {
                    self.note_card(3, &note); // asked to know it
                } else {
                    self.flash_pill(&note);
                }
                // what exactly was done matters for a correction
                self.acted(said, &format!("{note} ({cmd:?})"));
            }
            Err(_) if from_list && matches!(cmd, Cmd::Open(_) | Cmd::Close(_) | Cmd::Focus(_) | Cmd::CloseTab(_)) => self.ask_to_act(said.to_string(), false),
            Err(note) => self.live(2, &note),
        }
    }

    fn ask_confirm(&mut self, cmd: command::Cmd, said: &str, question: &str) {
        self.confirm = Some((cmd.clone(), said.to_string(), Instant::now()));
        if self.cfg.overlay_mode {
            // no buttons there: only by voice
            self.live(3, &format!("{question} Скажи «да» или «нет»"));
        } else {
            self.card_with_buttons(3, question, "Да", "Нет", CardButtons::Do(cmd, said.to_string()));
        }
        // the answer counts without the name
        if let Some(ear) = &mut self.ear {
            ear.follow = Some((Instant::now() + Duration::from_secs(20), 3));
        }
    }

    fn open_project(&mut self, said: &str, unity: bool, claude: bool, name: Option<String>) {
        let list = command::projects();
        if list.is_empty() {
            return self.flash_pill("Не нашёл проектов (список Unity Hub пуст)");
        }
        if let Some(p) = command::find_project(&list, name.as_deref(), unity && !claude) {
            return self.project_found(said, unity, claude, p);
        }
        // a name the sound-alike did not catch: the AI picks it from the list
        self.show_pill(2, "Ищу проект…");
        let (id, cfg, said) = (self.voice_id, self.cfg.clone(), said.to_string());
        std::thread::spawn(move || {
            let reply = llm::ask_agent(&cfg, command::pick_prompt(&list, &said), Vec::new()).map(|text| llm::Reply { text, fallback: None });
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.voice.is_some() || a.voice_id != id {
                        return;
                    }
                    match reply.ok().and_then(|r| command::picked(&list, &r.text)) {
                        Some(p) => a.project_found(&said, unity, claude, p),
                        None => a.flash_pill(&format!("Не понял, какой проект: «{}»", name.unwrap_or_default())),
                    }
                })
            });
        });
    }

    fn project_found(&mut self, said: &str, unity: bool, claude: bool, p: command::Project) {
        let mut done = Vec::new();
        let mut errors = Vec::new();
        if unity {
            match command::open_in_unity(&p) {
                Ok(()) => done.push("Unity"),
                Err(e) => errors.push(e),
            }
        }
        if claude {
            match command::open_claude_in(&p, &claudewatch::new_id()) {
                Ok(()) => {
                    done.push("Claude Code");
                }
                Err(e) => errors.push(e),
            }
        }
        let note = if done.is_empty() { errors.join("; ") } else { format!("«{}»: открываю {}", p.title, done.join(" и ")) };
        self.note_card(if done.is_empty() { 2 } else { 1 }, &note);
        self.acted(said, &format!("{note} — папка {}", p.path.display()));
    }

    fn voice_question(&mut self, text: String, selection: String) {
        self.new_chat();
        if selection.trim().is_empty() {
            self.send(Request { text: text.clone(), voice: true, ..Default::default() }, Some(text.clone()), text, false);
        } else {
            let q = format!("{} — {text}", selection.trim());
            self.send(Request { text: selection.clone(), extra: text, voice: true, ..Default::default() }, Some(selection), q, false);
        }
        if self.cfg.overlay_mode {
            self.show_overlay();
        } else {
            self.show_window();
        }
    }

    /// Esc, a too short press: the recording is thrown away.
    fn voice_cancel(&mut self) {
        let Some(mut v) = self.voice.take() else { return };
        drop(v.rec.take());
        self.voice_timer.stop();
        self.drop_escape_key();
        self.ear_busy = None;
        self.hide_pill();
        let ui = self.ui();
        ui.set_recording(false);
        ui.set_transcribing(false);
        if let Some((id, card)) = self.interrupted.take().filter(|_| !v.transcribing && v.by_key && self.voice_id == v.id) {
            self.voice_id = id;
            self.live(0, &card);
        }
    }

    fn drop_escape_key(&mut self) {
        if let Some(hk) = self.esc_hotkey.take() {
            let _ = self.hot_mgr.unregister(hk);
            self.hot_ids.remove(&hk.id());
        }
    }

    /// A problem with the voice: in the pill for a few seconds, or as a line in the open window.
    fn voice_problem(&mut self, text: &str, action: &str, popup: bool) {
        if let Some(mut v) = self.voice.take() {
            drop(v.rec.take());
        }
        self.voice_timer.stop();
        self.drop_escape_key();
        let ui = self.ui();
        ui.set_recording(false);
        ui.set_transcribing(false);
        if popup && action.is_empty() {
            self.put_card(2, text, "");
            return self.card_timer(8);
        }
        self.hide_pill();
        if popup {
            // a button is needed: show it in the window
            self.new_chat();
            self.turns.push(Answer {
                text: text.to_string(),
                req: None,
                is_error: true,
                record_q: None,
                question: i18n::tr("Голосовой ввод"),
                    note: String::new(),
                action: action.to_string(),
                open: true,
                waiting: false,
                ..Default::default()
            });
            self.render();
            self.show_window();
        } else {
            self.toast(text);
            if action == "mic" {
                native::open_url("ms-settings:privacy-microphone");
            } else if action == "settings" {
                self.open_settings();
            }
        }
    }

    /// Phases 0 (recording) and 1 (working out the words): the mascot by the pointer, no card.
    /// 2: a message or work in progress. 3: the card itself.
    fn show_pill(&mut self, phase: i32, message: &str) {
        if phase <= 1 {
            if let Some(p) = &self.pill {
                let _ = p.hide();
            }
            self.dot_apply(0.0);
            return self.esc_sync();
        }
        if phase == 2 {
            let heard = self.heard().unwrap_or_default();
            let state = if message.ends_with('…') { 0 } else if is_problem(message) { 2 } else { 1 };
            self.put_card(state, message, &heard);
            if state == 0 {
                self.still_working();
            }
            return;
        }
        if self.pill.is_none() {
            match VoicePill::new() {
                Ok(p) => {
                    p.on_dismiss(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.hide_pill()));
                    });
                    p.on_act(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.card_button(true)));
                    });
                    p.on_stop(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.card_button(false)));
                    });
                    p.on_open_chat(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.card_to_chat()));
                    });
                    // moved at once: a delayed move would add up the same shift twice
                    p.on_drag(|dx, dy| with_app(move |a| a.card_drag(dx, dy)));
                    p.on_dropped(|| with_app(move |a| a.memory.save()));
                    let t = p.global::<Theme>();
                    t.set_dark(self.dark);
                    set_custom_theme(&t, self.cfg.custom_rgb());
                    t.set_accent_name(self.cfg.accent().into());
                    self.pill = Some(p);
                }
                Err(e) => return log_err(&format!("voice card: {e}")),
            }
        }
        let Some(p) = &self.pill else { return };
        p.set_message(i18n::say(message).into());
        if !p.window().is_visible() {
            // it slides in
            p.set_on(false);
            let _ = p.show();
            Timer::single_shot(Duration::from_millis(40), || {
                with_app(move |a| {
                    if let Some(p) = &a.pill {
                        p.set_on(true);
                    }
                })
            });
        }
    }

    /// The whole of a long answer: the chat with it.
    fn card_to_chat(&mut self) {
        let (text, _, heard) = self.last_card.clone();
        self.hide_pill();
        if self.turns.is_empty() {
            self.turns.push(Answer { text: i18n::say(&text), question: heard, open: true, ..Default::default() });
            self.composer = Some(Composer::FollowUp);
            self.ui().set_composer_on(true);
            self.update_placeholder();
            self.render();
        }
        self.open_chat();
    }

    fn card_visible(&self) -> bool {
        self.pill.as_ref().is_some_and(|p| p.window().is_visible())
    }

    /// The card goes after `secs`, but never from under the mouse.
    fn card_timer(&mut self, secs: u64) {
        fn wait(card: u64, voice: u64, secs: u64) {
            Timer::single_shot(Duration::from_secs(secs), move || {
                with_app(move |a| {
                    if a.voice.is_some() || a.voice_id != voice || a.card_id != card || a.card_pinned {
                        return;
                    }
                    if a.pill.as_ref().is_some_and(|p| p.get_hovered()) {
                        return wait(card, voice, 2);
                    }
                    a.live_heard = None;
                    a.drop_question();
                    a.hide_pill();
                })
            });
        }
        self.card_id += 1;
        wait(self.card_id, self.voice_id, secs);
    }

    /// Esc closes one thing at a time, whatever window is in front: the recording, the drawings and
    /// numbers, the words over the windows, the card, the chat. The key is taken only while there is
    /// something to close.
    fn esc_sync(&mut self) {
        let need = !self.keys_off_for_game
            && (self.voice.as_ref().is_some_and(|v| v.popup) || !self.ink.is_empty() || self.labels.is_some() || (self.visible && self.overlay_view) || self.card_visible() || (self.work_since.is_some() && !self.card_task));
        if !need {
            return self.drop_escape_key();
        }
        if self.esc_hotkey.is_none() {
            if let Ok(hk) = HotKey::from_str("Escape") {
                if self.hot_mgr.register(hk).is_ok() {
                    self.hot_ids.insert(hk.id(), SLOT_ESCAPE);
                    self.esc_hotkey = Some(hk);
                }
            }
        }
    }

    /// Everything of the assistant's off the screen at once, and what it is thinking about dropped.
    /// The question "да или нет?" is gone from the screen: a later "да" is about something else.
    fn drop_question(&mut self) {
        if self.confirm.take().is_some() {
            self.after_yes.clear();
            self.goal = None;
        }
    }

    /// A question waits for its "да" now (20 s, as long as its card stands).
    fn asking(&self) -> bool {
        self.confirm.as_ref().is_some_and(|c| c.2.elapsed() < Duration::from_secs(20))
    }

    /// The user's own request is under way: a reminder or a background task waits with its card.
    fn busy_for_user(&self) -> bool {
        self.voice.is_some() || self.asking() || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst) || (self.work_since.is_some() && !self.card_task)
    }

    /// Shows it when the user's own request is over (at once, when there is none).
    fn when_free(&mut self, f: impl FnOnce(&mut App) + 'static) {
        if !self.busy_for_user() {
            return f(self);
        }
        Timer::single_shot(Duration::from_millis(700), move || with_app(move |a| a.when_free(f)));
    }

    fn esc_step(&mut self) {
        self.drop_question();
        // "Скажи, что сделать" waits for nothing any more: the next phrase is not its answer
        self.asked = None;
        if self.voice.is_some() {
            self.voice_cancel();
        } else if self.labels.is_some() || !self.ink.is_empty() || self.card_visible() || (self.work_since.is_some() && !self.card_task) {
            if self.work_since.take().is_some() && !study::running() && self.task_bg.is_none() {
                self.voice_id += 1;
                self.new_chain();
                screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            if self.labels.is_some() {
                self.hide_labels();
            }
            self.ink_wipe();
            self.card_pinned = false;
            self.live_heard = None;
            self.hide_pill();
        } else if self.visible && self.overlay_view {
            self.hide_window();
        }
        self.esc_sync();
    }

    fn place_pill(&mut self) {
        let Some(p) = self.pill.as_ref().filter(|p| p.window().is_visible()) else { return };
        let plain = p.get_plain();
        let (cx, cy) = native::cursor_pos();
        let wa = native::work_area_at(cx, cy);
        let scale = p.window().scale_factor();
        let (w, ht) = ((p.get_card_w() * scale) as u32, (p.get_card_height() * scale) as u32);
        let margin = (20.0 * scale) as i32;
        let (px, py) = self.memory.look.place;
        let mut x = match px {
            -1 => wa.0 + margin,
            1 => wa.0 + wa.2 - w as i32 - margin,
            _ => wa.0 + (wa.2 - w as i32) / 2,
        };
        let mut y = match py {
            -1 => wa.1 + margin,
            0 => wa.1 + (wa.3 - ht as i32) / 2,
            _ => wa.1 + wa.3 - ht as i32 - margin,
        };
        if let Some((cx, cy)) = self.memory.look.card_xy {
            (x, y) = native::clamp_to_screen(cx, cy, w, ht);
        } else if self.visible && !self.overlay_view {
            // the chat is open there: the card takes the free side
            let c = self.window_rect();
            let (cw, ch) = (c.w as i32, c.h as i32);
            if x < c.x + cw && c.x < x + w as i32 && y < c.y + ch && c.y < y + ht as i32 {
                let (left, right) = (c.x - wa.0, wa.0 + wa.2 - (c.x + cw));
                x = if left > right { (c.x - w as i32 - margin / 2).max(wa.0) } else { (c.x + cw + margin / 2).min(wa.0 + wa.2 - w as i32) };
            }
        }
        if plain {
            if let Some(dark) = native::screen_is_dark(x, y, w as i32, ht as i32) {
                p.set_on_dark(dark);
            }
        }
        p.window().with_winit_window(|w| {
            let _ = w.set_cursor_hittest(!plain);
        });
        match hwnd_of(p.window()) {
            Some(h) => {
                native::overlay_style(h, false);
                native::set_window_rect(h, x, y, w, ht);
            }
            // just shown for the first time: Windows has no window for it yet
            None => Timer::single_shot(Duration::from_millis(30), || with_app(move |a| a.place_pill())),
        }
    }

    fn hide_pill(&mut self) {
        // a pinned card stays: it comes back after a recording or a "Думаю…"
        if self.card_pinned && self.voice.is_none() {
            let (text, state, heard) = self.last_card.clone();
            if !text.is_empty() {
                return self.put_card(state, &text, &heard);
            }
        }
        self.work_since = None;
        if let Some(p) = &self.pill {
            let _ = p.hide();
        }
        self.guide_sync();
        self.esc_sync();
        if !self.visible && self.ear.is_none() {
            Self::trim_memory_soon();
        }
    }

    fn turn_action(&mut self, action: &str) {
        match action {
            "other-key" => self.open_settings(),
            "mic" => native::open_url("ms-settings:privacy-microphone"),
            _ => self.open_settings(),
        }
    }

    // ---------- settings ----------

    fn toggle_settings(&mut self) {
        if self.ui().get_settings_open() {
            self.close_settings();
        } else {
            self.open_settings();
        }
    }

    /// Settings open inside the same window, at the same size.
    /// The ways of speaking and their keys, in the settings.
    fn fill_voice_ui(&mut self) {
        let ui = self.ui();
        let names: Vec<slint::SharedString> = config::VOICE_KEYS.iter().map(|k| i18n::tr(k.1).into()).collect();
        let mut tests = names.clone();
        tests.push(i18n::tr("Нет, только голосом").into());
        let idx = |vk: u32| config::VOICE_KEYS.iter().position(|k| k.0 == vk).unwrap_or(0) as i32;
        ui.set_voice_key_names(std::rc::Rc::new(slint::VecModel::from(names)).into());
        ui.set_test_key_names(std::rc::Rc::new(slint::VecModel::from(tests)).into());
        ui.set_voice_hold(self.cfg.voice_hold());
        ui.set_voice_tap(self.cfg.voice_tap());
        ui.set_helper_on(self.cfg.helper());
        ui.set_task_ask(!self.cfg.task_no_ask);
        ui.set_voice_name(self.cfg.voice_name);
        ui.set_mascot_kind(self.cfg.mascot() as i32);
        ui.set_hold_key_index(idx(self.cfg.hold_vk()));
        ui.set_tap_key_index(idx(self.cfg.tap_vk()));
        let t = self.cfg.test_vk();
        ui.set_test_key_index(if t == 0 { config::VOICE_KEYS.len() as i32 } else { idx(t) });
        let f = self.cfg.follow_secs();
        let fi = config::FOLLOW_STEPS.iter().position(|&x| x >= f).unwrap_or(config::FOLLOW_STEPS.len() - 1);
        ui.set_voice_follow_index(fi as i32);
        let profile = wake::Profile::load(&config::data_dir());
        ui.set_wake_recorded(profile.is_some());
        ui.set_wake_ready(profile.is_some() || local_stt::available_now());
        ui.set_wake_name(profile.map(|p| p.name).unwrap_or_else(|| "Минти".into()).into());
    }

    /// A switch or a key changed in the settings.
    fn voice_modes_changed(&mut self) {
        let ui = self.ui();
        self.cfg.voice_no_hold = !ui.get_voice_hold();
        self.cfg.voice_no_tap = !ui.get_voice_tap();
        self.cfg.helper = Some(ui.get_helper_on());
        self.cfg.task_no_ask = !ui.get_task_ask();
        let name = ui.get_voice_name();
        let key = |i: i32| config::VOICE_KEYS.get(i.max(0) as usize).map(|k| k.0);
        self.cfg.voice_hold_vk = key(ui.get_hold_key_index());
        self.cfg.voice_tap_vk = key(ui.get_tap_key_index());
        self.cfg.test_vk = Some(key(ui.get_test_key_index()).unwrap_or(0));
        self.cfg.voice_follow = config::FOLLOW_STEPS.get(ui.get_voice_follow_index().max(0) as usize).copied();
        // no recognition on this computer: the name can only be told by its recordings. Recorded
        // first, the switch goes on after that
        if name && !local_stt::available_now() && wake::Profile::load(&config::data_dir()).is_none() {
            ui.set_voice_name(false);
            self.cfg.voice_name = false;
            self.save_now();
            self.apply_voice_modes();
            return self.wake_setup_open();
        }
        self.cfg.voice_name = name;
        self.save_now();
        self.apply_voice_modes();
    }

    /// The helper on or off as a whole; the keys to the keyboard watcher, the listening for the name.
    fn apply_voice_modes(&mut self) {
        let on = self.cfg.helper();
        HELPER_ON.store(on, std::sync::atomic::Ordering::SeqCst);
        if !on {
            command::unwatch();
            self.game_timer.stop();
            command::GAMING.store(false, std::sync::atomic::Ordering::SeqCst);
            if self.ear.is_some() {
                self.ear_off_quiet();
            }
            system::stop_watch_output();
            local_stt::unload();
            llm::claude_spare_stop();
            return;
        }
        if !cfg!(feature = "lab") {
            if let Err(e) = command::watch(|k| with_app(move |a| a.command_key(k))) {
                log_err(&format!("right shift: {e}"));
            }
        }
        if !self.game_timer.running() {
            self.game_timer.start(TimerMode::Repeated, Duration::from_secs(2), || with_app(move |a| a.game_check()));
        }
        command::set_keys(self.cfg.voice_hold(), self.cfg.voice_tap(), self.cfg.hold_vk(), self.cfg.tap_vk(), self.cfg.test_vk());
        self.ear_base();
    }

    /// Listening for the name runs on its own when that way is on (and the name is recorded);
    /// the open listening (a tap) is left alone.
    fn ear_base(&mut self) {
        if !self.cfg.helper() || command::GAMING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let profile = if self.cfg.voice_name { wake::Profile::load(&config::data_dir()) } else { None };
        let on = self.cfg.voice_name && (profile.is_some() || local_stt::available_now());
        match &self.ear {
            None if on => {
                self.ear_start(EarState::Waiting(profile));
            }
            Some(Ear { state: EarState::Waiting(_) | EarState::Request(..), .. }) if !on => self.ear_off_quiet(),
            _ => {}
        }
    }

    /// "Что я о тебе помню" in the settings.
    fn fill_memory_ui(&mut self) {
        let items: Vec<MemItem> = self.memory.items().into_iter().map(|(kind, index, text)| MemItem { kind, index, text: text.into() }).collect();
        let (f, a) = (self.memory.facts.len(), self.memory.aliases.len());
        let (fs, as_) = (f.to_string(), a.to_string());
        let sub = if f + a == 0 {
            i18n::tr("пусто")
        } else if a == 0 {
            i18n::trf("фактов: {f}", &[("f", &fs)])
        } else {
            i18n::trf("фактов: {f} · своих слов: {a}", &[("f", &fs), ("a", &as_)])
        };
        let ui = self.ui();
        ui.set_memory_items(std::rc::Rc::new(slint::VecModel::from(items)).into());
        ui.set_memory_sub(sub.into());
    }

    /// The words people use for a setting, where it is and what it is called.
    const SETTINGS: [(&'static str, i32, &'static str); 35] = [
        ("provider", 0, "нейросеть отвечает кто гемини грок клод чат гпт gemini groq claude chatgpt ai provider"),
        ("model", 0, "модель умнее быстрее model smarter faster"),
        ("key", 0, "ключ ключа api апи вставить получить key paste"),
        ("backup", 0, "запасная лимит ошибка занята backup spare limit"),
        ("prompt", 0, "промпт инструкция отвечай коротко подробно стиль prompt style short"),
        ("hold", 1, "зажать говорить голос микрофон шифт hold speak voice microphone"),
        ("helper", 1, "голосовой помощник агент команды голосом включить выключить voice helper assistant commands"),
        ("taskAsk", 1, "спрашивать задача файлы claude разрешение ask task files"),
        ("tap", 1, "нажать слушать слушай tap listen"),
        ("byName", 1, "имя минти позвать имени name call"),
        ("follow", 1, "секунд без имени после команды время seconds"),
        ("mascot", 3, "маскот паук ежик ёжик робот огонек мышь сова совенок кот логотип персонаж mascot spider robot owl cat"),
        ("testKey", 1, "тест решить решает f9 test quiz"),
        ("local", 1, "распознавание интернета скачать офлайн речь offline speech download"),
        ("memory", 1, "память помнишь забыть факты запомнил memory remember forget"),
        ("say", 1, "сказать примеры команды умеешь examples commands say"),
        ("keyMode", 2, "одна клавиша alt+w отдельные режим клавиш one key"),
        ("hotkeys", 2, "горячие клавиши сочетание кнопки поменять сменить hotkey shortcut"),
        ("shotWay", 2, "скриншот снимок экрана область ножницы screenshot area"),
        ("mode", 3, "режим тестов повседневный свой вид mode look"),
        ("theme", 3, "тема темная тёмная светлая ночная theme dark light"),
        ("textSize", 3, "шрифт буквы размер текста крупнее мелко мелкий font text size bigger"),
        ("accent", 3, "цвет акцент фиолетовый color accent"),
        ("opacity", 3, "прозрачность прозрачнее прозрачное окно просвечивает opacity transparent window"),
        ("overlay", 3, "поверх окон игры видео незаметно overlay top game"),
        ("overlayVis", 3, "заметность ответа бледный незаметнее visibility"),
        ("overlayFont", 3, "шрифт поверх буквы поверх"),
        ("whatsnew", 4, "нового новое изменения new changes"),
        ("history", 4, "история сохранять вопросы history save"),
        ("autostart", 4, "автозапуск запуск запускаться windows включении autostart startup"),
        ("tray", 4, "трей значок часов tray icon"),
        ("updates", 4, "обновление обновить версия update version"),
        ("lang", 4, "язык английский русский language english russian"),
        ("quit", 4, "выйти закрыть выход выключить quit exit close"),
        ("uninstall", 4, "удалить деинсталлировать uninstall remove delete"),
    ];

    /// "Спроси меня…": the setting whose words are the closest to what was typed.
    fn find_setting(question: &str) -> Option<&'static str> {
        let words: Vec<String> = question
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '+')
            .filter(|w| w.chars().count() >= 3)
            .map(String::from)
            .collect();
        let same = |a: &str, b: &str| {
            // the ends of words do not matter: "прозрачнее" and "прозрачность"
            let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
            let (la, lb) = (a.chars().count(), b.chars().count());
            if a == b {
                3
            } else if common >= 4 && common + 4 >= la.min(lb) || common == la && la >= 3 {
                2
            } else {
                0
            }
        };
        let helper = HELPER_ON.load(std::sync::atomic::Ordering::SeqCst);
        Self::SETTINGS
            .iter()
            // the rows of the helper are hidden while it is off
            .filter(|s| s.1 != 1 || s.0 == "helper" || helper)
            .map(|(name, _, keys)| (words.iter().map(|w| keys.split(' ').map(|k| same(w, k)).max().unwrap_or(0)).sum::<i32>(), *name))
            // the first of the equal ones
            .fold((0, None), |best, (n, name)| if n > best.0 { (n, Some(name)) } else { best })
            .1
    }

    fn settings_ask(&mut self, text: &str) {
        self.ask_gen += 1;
        let gen = self.ask_gen;
        let text = text.to_string();
        // once the typing stops
        Timer::single_shot(Duration::from_millis(350), move || {
            with_app(move |a| {
                if a.ask_gen != gen || text.trim().chars().count() < 3 {
                    return;
                }
                match Self::find_setting(&text) {
                    Some(name) => a.settings_show(name),
                    None => a.ui().global::<Guide>().set_say(i18n::tr("Не понял. Попробуй по-другому: «тема», «ключ», «клавиши»…").into()),
                }
            })
        });
    }

    /// Opens the section of a setting and lights its row up for a moment.
    fn settings_show(&mut self, name: &'static str) {
        let Some((_, page, _)) = Self::SETTINGS.iter().find(|s| s.0 == name) else { return };
        self.ask_gen += 1;
        let gen = self.ask_gen;
        let ui = self.ui();
        ui.set_set_page(*page);
        if name.starts_with("overlay") && !self.cfg.overlay_mode && name != "overlay" {
            return self.settings_show("overlay"); // its row appears only with the mode on
        }
        ui.global::<Guide>().set_flash("".into());
        ui.global::<Guide>().set_flash_y(-1.0);
        // the rows of that section have to be there first
        Timer::single_shot(Duration::from_millis(60), move || with_app(move |a| a.ui().global::<Guide>().set_flash(name.into())));
        Timer::single_shot(Duration::from_millis(2600), move || {
            with_app(move |a| {
                if a.ask_gen == gen {
                    a.ui().global::<Guide>().set_flash("".into());
                }
            })
        });
    }

    /// "Попробовать" next to a novelty: to the chat, or to a setting.
    fn news_try(&mut self, go: &str) {
        match go.strip_prefix("set:") {
            Some(name) => {
                if let Some(s) = Self::SETTINGS.iter().find(|s| s.0 == name) {
                    self.settings_show(s.0);
                }
            }
            None => {
                self.close_settings();
                if go == "history" {
                    self.toggle_history();
                }
            }
        }
    }

    // ---- the very first start: who answers, then the mascot ----

    fn setup_start(&mut self) {
        self.open_chat();
        self.fill_settings();
        self.ui().set_setup_step(1);
    }

    fn setup_next(&mut self) {
        let ui = self.ui();
        if ui.get_setup_step() == 1 {
            self.key_done();
            return ui.set_setup_step(2);
        }
        ui.set_setup_step(0);
        ui.set_api_key("".into());
        self.focus_input_soon();
    }

    fn open_settings(&mut self) {
        if !self.visible || self.overlay_view {
            self.show_window();
        }
        self.hide_hist();
        self.fill_settings();
        self.fill_memory_ui();
        self.fill_voice_ui();
        let ui = self.ui();
        ui.set_setup_step(0);
        ui.set_ask_text("".into());
        ui.global::<Guide>().set_say("".into());
        ui.set_settings_open(true);
        self.check_saved_key();
    }

    fn close_settings(&mut self) {
        let ui = self.ui();
        if !ui.get_settings_open() {
            return;
        }
        self.key_note = None;
        self.hotkey_capture(false);
        self.key_done();
        ui.set_settings_open(false);
        ui.set_settings_note("".into());
        ui.set_api_key("".into());
        self.smart_explain = false;
        ui.set_smart_explain(false);
        ui.set_has_key(self.cfg.has_key());
        self.refresh_hints();
        if self.composer.is_some() {
            self.focus_input_soon();
        }
    }

    /// The "Модель" row in "Расширенные": Gemini's list (Groq has one model, an own service
    /// chooses its model under the key).
    fn fill_models(&mut self) {
        let ui = self.ui();
        let (labels, ids) = (&GEMINI_LABELS, &GEMINI_IDS);
        let current = if self.cfg.model.trim().is_empty() { GEMINI_IDS[0].to_string() } else { self.cfg.model.trim().to_string() };
        let mut models: Vec<String> = labels.iter().map(|s| i18n::tr(s)).collect();
        models.push(i18n::tr("Своя модель…"));
        // the closed field shows just the name, the open list says what each one is for
        let short: Vec<SharedString> = models.iter().map(|m| m.split(" · ").next().unwrap_or(m).into()).collect();
        ui.set_models(ModelRc::new(VecModel::from(models.iter().map(SharedString::from).collect::<Vec<_>>())));
        ui.set_models_short(ModelRc::new(VecModel::from(short)));
        match ids.iter().position(|m| *m == current) {
            Some(i) => {
                ui.set_model_index(i as i32);
                ui.set_model_custom("".into());
            }
            None => {
                ui.set_model_index(ids.len() as i32);
                ui.set_model_custom(current.into());
            }
        }
        ui.set_model_placeholder(i18n::tr("Например: gemini-3.8-flash").into());
    }

    /// The "Распознавание на компьютере" row; while downloading it refreshes itself.
    fn fill_stt(&mut self) {
        use local_stt::get::State;
        let ui = self.ui();
        let mb = |b: u64| (b as f64 / 1_048_576.0).round() as u64;
        let (sub, button) = match local_stt::get::state() {
            State::Ready => (i18n::tr("установлено · без интернета"), String::new()),
            State::Missing => (i18n::trf("не установлено · {n} МБ", &[("n", &mb(local_stt::get::total()).to_string())]), i18n::tr("Скачать")),
            State::Loading { done, total } => {
                let pct = (done * 100 / total.max(1)).to_string();
                (i18n::trf("скачиваю… {p} % из {n} МБ", &[("p", &pct), ("n", &mb(total).to_string())]), i18n::tr("Остановить"))
            }
            State::Failed(e) => {
                let why = if e == "stopped" { i18n::tr("остановлено") } else { i18n::tr("не скачалось — проверь интернет") };
                (why, i18n::tr("Скачать"))
            }
        };
        let loading = matches!(local_stt::get::state(), State::Loading { .. });
        ui.set_stt_sub(sub.into());
        ui.set_stt_button(button.into());
        if loading {
            Timer::single_shot(Duration::from_millis(500), || with_app(move |a| a.fill_stt()));
        }
    }

    fn stt_get(&mut self) {
        if matches!(local_stt::get::state(), local_stt::get::State::Loading { .. }) {
            local_stt::get::stop();
        } else {
            local_stt::get::start();
        }
        Timer::single_shot(Duration::from_millis(100), || with_app(move |a| a.fill_stt()));
    }

    fn fill_settings(&mut self) {
        let ui = self.ui();
        ui.set_provider_index(self.cfg.provider().index());
        ui.set_claude_available(config::CLAUDE_ON);
        ui.set_stt_available(local_stt::library());
        self.fill_stt();
        self.fill_models();
        ui.set_api_key("".into());
        self.update_key_ui();
        self.refresh_switch();
        ui.set_smart_explain(self.smart_explain);
        ui.set_smart_keys(self.cfg.smart_keys());
        ui.set_key_mode_index(if self.cfg.smart_keys() { 0 } else { 1 });
        self.refresh_keys_ui();
        ui.set_style_index(self.style_index());
        let prompt = if self.cfg.prompt.trim().is_empty() { llm::DEFAULT_PROMPT } else { self.cfg.prompt.as_str() };
        ui.set_prompt_text(prompt.into());
        ui.set_theme_index(match self.cfg.theme_mode() {
            "dark" => 1,
            "light" => 2,
            _ => 0,
        });
        ui.set_opacity_pct((self.cfg.opacity() * 100.0).round());
        ui.set_ov_visible_pct((self.cfg.overlay_visible() * 100.0).round());
        ui.set_text_scale_index(config::TEXT_SCALES.iter().position(|&x| x == self.cfg.text_scale()).unwrap_or(1) as i32);
        ui.set_overlay_mode(self.cfg.overlay_mode);
        ui.set_overlay_fonts(ModelRc::new(VecModel::from(config::OVERLAY_FONTS.iter().map(|&f| f as i32).collect::<Vec<_>>())));
        ui.set_overlay_font_index(self.cfg.overlay_font_index() as i32);
        ui.set_shot_mode(self.cfg.shot_mode_index() as i32);
        ui.set_history_enabled(self.cfg.history_on());
        ui.set_autostart(self.cfg.autostart);
        ui.set_show_tray(!self.cfg.hide_tray);
        ui.set_auto_update(!self.cfg.no_update_check);
        ui.set_update_status("".into());
        let rgb = self.cfg.custom_rgb();
        let (h, s, v) = rgb_to_hsv(rgb);
        ui.set_custom_h(h);
        ui.set_custom_s(s);
        ui.set_custom_v(v);
        ui.set_custom_text(config::hex_color(rgb).into());
        ui.set_custom_open(false);
        ui.set_version_text(i18n::trf("Версия {v}", &[("v", update::SHOWN_VERSION)]).into());
        ui.set_settings_note("".into());
    }

    /// 0 short, 1 with a reason, 2 detailed, -1 the user's own prompt.
    fn style_index(&self) -> i32 {
        let p = self.cfg.prompt.trim();
        if p.is_empty() {
            return 0;
        }
        llm::PRESETS.iter().position(|x| x.trim() == p).map(|i| i as i32).unwrap_or(-1)
    }

    /// The model list of a card without a key (Claude, ChatGPT, Gemini 4).
    fn fill_cli_models(&self) {
        let ui = self.ui();
        let p = self.cfg.provider();
        let names: &[&str] = match p {
            Provider::Codex => &["Luna · быстрая", "Sol · умная", "Astra · самая умная, медленнее"],
            Provider::Agy => &["Hydrogen Low · быстрая", "Hydrogen Medium · обычная", "Hydrogen High · умнее, медленнее"],
            _ => &["Haiku · самая быстрая", "Sonnet · умнее", "Opus · самая умная, медленнее"],
        };
        ui.set_cli_models(ModelRc::new(VecModel::from(names.iter().map(|n| SharedString::from(i18n::tr(n))).collect::<Vec<_>>())));
        ui.set_cli_model_index(self.cfg.cli_models(p).1 as i32);
    }

    fn update_key_ui(&mut self) {
        let ui = self.ui();
        let p = self.cfg.provider();
        self.fill_cli_models();
        let saved = self.cfg.key_of(p).to_string();
        let placeholder = if !saved.is_empty() {
            i18n::tr("•••••••• ключ сохранён")
        } else {
            i18n::tr(match p {
                Provider::Groq => "Вставь ключ Groq",
                Provider::Custom => "Вставь ключ любой нейросети",
                Provider::Claude | Provider::Codex | Provider::Agy => "Ключ не нужен",
                Provider::Gemini => "Вставь ключ из Google AI Studio",
            })
        };
        ui.set_api_key_placeholder(placeholder.into());
        ui.set_key_link_visible(p != Provider::Custom && !config::Config::is_local_cli(p));
        ui.set_custom_name(self.cfg.custom_name.trim().into());
        if p == Provider::Custom {
            ui.set_custom_url(self.cfg.custom_url.clone().into());
            self.fill_custom_models();
        }
        match self.key_checks.get(saved.as_str()) {
            Some(true) if !saved.is_empty() => {
                ui.set_key_state(2);
                ui.set_key_state_text(self.key_ok_text(p).into());
            }
            _ => {
                ui.set_key_state(0);
                ui.set_key_state_text("".into());
            }
        }
    }

    fn key_ok_text(&self, p: Provider) -> String {
        if p == Provider::Custom && !self.cfg.custom_name.trim().is_empty() {
            i18n::trf("{name} · ключ работает", &[("name", self.cfg.custom_name.trim())])
        } else {
            i18n::tr("Ключ работает")
        }
    }

    fn provider_picked(&mut self, i: usize) {
        let p = config::Provider::from_index(i);
        if self.cfg.provider() == p {
            return;
        }
        self.key_done();
        self.choose_provider(p);
    }

    fn choose_provider(&mut self, p: Provider) {
        self.cfg.provider = p.id().into();
        self.save_now();
        let ui = self.ui();
        ui.set_provider_index(p.index());
        ui.set_api_key("".into());
        self.key_check_id += 1;
        self.fill_models();
        self.update_key_ui();
        self.check_saved_key();
        self.refresh_switch();
        ui.set_has_key(self.cfg.has_key());
    }

    /// Typed or pasted into the key field: saved and checked once the typing stops.
    fn key_edited(&mut self) {
        self.key_edit_gen += 1;
        let gen = self.key_edit_gen;
        Timer::single_shot(Duration::from_millis(700), move || {
            with_app(move |a| {
                if a.key_edit_gen == gen {
                    a.key_done();
                }
            })
        });
    }

    fn key_done(&mut self) {
        let ui = self.ui();
        let typed = ui.get_api_key().trim().to_string();
        if typed.is_empty() {
            return;
        }
        let p = self.cfg.provider();
        if self.cfg.key_of(p) == typed {
            return;
        }
        if !config::key_looks_valid(&typed) {
            ui.set_key_state(3);
            ui.set_key_state_text(i18n::tr("Это не похоже на ключ: он одним словом, без пробелов.").into());
            return;
        }
        if p == Provider::Custom {
            return self.custom_key_typed(typed);
        }
        self.cfg.set_key_of(p, typed.clone());
        self.save_now();
        ui.set_has_key(self.cfg.has_key());
        self.refresh_switch();
        self.run_key_check(p, typed);
    }

    /// A key pasted into "Своя": the service is guessed by the look of the key. A key of a
    /// built-in service goes to that service, a known one fills in the address.
    fn custom_key_typed(&mut self, typed: String) {
        let ui = self.ui();
        match llm::detect_key(&typed) {
            llm::KeyKind::Builtin(b) => {
                self.cfg.set_key_of(b, typed);
                self.key_edit_gen += 1;
                self.choose_provider(b);
                ui.set_settings_note(i18n::trf("Это ключ {name} — сохранил его туда", &[("name", &self.cfg.name_of(b))]).into());
                return;
            }
            llm::KeyKind::Service(name, url) => {
                self.cfg.custom_url = url.to_string();
                self.cfg.custom_name = name.to_string();
                self.cfg.custom_model.clear();
            }
            llm::KeyKind::Unknown => {
                if self.cfg.custom_url.trim().is_empty() {
                    self.cfg.custom_name.clear();
                }
            }
        }
        self.cfg.custom_key = typed;
        self.custom_models.clear();
        self.save_now();
        ui.set_settings_note("".into());
        ui.set_has_key(self.cfg.has_key());
        self.update_key_ui();
        if self.cfg.custom_url.trim().is_empty() {
            ui.set_key_state(3);
            ui.set_key_state_text(i18n::tr("Не узнал ключ — впиши адрес сервиса ниже").into());
        } else {
            self.run_custom_check();
        }
        self.refresh_switch();
    }

    fn custom_url_done(&mut self) {
        let ui = self.ui();
        let typed = ui.get_custom_url().trim().to_string();
        if typed.is_empty() {
            return;
        }
        let Some(url) = config::normalize_url(&typed) else {
            ui.set_key_state(3);
            ui.set_key_state_text(i18n::tr("Адрес должен начинаться с https://").into());
            return;
        };
        ui.set_custom_url(url.clone().into());
        if url == self.cfg.custom_url {
            return;
        }
        self.cfg.custom_name = llm::name_for_url(&url);
        self.cfg.custom_url = url;
        self.custom_models.clear();
        self.save_now();
        ui.set_custom_name(self.cfg.custom_name.clone().into());
        self.refresh_switch();
        self.run_custom_check();
    }

    /// The model list of an own service: the first ten it offers, the chosen one and "Другая…".
    fn fill_custom_models(&self) {
        let ui = self.ui();
        let current = self.cfg.custom_model.trim().to_string();
        let mut shown: Vec<String> = self.custom_models.iter().take(10).cloned().collect();
        if !current.is_empty() && !shown.contains(&current) && self.custom_models.contains(&current) {
            shown.insert(0, current.clone());
        }
        let index = shown.iter().position(|m| *m == current);
        let mut items: Vec<SharedString> = shown.iter().map(SharedString::from).collect();
        items.push(i18n::tr("Другая…").into());
        ui.set_custom_model_index(index.unwrap_or(items.len() - 1) as i32);
        ui.set_custom_model_text(if index.is_some() { "".into() } else { current.into() });
        ui.set_custom_models(ModelRc::new(VecModel::from(items)));
    }

    fn custom_model_picked(&mut self) {
        let ui = self.ui();
        let list = ui.get_custom_models();
        let i = ui.get_custom_model_index();
        let model = if i >= 0 && (i as usize) + 1 < list.row_count() {
            list.row_data(i as usize).map(|s| s.to_string()).unwrap_or_default()
        } else {
            ui.get_custom_model_text().trim().to_string()
        };
        if model.is_empty() || model == self.cfg.custom_model {
            return;
        }
        if !config::valid_model_name(&model) {
            ui.set_settings_note(i18n::tr("Недопустимое имя модели").into());
            return;
        }
        ui.set_settings_note("".into());
        self.cfg.custom_model = model;
        self.save_now();
        self.refresh_switch();
    }

    /// The saved key of the chosen service is checked once per session when the settings open.
    fn check_saved_key(&mut self) {
        let p = self.cfg.provider();
        let key = self.cfg.key_of(p).to_string();
        if key.is_empty() {
            return;
        }
        if p == Provider::Custom {
            // the list of its models is needed every time the settings open
            if !self.cfg.custom_url.trim().is_empty() && (self.custom_models.is_empty() || !self.key_checks.contains_key(&key)) {
                self.run_custom_check();
            }
            return;
        }
        if self.key_checks.contains_key(&key) {
            return;
        }
        self.run_key_check(p, key);
    }

    fn run_key_check(&mut self, p: Provider, key: String) {
        let ui = self.ui();
        self.key_check_id += 1;
        let id = self.key_check_id;
        ui.set_key_state(1);
        ui.set_key_state_text(i18n::tr("Проверяю ключ…").into());
        let model = match p {
            Provider::Gemini => self.cfg.model.clone(),
            _ => String::new(),
        };
        std::thread::spawn(move || {
            let res = llm::check_key(p, &key, &model);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (ok, text) = match res {
                        Ok(t) if config::Config::is_local_cli(p) => (true, t),
                        Ok(_) => (true, i18n::tr("Ключ работает")),
                        Err(e) => (false, e),
                    };
                    if ok {
                        a.key_checks.insert(key.clone(), true);
                    }
                    if a.key_check_id != id {
                        return;
                    }
                    let ui = a.ui();
                    ui.set_key_state(if ok { 2 } else { 3 });
                    ui.set_key_state_text(text.into());
                })
            });
        });
    }

    /// An own service: the key is checked by asking for its models, which then fill the list.
    fn run_custom_check(&mut self) {
        let (url, key) = (self.cfg.custom_url.trim().to_string(), self.cfg.custom_key.trim().to_string());
        if url.is_empty() || key.is_empty() {
            return;
        }
        let ui = self.ui();
        self.key_check_id += 1;
        let id = self.key_check_id;
        ui.set_key_state(1);
        ui.set_key_state_text(i18n::tr("Проверяю ключ…").into());
        std::thread::spawn(move || {
            let res = llm::custom_models(&url, &key);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // the answer for an address or key that has been changed since is of no use
                    if a.cfg.custom_url.trim() != url || a.cfg.custom_key.trim() != key {
                        return;
                    }
                    let res = res.map(|list| {
                        a.key_checks.insert(key.clone(), true);
                        if a.cfg.custom_model.trim().is_empty() {
                            if let Some(first) = list.first() {
                                a.cfg.custom_model = first.clone();
                                a.save_now();
                            }
                        }
                        a.custom_models = list;
                    });
                    a.refresh_switch();
                    if a.key_check_id != id || a.cfg.provider() != Provider::Custom {
                        return;
                    }
                    a.fill_custom_models();
                    let ui = a.ui();
                    match res {
                        Ok(()) => {
                            ui.set_key_state(2);
                            ui.set_key_state_text(a.key_ok_text(Provider::Custom).into());
                        }
                        Err(e) => {
                            ui.set_key_state(3);
                            ui.set_key_state_text(e.into());
                        }
                    }
                })
            });
        });
    }

    /// "Запасная нейросеть": on or off, and which services the question would go to.
    fn refresh_switch(&self) {
        let ui = self.ui();
        let mut on = self.cfg.clone();
        on.auto_switch = Some(true);
        let names: Vec<String> = on.spares().into_iter().map(|p| self.cfg.name_of(p)).collect();
        let sub = if names.is_empty() { i18n::tr("нужен ключ ещё одной") } else { format!("→ {}", names.join(", ")) };
        ui.set_auto_switch(self.cfg.auto_switch());
        ui.set_switch_sub(sub.into());
    }

    fn auto_switch_changed(&mut self) {
        self.cfg.auto_switch = Some(self.ui().get_auto_switch());
        self.save_now();
        self.refresh_switch();
    }

    fn model_picked(&mut self) {
        let ui = self.ui();
        let ids: &[&str] = &GEMINI_IDS;
        let i = ui.get_model_index();
        let model = if i < 0 || i as usize >= ids.len() { ui.get_model_custom().trim().to_string() } else { ids[i as usize].to_string() };
        if model.is_empty() {
            return;
        }
        if !config::valid_gemini_model(&model) {
            ui.set_settings_note(i18n::tr("Недопустимое имя модели Gemini").into());
            return;
        }
        ui.set_settings_note("".into());
        let stored = if model == ids[0] { String::new() } else { model };
        if self.cfg.model != stored {
            self.cfg.model = stored;
            self.save_now();
            self.key_checks.clear();
            self.check_saved_key();
        }
    }

    fn set_key_mode(&mut self, smart: bool) {
        self.cfg.key_mode = if smart { "smart" } else { "classic" }.into();
        self.save_now();
        self.register_hotkeys();
        let ui = self.ui();
        ui.set_smart_keys(smart);
        ui.set_key_mode_index(if smart { 0 } else { 1 });
        self.refresh_keys_ui();
    }

    fn offer_try(&mut self) {
        self.cfg.smart_offer = "done".into();
        self.set_key_mode(true);
        self.smart_explain = true;
        self.refresh_notice();
        self.open_settings();
        self.ui().set_set_page(2);
    }

    /// Hints of the empty window and the "how the keys work now" card.
    fn refresh_hints(&self) {
        let k = self.cfg.hotkeys();
        let row = |accel: &str, text: &str| HintRow { keys: key_caps(accel), text: i18n::tr(text).into() };
        let rows = if self.cfg.smart_keys() {
            vec![
                row(&k.ask, "спросить про выделенное или экран"),
                row(&k.free, "открыть или спрятать чат"),
                row(&k.voice, "зажми и говори"),
            ]
        } else {
            vec![
                row(&k.selection, "вопрос по выделенному тексту"),
                row(&k.screenshot, "скриншот"),
                row(&k.retry, "повторить последний запрос"),
                row(&k.voice, "зажми и говори"),
            ]
        };
        let ui = self.ui();
        ui.set_hints(ModelRc::new(VecModel::from(rows)));
        ui.set_has_key(self.cfg.has_key());
        ui.set_voice_key(k.voice.as_str().into());
    }

    /// The hotkey rows of the settings, with remarks.
    fn refresh_keys_ui(&mut self) {
        self.refresh_hints();
        let k = self.cfg.hotkeys();
        let smart = self.cfg.smart_keys();
        let failed = self.hot_failed.clone();
        let note = self.key_note.clone();
        let make = |slot: usize, label: &str| {
            let accel = k.get(slot).to_string();
            if let Some((_, text)) = note.as_ref().filter(|(s, _)| *s == slot) {
                return KeyRow { slot: slot as i32, label: i18n::tr(label).into(), keys: key_caps(&accel), warn: text.as_str().into(), bad: true };
            }
            let bad = failed.contains(&slot);
            let warn = if bad {
                i18n::tr("Занято другой программой — нажми и выбери другое")
            } else if slot == HK_VOICE && types_text(&accel) {
                i18n::tr("Перестанет печататься в других программах")
            } else {
                String::new()
            };
            KeyRow { slot: slot as i32, label: i18n::tr(label).into(), keys: key_caps(&accel), warn: warn.into(), bad }
        };
        let main = if smart {
            vec![make(HK_SMART, "Выделенное или экран"), make(HK_CHAT, "Открыть чат"), make(HK_VOICE, "Голос — зажми")]
        } else {
            vec![make(HK_ASK, "Выделенный текст"), make(HK_SHOT, "Скриншот"), make(HK_CHAT, "Чат"), make(HK_VOICE, "Голос — зажми")]
        };
        let extra = if smart {
            vec![make(HK_NOTE, "Спросить с пометкой"), make(HK_RETRY, "Повторить запрос")]
        } else {
            vec![make(HK_RETRY, "Повторить запрос")]
        };
        let ui = self.ui();
        ui.set_main_keys(ModelRc::new(VecModel::from(main)));
        ui.set_extra_keys(ModelRc::new(VecModel::from(extra)));
        let hint = if is_f_key(&k.voice) { i18n::tr("На ноутбуке F-клавиши иногда нажимаются с Fn") } else { String::new() };
        ui.set_keys_hint(hint.into());
    }

    /// The settings start or stop waiting for a new key combination. Meanwhile the program's own
    /// hotkeys are off: pressed, they are recorded instead of opening the chat or taking a snapshot.
    fn hotkey_capture(&mut self, on: bool) {
        if self.capturing == on {
            return;
        }
        self.capturing = on;
        if on {
            for hk in self.registered.drain(..) {
                let _ = self.hot_mgr.unregister(hk);
            }
            self.hot_ids.clear();
        } else {
            self.register_hotkeys();
        }
    }

    /// A problem with the combination just pressed: under that key's row, not at the bottom of the settings.
    fn key_problem(&mut self, slot: usize, text: String) {
        self.key_note = Some((slot, text));
        // the rows are drawn anew, so the field stops waiting: the hotkeys work again
        self.capturing = false;
        self.register_hotkeys();
        self.refresh_keys_ui();
    }

    fn hotkey_key(&mut self, slot: usize, text: &str, ctrl: bool, alt: bool, shift: bool, meta: bool) {
        let Some(mut key) = key_name(text) else { return };
        // keypad digits come in like the ones above the letters
        if key.len() == 1 {
            if let Some(d) = key.chars().next().and_then(|c| c.to_digit(10)) {
                if native::numpad_down(d) {
                    key = format!("Numpad{d}");
                }
            }
        }
        let plain = !(ctrl || alt || shift || meta);
        // the voice key may be any single key; the others need a modifier (or an F key)
        if plain && slot != HK_VOICE && !is_f_key(&key) {
            return self.key_problem(slot, i18n::tr("Добавь Alt, Ctrl или Shift (или выбери F1–F12)"));
        }
        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl".to_string());
        }
        if alt {
            parts.push("Alt".to_string());
        }
        if shift {
            parts.push("Shift".to_string());
        }
        if meta {
            parts.push("Super".to_string());
        }
        parts.push(key);
        let accel = parts.join("+");
        if !config::valid_accel(&accel) {
            return self.key_problem(slot, i18n::trf("Так нельзя: {a}", &[("a", &accel)]));
        }
        let mut keys = self.cfg.hotkeys();
        if accel == "Alt+Shift+Delete" {
            return self.key_problem(slot, i18n::tr("Это сочетание занято: удаление программы"));
        }
        if let Some(other) = Hotkeys::active(self.cfg.smart_keys()).into_iter().find(|&i| i != slot && keys.get(i) == accel) {
            return self.key_problem(slot, i18n::trf("Уже занято: {what}", &[("what", &slot_label(other, self.cfg.smart_keys()))]));
        }
        keys.set(slot, accel);
        self.cfg.hotkeys = Some(keys);
        self.save_now();
        self.key_note = None;
        let ui = self.ui();
        ui.invoke_focus_root();
        self.capturing = false;
        self.register_hotkeys();
    }

    fn reset_hotkeys(&mut self) {
        self.key_note = None;
        self.cfg.hotkeys = Some(Hotkeys::default());
        self.save_now();
        self.register_hotkeys();
    }

    fn style_picked(&mut self, i: usize) {
        let Some(p) = llm::PRESETS.get(i) else { return };
        // the built-in prompt is stored as "default", so later versions of it still apply
        self.cfg.prompt = if i == 0 { String::new() } else { p.to_string() };
        self.save_now();
        let ui = self.ui();
        ui.set_prompt_text((*p).into());
        ui.set_style_index(i as i32);
    }

    fn prompt_saved(&mut self) {
        let ui = self.ui();
        let prompt = ui.get_prompt_text().trim().to_string();
        if prompt.chars().count() > config::MAX_PROMPT {
            ui.set_settings_note(i18n::trf("Промпт слишком длинный (больше {max} символов)", &[("max", &config::MAX_PROMPT.to_string())]).into());
            return;
        }
        self.cfg.prompt = if prompt == llm::DEFAULT_PROMPT.trim() { String::new() } else { prompt };
        self.save_now();
        ui.set_style_index(self.style_index());
        self.toast(&i18n::tr("Промпт сохранён"));
    }

    fn theme_picked(&mut self, i: usize) {
        self.cfg.theme = match i {
            1 => "dark",
            2 => "light",
            _ => "system",
        }
        .into();
        self.save_now();
        self.apply_theme();
    }

    fn pick_accent(&mut self, name: &str) {
        if ACCENTS.contains(&name) {
            self.cfg.accent = name.to_string();
            self.ui().global::<Theme>().set_accent_name(name.into());
            self.save_now();
            self.render();
        }
    }

    fn overlay_changed(&mut self) {
        self.cfg.overlay_mode = self.ui().get_overlay_mode();
        self.save_now();
    }

    /// Switches and lists of the settings: everything is read and saved at once.
    fn setting_changed(&mut self) {
        let ui = self.ui();
        self.cfg.history = Some(ui.get_history_enabled());
        let autostart = ui.get_autostart();
        if autostart != self.cfg.autostart {
            if let Err(e) = native::set_autostart(autostart) {
                log_err(&format!("autostart: {e}"));
            }
        }
        self.cfg.autostart = autostart;
        self.cfg.hide_tray = !ui.get_show_tray();
        self.cfg.no_update_check = !ui.get_auto_update();
        self.auto_update.store(!self.cfg.no_update_check, Ordering::SeqCst);
        let shot = (ui.get_shot_mode().max(0) as usize).min(SHOT_MODES.len() - 1);
        self.cfg.shot_mode = SHOT_MODES[shot].to_string();
        self.cfg.full_screenshot = shot == 1;
        let fi = (ui.get_overlay_font_index().max(0) as usize).min(config::OVERLAY_FONTS.len() - 1);
        self.cfg.overlay_font = Some(config::OVERLAY_FONTS[fi]);
        self.apply_tray();
        self.save_now();
    }

    /// "Что нового": every version, newest first.
    fn fill_news(&self) {
        let ui = self.ui();
        let versions: Vec<NewsVersion> = changelog::VERSIONS
            .iter()
            .map(|v| NewsVersion {
                version: v.version.into(),
                date: changelog::date_text(v).into(),
                items: ModelRc::new(VecModel::from(
                    v.items.iter().map(|it| NewsItem { tag: it.tag as i32, text: changelog::item_text(it).into(), go: it.go.into() }).collect::<Vec<_>>(),
                )),
            })
            .collect();
        ui.set_news(ModelRc::new(VecModel::from(versions)));
        ui.set_news_title(i18n::trf("Что нового в {v}", &[("v", update::VERSION)]).into());
    }

    fn show_news(&mut self) {
        self.news_pending = false;
        self.refresh_notice();
        self.open_settings();
        let ui = self.ui();
        ui.set_set_page(4);
        ui.set_news_open(true);
    }

    /// What the mascot has to say in the chat now.
    fn refresh_notice(&mut self) {
        let ui = self.ui();
        let pending_update = self.update.as_ref().filter(|_| !self.update_dismissed).map(|r| r.version.clone());
        self.notice = match &pending_update {
            Some(_) => Notice::Update,
            None if self.news_pending => Notice::News,
            None if self.cfg.smart_offer == "pending" => Notice::Keys,
            None => Notice::None,
        };
        let (title, text, yes, no) = match self.notice {
            Notice::Update => {
                let v = pending_update.unwrap_or_default();
                if self.updating {
                    (i18n::trf("Скачиваю версию {v}…", &[("v", &v)]), i18n::tr("Перезапущусь сам"), String::new(), String::new())
                } else {
                    (i18n::trf("Вышла версия {v}", &[("v", &v)]), self.update_error.clone(), i18n::tr("Обновить"), i18n::tr("Потом"))
                }
            }
            Notice::News => (i18n::trf("Я обновился до {v}", &[("v", update::VERSION)]), String::new(), i18n::tr("Что нового"), i18n::tr("Понятно")),
            Notice::Keys => (
                i18n::tr("Новое: одна клавиша на всё"),
                i18n::tr("Alt+W сам поймёт, что спросить: выделенный текст или то, что на экране."),
                i18n::tr("Попробовать"),
                i18n::tr("Не сейчас"),
            ),
            Notice::None => Default::default(),
        };
        ui.set_notice_level(if self.update_error.is_empty() || self.notice != Notice::Update { 0 } else { 1 });
        ui.set_notice_title(title.into());
        ui.set_notice_text(text.into());
        ui.set_notice_yes(yes.into());
        ui.set_notice_no(no.into());
    }

    fn notice_answer(&mut self, yes: bool) {
        match (self.notice, yes) {
            (Notice::Update, true) => self.update_now(),
            (Notice::Update, false) => self.update_dismissed = true,
            (Notice::News, true) => return self.show_news(),
            (Notice::News, false) => self.news_pending = false,
            (Notice::Keys, true) => return self.offer_try(),
            (Notice::Keys, false) => {
                self.cfg.smart_offer = "done".into();
                self.save_now();
            }
            (Notice::None, _) => {}
        }
        self.refresh_notice();
    }

    // ---------- updates ----------

    fn update_found(&mut self, rel: update::Release) {
        self.update = Some(rel);
        self.refresh_notice();
    }

    fn check_updates(&mut self) {
        let ui = self.ui();
        ui.set_update_status(i18n::tr("Проверяю…").into());
        std::thread::spawn(|| {
            let res = update::check();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let text = match res {
                        Ok(Some(rel)) => {
                            let t = i18n::trf("Есть версия {v}: нажми «Обновить» в окне чата.", &[("v", &rel.version)]);
                            a.update_dismissed = false;
                            a.update_found(rel);
                            t
                        }
                        Ok(None) => i18n::tr("У тебя последняя версия."),
                        Err(e) => i18n::trf("Не удалось проверить: {e}.", &[("e", &e.to_string())]),
                    };
                    a.ui().set_update_status(text.into());
                })
            });
        });
    }

    fn update_now(&mut self) {
        let Some(rel) = self.update.clone() else { return };
        if self.updating {
            return;
        }
        let ready = if update::is_installed() { rel.installer.is_some() } else { rel.portable.is_some() };
        if !ready {
            native::open_url(&rel.page); // nothing to install automatically: show the release page
            return;
        }
        self.updating = true;
        self.update_error.clear();
        self.refresh_notice();
        std::thread::spawn(move || {
            let res = update::apply(&rel);
            let _ = slint::invoke_from_event_loop(move || match res {
                Ok(()) => {
                    let _ = slint::quit_event_loop();
                }
                Err(e) => with_app(move |a| {
                    log_err(&format!("update: {e}"));
                    a.updating = false;
                    a.update_error = i18n::trf("Не получилось: {e}", &[("e", &e.to_string())]);
                    a.refresh_notice();
                }),
            });
        });
    }

}

/// Skia draws on the CPU too (no graphics driver memory), with smoother shapes and text.
fn renderer_name() -> String {
    #[cfg(debug_assertions)]
    if let Ok(r) = std::env::var("NORTEX_RENDERER") {
        return r;
    }
    "skia-software".into()
}

fn main() {
    std::panic::set_hook(Box::new(|info| log_err(&format!("panic: {info}"))));
    if std::env::args().any(|a| a == update::AFTER_UPDATE_ARG) {
        // started by a portable self-update: the old copy is still quitting
        let deadline = Instant::now() + Duration::from_secs(15);
        while !native::acquire_single_instance() {
            if Instant::now() > deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    } else if !native::acquire_single_instance() {
        return;
    }
    update::cleanup();
    let store = match crypto::Store::open(&config::data_dir()) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            log_err(&format!("storage: {e}"));
            return;
        }
    };
    let fresh = !config::exists();
    let mut cfg = config::load(&store);
    // 1.5: no more "Как отвечать"; a ready-made style chosen there becomes the one built-in shape
    if llm::PRESETS.iter().any(|p| p.trim() == cfg.prompt.trim()) {
        cfg.prompt.clear();
    }
    let mut news_pending = false;
    llm::find_cli_programs();
    #[cfg(feature = "test-copy")]
    {
        if fresh {
            config::import_real_keys(&mut cfg);
        }
        cfg.no_update_check = true; // the test copy never updates itself
    }
    #[cfg(feature = "personal")]
    {
        cfg.autostart = native::autostart_on();
    }
    if fresh {
        // the very first start: language from Windows, the new key mode, nothing to tell about
        cfg.lang = if native::windows_english() { "en".into() } else { "ru".into() };
        cfg.key_mode = "smart".into();
        cfg.seen_version = update::VERSION.into();
    } else {
        if cfg.key_mode.is_empty() {
            // updated from 1.3: the keys keep working as before, the new mode is offered once
            cfg.key_mode = "classic".into();
            cfg.smart_offer = "pending".into();
        }
        if cfg.seen_version != update::VERSION {
            // marked as seen once the window shows the strip (see present): a restart before
            // the first opening must not lose it
            news_pending = true;
        }
    }
    let _ = config::save(&store, &cfg);
    i18n::set_en(cfg.is_en());
    #[cfg(debug_assertions)]
    {
        if let Ok(k) = std::env::var("NORTEX_GEMINI_KEY") {
            cfg.gemini_key = k;
        }
        if let Ok(k) = std::env::var("NORTEX_GROQ_KEY") {
            cfg.groq_key = k;
            cfg.provider = "groq".into();
        }
        if std::env::var("NORTEX_OVERLAY").is_ok() {
            cfg.overlay_mode = true;
        }
        if let Ok(p) = std::env::var("NORTEX_PROVIDER") {
            cfg.provider = p; // test runs: pick the provider without touching the saved settings
        }
    }

    // Windows are created "inactive": showing the overlay must not steal focus from a game.
    // The regular window takes focus explicitly (see force_focus).
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(renderer_name())
        // no taskbar button: the app lives in the tray
        .with_winit_window_attributes_hook(|attrs| attrs.with_active(false).with_skip_taskbar(true))
        .select()
        .expect("select winit backend");

    let ui = MainWindow::new().expect("create window");
    // English texts come from the bundled .po file; "" selects the Russian source texts
    let _ = slint::select_bundled_translation(if cfg.is_en() { "en-US" } else { "" });
    ui.set_lang_en(cfg.is_en());
    // files and folders dragged from Explorer into the window are attached like the paperclip ones
    ui.window().on_winit_window_event(|_, event| {
        if let slint::winit_030::winit::event::WindowEvent::DroppedFile(path) = event {
            let path = path.clone();
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.files_dropped(path)));
        }
        slint::winit_030::EventResult::Propagate
    });
    let dark = cfg.dark();
    {
        let theme = ui.global::<Theme>();
        theme.set_dark(dark);
        set_custom_theme(&theme, cfg.custom_rgb());
        theme.set_accent_name(cfg.accent().into());
    }
    ui.invoke_sync_palette();

    let hot_mgr = match GlobalHotKeyManager::new() {
        Ok(m) => m,
        Err(e) => {
            log_err(&format!("hotkey manager: {e}"));
            return;
        }
    };
    #[cfg(debug_assertions)]
    let open_settings = std::env::var("NORTEX_OPEN_SETTINGS").is_ok();
    #[cfg(not(debug_assertions))]
    let open_settings = false;
    let first_run = !cfg.has_key() || open_settings;
    let cfg_auto_off = cfg.no_update_check;
    let feed = Rc::new(VecModel::<FeedItem>::default());
    ui.set_feed(ModelRc::from(feed.clone()));
    let app = Rc::new(RefCell::new(App {
        ui: ui.as_weak(),
        history: History::new(store.clone()),
        memory: memory::Memory::load(store.clone()),
        store,
        cfg,
        turns: Vec::new(),
        feed,
        status: String::new(),
        last_activity: Instant::now(),
        req_id: 0,
        live_req: Arc::new(AtomicU64::new(0)),
        busy: false,
        in_flight: None,
        update: None,
        update_dismissed: false,
        updating: false,
        update_error: String::new(),
        notice: Notice::None,
        hist_ids: Vec::new(),
        hist_sel: None,
        copied_gen: 0,
        ask_gen: 0,
        auto_update: Arc::new(AtomicBool::new(!cfg_auto_off)),
        chat: Vec::new(),
        composer: None,
        pending: Vec::new(),
        attached: Vec::new(),
        dialog_open: Arc::new(AtomicBool::new(false)),
        uninstall_left: 0,
        uninstall_timer: Timer::default(),
        shot_auto: false,
        visible: false,
        overlay_view: false,
        auto_hide: None,
        last_hide: Instant::now(),
        tick_timer: Timer::default(),
        ticks: 0,
        placed: false,
        pinned: false,
        hist_open: false,
        shown_at: Instant::now(),
        drag: None,
        snip_token: Arc::new(AtomicU64::new(0)),
        picker: None,
        picker_src: None,
        picker_at: (0, 0),
        picker_ctx: (0, false),
        win_target: None,
        toast_gen: 0,
        save_gen: 0,
        tray: None,
        dark,
        hot_mgr,
        registered: Vec::new(),
        hot_ids: HashMap::new(),
        hot_failed: Vec::new(),
        keys_off_for_game: false,
        game_checks: 0,
        esc_hotkey: None,
        key_check_id: 0,
        key_edit_gen: 0,
        key_checks: HashMap::new(),
        custom_models: Vec::new(),
        capturing: false,
        key_note: None,
        smart_explain: false,
        web_check: false,
        news_pending,
        had_focus: false,
        voice: None,
        voice_id: 0,
        card_id: 0,
        ear: None,
        ear_timer: Timer::default(),
        game_timer: Timer::default(),
        tray_look: (0, 0),
        menu_win: None,
        done_at: None,
        guard_timer: Timer::default(),
        key_up: None,
        work_since: None,
        raise_tries: 0,
        card_task: false,
        interrupted: None,
        contested: None,
        phrase: 0,
        ink_by: 0,
        labels_by: 0,
        rec_note: (false, 0),
        ink_guide: false,
        ink_fresh: false,
        last_action: None,
        last_typed: None,
        confirm: None,
        card_buttons: CardButtons::None,
        ear_busy: None,
        chain_id: 0,
        goal: None,
        after_yes: Vec::new(),
        sure: 0,
        note: None,
        chain_list: false,
        chain_paused: None,
        correcting: None,
        voice_by_key: false,
        last_cmds: Vec::new(),
        last_cmds_at: None,
        timers: Vec::new(),
        later: Default::default(),
        timer_seq: 0,
        labels: None,
        labels_win: None,
        labels_seq: 0,
        recent: memory::Recent::default(),
        live_heard: None,
        card_pinned: false,
        last_card: (String::new(), 3, String::new()),
        ink: Vec::new(),
        ink_area: None,
        ink_win: None,
        ink_closes: Vec::new(),
        ink_clear: None,
        ink_seq: 0,
        mark_at: None,
        task_id: None,
        task_bg: None,
        files: Vec::new(),
        undo: None,
        asked: None,
        mark_timer: Timer::default(),
        mark_down: false,
        wake_setup: None,
        voice_timer: Timer::default(),
        pill: None,
    }));
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    // ---- UI callbacks ----
    ui.on_submit(|text| with_app(move |a| a.submit(text.to_string())));
    ui.on_stop(|| with_app(move |a| a.stop()));
    ui.on_next_clicked(|q| with_app(move |a| a.ask_next(q.to_string())));
    ui.on_translate_answer(|| with_app(move |a| a.translate_answer()));
    ui.on_retry(|| with_app(move |a| a.retry()));
    ui.on_copy_turn(|i| with_app(move |a| a.copy_turn(i.max(0) as usize)));
    ui.on_rate_answer(|i, v| with_app(move |a| a.rate_answer(i.max(0) as usize, v.signum() as i8)));
    ui.on_model_row_picked(|i| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.model_row_picked(i.max(0) as usize)));
    });
    ui.on_size_changed(|| {
        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.fit_window()));
    });
    ui.on_menu_changed(|| {
        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.menu_sync()));
    });
    ui.on_show_screen(|| {
        with_app(move |a| {
            a.shot_auto = false;
            a.start_screenshot()
        })
    });
    ui.on_last_question(|| with_app(move |a| a.last_question()));
    ui.on_notice_agreed(|| with_app(move |a| a.notice_answer(true)));
    ui.on_notice_declined(|| with_app(move |a| a.notice_answer(false)));
    ui.on_history_search(|| with_app(move |a| a.refresh_history()));
    ui.on_history_go_on(|| with_app(move |a| a.history_go_on(a.hist_sel)));
    ui.on_history_copy(|| with_app(move |a| a.history_copy()));
    ui.on_history_delete(|| with_app(move |a| a.history_delete()));
    ui.on_settings_ask(|t| with_app(move |a| a.settings_ask(&t)));
    ui.on_news_try(|go| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.news_try(&go)));
    });
    ui.on_setup_next(|| with_app(move |a| a.setup_next()));
    ui.on_ov_visible_changed(|v| with_app(move |a| a.set_overlay_visible(v)));
    ui.on_copy_code(|t| clip::set_text(&t));
    ui.on_toggle_sources(|i| with_app(move |a| a.toggle_sources(i.max(0) as usize)));
    ui.on_web_toggle(|| with_app(move |a| a.toggle_web()));
    ui.on_open_source(|url| {
        let url = url.to_string();
        if url.starts_with("https://") || url.starts_with("http://") {
            native::open_url(&url);
        }
    });
    ui.on_turn_action(|s| with_app(move |a| a.turn_action(&s)));
    ui.on_mic_clicked(|| with_app(move |a| a.mic_clicked()));
    ui.on_attach_pick(|folder| with_app(move |a| a.attach_pick(folder)));
    ui.on_remove_file(|i| with_app(move |a| a.remove_file(i.max(0) as usize)));
    ui.on_paste_image(|| {
        ask_app(|a| a.paste_image()).unwrap_or(false)
    });
    ui.on_remove_image(|i| with_app(move |a| a.remove_image(i.max(0) as usize)));
    ui.on_toggle_history(|| with_app(move |a| a.toggle_history()));
    ui.on_new_chat(|| with_app(move |a| a.new_chat_clicked()));
    ui.on_history_selected(|i| with_app(move |a| a.history_show(i.max(0) as usize)));
    ui.on_clear_history(|| with_app(move |a| a.clear_history()));
    ui.on_toggle_settings(|| with_app(move |a| a.toggle_settings()));
    ui.on_mode_picked(|i| with_app(move |a| a.pick_mode(i)));
    ui.on_mode_save_own(|| with_app(move |a| a.save_own_mode()));
    ui.on_toggle_pin(|| {
        with_app(move |a| {
            a.pinned = !a.pinned;
            a.ui().set_pinned(a.pinned);
        })
    });
    ui.on_hide_window(|| {
        with_app(move |a| {
            if a.voice.is_some() || a.busy {
                return a.close_pressed();
            }
            a.hide_window();
        })
    });
    ui.on_escape_pressed(|| with_app(move |a| a.close_pressed()));
    // Moving/resizing is done by following the cursor ourselves rather than via the native
    // modal loop, which swallows the mouse-up and leaves the toolkit's buttons unresponsive.
    ui.on_drag_start(|| with_app(move |a| a.drag_start()));
    ui.on_drag_move(|| with_app(move |a| a.drag_move()));
    // settings
    ui.on_provider_picked(|i| with_app(move |a| a.provider_picked(i.max(0) as usize)));
    ui.on_key_edited(|_| with_app(move |a| a.key_edited()));
    ui.on_key_done(|| with_app(move |a| a.key_done()));
    ui.on_open_key_link(|| {
        with_app(move |a| {
            native::open_url(match a.cfg.provider() {
                Provider::Groq => "https://console.groq.com/keys",
                _ => "https://aistudio.google.com/app/apikey",
            })
        })
    });
    ui.on_model_picked(|| with_app(move |a| a.model_picked()));
    ui.on_custom_url_done(|| with_app(move |a| a.custom_url_done()));
    ui.on_custom_model_picked(|| with_app(move |a| a.custom_model_picked()));
    ui.on_cli_model_picked(|i| {
        with_app(move |a| {
            let p = a.cfg.provider();
            let (list, _) = a.cfg.cli_models(p);
            let m = list.get(i.max(0) as usize).copied().unwrap_or(list[0]).to_string();
            let slot = match p {
                Provider::Codex => &mut a.cfg.codex_model,
                Provider::Agy => &mut a.cfg.agy_model,
                _ => &mut a.cfg.claude_model,
            };
            if *slot != m {
                *slot = m;
                a.save_now();
            }
        })
    });
    ui.on_auto_switch_changed(|| with_app(move |a| a.auto_switch_changed()));
    ui.on_key_mode_picked(|smart| with_app(move |a| a.set_key_mode(smart)));
    ui.on_explain_done(|| {
        with_app(move |a| {
            a.smart_explain = false;
            a.ui().set_smart_explain(false);
        })
    });
    ui.on_hotkey_key(|i, t, c, al, s, m| with_app(move |a| a.hotkey_key(i.max(0) as usize, &t, c, al, s, m)));
    ui.on_hotkey_cancelled({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_focus_root();
            }
        }
    });
    ui.on_reset_hotkeys(|| with_app(move |a| a.reset_hotkeys()));
    ui.on_stt_get(|| with_app(move |a| a.stt_get()));
    ui.on_voice_modes_changed(|| {
        let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.voice_modes_changed()));
    });
    ui.on_wake_record(|| with_app(move |a| a.wake_setup_open()));
    ui.on_mascot_picked(|k| {
        let _ = slint::invoke_from_event_loop(move || {
            with_app(move |a| {
                a.cfg.mascot = Some(k.clamp(0, 7) as u8);
                a.save_now();
            })
        });
    });
    ui.on_memory_add(|t| {
        with_app(move |a| {
            a.memory.remember(&t);
            a.ui().set_memory_new("".into());
            a.fill_memory_ui();
        })
    });
    ui.on_memory_edit(|k, i, t| {
        let t = t.to_string();
        // the list is rebuilt after the edit: not from inside the field's own callback
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| {
            a.memory.edit(k, i, &t);
            a.fill_memory_ui();
        }));
    });
    ui.on_memory_delete(|k, i| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| {
            a.memory.delete(k, i);
            a.fill_memory_ui();
        }));
    });
    ui.on_memory_clear(|| with_app(move |a| {
        a.memory.clear_everything();
        a.fill_memory_ui();
    }));
    // deferred: the key field also loses its focus while the app itself redraws the rows
    ui.on_hotkey_capture(|on| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.hotkey_capture(on)));
    });
    ui.on_style_picked(|i| with_app(move |a| a.style_picked(i.max(0) as usize)));
    ui.on_prompt_saved(|| with_app(move |a| a.prompt_saved()));
    ui.on_theme_picked(|i| with_app(move |a| a.theme_picked(i.max(0) as usize)));
    ui.on_accent_picked(|name| with_app(move |a| a.pick_accent(&name)));
    ui.on_custom_color_picked(|c| with_app(move |a| a.custom_color_picked(c)));
    ui.on_custom_text_edited(|t| with_app(move |a| a.custom_text_edited(&t)));
    ui.on_opacity_changed(|v| with_app(move |a| a.set_opacity(v)));
    ui.on_text_scale_changed(|i| with_app(move |a| a.set_text_scale_index(i.max(0) as usize)));
    ui.on_overlay_changed(|| with_app(move |a| a.overlay_changed()));
    ui.on_setting_changed(|| with_app(move |a| a.setting_changed()));
    ui.on_check_updates(|| with_app(move |a| a.check_updates()));
    ui.on_toggle_lang(|| with_app(move |a| a.toggle_language()));
    ui.on_exit_app(|| {
        with_app(move |a| a.close_settings());
        let _ = slint::quit_event_loop();
    });
    ui.on_uninstall_ask(|| with_app(move |a| a.uninstall_ask()));
    ui.on_uninstall_cancel(|| with_app(move |a| a.uninstall_cancel()));
    ui.on_uninstall_confirm(|| with_app(move |a| a.uninstall_confirmed()));
    ui.window().on_close_requested(|| {
        with_app(move |a| {
            if a.ui().get_settings_open() {
                a.close_settings();
            }
            a.visible = false;
            a.tick_timer.stop();
        });
        slint::CloseRequestResponse::HideWindow
    });

    // ---- hotkeys, texts that depend on the settings ----
    {
        let mut a = app.borrow_mut();
        a.register_hotkeys();
        if !a.hot_failed.is_empty() {
            log_err(&format!("hotkeys not registered: {:?}", a.hot_failed));
            let keys: Vec<String> = a.hot_failed.iter().map(|&i| a.cfg.hotkeys().get(i).to_string()).collect();
            let text = i18n::trf("Клавиши {keys} заняты другой программой (может, запущена вторая копия Nortex). Настройки → Клавиши", &[("keys", &keys.join(", "))]);
            Timer::single_shot(Duration::from_millis(1500), move || with_app(move |a| a.note_card(2, &text)));
        }
        a.refresh_keys_ui();
        a.fill_news();
        a.update_placeholder();
        let ui = a.ui();
        ui.set_version_text(i18n::trf("Версия {v}", &[("v", update::SHOWN_VERSION)]).into());
        ui.set_mascot_kind(a.cfg.mascot() as i32);
        ui.set_provider_index(a.cfg.provider().index());
        ui.set_claude_available(config::CLAUDE_ON);
        a.refresh_mode();
        a.refresh_notice();
    }
    // ---- tray icon (the app has no taskbar button) ----
    let open_item = MenuItem::new(i18n::tr("Открыть"), true, None);
    let settings_item = MenuItem::new(i18n::tr("Настройки"), true, None);
    let quit_item = MenuItem::new(i18n::tr("Выход"), true, None);
    TRAY_ITEMS.with(|t| *t.borrow_mut() = Some((open_item.clone(), settings_item.clone(), quit_item.clone())));
    let menu = Menu::new();
    let _ = menu.append_items(&[&open_item, &settings_item, &PredefinedMenuItem::separator(), &quit_item]);
    let tray = tray_icon(0, 0, (0, 0, 0))
        .and_then(|icon| {
            TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip("Nortex Assist")
                .with_icon(icon)
                .build()
                .map_err(|e| e.to_string())
        })
        .map_err(|e| log_err(&format!("tray icon: {e}")))
        .ok();
    {
        let mut a = app.borrow_mut();
        a.tray = tray;
        a.apply_tray();
        // out of the arrow, to the clock: once for this program, Windows needs a moment to note the icon
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        if !a.cfg.hide_tray && a.cfg.tray_placed != exe && std::env::var("NORTEX_NO_TRAY_PLACE").is_err() {
            Timer::single_shot(Duration::from_secs(3), move || {
                with_app(move |a| {
                    if native::tray_by_the_clock() {
                        a.cfg.tray_placed = exe;
                        a.save_now();
                    }
                })
            });
        }
    }
    let (open_id, settings_id, quit_id) = (open_item.id().clone(), settings_item.id().clone(), quit_item.id().clone());

    // Hotkey and tray events arrive on the UI thread through the Win32 message loop; forward each
    // one to the Slint event loop instead of polling, so the idle app does not wake up at all.
    GlobalHotKeyEvent::set_event_handler(Some(|ev: GlobalHotKeyEvent| {
        let id = ev.id;
        let pressed = ev.state == HotKeyState::Pressed;
        let _ = slint::invoke_from_event_loop(move || {
            with_app(move |a| {
                if let Some(&slot) = a.hot_ids.get(&id) {
                    a.on_hotkey(slot, pressed);
                }
            })
        });
    }));
    // once the windows are up
    Timer::single_shot(Duration::from_millis(1500), || with_app(move |a| a.apply_voice_modes()));
    Timer::single_shot(Duration::from_millis(2500), || with_app(move |a| a.restore_reminders()));
    TrayIconEvent::set_event_handler(Some(|ev: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.tray_open()));
        }
    }));
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if ev.id == open_id {
            let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.tray_open()));
        } else if ev.id == settings_id {
            let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.tray_settings()));
        } else if ev.id == quit_id {
            let _ = slint::quit_event_loop();
        }
    }));

    if !update::REPO.is_empty() && !cfg!(feature = "test-copy") {
        let enabled = app.borrow().auto_update.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(10));
            if enabled.load(Ordering::SeqCst) {
                match update::check() {
                    Ok(Some(rel)) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            with_app(move |a| {
                                if a.news_pending {
                                    a.update = Some(rel); // shown after the "what's new" strip
                                } else {
                                    a.update_found(rel);
                                }
                            })
                        });
                    }
                    Ok(None) => {}
                    Err(e) => log_err(&format!("update check: {e}")),
                }
            }
            std::thread::sleep(Duration::from_secs(12 * 3600));
        });
    }

    App::trim_memory_soon();

    #[cfg(debug_assertions)]
    let demo = std::env::var("NORTEX_DEMO_OUT").ok();
    #[cfg(not(debug_assertions))]
    let demo: Option<String> = None;

    if first_run && demo.is_none() {
        // on first launch show the window so the user can enter a key
        let mut a = app.borrow_mut();
        if fresh {
            a.setup_start();
        } else {
            a.open_chat();
            a.open_settings();
        }
    }

    #[cfg(debug_assertions)]
    if let Some(dir) = demo {
        demo::run(std::path::PathBuf::from(dir));
    }

    #[cfg(feature = "lab")]
    lab::serve();

    slint::run_event_loop_until_quit().expect("event loop");
    llm::claude_spare_stop();
}

#[cfg(test)]
mod tests {
    use super::short_title;

    #[test]
    fn the_answer_first_then_a_line_and_the_rest() {
        let kinds = |t: &str| super::App::blocks_of(t, "#6d5df6").iter().map(|b| b.kind).collect::<Vec<_>>();
        assert_eq!(kinds("Кишинёв."), [7]);
        assert_eq!(kinds("Кишинёв.\n\nЭто столица Молдовы."), [7, 0]);
        let long = "Слова объяснения. ".repeat(12);
        assert_eq!(kinds(&format!("x = 5\n\n{long}\n\n- раз\n- два")), [7, 8, 0, 2, 2]);
    }

    #[test]
    fn the_like_of_the_short_on_the_screen() {
        let b = |name: &str, y: i32| crate::screen::Elem { name: name.into(), role: "button", x: 900, y, w: 40, h: 40, on: None, more: String::new() };
        let part = Some((0, 100, 1900, 1000));
        let like = "поставить отметку \"Нравится\" (это видео понравилось 15 тысяч пользователям)";
        let list = vec![b(like, -400), b("поставить отметку \"Не нравится\"", 500), b("Поставить отметку \"Нравится\" этому комментарию", 510), b(like, 440), b(like, 1500)];
        let got = super::like_button(list, part).unwrap();
        assert!(got.y == 440 && got.on.is_none());
        assert_eq!(super::like_button(vec![b("Убрать отметку \"Нравится\"", 440)], part).and_then(|e| e.on), Some(true));
        assert_eq!(super::like_button(vec![b("Unlike", 440)], part).and_then(|e| e.on), Some(true));
        assert!(super::like_button(vec![b(like, 1500), b("Dislike this video", 440), b("Убрать отметку \"Не нравится\"", 440)], part).is_none());
    }

    #[test]
    fn window_captions_lose_the_program_name() {
        assert_eq!(short_title("Тестовая статья про Канберру: [InPrivate]: Microsoft\u{200b} Edge"), "Тестовая статья про Канберру");
        assert_eq!(short_title("Статья — Личный: Microsoft Edge"), "Статья");
        assert_eq!(short_title("notes.txt - Notepad"), "notes.txt");
        assert_eq!(short_title("Задание 3: уравнения"), "Задание 3: уравнения");
        assert_eq!(short_title("Урок — Google Chrome"), "Урок");
    }
}

/// The always-open microphone of the waiting mode.
struct Ear {
    /// None while a game is on the whole screen: the microphone is closed then
    rec: Option<voice::Recorder>,
    cut: wake::Segmenter,
    state: EarState,
    /// until then a phrase counts without the name (and how many more may be sent to be recognised)
    follow: Option<(Instant, u8)>,
    /// the name as just heard, kept if the request after it turns out to be real speech
    heard_name: Option<wake::Features>,
    /// another program is using the microphone (checked every two seconds)
    mic_busy: bool,
    ticks: u32,
    /// open listening while sound plays: the name was just said alone, the next phrase is the request
    name_at: Option<Instant>,
    /// the assistant's name, as the owner chose it
    name: String,
    spot: Spot,
}

/// The name looked for in the last seconds of sound again and again: music or a video never pauses,
/// so the phrase said over it has no end of its own.
#[derive(Default)]
struct Spot {
    ring: Vec<i16>,
    polled: Option<Instant>,
    busy: bool,
    /// the name was found: since when; the sound is kept from then on
    since: Option<Instant>,
    /// the request as heard last time: the same twice means it is complete
    last: String,
    /// an answer about older sound is not taken
    seq: u64,
}

impl Spot {
    const KEEP: usize = voice::RATE as usize * 3;
    const LONGEST: usize = voice::RATE as usize * 10;

    fn feed(&mut self, sound: &[i16]) {
        self.ring.extend_from_slice(sound);
        let max = if self.since.is_some() { Self::LONGEST } else { Self::KEEP };
        let extra = self.ring.len().saturating_sub(max);
        self.ring.drain(..extra);
    }

    fn reset(&mut self) {
        let seq = self.seq + 1;
        *self = Spot { seq, ..Default::default() };
    }
}

impl Ear {
    fn learn_name(&mut self) {
        let Some(f) = self.heard_name.take() else { return };
        if let EarState::Waiting(Some(p)) | EarState::Request(Some(p), _) = &mut self.state {
            p.learn(f);
            if let Err(e) = p.save(&config::data_dir()) {
                log_err(&format!("wake profile: {e}"));
            }
            log_err("wake: learned one more way the name sounds");
        }
    }
}

enum EarState {
    /// recording the name: what has been recorded so far
    Learning { name: String, got: Vec<wake::Features> },
    /// waiting for the name; the owner's recordings of it, when there are any (it is found in the
    /// recognised words without them)
    Waiting(Option<wake::Profile>),
    /// the name was heard: the next phrase is the request
    Request(Option<wake::Profile>, Instant),
    /// every phrase counts, no name needed (the right Shift tapped once)
    Open,
}

impl App {
    fn ear_toggle(&mut self) {
        let name_on = self.cfg.voice_name;
        match self.ear.as_ref().map(|e| matches!(e.state, EarState::Open)) {
            // open listening off: back to waiting for the name, when that way is on
            Some(true) => {
                let profile = wake::Profile::load(&config::data_dir());
                if name_on && (profile.is_some() || local_stt::available_now()) {
                    let name = profile.as_ref().map_or("Минти".to_string(), |p| p.name.clone());
                    if let Some(ear) = self.ear.as_mut() {
                        ear.state = EarState::Waiting(profile);
                        ear.follow = None;
                    }
                    self.flash_pill(&format!("Слушаю только после «{name}»"));
                } else {
                    self.ear_off()
                }
            }
            // waiting for the name: a tap opens the listening
            Some(false) => {
                if let Some(ear) = self.ear.as_mut() {
                    if matches!(ear.state, EarState::Learning { .. }) {
                        return;
                    }
                    ear.state = EarState::Open;
                }
                local_stt::preload();
                self.flash_pill("Слушаю — просто говори. Ещё раз нажми — выключить");
            }
            None => {
                // without the name: just speak; what is not meant for the assistant is let go
                if self.ear_start(EarState::Open) {
                    self.flash_pill("Слушаю — просто говори. Ещё раз нажми — выключить");
                }
            }
        }
    }

    /// Off without a word (the settings changed).
    fn ear_off_quiet(&mut self) {
        self.ear_off();
        self.hide_pill();
    }

    fn ear_off(&mut self) {
        self.ear_timer.stop();
        self.dot_apply(0.0);
        system::stop_watch_output();
        if self.ear.take().is_some() {
            if let Some(t) = &self.tray {
                let _ = t.set_tooltip(Some("Nortex Assist"));
            }
            // switched off: the speech model leaves the memory, the waiting Claude Code is closed
            local_stt::unload();
            llm::claude_spare_stop();
            self.flash_pill("Больше не слушаю");
        }
    }

    fn ear_start(&mut self, state: EarState) -> bool {
        if voice::mic_blocked() {
            self.flash_pill("Windows не даёт программам слушать микрофон.");
            return false;
        }
        match voice::Recorder::stream() {
            Ok(rec) => {
                system::watch_output();
                local_stt::preload();
                system::load_start_apps();
                let name = match &state {
                    EarState::Waiting(Some(p)) | EarState::Request(Some(p), _) => p.name.clone(),
                    EarState::Learning { name, .. } => name.clone(),
                    _ => wake::Profile::load(&config::data_dir()).map_or("Минти".into(), |p| p.name),
                };
                self.ear = Some(Ear { rec: Some(rec), cut: wake::Segmenter::new(), state, follow: None, heard_name: None, mic_busy: false, ticks: 0, name_at: None, name, spot: Spot::default() });
                if let Some(t) = &self.tray {
                    let _ = t.set_tooltip(Some(i18n::tr("Nortex Assist · слушаю")));
                }
                self.ear_timer.start(TimerMode::Repeated, Duration::from_millis(100), || with_app(move |a| a.ear_tick()));
                // no speech model yet: once a run, say where to get it
                static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if local_stt::library() && !local_stt::available_now() && !TOLD.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    self.note_card(3, "Слушаю. Для быстрого распознавания без интернета скачай модель: настройки → Помощник.");
                }
                true
            }
            Err(e) => {
                self.note_card(2, &e);
                false
            }
        }
    }

    fn wake_setup_open(&mut self) {
        self.ear_off();
        if self.wake_setup.is_none() {
            let Ok(w) = WakeSetup::new() else { return log_err("wake setup window") };
            let t = w.global::<Theme>();
            t.set_dark(self.dark);
            set_custom_theme(&t, self.cfg.custom_rgb());
            t.set_accent_name(self.cfg.accent().into());
            w.on_record(|name| with_app(move |a| a.wake_record(&name)));
            w.on_cancel(|| {
                let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.wake_setup_close()));
            });
            self.wake_setup = Some(w);
        }
        let Some(w) = &self.wake_setup else { return };
        let name = wake::Profile::load(&config::data_dir()).map(|p| p.name).unwrap_or_else(|| "Минти".into());
        w.set_name_text(name.into());
        w.set_kind(self.cfg.mascot() as i32);
        w.set_got(0);
        w.set_status(i18n::say("Нажми «Записать» и скажи имя пять раз").into());
        w.set_recording(false);
        let _ = w.show();
        if let Some(h) = hwnd_of(w.window()) {
            native::focus_window(h);
        }
    }

    fn wake_setup_close(&mut self) {
        if matches!(&self.ear, Some(Ear { state: EarState::Learning { .. }, .. })) {
            self.ear_off();
        }
        if let Some(w) = self.wake_setup.take() {
            let _ = w.hide();
        }
        // cancelled: the listening goes back to what the settings say
        if self.ear.is_none() {
            self.ear_base();
        }
    }

    fn wake_record(&mut self, name: &str) {
        let name = name.trim().to_string();
        local_stt::preload();
        let started = !name.is_empty() && self.ear_start(EarState::Learning { name: name.clone(), got: Vec::new() });
        if let Some(w) = self.wake_setup.as_ref().filter(|_| started) {
            w.set_recording(true);
            w.set_got(0);
            w.set_status(i18n::say(&format!("Скажи «{name}» — 1 из {}", wake::SAMPLES)).into());
        }
    }

    /// A game on the whole screen: listening sleeps, the speech model leaves the memory, the right
    /// Shift and F9 belong to the game. After it, all comes back by itself.
    fn game_check(&mut self) {
        // keys taken by another program (a second copy, say): tried again every 30 s
        self.game_checks = self.game_checks.wrapping_add(1);
        if self.game_checks % 15 == 0 && !self.hot_failed.is_empty() && !self.capturing && !self.keys_off_for_game {
            let before = self.hot_failed.len();
            self.register_hotkeys();
            if self.hot_failed.len() < before {
                log_err(&format!("hotkeys registered again, still taken: {:?}", self.hot_failed));
            }
        }
        let game = native::fullscreen_game();
        let was = command::GAMING.swap(game.is_some(), std::sync::atomic::Ordering::SeqCst);
        if was == game.is_some() {
            return;
        }
        match &game {
            Some(exe) => {
                crate::logging::trace(&format!("ИГРА на весь экран ({exe}): прослушка спит, модель выгружена"));
                log_err("game on the whole screen: voice asleep");
                local_stt::unload();
                // the game gets everything: the microphone closed, the keys back, Claude Code not waiting
                llm::claude_spare_stop();
                if let Some(ear) = self.ear.as_mut() {
                    ear.rec = None;
                }
                system::stop_watch_output();
                self.keys_off_for_game = true;
                self.register_hotkeys();
                self.dot_apply(0.0);
            }
            None => {
                crate::logging::trace("игра закрыта или свёрнута: прослушка снова работает");
                log_err("game gone: voice awake");
                self.keys_off_for_game = false;
                self.register_hotkeys();
                if let Some(ear) = self.ear.as_mut() {
                    match voice::Recorder::stream() {
                        Ok(rec) => {
                            ear.rec = Some(rec);
                            system::watch_output();
                        }
                        Err(e) => {
                            log_err(&format!("microphone after the game: {e}"));
                            self.live_heard = None;
                            self.put_card(2, "Микрофон пока недоступен. Пробую снова", "");
                            self.card_timer(6);
                        }
                    }
                }
                if self.ear.is_some() {
                    local_stt::preload();
                }
            }
        }
    }

    fn ear_tick(&mut self) {
        // the hold-to-talk recording has the floor
        let busy = self.voice.is_some();
        let Some(ear) = self.ear.as_mut() else { return self.ear_timer.stop() };
        let sound = ear.rec.as_ref().map(|r| r.take()).unwrap_or_default();
        ear.ticks += 1;
        // the microphone did not open after a game: tried again every 5 s, told once
        if ear.rec.is_none() && !command::GAMING.load(std::sync::atomic::Ordering::SeqCst) && ear.ticks % 50 == 0 {
            if let Ok(rec) = voice::Recorder::stream() {
                ear.rec = Some(rec);
                system::watch_output();
            }
        }
        if ear.ticks % 20 == 1 {
            let now = voice::mic_busy_elsewhere();
            if now != ear.mic_busy {
                log_err(if now { "wake: the microphone is used by another program, pausing" } else { "wake: the microphone is free again" });
            }
            ear.mic_busy = now;
        }
        if busy || ear.mic_busy || command::GAMING.load(std::sync::atomic::Ordering::SeqCst) {
            ear.cut = wake::Segmenter::new();
            // a call or a game began right after the name: it is not waited for
            if let EarState::Request(p, since) = &ear.state {
                if !busy && since.elapsed() > Duration::from_secs(7) {
                    ear.heard_name = None;
                    ear.state = EarState::Waiting(p.clone());
                }
            }
            // the recording itself moves the mascot
            return if busy { () } else { self.dot_apply(0.0) };
        }
        // a pause of 0.9 s ends a phrase said to the assistant (0.4 s while waiting for the name)
        ear.cut.pause = if matches!(ear.state, EarState::Request(..) | EarState::Open) { 45 } else { 20 };
        let phrases = ear.cut.feed(&sound);
        // over music or a video: the name is looked for in the last seconds, without waiting for a pause
        let spotting = matches!(ear.state, EarState::Waiting(_) | EarState::Open) && local_stt::available() && system::output_recent(1200);
        if !spotting || !phrases.is_empty() {
            if ear.spot.since.is_none() {
                ear.spot.reset();
            }
        } else if ear.cut.speech_ms() > 700 || ear.spot.since.is_some() {
            ear.spot.feed(&sound);
        }
        let poll = !ear.spot.busy && ear.spot.ring.len() > voice::RATE as usize && ear.spot.polled.map_or(true, |t| t.elapsed() > Duration::from_millis(700));
        if poll {
            ear.spot.busy = true;
            ear.spot.polled = Some(Instant::now());
            let (ring, seq) = (ear.spot.ring.clone(), ear.spot.seq);
            std::thread::spawn(move || {
                let text = local_stt::transcribe(&ring).and_then(|r| r.ok()).unwrap_or_default();
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.ear_spotted(text, seq)));
            });
        }
        let phrases = if ear.spot.since.is_some() { Vec::new() } else { phrases };
        let speaking = ear.cut.speaking();
        // how loud: the ring around the "N" breathes with the voice
        let level = if sound.is_empty() { 0.0 } else { ((sound.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / sound.len() as f64).sqrt() / 3000.0).min(1.0) as f32 };
        let level = if speaking { level } else { 0.0 };
        if matches!(ear.state, EarState::Learning { .. }) {
            if let Some(w) = &self.wake_setup {
                w.set_level(level);
            }
        } else {
            self.dot_apply(level);
        }
        let Some(ear) = self.ear.as_mut() else { return };
        if let EarState::Request(p, since) = &ear.state {
            if phrases.is_empty() && !ear.cut.speaking() && since.elapsed() > Duration::from_secs(7) {
                ear.heard_name = None;
                ear.state = EarState::Waiting(p.clone());
                return self.hide_pill();
            }
        }
        for phrase in phrases {
            self.ear_phrase(phrase);
        }
    }

    /// One of the five recordings of the name; `text`: what was recognised in it, when it could be.
    fn name_said(&mut self, name: String, f: wake::Features, text: Option<String>) {
        let Some(ear) = self.ear.as_mut() else { return };
        let EarState::Learning { name: now, got } = &mut ear.state else { return };
        if *now != name {
            return; // another name is being recorded already
        }
        if let Some(t) = text.filter(|t| !name::near(t, &name, false)) {
            let heard = t.trim().trim_end_matches(['.', '!', '?', ',']);
            crate::logging::trace(&format!("запись имени «{name}»: услышал «{heard}» — не засчитано"));
            let note = if heard.is_empty() { format!("Не расслышал. Скажи «{name}» ещё раз") } else { format!("Это «{heard}», а нужно «{name}». Скажи ещё раз") };
            if let Some(w) = &self.wake_setup {
                w.set_status(i18n::say(&note).into());
            }
            return;
        }
        got.push(f);
        let count = got.len();
        if count < wake::SAMPLES {
            if let Some(w) = &self.wake_setup {
                w.set_got(count as i32);
                w.set_status(i18n::say(&format!("Ещё раз: «{name}» — {} из {}", count + 1, wake::SAMPLES)).into());
            }
            return;
        }
        let profile = wake::Profile::new(name.clone(), std::mem::take(got));
        if let Err(e) = profile.save(&config::data_dir()) {
            log_err(&format!("wake profile: {e}"));
        }
        ear.state = EarState::Waiting(Some(profile));
        // the name recorded: listening by the name is on from now on
        self.cfg.voice_name = true;
        self.save_now();
        self.wake_setup_close();
        if self.ui().get_settings_open() {
            self.fill_voice_ui();
        }
        self.note_card(3, &format!("Готово. Скажи «{name}» и говори"));
    }

    fn ear_phrase(&mut self, sound: Vec<i16>) {
        // a sniff, a sigh, a rustle: no voice, whatever it looks like in words ("Угу", "А?")
        if sound.len() < voice::RATE as usize * 4 && !wake::has_voice(&sound) {
            return crate::logging::trace(&format!("звук {:.1} с без голоса — пропущен", sound.len() as f32 / voice::RATE as f32));
        }
        // "да" is short: too short for the usual "is it speech" check
        let confirming = self.asking();
        // while Whisper listens to it: the connection kept, the window read
        if self.ear.as_ref().is_some_and(|e| !matches!(e.state, EarState::Learning { .. })) {
            llm::warm_up(&self.cfg);
            // without the name most phrases are talk in the room: the window is read only once the
            // phrase turns out to be a request (reading it wakes up the accessibility of a browser)
            if !self.ear.as_ref().is_some_and(|e| matches!(e.state, EarState::Open)) {
                screen::prefetch(screen::foreground());
            }
        }
        let Some(ear) = self.ear.as_mut() else { return };
        match &mut ear.state {
            EarState::Learning { name, .. } => {
                let f = wake::features(&sound);
                // a cough or a click: too short or too long for a name; a sniff: no voice in it
                if !(20..=200).contains(&f.len()) || !wake::has_voice(&sound) {
                    return;
                }
                let name = name.clone();
                // is it the name at all, or some other word? Told on the computer; without that nobody checks
                if !local_stt::available() {
                    return self.name_said(name, f, None);
                }
                std::thread::spawn(move || {
                    let text = local_stt::transcribe(&sound).and_then(|r| r.ok());
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.name_said(name, f, text)));
                });
            }
            // the words tell the name (recognised here, on the computer), the recordings only help
            EarState::Waiting(p) if local_stt::available() => {
                if !confirming && voice::is_silent(&sound) {
                    return;
                }
                let p = p.clone();
                self.ear_judge(sound, p);
            }
            EarState::Waiting(None) => {}
            EarState::Waiting(Some(p)) => {
                let (_, max) = p.score(&[]);
                let (d, cut) = p.find(&sound);
                // only the numbers, to tune the strictness
                log_err(&format!("wake: difference {d:.2}, allowed {max:.2}, {:.1} s", sound.len() as f32 / voice::RATE as f32));
                if d > max {
                    // no name, but something was just done: a correction or a next step
                    let open = ear.follow.filter(|(until, left)| *left > 0 && Instant::now() < *until);
                    if let Some((until, left)) = open.filter(|_| confirming || !voice::is_silent(&sound)) {
                        ear.follow = Some((until, left - 1));
                        self.follow_up(sound);
                    }
                } else {
                    ear.follow = None;
                    // barely recognised: if a real request follows, this is one more way the name sounds
                    ear.heard_name = (d > max * 0.75).then(|| wake::features(&sound[..cut.min(sound.len())]));
                    let p = p.clone();
                    // "Минти, открой …" in one breath: the rest is the request
                    let rest = sound[cut.min(sound.len())..].to_vec();
                    if !voice::is_silent(&rest) {
                        ear.state = EarState::Waiting(Some(p));
                        return self.voice_from_ear(rest);
                    }
                    ear.state = EarState::Request(Some(p), Instant::now());
                    self.voice_id += 1; // an older message must not close this one
                    self.show_pill(0, "");
                }
            }
            EarState::Open => {
                if !confirming && voice::is_silent(&sound) {
                    return;
                }
                // music or a video plays: the microphone hears it, and every piece of it would use up
                // the recognition limit (about 20 a minute) — then the user's own phrases get lost.
                // Holding the right Shift still works.
                let answering = self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
                if !confirming && !answering && system::output_recent(1200) {
                    // then only after the name, which is told apart here, without the internet
                    if ear.name_at.take().is_some_and(|t| t.elapsed() < Duration::from_secs(7)) {
                        crate::logging::trace("после имени — фраза в распознавание");
                        return self.voice_from_ear(sound);
                    }
                    if local_stt::available() {
                        let p = wake::Profile::load(&config::data_dir());
                        return self.ear_judge(sound, p);
                    }
                    let secs = sound.len() as f32 / voice::RATE as f32;
                    let Some(p) = wake::Profile::load(&config::data_dir()) else {
                        crate::logging::trace(&format!("пропущено {secs:.1} с звука: играет звук, имя не записано"));
                        self.deaf_hint("Играет звук, поэтому не слышу. Держи правый Shift или скачай распознавание речи в разделе «Голос и помощник»");
                        return;
                    };
                    let (_, max) = p.score(&[]);
                    let (d, cut) = p.find(&sound);
                    crate::logging::trace(&format!("играет звук, {secs:.1} с: имя? отличие {d:.2}, порог {max:.2}"));
                    if d <= max {
                        let rest = sound[cut.min(sound.len())..].to_vec();
                        // "Минти, следующий трек" in one breath: the rest is the request
                        if !voice::is_silent(&rest) {
                            return self.voice_from_ear(rest);
                        }
                        if let Some(ear) = self.ear.as_mut() {
                            ear.name_at = Some(Instant::now());
                        }
                        self.voice_id += 1;
                        return self.show_pill(0, "");
                    }
                    static HINT_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    if now.saturating_sub(HINT_AT.load(std::sync::atomic::Ordering::Relaxed)) > 300 {
                        HINT_AT.store(now, std::sync::atomic::Ordering::Relaxed);
                        self.flash_pill(&format!("Играет звук — начинай с «{}» или держи правый Shift", p.name));
                    }
                    return;
                }
                self.follow_up(sound);
            }
            EarState::Request(p, _) => {
                if !confirming && voice::is_silent(&sound) {
                    return;
                }
                let p = p.clone();
                ear.state = EarState::Waiting(p);
                self.voice_from_ear(sound);
            }
        }
    }

    /// A phrase while only the name counts: turned into words on this computer and dropped unless
    /// the name is in it (or it follows an action). Nothing of it leaves the computer before that.
    fn ear_judge(&mut self, sound: Vec<i16>, profile: Option<wake::Profile>) {
        let playing = system::output_recent(1200);
        let name = self.ear.as_ref().map_or("Минти".to_string(), |e| e.name.clone());
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let voice = profile.map(|p| {
                let (_, max) = p.score(&[]);
                let (d, cut) = p.find(&sound);
                (d <= max, cut.min(sound.len()))
            });
            let mut text = local_stt::transcribe(&sound).and_then(|r| r.ok()).unwrap_or_default();
            // a request without the name: the recogniser may have swallowed it. The same a little
            // slower: another chance (58 of 60 phrases instead of 56, no new false ones)
            if sound.len() < voice::RATE as usize * 7 && name::find(&text, &name, playing).is_none() && (command::asks(&text) || command::parse_all(&text).is_some()) {
                let again = local_stt::transcribe(&voice::slower(&sound, 0.92)).and_then(|r| r.ok()).unwrap_or_default();
                if name::find(&again, &name, playing).is_some() {
                    crate::logging::trace(&format!("  второй раз медленнее: «{text}» → «{again}»"));
                    text = again;
                }
            }
            if name::find(&text, &name, playing).is_some() && command::for_site(&text) {
                tabs::note_front();
            }
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.ear_judged(text, sound, voice, playing, t0)));
        });
    }

    fn ear_judged(&mut self, text: String, sound: Vec<i16>, voice: Option<(bool, usize)>, playing: bool, t0: Instant) {
        if self.voice.is_some() || t0.elapsed() >= flow::RECOGNISE_MAX {
            return;
        }
        let Some(ear) = self.ear.as_mut() else { return };
        let hit = name::find(&text, &ear.name, playing);
        let by_voice = voice.is_some_and(|v| v.0);
        crate::logging::trace(&format!("имя? «{text}» за {} мс: {}{}", t0.elapsed().as_millis(), hit.as_ref().map_or("нет".into(), |h| format!("похоже ({:.1})", h.dist)), if by_voice { ", голос похож" } else { "" }));
        if let Some(h) = hit.filter(|h| h.strong() || by_voice || command::asks(&h.rest) || command::parse_all(&h.rest).is_some()) {
            return self.ear_named(h.rest);
        }
        // the owner's recordings say it is the name, the words are only near it: the rest of the sound is the
        // request. The recordings alone are not enough: a short name is like many other sounds
        if let Some((true, cut)) = voice.filter(|_| name::near(&text, &ear.name, playing)) {
            let rest = sound[cut..].to_vec();
            return if voice::is_silent(&rest) { self.ear_named(String::new()) } else { self.voice_from_ear(rest) };
        }
        // a command, but over a video it counts only after the name; the sound, a pause, the next
        // track do no harm even if it was the video that said it
        let over = playing && matches!(ear.state, EarState::Open) && !self.asking();
        let ready = if over { command::parse_all(&text) } else { None };
        if ready.as_ref().is_some_and(|c| command::harmless(c, &text)) {
            crate::logging::trace("  поверх звука без имени: безобидное, выполняю");
            self.voice_id += 1; // an older message must not close this one
            return self.ear_command(text);
        }
        if ready.is_some() {
            let name = self.ear.as_ref().map_or(String::new(), |e| e.name.clone());
            return self.deaf_hint(&format!("Играет звук — начинай с «{name}» или держи правый Shift"));
        }
        let follow = self.ear.as_ref().and_then(|e| e.follow).filter(|(until, left)| *left > 0 && Instant::now() < *until);
        if let Some((until, left)) = follow.filter(|_| !playing || self.asking()) {
            if let Some(ear) = self.ear.as_mut() {
                ear.follow = Some((until, left - 1));
            }
            self.ear_text(text);
        }
    }

    /// Why nothing is done while something plays: told, but not over and over.
    fn deaf_hint(&mut self, text: &str) {
        thread_local!(static AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) });
        if AT.get().is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            AT.set(Some(Instant::now()));
            self.note_card(3, text);
        }
    }

    /// The name was said: with the request after it, or alone (then the next phrase is the request).
    fn ear_named(&mut self, rest: String) {
        let Some(ear) = self.ear.as_mut() else { return };
        ear.spot.reset();
        ear.cut = wake::Segmenter::new();
        self.voice_id += 1; // an older message must not close this one
        if rest.chars().any(char::is_alphanumeric) {
            ear.follow = None;
            ear.name_at = None;
            if let EarState::Request(p, _) = &ear.state {
                ear.state = EarState::Waiting(p.clone());
            }
            // said to the assistant by name, but not a request by the look of it: the AI decides
            if command::parse_all(&rest).is_none() && !command::looks_addressed(&rest) && !self.asking() {
                self.phrase += 1;
                self.live_heard = Some((rest.clone(), Instant::now()));
                return self.ask_to_act(rest, true);
            }
            return self.ear_command(rest);
        }
        match &ear.state {
            EarState::Waiting(p) => ear.state = EarState::Request(p.clone(), Instant::now()),
            _ => ear.name_at = Some(Instant::now()),
        }
        llm::warm_up(&self.cfg);
        screen::prefetch(screen::foreground());
        self.show_pill(0, "");
    }

    /// Words heard without the key and meant for the assistant: the same way as said with the key.
    fn ear_command(&mut self, text: String) {
        self.voice_id += 1;
        let id = self.voice_id;
        self.voice = Some(VoiceRun { rec: None, started: Instant::now(), popup: true, by_key: false, command: true, selection: Arc::default(), transcribing: true, id });
        self.voice_done(id, Ok(text));
    }

    /// The last seconds of sound in words: the name in them, and whether the request after it is complete.
    fn ear_spotted(&mut self, text: String, seq: u64) {
        let busy = self.voice.is_some();
        let Some(ear) = self.ear.as_mut() else { return };
        if seq != ear.spot.seq {
            return;
        }
        ear.spot.busy = false;
        if busy {
            return ear.spot.reset();
        }
        let hit = name::find(&text, &ear.name, true);
        let ready = hit.as_ref().and_then(|h| command::ready_start(&h.rest));
        let waited = ear.spot.since.map_or(0.0, |t| t.elapsed().as_secs_f32());
        let Some(h) = hit.filter(|h| h.strong() || ready.is_some()) else {
            // the name went out of the words again: it was not it
            if waited > 6.0 {
                ear.spot.reset();
            }
            return;
        };
        if ear.spot.since.is_none() {
            crate::logging::trace(&format!("имя поверх звука: «{text}»"));
            ear.spot.since = Some(Instant::now());
            ear.name_at = Some(Instant::now());
            self.guard_start();
        }
        let Some(ear) = self.ear.as_mut() else { return };
        let said = ready.clone().unwrap_or(h.rest);
        let same = !said.is_empty() && said == ear.spot.last;
        ear.spot.last = said.clone();
        if same || (waited > 8.0 && !said.is_empty()) {
            ear.name_at = None;
            crate::logging::trace(&format!("поверх звука сказано: «{said}»"));
            return self.ear_named(said);
        }
        if waited > 6.0 && said.is_empty() {
            ear.name_at = None;
            ear.spot.reset();
        }
    }

    fn card_drag(&mut self, dx: f32, dy: f32) {
        let Some(p) = &self.pill else { return };
        let Some(h) = hwnd_of(p.window()) else { return };
        let Some((x, y, w, ht)) = native::window_rect(h) else { return };
        let scale = p.window().scale_factor();
        let (x, y) = (x + (dx * scale) as i32, y + (dy * scale) as i32);
        native::set_window_rect(h, x, y, w, ht);
        self.memory.look.card_xy = Some((x, y));
    }

    /// The icon by the clock: 1 listening, 2 hears the user, 3 working, 4 done; None: nothing goes on.
    fn dot_state(&self) -> Option<i32> {
        if let Some(s) = self.facts().mascot() {
            Some(s)
        } else if self.work_since.is_some() || self.task_bg.is_some() || study::running() {
            Some(3)
        } else if self.done_at.is_some_and(|t| t.elapsed() < Duration::from_secs(4)) {
            Some(4)
        } else {
            self.ear.as_ref().filter(|e| !matches!(e.state, EarState::Learning { .. })).map(|_| 1)
        }
    }

    /// The program's icon by the clock tells what goes on: the assistant's only sign while all goes well.
    fn dot_apply(&mut self, level: f32) {
        let state = self.dot_state().filter(|_| !command::GAMING.load(std::sync::atomic::Ordering::SeqCst)).unwrap_or(0);
        if state != 0 {
            // follows the work from here on
            self.guard_start();
        }
        let step = match state {
            2 => (level * 1.6 * 3.0).clamp(0.0, 3.0) as u8,
            3 => (self.work_since.unwrap_or(self.shown_at).elapsed().as_millis() / 400 % 2) as u8 * 3,
            _ => 0,
        };
        if self.tray_look == (state, step) {
            return;
        }
        let done = state == 4 && self.tray_look.0 != 4;
        self.tray_look = (state, step);
        let tint = parse_color(&self.memory.look.dot_color).unwrap_or(slint::Color::from_rgb_u8(150, 134, 255));
        let Some(t) = &self.tray else { return };
        if let Err(e) = tray_icon(state, step, (tint.red(), tint.green(), tint.blue())).and_then(|i| t.set_icon(Some(i)).map_err(|e| e.to_string())) {
            log_err(&format!("tray icon: {e}"));
        }
        // with the mouse on it: what was done last
        if done && !self.last_card.0.is_empty() {
            let last: String = i18n::say(&self.last_card.0).replace('\n', " ").chars().take(90).collect();
            let _ = t.set_tooltip(Some(format!("Nortex Assist · {last}")));
        }
    }

    /// What goes on now, as `flow` wants to know it.
    fn facts(&self) -> flow::Facts {
        let now = Instant::now();
        let rec = self.voice.as_ref().filter(|v| !v.transcribing);
        let ear = self.ear.as_ref();
        flow::Facts {
            recording: rec.map(|v| v.started.elapsed()),
            by_key: rec.is_some_and(|v| v.by_key && v.command),
            key_up: self.key_up.map(|t| t.elapsed()),
            recognising: self.voice.as_ref().filter(|v| v.transcribing).map(|v| v.started.elapsed()).or(self.ear_busy.map(|t| t.elapsed())),
            dictation: self.voice.as_ref().is_some_and(|v| !v.popup),
            working: self.work_since.map(|t| t.elapsed()),
            long_work: study::running() || self.task_bg.is_some(),
            ear_on: ear.is_some(),
            named: ear.is_some_and(|e| matches!(&e.state, EarState::Request(_, since) if since.elapsed() < Duration::from_secs(7) || e.cut.speaking()) || e.name_at.is_some_and(|t| t.elapsed() < Duration::from_secs(7))),
            open: ear.is_some_and(|e| matches!(e.state, EarState::Open) || e.follow.is_some_and(|(until, left)| left > 0 && now < until)),
            playing: system::output_recent(1200),
            speech_ms: ear.map_or(0, |e| e.cut.speech_ms()),
            shown: self.card_visible() || !self.ink.is_empty() || self.labels.is_some(),
        }
    }

    // ---------- the guard ----------

    fn guard_start(&mut self) {
        if !self.guard_timer.running() {
            self.contested = None;
            self.guard_timer.start(TimerMode::Repeated, Duration::from_millis(200), || with_app(move |a| a.guard_tick()));
        }
    }

    /// Something of ours has just been shown: over the others at once, not at the next tick.
    fn raise_soon(&mut self) {
        self.raise_tries = 0;
        self.guard_start();
        for ms in [45, 110] {
            Timer::single_shot(Duration::from_millis(ms), || with_app(move |a| a.keep_on_top()));
        }
    }

    /// Five times a second while anything goes on: the rules of `flow` hold whatever went wrong.
    fn guard_tick(&mut self) {
        let f = self.facts();
        if f.recording.is_some() && f.by_key && !command::key_is_held() {
            self.key_up.get_or_insert_with(Instant::now);
        } else {
            self.key_up = None;
        }
        let f = self.facts();
        match f.trouble() {
            Some(flow::Trouble::KeyLost) => {
                crate::logging::trace("СТОРОЖ: клавишу отпустили, а Windows не сказала — запись закончена");
                command::key_forget();
                self.key_up = None;
                self.voice_release();
            }
            Some(flow::Trouble::RecogniseStuck) => {
                crate::logging::trace("СТОРОЖ: распознавание зависло — бросаю");
                log_err("guard: recognition hung");
                self.ear_busy = None;
                self.voice_id += 1;
                self.live_heard = None;
                let popup = self.voice.as_ref().map_or(true, |v| v.popup);
                self.voice_problem("Распознавание зависло. Скажи ещё раз", "", popup);
            }
            Some(flow::Trouble::ThinkStuck) => {
                crate::logging::trace("СТОРОЖ: нейросеть молчит слишком долго — бросаю");
                log_err("guard: the AI has been silent for too long");
                self.voice_id += 1;
                self.new_chain();
                self.live(2, "Нейросеть не ответила. Скажи ещё раз");
            }
            None => {}
        }
        // the loudness comes with the sound itself (`dot_apply` from the recording)
        if self.tray_look.0 != 2 || self.facts().mascot() != Some(2) {
            self.dot_apply(0.0);
        }
        self.keep_on_top();
        if self.contested.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            self.contested = None;
            self.guard_timer.set_interval(Duration::from_millis(200));
        }
        if self.facts().quiet() && self.dot_state().is_none() {
            self.guard_timer.stop();
        }
    }

    /// Our little windows over all the others, whatever other programs do. Among themselves: a
    /// drawing, the numbers, the crosses, the Claude Code card, the card, the mascot.
    fn keep_on_top(&mut self) {
        let shown = |w: &slint::Window| hwnd_of(w).filter(|_| w.is_visible());
        // the drawing's window is as big as the screen: only the places with a drawing matter
        let spots: Vec<_> = self.ink_area.iter().flat_map(|a| self.ink.iter().filter_map(|d| ink::drawing_box(d, a))).collect();
        let mut ours: Vec<(isize, bool)> = Vec::new();
        ours.extend(self.ink_win.as_ref().and_then(|w| shown(w.window())).map(|h| (h, true)));
        let ink_h = ours.first().map(|o| o.0);
        ours.extend(self.labels_win.as_ref().and_then(|w| shown(w.window())).map(|h| (h, true)));
        ours.extend(self.ink_closes.iter().filter_map(|w| shown(w.window())).map(|h| (h, false)));
        ours.extend(self.ink_clear.as_ref().and_then(|w| shown(w.window())).map(|h| (h, false)));
        ours.extend(self.pill.as_ref().and_then(|w| shown(w.window())).map(|h| (h, false)));
        for &(h, through) in &ours {
            native::overlay_style(h, through);
        }
        if !ours.iter().any(|&(h, _)| native::covered(h, (ink_h == Some(h)).then_some(&spots[..]))) {
            self.raise_tries = 0;
            return;
        }
        if self.contested.replace(Instant::now()).is_none() && self.guard_timer.running() {
            self.guard_timer.set_interval(Duration::from_millis(40));
        }
        // Windows' own notices stand higher than any program's window: no use fighting them
        self.raise_tries += 1;
        if self.raise_tries <= 5 || self.raise_tries % 10 == 0 {
            ours.iter().for_each(|&(h, _)| native::raise(h));
        }
    }

    /// The mascot by a drawing stands there only while it is nowhere else.
    fn guide_sync(&self) {
        let Some(w) = &self.ink_win else { return };
        w.set_guide(self.ink_guide && !self.card_visible() && !self.cfg.overlay_mode);
    }

    /// "Фон синим", "фон прозрачнее", "букву эн красной", "верни всё по умолчанию".
    fn look_cmd(&mut self, c: command::LookCmd, said: &str) {
        use command::LookCmd as L;
        let look = &mut self.memory.look;
        let note = match c {
            L::Bg(col) => {
                look.bg = col.clone();
                if col.is_empty() { "Обычный фон" } else { "Фон поменял. Так?" }.to_string()
            }
            L::BgAlpha { set, by } => {
                look.bg_alpha = set.unwrap_or(look.bg_alpha + by).clamp(0.15, 1.0);
                format!("Фон: {} % прозрачности", ((1.0 - look.bg_alpha) * 100.0).round())
            }
            L::DotColor(col) => {
                look.dot_color = col;
                "Значок перекрасил".to_string()
            }
            L::DotSize(_) | L::DotPlace(_) => return self.live(3, "Мой значок стоит у часов, размер задаёт Windows"),
            L::Reset => {
                *look = memory::Look::default();
                "Всё как по умолчанию".to_string()
            }
        };
        self.memory.save();
        self.acted(said, &format!("поменял вид: {note}"));
        self.reshow_card(&note);
    }

    /// Something was done by voice: it can now be corrected without saying the name.
    fn acted(&mut self, asked: &str, did: &str) {
        self.recent.push(asked, did);
        self.last_action = Some((asked.to_string(), did.to_string(), Instant::now()));
        let secs = self.cfg.follow_secs() as u64;
        if let Some(ear) = &mut self.ear {
            ear.follow = (secs > 0).then(|| (Instant::now() + Duration::from_secs(secs), 6));
        }
    }

    /// The card's text size, the old one kept for "верни обратно".
    fn set_zoom(&mut self, z: f32, said: &str) {
        let was = self.memory.look.zoom;
        self.memory.look.zoom = z.clamp(ZOOM_MIN, ZOOM_MAX);
        self.memory.save();
        self.undo = Some((Change::Zoom(was), Instant::now()));
        let (a, b) = ((CARD_FONT * was).round(), (CARD_FONT * self.memory.look.zoom).round());
        self.acted(said, &format!("изменил размер текста карточки помощника: {a} → {b} px"));
    }

    /// "Верни обратно": the assistant's own last change; when there is none, Ctrl+Z in the window.
    /// `from_list`: the user said "верни обратно" itself. When only the AI took the phrase for it and
    /// there is nothing of ours to take back, Ctrl+Z in somebody's window would be a guess.
    fn undo_last(&mut self, said: &str, from_list: bool) {
        let Some((change, at)) = self.undo.take().filter(|u| u.1.elapsed() < Duration::from_secs(600)) else {
            if !from_list {
                return self.live(2, "Нечего возвращать. Нужно Ctrl+Z в окне — скажи «отмени»");
            }
            command::press(&[phrases::VK_CTRL, 0x5A], 1);
            self.flash_pill("Отменил (Ctrl+Z)");
            return self.acted(said, "нажал Ctrl+Z в окне");
        };
        let _ = at;
        let note = match change {
            Change::Zoom(z) => {
                self.memory.look.zoom = z;
                self.memory.save();
                self.reshow_card(&format!("Вернул размер: {} px", (CARD_FONT * z).round()));
                return self.acted(said, "вернул прежний размер текста карточки");
            }
            Change::Color(c) => {
                self.memory.look.color = c;
                self.memory.save();
                self.reshow_card("Вернул цвет");
                return self.acted(said, "вернул прежний цвет карточки");
            }
            Change::Place(p) => {
                self.memory.look.place = p;
                self.memory.save();
                self.reshow_card("Вернул на место");
                return self.acted(said, "вернул карточку на прежнее место");
            }
            Change::Volume(v) => match system::set_volume(v) {
                Some(got) => format!("Громкость {got}%, как было"),
                None => "Не получилось вернуть громкость".into(),
            },
            Change::Typed(n) => {
                command::press(&[0x08], n as u32);
                self.last_typed = None;
                "Стёр написанное".into()
            }
        };
        self.flash_pill(&note);
        self.acted(said, &note);
    }

    fn remember_file(&mut self, p: &std::path::Path) {
        self.files.retain(|f| f != p);
        self.files.insert(0, p.to_path_buf());
        self.files.truncate(12);
    }

    /// A file by its spoken name, looked for off the UI thread.
    fn open_file(&mut self, name: String, ext: String, place: String, with: String, said: &str) {
        let fg = native::process_name(screen::foreground()).to_lowercase();
        // VS Code in front: "открой калькулятор пай" means there
        let with = if with.is_empty() && fg == "code.exe" { "code".to_string() } else { with };
        self.show_pill(2, "Ищу файл…");
        let (id, known, said) = (self.voice_id, self.files.clone(), said.to_string());
        std::thread::spawn(move || {
            let ext_opt = (!ext.is_empty()).then_some(ext.as_str());
            let place_opt = (!place.is_empty()).then_some(place.as_str());
            let found = files::find(&name, ext_opt, place_opt, &known);
            let res = found.as_ref().ok_or(()).map(|p| files::open_with(p, &with));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.voice.is_some() || a.voice_id != id {
                        return;
                    }
                    a.hide_pill();
                    let shown = if ext.is_empty() { name.clone() } else { format!("{name}.{ext}") };
                    match (found, res) {
                        (Some(p), Ok(Ok(note))) => {
                            a.remember_file(&p);
                            a.live(1, &note);
                            a.acted(&said, &format!("{note} ({})", p.display()));
                        }
                        (Some(p), Ok(Err(e))) => {
                            a.remember_file(&p);
                            a.live(2, &e);
                        }
                        _ => {
                            // not found: asked where it is, the answer is understood
                            let q = if name.is_empty() { "Какой файл открыть?".to_string() } else { format!("Не нашёл «{shown}» на рабочем столе, в Документах и Загрузках. Как он называется или где лежит?") };
                            a.do_cmd(command::Cmd::Ask(q), &said, false, true);
                        }
                    }
                })
            });
        });
    }

    fn before(&self) -> Option<(String, String)> {
        self.last_action.as_ref().filter(|l| l.2.elapsed() < Duration::from_secs(120)).map(|l| (l.0.clone(), l.1.clone()))
    }

    fn run_task(&mut self, said: &str, task: &str) {
        if llm::claude_exe().is_none() {
            return self.live(2, "Для таких задач нужен Claude Code — он не установлен");
        }
        let session = claudewatch::new_id();
        let (model, task_text, said_s) = (self.cfg.claude_model().to_string(), task.to_string(), said.to_string());
        self.live(0, "Claude берётся за задачу…");
        self.card_task = true;
        self.acted(said, "делаю эту задачу в фоне (Claude Code), результат будет позже");
        self.task_bg = Some(said.to_string());
        self.task_id = Some(session.clone());
        std::thread::spawn(move || {
            let res = command::run_task(&task_text, &model, &session);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.task_finished(session, said_s, res)));
        });
    }

    /// The background task is over: its result on the card, its files remembered for "открой его".
    fn task_finished(&mut self, session: String, said: String, res: Result<String, String>) {
        if self.task_id.as_deref() == Some(&session) {
            self.task_id = None;
            self.task_bg = None;
        }
        match res {
            Ok(text) => {
                let (words, mut made) = command::task_files(&text);
                made.extend(claudewatch::files_of(&session));
                let made: Vec<std::path::PathBuf> = made.into_iter().filter(|p| p.is_file()).fold(Vec::new(), |mut v, p| {
                    if !v.contains(&p) {
                        v.push(p);
                    }
                    v
                });
                for p in made.iter().rev() {
                    self.remember_file(p);
                }
                let summary = md::plain(words.trim());
                let summary: String = if summary.chars().count() > 400 { summary.chars().take(397).collect::<String>() + "…" } else { summary };
                let hint = if made.is_empty() { String::new() } else { "\n«Открой его» — открою, «запусти его» — запущу".to_string() };
                let card = format!("✓ Готово: {summary}{hint}");
                let heard = said.clone();
                self.when_free(move |a| {
                    a.live_heard = Some((heard, Instant::now()));
                    a.live(3, &card);
                });
                let files: Vec<String> = made.iter().map(|p| p.display().to_string()).collect();
                self.acted(&said, &format!("задача сделана: {summary}. Файлы: {}", if files.is_empty() { "-".into() } else { files.join(" | ") }));
            }
            Err(e) => {
                let (card, heard) = (format!("Задача не сделана: {e}"), said.clone());
                self.when_free(move |a| {
                    a.live_heard = Some((heard, Instant::now()));
                    a.live(2, &card);
                });
                self.acted(&said, &format!("задача не получилась: {e}"));
            }
        }
    }

    /// A phrase without the name: recognised quietly, and dropped unless it is meant for us.
    fn follow_up(&mut self, sound: Vec<i16>) {
        self.ear_busy = Some(Instant::now());
        self.guard_start();
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let res = voice::transcribe(&cfg, &sound);
            if let Err(e) = &res {
                crate::logging::trace(&format!("не распознано за {} мс: {e}", t0.elapsed().as_millis()));
            }
            // "найди …", "включи …": on the site in front, whichever it is
            if res.as_ref().is_ok_and(|t| command::for_site(t)) {
                tabs::note_front();
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // hung, and already told about: too late to act on it
                    if t0.elapsed() >= flow::RECOGNISE_MAX {
                        return;
                    }
                    a.ear_busy = None;
                    let text = match res {
                        Ok(t) => t,
                        // a limit or no internet: said, not silently dropped
                        Err(e) => {
                            if a.voice.is_none() && a.ear.is_some() {
                                a.flash_pill(&format!("Не расслышал: {e}"));
                            }
                            return;
                        }
                    };
                    a.ear_text(text);
                })
            });
        });
    }

    /// The words of a phrase said without the key, where it counts without the name too.
    fn ear_text(&mut self, text: String) {
        if self.voice.is_some() || text.trim().is_empty() {
            return;
        }
        let Some(ear) = &self.ear else { return };
        // the name said although it was not needed
        if let Some(h) = name::find(&text, &ear.name, false).filter(|h| h.strong() || command::asks(&h.rest) || command::parse_all(&h.rest).is_some()) {
            return self.ear_named(h.rest);
        }
        // "Угу", "А?", "Okay" without the name: a sound of the room. It is an answer only to "да или нет?"
        // or, a plain "да", to the assistant's own question
        let asked = self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
        if !self.asking() && command::is_noise(&text) && !(asked && command::normalize(&text) == "да") {
            return crate::logging::trace(&format!("ФРАЗА «{text}» — просто звук, пропущена"));
        }
        let text = self.own_words(text);
        self.voice_by_key = false;
        if self.chain_words(&text) {
            return;
        }
        // not one of the ready commands: the AI tells a request from talk in the room
        let ready = command::parse(&text).is_some() || command::parse_all(&text).is_some() || command::here(&text, &wintext::title(screen::foreground())).is_some();
        if !ready && !command::is_screen_task(&text) && !self.asking() && self.label_number(&text).is_none() {
            crate::logging::trace("");
            crate::logging::trace(&format!("ФРАЗА без Shift «{text}» → к нейросети"));
            // an answer to the assistant's own question is meant for it
            let answering = self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
            // right after an action a phrase is likely a correction: the AI decides
            let following = self.ear.as_ref().is_some_and(|e| e.follow.is_some_and(|(until, _)| Instant::now() < until));
            if !answering && !following && !command::looks_addressed(&text) {
                crate::logging::trace("  похоже на разговор, не на просьбу — пропущено без нейросети");
                return;
            }
            self.live_heard = Some((text.clone(), Instant::now()));
            self.phrase += 1;
            return self.ask_to_act(text, !answering);
        }
        self.ear_command(text);
    }

    /// The card again, as it was, in its new colour or place (or with a word, when there was none).
    fn reshow_card(&mut self, fallback: &str) {
        let (text, state, heard) = self.last_card.clone();
        if text.is_empty() || state == 0 {
            return self.live(3, fallback);
        }
        // its new look is what the user wants to see
        self.put_card(state.max(2), &text, &heard);
        self.card_timer(8);
    }

    /// The last minutes' talk as a dialog for the AI.
    fn recent_turns(&self) -> Vec<Turn> {
        let Some((asked, did, at)) = &self.last_action else { return Vec::new() };
        if at.elapsed() > Duration::from_secs(30 * 60) {
            return Vec::new();
        }
        vec![Turn { model: false, text: asked.clone() }, Turn { model: true, text: did.clone() }]
    }

    // ---------- over the screen ----------

    /// The screen the cursor (or a point) is on.
    fn screen_at(x: i32, y: i32) -> ink::Area {
        let (mx, my, mw, mh) = native::monitor_at(x, y);
        ink::Area { x: mx, y: my, w: mw.max(1) as u32, h: mh.max(1) as u32 }
    }

    fn ink_add(&mut self, area: ink::Area, d: ink::Drawing) {
        // another screen: what was on the old one goes
        if self.ink_area != Some(area) {
            self.ink.clear();
        }
        self.ink_area = Some(area);
        if d.mark {
            self.ink.retain(|x| !x.mark);
        }
        self.ink.push(d);
        self.ink_by = self.phrase;
        self.ink_fresh = true;
        self.ink_show();
        // nobody keeps a drawing over the screen for long: it goes after five minutes
        self.ink_seq += 1;
        let seq = self.ink_seq;
        Timer::single_shot(Duration::from_secs(300), move || {
            with_app(move |a| {
                if a.ink_seq == seq && !a.ink.is_empty() {
                    a.ink.clear();
                    a.mark_at = None;
                    a.ink_show();
                }
            })
        });
    }

    /// All the drawings away.
    fn ink_wipe(&mut self) {
        self.mark_at = None;
        if !self.ink.is_empty() {
            self.ink.clear();
            self.ink_show();
        }
    }

    /// A new request: the drawings and the numbers of the earlier ones go by themselves.
    fn wipe_old(&mut self) {
        if self.ink_by != self.phrase {
            self.ink_wipe();
        }
        if self.labels.is_some() && self.labels_by != self.phrase {
            self.hide_labels();
        }
    }

    fn ink_drop_marks(&mut self) {
        let before = self.ink.len();
        self.ink.retain(|d| !d.mark);
        self.mark_at = None;
        if self.ink.len() != before {
            self.ink_show();
        }
    }

    fn ink_show(&mut self) {
        // only something new is drawn stroke by stroke, not what was there already
        let fresh = std::mem::take(&mut self.ink_fresh);
        if self.ink.is_empty() {
            self.ink_crosses();
            if let Some(w) = &self.ink_win {
                let _ = w.hide();
            }
            return self.esc_sync();
        }
        let Some(area) = self.ink_area else { return };
        if self.ink_win.is_none() {
            match InkOverlay::new() {
                Ok(w) => self.ink_win = Some(w),
                Err(e) => return log_err(&format!("ink: {e}")),
            }
        }
        let Some(w) = &self.ink_win else { return };
        let shapes: Vec<InkShape> = self
            .ink
            .iter()
            .enumerate()
            .flat_map(|(n, d)| d.shapes.iter().enumerate().map(move |(i, s)| (n, i, s)))
            .map(|(n, i, s)| {
                // from a little before its left edge to a little after the right one
                let (x0, x1) = ink::path_box(&s.d).map_or((0.0, 1.0), |b| (b.0 / s.view.0.max(1.0) - 0.01, b.2 / s.view.0.max(1.0) + 0.01));
                InkShape {
                    d: s.d.clone().into(),
                    color: parse_color(&s.color).unwrap_or(slint::Color::from_rgb_u8(124, 92, 255)),
                    width: s.width,
                    fill: s.fill,
                    vw: s.view.0,
                    vh: s.view.1,
                    x0: x0.clamp(0.0, 1.0),
                    x1: x1.clamp(0.0, 1.0),
                    fresh: fresh && n + 1 == self.ink.len(),
                    delay: (i as i32 * 130).min(900),
                }
            })
            .collect();
        let texts: Vec<InkText> = self
            .ink
            .iter()
            .enumerate()
            .flat_map(|(n, d)| d.labels.iter().map(move |t| (n, d.mark, t)))
            .map(|(n, hint, t)| InkText { hint, fresh: fresh && n + 1 == self.ink.len(), x: t.x, y: t.y, text: t.text.clone().into(), color: parse_color(&t.color).unwrap_or(slint::Color::from_rgb_u8(255, 255, 255)), size: t.size })
            .collect();
        let guide = self.ink.last().and_then(|d| ink::guide(d, &area));
        self.ink_guide = guide.is_some();
        if let Some((x, y)) = guide {
            w.set_guide_x(x);
            w.set_guide_y(y);
        }
        w.set_guide_kind(self.cfg.mascot() as i32);
        w.set_vw(area.canvas_width());
        w.set_shapes(ModelRc::new(VecModel::from(shapes)));
        w.set_texts(ModelRc::new(VecModel::from(texts)));
        // one pixel short of the whole screen: a topmost window exactly the size of the monitor counts
        // as a full-screen program, and the taskbar starts flickering under it
        let (ww, wh) = (area.w, area.h.saturating_sub(1).max(1));
        w.window().set_size(slint::PhysicalSize::new(ww, wh));
        let _ = w.show();
        self.ink_place(0);
        // shown after the drawing's window: over it
        self.ink_crosses();
        self.raise_soon();
        self.guide_sync();
        self.esc_sync();
    }

    /// A cross at the top right corner of each drawing; the one clicked takes its drawing away.
    fn ink_crosses(&mut self) {
        while self.ink_closes.len() > self.ink.len() {
            if let Some(w) = self.ink_closes.pop() {
                let _ = w.hide();
            }
        }
        while self.ink_closes.len() < self.ink.len() {
            let i = self.ink_closes.len();
            let Ok(w) = InkClose::new() else { return log_err("ink cross") };
            w.on_erase(move || {
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.ink_erase(i)));
            });
            self.ink_closes.push(w);
        }
        for w in &self.ink_closes {
            let _ = w.show();
        }
        // two and more: one button for all of them
        if self.ink.len() >= 2 {
            if self.ink_clear.is_none() {
                match InkClear::new() {
                    Ok(w) => {
                        w.on_erase(|| {
                            let _ = slint::invoke_from_event_loop(|| with_app(move |a| a.ink_wipe()));
                        });
                        self.ink_clear = Some(w);
                    }
                    Err(e) => log_err(&format!("ink clear: {e}")),
                }
            }
            if let Some(w) = &self.ink_clear {
                w.set_label(i18n::say("Убрать всё").into());
                let _ = w.show();
            }
        } else if let Some(w) = &self.ink_clear {
            let _ = w.hide();
        }
        self.ink_cross_place(0);
    }

    fn ink_cross_place(&mut self, attempt: u32) {
        let Some(area) = self.ink_area else { return };
        let mut missing = false;
        let mut taken: Vec<(i32, i32)> = Vec::new();
        for (i, w) in self.ink_closes.iter().enumerate() {
            let Some(d) = self.ink.get(i) else { continue };
            let Some(h) = hwnd_of(w.window()) else {
                missing = true;
                continue;
            };
            let side = (30.0 * w.window().scale_factor()) as i32;
            let (mut x, y) = ink::cross_at(d, &area, side);
            // two crosses at one place: side by side
            while taken.iter().any(|&(tx, ty): &(i32, i32)| (tx - x).abs() < side && (ty - y).abs() < side) && x > area.x + side {
                x -= side + 4;
            }
            taken.push((x, y));
            native::overlay_style(h, false);
            native::set_window_rect(h, x, y, side as u32, side as u32);
        }
        if let Some(w) = self.ink_clear.as_ref().filter(|w| w.window().is_visible()) {
            match hwnd_of(w.window()) {
                Some(h) => {
                    let scale = w.window().scale_factor();
                    let (ww, wh) = ((160.0 * scale) as i32, (38.0 * scale) as i32);
                    native::overlay_style(h, false);
                    native::set_window_rect(h, area.x + (area.w as i32 - ww) / 2, area.y + (14.0 * scale) as i32, ww as u32, wh as u32);
                }
                None => missing = true,
            }
        }
        if missing && attempt < 40 {
            Timer::single_shot(Duration::from_millis(25), move || with_app(move |a| a.ink_cross_place(attempt + 1)));
        }
    }

    fn ink_erase(&mut self, i: usize) {
        if i < self.ink.len() {
            let gone = self.ink.remove(i);
            if gone.mark {
                self.mark_at = None;
            }
            self.ink_show();
        }
    }

    /// The drawing's window put over the screen, the clicks let through. Right after the first
    /// show Windows has no window for it yet: then a moment later again.
    fn ink_place(&mut self, attempt: u32) {
        let (Some(w), Some(area)) = (&self.ink_win, self.ink_area) else { return };
        if !w.window().is_visible() {
            return;
        }
        let Some(h) = hwnd_of(w.window()) else {
            if attempt < 40 {
                Timer::single_shot(Duration::from_millis(25), move || with_app(move |a| a.ink_place(attempt + 1)));
            } else {
                log_err("ink: the window never got a handle");
            }
            return;
        };
        let (ww, wh) = (area.w, area.h.saturating_sub(1).max(1));
        w.window().with_winit_window(|win| {
            let _ = win.set_cursor_hittest(false);
        });
        native::set_window_rect(h, area.x, area.y, ww, wh);
        // the clicks go through to the windows under it
        native::overlay_style(h, true);
        #[cfg(debug_assertions)]
        {
            let (s0, u0) = native::debug_hit(h);
            log_err(&format!("ink window (attempt {attempt}): exstyle 0x{s0:X}, under its middle: {u0}"));
        }
    }

    /// "Где тут настроить язык": the window's own buttons first, then what the screen looks like.
    fn point_at(&mut self, what: String, said: &str) {
        let fg = screen::foreground();
        self.show_pill(2, "Смотрю на экран…");
        let (id, cfg, said) = (self.voice_id, self.cfg.clone(), said.to_string());
        std::thread::spawn(move || {
            let elems = screen::elements(fg);
            let (found, hint) = locate(&cfg, &what, &said, elems, None);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.point_found(id, found, hint, &said)));
        });
    }

    fn point_found(&mut self, id: u64, found: Option<(i32, i32, String)>, hint: String, said: &str) {
        if self.voice.is_some() || self.voice_id != id {
            return;
        }
        let Some((x, y, name)) = found else {
            let text = if hint.is_empty() { "Не нашёл это на экране".to_string() } else { format!("На экране этого нет. {hint}") };
            return self.live(2, &text);
        };
        let area = Self::screen_at(x, y);
        let at = area.to_canvas(x, y);
        let label = if hint.is_empty() { "Здесь".to_string() } else { hint.clone() };
        self.ink_add(area, ink::mark(&area, at, &label));
        self.mark_at = Some((x, y, name));
        self.ink_seq += 1;
        let seq = self.ink_seq;
        // the ring is for now: the window will change
        Timer::single_shot(Duration::from_secs(45), move || {
            with_app(move |a| {
                if a.ink_seq == seq {
                    a.ink_drop_marks();
                }
            })
        });
        if let Some(ear) = &mut self.ear {
            ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
        }
        self.live(1, &format!("{label} · «нажми туда» — нажму"));
        self.watch_mark_click();
        self.acted(said, &format!("показал на экране: {label}"));
    }

    /// The user clicks where the ring shows (or near it): the ring has done its job and goes.
    fn watch_mark_click(&mut self) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        self.mark_down = unsafe { GetAsyncKeyState(0x01) } < 0;
        self.mark_timer.start(TimerMode::Repeated, Duration::from_millis(50), || {
            with_app(move |a| {
                let Some((mx, my, _)) = a.mark_at.clone() else { return a.mark_timer.stop() };
                let down = unsafe { GetAsyncKeyState(0x01) } < 0;
                let pressed = down && !a.mark_down;
                a.mark_down = down;
                if !pressed {
                    return;
                }
                let (cx, cy) = native::cursor_pos();
                let scale = a.pill.as_ref().map_or(1.0, |p| p.window().scale_factor());
                let near = (220.0 * scale) as i64;
                let (dx, dy) = ((cx - mx) as i64, (cy - my) as i64);
                if dx * dx + dy * dy <= near * near {
                    a.ink_drop_marks();
                    a.mark_timer.stop();
                    if a.ink.is_empty() {
                        a.hide_pill();
                    }
                }
            })
        });
    }

    /// Something drawn by the AI over the screen, looking at it first.
    fn draw(&mut self, what: String) {
        self.show_pill(2, "Рисую…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        std::thread::spawn(move || {
            let res = (|| {
                let (x, y, w, h, rgba) = native::capture_cursor_monitor_rect().ok_or("Не получилось снять экран")?;
                let area = ink::Area { x, y, w, h };
                // a size the AI does not shrink again: its coordinates are then the pixels it saw
                let (b64, iw, ih) = clip::encode_rgba_fit(w, h, rgba, 1366).ok_or("Не получилось снять экран")?;
                let r = llm::ask_agent(&cfg, ink::draw_prompt(&what, iw, ih), vec![b64])?;
                let (d, say) = ink::from_ai(&r, (iw as f32, ih as f32)).ok_or_else(|| {
                    log_err(&format!("draw: no shapes in {} chars: {}", r.len(), r.chars().take(160).collect::<String>().replace('\n', " ")));
                    "Нейросеть не нарисовала — попробуй сказать иначе".to_string()
                })?;
                Ok::<_, String>((area, d, say))
            })();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.voice.is_some() || a.voice_id != id {
                        return;
                    }
                    match res {
                        Ok((area, d, say)) => {
                            a.ink_add(area, d);
                            a.live(1, &format!("{say} · «убери рисунок» — сотру"));
                            a.acted(&what, &format!("нарисовал на экране: {say}"));
                        }
                        Err(e) => a.live(2, &e),
                    }
                })
            });
        });
    }

    /// Voice commands as said: remembered for "повтори", then carried out in turn.
    fn run_voice(&mut self, cmds: Vec<command::Cmd>, said: &str, from_list: bool) {
        use command::Cmd;
        let remember = !cmds.iter().any(|c| matches!(c, Cmd::Repeat | Cmd::Ignore | Cmd::Say(_) | Cmd::Switch(..) | Cmd::TimerLeft | Cmd::Task(_)));
        if remember {
            self.last_cmds = cmds.clone();
            self.last_cmds_at = Some(Instant::now());
        }
        if cmds.len() == 1 && !proof::checked(&cmds[0]) {
            let c = cmds.into_iter().next().unwrap();
            self.new_chain();
            return self.do_cmd(c, said, from_list, false);
        }
        let single = from_list && cmds.len() == 1;
        self.run_chain(cmds, said, 0, None);
        self.chain_list = single;
    }

    /// For "повтори".
    fn remember_cmds(&mut self, cmds: &[command::Cmd]) {
        use command::Cmd;
        if !cmds.iter().any(|c| matches!(c, Cmd::Repeat | Cmd::Ignore | Cmd::Say(_) | Cmd::Switch(..) | Cmd::TimerLeft | Cmd::Task(_) | Cmd::Done(..))) {
            self.last_cmds = cmds.to_vec();
            self.last_cmds_at = Some(Instant::now());
        }
    }

    /// Everything under way is over: the steps, what waits for a "да", the long request.
    fn new_chain(&mut self) {
        self.chain_id += 1;
        proof::CHAIN_ID.store(self.chain_id, std::sync::atomic::Ordering::SeqCst);
        self.goal = None;
        self.confirm = None;
        self.after_yes.clear();
        self.sure = 0;
        self.chain_list = false;
        self.chain_paused = None;
        self.note = None;
    }

    /// The steps one after another, each seen to have worked. `sure`: for so many first steps the
    /// user has already said "да".
    fn run_chain(&mut self, cmds: Vec<command::Cmd>, said: &str, sure: usize, goal: Option<Goal>) {
        self.new_chain();
        // several steps: what is done is remembered, so that the AI can take over where one fails
        let several = cmds.len() > 1 && sure == 0;
        self.goal = goal.or_else(|| several.then(|| Goal { said: said.to_string(), done: Vec::new(), rounds: 0, since: Instant::now(), more: false, tried: Vec::new(), wrote: None }));
        self.sure = sure;
        // the mouse is the user's where it is now
        screen::mark_mouse();
        self.do_cmds(cmds, said);
    }

    /// "Да": the step it was asked about, then the ones after it.
    fn confirmed(&mut self, cmd: command::Cmd, said: &str) {
        let (rest, goal) = (std::mem::take(&mut self.after_yes), self.goal.take());
        self.confirm = None;
        let mut all = match cmd {
            command::Cmd::Confirm(_, inner) => inner,
            c => vec![c],
        };
        let sure = all.len();
        all.extend(rest);
        if goal.is_none() && all.len() == 1 && !proof::checked(&all[0]) {
            return self.do_cmd(all.remove(0), said, false, true);
        }
        self.run_chain(all, said, sure, goal);
    }

    /// "Лайк": the like button of the page in front (YouTube, SoundCloud), pressed and checked.
    fn like(&mut self, said: &str) {
        let fg = screen::foreground();
        let said = said.to_string();
        self.live(0, "Ищу кнопку лайка…");
        let busy = proof::Busy::new();
        std::thread::spawn(move || {
            let _busy = busy;
            let elems = screen::elements(fg);
            let found = like_button(elems, screen_part(fg));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| match found {
                    Some(e) if e.on == Some(true) => a.live(1, "Лайк уже стоит"),
                    Some(e) => a.run_voice(vec![command::Cmd::ClickAt { x: e.x, y: e.y, name: e.name, how: 0, risky: false }], &said, false),
                    None => a.live(2, "Не нашёл кнопку лайка — открой страницу видео или трека (и войди в аккаунт)"),
                })
            });
        });
    }

    /// After a step: it worked → the next one; it did not → another way, then an honest "не вышло".
    fn step_after(&mut self, id: u64, step: command::Cmd, rest: Vec<command::Cmd>, said: String, out: proof::Outcome, again: bool) {
        use proof::Outcome;
        if id != self.chain_id || out == Outcome::Gone {
            return;
        }
        // it asked "да или нет?": the rest waits for the answer
        if self.confirm.is_some() {
            self.after_yes = rest;
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        crate::logging::trace(&format!("  шаг «{}»: {out:?}", step_words(&step)));
        let why = match out {
            Outcome::Came | Outcome::Unsure => {
                if let Some(g) = &mut self.goal {
                    if !matches!(step, command::Cmd::Done(..) | command::Cmd::Say(_)) {
                        g.done.push(step_words(&step));
                    }
                }
                // the user took the mouse: the next step would pull it out of their hand
                if screen::user_moved() && rest.iter().any(proof::by_hand) {
                    return self.chain_pause(rest, said);
                }
                return self.do_cmds(rest, &said);
            }
            Outcome::Mouse => {
                let mut left = vec![step];
                left.extend(rest);
                return self.chain_pause(left, said);
            }
            Outcome::Failed(why) => why,
            // a neighbour of the video was opened: back, and the right one without the mouse
            Outcome::Other if !again => {
                std::thread::spawn(move || {
                    command::press(&[phrases::VK_ALT, 0x25], 1);
                    std::thread::sleep(Duration::from_millis(1800));
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| if a.chain_id == id { a.press_again(id, step, rest, said, false) }));
                });
                return;
            }
            Outcome::Other => "открылось другое видео".into(),
            _ => {
                // a click that did nothing: the button pressed another way, without the mouse
                if !again && matches!(step, command::Cmd::ClickAt { how: 0, risky: false, .. }) {
                    return self.press_again(id, step, rest, said, true);
                }
                proof::nothing_came(&step)
            }
        };
        let what = step_words(&step);
        if let Some(mut g) = self.goal.take() {
            g.more = true;
            return self.goal_next(g, Some(format!("{what} — {why}")));
        }
        screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        self.acted(&said, &format!("не получилось: {what} — {why}, остальные шаги не делал"));
        self.asked = Some(Instant::now());
        if let Some(ear) = &mut self.ear {
            ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
        }
        self.live(2, &format!("Не вышло {what}: {why}. Скажи, как сделать иначе"));
    }

    /// The same button through Windows itself: the mouse may have missed it or been covered.
    fn press_again(&mut self, id: u64, step: command::Cmd, rest: Vec<command::Cmd>, said: String, pressed_once: bool) {
        let command::Cmd::ClickAt { x, y, name, .. } = step.clone() else { return };
        let settle = !rest.is_empty() || self.goal.as_ref().is_some_and(|g| g.more);
        std::thread::spawn(move || {
            let before = proof::mark(&step);
            let fg = screen::foreground();
            // a like is called another way once it is put ("… 15 тысяч", "убрать отметку"): a button that is
            // no longer there by its name has worked, and a second press would take it back
            if pressed_once && !name.is_empty() && screen::under(x, y, &name) == Some(false) && !screen::elements(fg).iter().any(|e| e.name == name && (e.x - x).abs() < 80 && (e.y - y).abs() < 80) {
                crate::logging::trace(&format!("  «{name}» уже называется иначе: нажалась"));
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.step_after(id, step, rest, said, proof::Outcome::Came, true)));
                return;
            }
            let pressed = !name.is_empty() && screen::uia_do(fg, &name, "", (x, y), screen::Uia::Press);
            crate::logging::trace(&format!("  «{name}» ещё раз, без мыши: {}", if pressed { "нажато" } else { "не нашлась" }));
            if !pressed {
                screen::click(x, y, 0);
            }
            let out = proof::watch(&step, &before, id, settle);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.step_after(id, step, rest, said, out, true)));
        });
    }

    fn chain_pause(&mut self, left: Vec<command::Cmd>, said: String) {
        let n = left.len();
        let next = left.first().map(step_words).unwrap_or_default();
        self.chain_paused = Some((left, said));
        screen::CHAIN.store(true, std::sync::atomic::Ordering::SeqCst);
        let steps = if n == 1 { "Остался 1 шаг".to_string() } else { format!("Осталось шагов: {n}") };
        self.card_with_buttons(2, &format!("Пауза — ты взял мышь. {steps}, следующий: {next}. F9 или «продолжай» — дальше"), "Продолжить", "Стоп", CardButtons::Chain);
    }

    fn chain_resume(&mut self) {
        let Some((left, said)) = self.chain_paused.take() else { return };
        let (goal, sure) = (self.goal.take(), self.sure);
        self.live_heard = Some((said.clone(), Instant::now()));
        self.live(0, "Продолжаю…");
        self.run_chain(left, &said, sure, goal);
    }

    fn chain_stop(&mut self) {
        let was = self.chain_paused.take().is_some() || self.goal.is_some() || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst);
        self.new_chain();
        screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        if was {
            self.live(1, "Остановил");
        }
    }

    /// The user's own meaning of these words (taught after "не то"), and the answer to "что нужно
    /// было сделать?" remembered for next time.
    fn own_words(&mut self, text: String) -> String {
        if let Some((asked, at)) = self.correcting.take() {
            if at.elapsed() < Duration::from_secs(90) && !command::is_wrong(&text) && !study::is_stop_word(&text) {
                self.memory.learn_alias(&asked, &text);
                self.memory.remember(&format!("Когда пользователь говорит «{asked}», он имеет в виду: {text}"));
                crate::logging::trace(&format!("  запомнил: «{asked}» = «{text}»"));
                return text;
            }
        }
        match self.memory.alias(&text) {
            Some(meant) => {
                crate::logging::trace(&format!("  «{text}» по-своему: «{meant}»"));
                meant
            }
            None => text,
        }
    }

    /// Words about the chain under way or what was just done: "стоп", "продолжай", "не то".
    /// true: handled.
    fn chain_words(&mut self, text: &str) -> bool {
        // after "Здесь?": a nod is the end of it, "влево" moves the card on
        let answering = self.asking() || self.chain_paused.is_some() || study::paused() || self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
        let moved = self.undo.as_ref().is_some_and(|(c, at)| matches!(c, Change::Place(_)) && at.elapsed() < Duration::from_secs(60));
        if !answering && moved {
            if let Some(c) = command::bare_place(text) {
                self.live_heard = Some((text.to_string(), Instant::now()));
                self.do_cmd(c, text, true, false);
                return true;
            }
        }
        if !answering && command::is_nod(text) {
            crate::logging::trace(&format!("ФРАЗА «{text}» — кивок, делать нечего"));
            return true;
        }
        if self.chain_active() && study::is_stop_word(text) {
            self.chain_stop();
            return true;
        }
        if self.chain_paused.is_some() && study::is_go_on(text) {
            self.chain_resume();
            return true;
        }
        // "не надо, отбой": whatever is under way or was just asked is let go
        if command::is_drop(text) && (self.chain_active() || self.asked.is_some() || self.before().is_some() || self.voice_by_key) {
            let was = self.chain_active();
            self.chain_stop();
            self.asked = None;
            self.correcting = None;
            if !was {
                self.live_heard = Some((text.to_string(), Instant::now()));
                self.live(1, "Хорошо, ничего не делаю");
            }
            return true;
        }
        if command::is_wrong(text) {
            if let Some((asked, _)) = self.before() {
                self.chain_stop();
                self.correcting = Some((asked.clone(), Instant::now()));
                self.asked = Some(Instant::now());
                if let Some(ear) = &mut self.ear {
                    ear.follow = Some((Instant::now() + Duration::from_secs(60), 3));
                }
                self.live_heard = Some((text.to_string(), Instant::now()));
                self.live(3, &format!("Понял, не то. Что нужно было сделать на «{asked}»? Запомню"));
                return true;
            }
        }
        false
    }

    fn chain_active(&self) -> bool {
        self.chain_paused.is_some() || self.goal.is_some() || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The first of the steps, the others after it is seen to have worked.
    fn do_cmds(&mut self, mut cmds: Vec<command::Cmd>, said: &str) {
        use command::Cmd;
        command::one_new_tab(&mut cmds);
        use std::sync::atomic::Ordering::SeqCst;
        if cmds.is_empty() {
            screen::CHAIN.store(false, SeqCst);
            // a long request: what does the screen show now, and what is left to do
            let note = self.note.take();
            if let Some(g) = self.goal.take().filter(|g| g.more) {
                return self.goal_next(g, None);
            }
            if let Some(n) = note {
                self.flash_pill(&n);
            }
            return;
        }
        let first = cmds.remove(0);
        let (id, said) = (self.chain_id, said.to_string());
        screen::CHAIN.store(true, SeqCst);
        match &first {
            Cmd::Click { .. } | Cmd::Pick(_) => self.live(0, "Ищу на экране…"),
            Cmd::TypeInto { field, .. } if !field.is_empty() => self.live(0, "Ищу поле…"),
            _ => {}
        }
        let cfg = self.cfg.clone();
        let after_page = self.goal.as_ref().is_some_and(|g| !g.done.is_empty());
        // off the window's thread: the screen before the step. A button found before the previous
        // step may have moved: its place is looked up again by its name, and the mouse goes there
        // first, so that a button lit up under it is not taken for the result of the click
        std::thread::spawn(move || {
            let mut first = first;
            // a button or a field by its name: where it is
            let found = match &first {
                Cmd::Click { target, how } => find_button(&cfg, target, &said).map(|(x, y, name)| Some(Cmd::ClickAt { x, y, risky: screen::is_risky(&name), name, how: *how })),
                Cmd::TypeInto { field, text } if !field.is_empty() => {
                    let fg = screen::foreground();
                    let look = command::normalize(field).starts_with("поиск");
                    // a terminal (Claude Code in it) is all one field, and Windows sees none
                    if !look && native::is_terminal(&native::window_class(fg), &native::process_name(fg)) {
                        Ok(Some(Cmd::TypeInto { field: String::new(), text: text.clone() }))
                    } else {
                    let elems = screen::elements(fg);
                    screen::field_for(&elems, field, text)
                        .map(|(e, text)| Some(Cmd::TypeAt { x: e.x, y: e.y, text, enter: look && screen::is_search(&e.name) }))
                        .ok_or_else(|| "такого поля на экране нет".to_string())
                    }
                }
                Cmd::Pick(how) => match pick_video(how, id, after_page) {
                    // another tab still plays: two videos at once are a mess
                    Some((x, y, name)) => {
                        if media::now().is_some_and(|n| n.playing && !wintext::title(screen::foreground()).contains(n.title.trim())) {
                            media::hush();
                        }
                        Ok(Some(Cmd::ClickAt { x, y, name, how: 0, risky: false }))
                    }
                    // the page does not tell which one: the AI looks at it
                    None => {
                        let why = format!("включить {} — такого ролика на экране не видно", how.words());
                        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.over_to_ai(id, said, why)));
                        return;
                    }
                },
                Cmd::Full(on) => Ok(Some(full_screen(*on))),
                // pressed as a step of this very chain; already there or not found: `like` says so
                Cmd::Like => Ok(like_button(screen::elements(screen::foreground()), screen_part(screen::foreground())).filter(|e| e.on != Some(true)).map(|e| Cmd::ClickAt { x: e.x, y: e.y, name: e.name, how: 0, risky: false })),
                Cmd::Skip => {
                    let elems = screen::elements(screen::foreground());
                    let own = elems.iter().find(|e| ["button", "link"].contains(&e.role) && ["пропустить", "skip"].iter().any(|w| e.name.to_lowercase().starts_with(w)) && !e.name.to_lowercase().contains("навигац") && !e.name.to_lowercase().contains("navigation"));
                    Ok(Some(own.map_or(Cmd::Media(media::Act::SeekBy(85)), |e| Cmd::ClickAt { x: e.x, y: e.y, name: e.name.clone(), how: 0, risky: false })))
                }
                _ => Ok(None),
            };
            match found {
                Ok(Some(c)) => first = c,
                Ok(None) => {}
                Err(why) => {
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.step_after(id, first, cmds, said, proof::Outcome::Failed(why), true)));
                    return;
                }
            }
            if let Cmd::ClickAt { x, y, name, .. } = &mut first {
                if !name.is_empty() {
                    let elems = screen::elements(screen::foreground());
                    if let Some(e) = elems.iter().filter(|e| e.name == *name).min_by_key(|e| (e.x - *x).abs() + (e.y - *y).abs()) {
                        if (e.x, e.y) != (*x, *y) {
                            crate::logging::trace(&format!("  «{name}» сдвинулась: ({x},{y}) → ({},{})", e.x, e.y));
                            (*x, *y) = (e.x, e.y);
                        }
                    }
                }
            }
            if let (Cmd::ClickAt { x, y, .. } | Cmd::TypeAt { x, y, .. }, false) = (&first, screen::user_moved()) {
                if proof::CHAIN_ID.load(SeqCst) == id && screen::glide(*x, *y) {
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
            let mut before = proof::mark(&first);
            // a page that still loads: something else may stand there by now
            for _ in 0..4 {
                let Cmd::ClickAt { x, y, name, how: 0, .. } = &mut first else { break };
                if name.is_empty() || screen::user_moved() || proof::CHAIN_ID.load(SeqCst) != id || screen::under(*x, *y, name) != Some(false) {
                    break;
                }
                let at = |list: &[screen::Elem]| list.iter().filter(|e| e.name == *name).min_by_key(|e| (e.x - *x).abs() + (e.y - *y).abs()).map(|e| (e.x, e.y));
                let now = at(&screen::elements(screen::foreground()));
                // where it was and nothing of ours to be seen: covered, or named another way
                let Some(now) = now.filter(|p| *p != (*x, *y)) else { break };
                crate::logging::trace(&format!("  «{}» уехала из-под мыши: ({x},{y}) → {now:?}", screen::short(name, 40)));
                (*x, *y) = now;
                if !screen::glide(now.0, now.1) {
                    break;
                }
                before = proof::mark(&first);
            }
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.do_step(id, first, cmds, said, before)));
        });
    }

    /// A step the list knows but the screen does not show: the AI goes on from here.
    fn over_to_ai(&mut self, id: u64, said: String, why: String) {
        if id != self.chain_id {
            return;
        }
        match self.goal.take() {
            // it was the AI that chose this: told that it is not there, and the rounds are counted, or
            // it would choose the same for ever
            Some(mut g) => {
                g.more = true;
                self.goal_next(g, Some(why));
            }
            None => self.ask_to_act(said, false),
        }
    }

    fn do_step(&mut self, id: u64, first: command::Cmd, rest: Vec<command::Cmd>, said: String, before: proof::Mark) {
        if id != self.chain_id {
            return;
        }
        // the user took the mouse between two steps: wait for them
        if proof::by_hand(&first) && screen::user_moved() {
            let mut left = vec![first];
            left.extend(rest);
            return self.chain_pause(left, said);
        }
        let from_list = std::mem::take(&mut self.chain_list);
        let sure = self.sure > 0;
        self.sure = self.sure.saturating_sub(1);
        self.do_cmd(first.clone(), &said, from_list, sure);
        if id != self.chain_id {
            return;
        }
        // it asked "да или нет?": the rest waits for the answer
        if self.confirm.is_some() {
            self.after_yes = rest;
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        let settle = !rest.is_empty() || self.goal.as_ref().is_some_and(|g| g.more);
        std::thread::spawn(move || {
            let out = proof::watch(&first, &before, id, settle);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.step_after(id, first, rest, said, out, false)));
        });
    }

    fn start_timer(&mut self, secs: u64, label: String) {
        self.timer_seq += 1;
        let id = self.timer_seq;
        self.timers.push((id, Instant::now() + Duration::from_secs(secs), label.clone()));
        Timer::single_shot(Duration::from_secs(secs), move || with_app(move |a| a.timer_done(id)));
        let what = if label.is_empty() { "Таймер".to_string() } else { format!("Напомню «{label}»") };
        // far ahead: also when by the clock
        let at = if secs < 3600 { String::new() } else { (chrono::Local::now() + chrono::Duration::seconds(secs as i64)).format(", в %H:%M").to_string() };
        self.flash_pill(&format!("{what} через {}{at}", phrases::say_duration(if secs < 3600 { secs } else { secs / 60 * 60 })));
    }

    /// After a restart: the reminders go on; what was missed while the program was off is told.
    fn restore_reminders(&mut self) {
        let now = chrono::Local::now().timestamp();
        let all = std::mem::take(&mut self.cfg.reminders);
        if all.is_empty() {
            return;
        }
        let (late, ahead): (Vec<_>, Vec<_>) = all.into_iter().partition(|(at, _)| *at <= now);
        self.cfg.reminders = ahead.clone();
        self.save_now();
        for (at, label) in ahead {
            self.timer_seq += 1;
            let id = self.timer_seq;
            let left = Duration::from_secs((at - now) as u64);
            self.timers.push((id, Instant::now() + left, label));
            Timer::single_shot(left, move || with_app(move |a| a.timer_done(id)));
        }
        let missed: Vec<String> = late.into_iter().filter(|(at, l)| !l.is_empty() && now - at < 24 * 3600).map(|(_, l)| l).collect();
        if !missed.is_empty() {
            self.show_card(&format!("⏰ Пока меня не было: {}", missed.join(", ")));
        }
    }

    fn timer_done(&mut self, id: u64) {
        let Some(i) = self.timers.iter().position(|t| t.0 == id) else { return };
        let (_, _, label) = self.timers.remove(i);
        let now = chrono::Local::now().timestamp();
        if let Some(k) = self.cfg.reminders.iter().position(|(at, l)| *l == label && (at - now).abs() < 90) {
            self.cfg.reminders.remove(k);
            self.save_now();
        }
        if let Some(what) = self.later.remove(&id) {
            // the computer goes off: half a minute to say "отмени"
            if what.iter().any(|c| matches!(c, command::Cmd::Power(_))) && !label.is_empty() {
                self.later.insert(self.timer_seq + 1, what);
                self.start_timer(30, String::new());
                self.live_heard = None;
                self.live(3, &format!("Через 30 с {label}. Скажи «отмени таймер», если не нужно"));
                return;
            }
            crate::logging::trace(&format!("ТАЙМЕР: пора — {what:?}"));
            let n = what.len();
            self.live_heard = None;
            return self.run_chain(what, "по таймеру", n, None);
        }
        use std::os::windows::process::CommandExt;
        let sound = r"(New-Object Media.SoundPlayer 'C:\Windows\Media\Alarm01.wav').PlaySync()";
        // the checks make no sound
        if !cfg!(feature = "lab") {
            let _ = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", sound]).creation_flags(0x0800_0000).spawn();
        }
        self.when_free(move |a| {
            a.live_heard = None;
            a.show_card(&if label.is_empty() { "⏰ Время вышло".to_string() } else { format!("⏰ Напоминание: {label}") });
        });
    }

    /// "Напиши бато": into the field with the cursor, as it is; no such field: into the first one.
    fn type_into(&mut self, text: String) {
        let fg = screen::foreground();
        let id = self.voice_id;
        let busy = proof::Busy::new();
        std::thread::spawn(move || {
            let _busy = busy;
            // a terminal (cmd, PowerShell, Windows Terminal) tells Windows of no field: it takes
            // what is typed into it as it is
            let terminal = native::is_terminal(&native::window_class(fg), &native::process_name(fg));
            let here = terminal || screen::focused().is_some();
            let typed = text.chars().count();
            if !here {
                let elems = screen::elements(fg);
                match screen::field_for(&elems, "", &text) {
                    Some((e, _)) => {
                        screen::click(e.x, e.y, 0);
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    None => return proof::fail("не вижу, куда писать, сначала нажми на поле"),
                }
            }
            command::type_text(&text);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.last_typed = Some((typed, Instant::now()));
                    a.undo = Some((Change::Typed(typed), Instant::now()));
                    if a.voice.is_none() && a.voice_id == id {
                        a.live(0, &format!("Пишу: {text}"));
                        a.note = Some(format!("Написал: {text}"));
                    }
                })
            });
        });
    }

    /// A bare number while the numbers are on the screen: "пять", "номер 12", "нажми 3".
    fn label_number(&self, text: &str) -> Option<u32> {
        let (elems, at) = self.labels.as_ref()?;
        if at.elapsed() > Duration::from_secs(60) {
            return None;
        }
        let t = command::normalize(text);
        let words: Vec<&str> = t.split(' ').filter(|w| !["номер", "нажми", "на", "кликни", "выбери", "под"].contains(w)).collect();
        let (n, used) = phrases::number(&words)?;
        (used == words.len() && n >= 1 && n as usize <= elems.len()).then_some(n as u32)
    }

    fn show_labels(&mut self) {
        let fg = screen::foreground();
        self.show_pill(2, "Ищу кнопки…");
        let id = self.voice_id;
        let busy = proof::Busy::new();
        std::thread::spawn(move || {
            let _busy = busy;
            let mut elems = screen::elements(fg);
            elems.truncate(120);
            let rect = native::window_rect(fg);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.labels_ready(id, elems, rect)));
        });
    }

    fn labels_ready(&mut self, id: u64, elems: Vec<screen::Elem>, rect: Option<(i32, i32, u32, u32)>) {
        if self.voice.is_some() || self.voice_id != id {
            return;
        }
        self.hide_pill();
        let Some((wx, wy, ww, wh)) = rect.filter(|_| !elems.is_empty()) else { return self.flash_pill("В этом окне Windows не видит кнопок") };
        if self.labels_win.is_none() {
            match LabelsOverlay::new() {
                Ok(w) => self.labels_win = Some(w),
                Err(e) => return log_err(&format!("labels: {e}")),
            }
        }
        let Some(w) = &self.labels_win else { return };
        let _ = w.show();
        self.labels_place(wx, wy, ww, wh, 0);
        let Some(w) = &self.labels_win else { return };
        let scale = w.window().scale_factor();
        let marks: Vec<LabelPos> = elems
            .iter()
            .enumerate()
            .map(|(i, e)| LabelPos { x: (e.x - e.w / 2 - wx) as f32 / scale, y: (e.y - e.h / 2 - wy) as f32 / scale, n: i as i32 + 1 })
            .collect();
        w.set_picked(0);
        w.set_labels(ModelRc::new(VecModel::from(marks)));
        self.labels = Some((elems, Instant::now()));
        self.labels_by = self.phrase;
        self.raise_soon();
        self.labels_seq += 1;
        let seq = self.labels_seq;
        // they would go stale: the page scrolls, windows move
        Timer::single_shot(Duration::from_secs(40), move || {
            with_app(move |a| {
                if a.labels_seq == seq {
                    a.hide_labels();
                }
            })
        });
        if let Some(ear) = &mut self.ear {
            ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
        }
        self.flash_pill("Скажи номер");
    }

    /// The numbers' window over the window they number, the clicks let through (again a moment
    /// later when Windows has no window for it yet).
    fn labels_place(&mut self, x: i32, y: i32, w: u32, h: u32, attempt: u32) {
        let Some(win) = &self.labels_win else { return };
        let Some(hw) = hwnd_of(win.window()) else {
            if attempt < 40 && win.window().is_visible() {
                Timer::single_shot(Duration::from_millis(25), move || with_app(move |a| a.labels_place(x, y, w, h, attempt + 1)));
            }
            return;
        };
        win.window().with_winit_window(|ww| {
            let _ = ww.set_cursor_hittest(false);
        });
        native::set_window_rect(hw, x, y, w, h);
        native::overlay_style(hw, true);
    }

    fn hide_labels(&mut self) {
        self.labels = None;
        if let Some(w) = &self.labels_win {
            let _ = w.hide();
        }
        self.esc_sync();
    }

    /// The request after the name goes the same way as one said with the key held.
    fn voice_from_ear(&mut self, sound: Vec<i16>) {
        self.voice_id += 1;
        let id = self.voice_id;
        self.voice = Some(VoiceRun { rec: None, started: Instant::now(), popup: true, by_key: false, command: true, selection: Arc::default(), transcribing: true, id });
        // no window for it: the "N" runs a ring while the words are worked out
        self.ear_busy = Some(Instant::now());
        self.rec_note = (true, 0);
        self.guard_start();
        self.show_pill(1, "");
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let res = voice::transcribe(&cfg, &sound);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.voice_done(id, res)));
        });
    }
}

/// The last way to start the music: the player's Play button found on a picture of the screen
/// (a page Windows does not know yet, a browser that does not show its buttons) and pressed.
fn play_by_eye(cfg: &Config) -> Option<String> {
    let ask = "Нажать кнопку воспроизведения (Play, треугольник ▶) музыкального или видеоплеера на этой странице, чтобы заиграло. Не кнопку «Далее», не обложку альбома";
    let (found, hint) = locate(cfg, "Play", ask, Vec::new(), None);
    crate::logging::trace(&format!("  кнопка Play по снимку: {found:?} «{hint}»"));
    let (x, y, _) = found?;
    if !screen::click(x, y, 0) {
        return None;
    }
    // a page loads its sound after the press: SoundCloud takes 2–4 s
    for _ in 0..24 {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(n) = media::now().filter(|n| n.playing) {
            return Some(format!("Играю: {}", n.say()));
        }
    }
    None
}

/// Where on the screen the asked-for thing is: the window's own buttons first, then the picture
/// (`shot`: a part of the screen with its place, or None — the whole monitor taken now).
/// The point found, with a name for "нажми туда", and a short hint.
fn locate(cfg: &Config, what: &str, said: &str, elems: Vec<screen::Elem>, shot: Option<(i32, i32, u32, u32, Vec<u8>)>) -> (Option<(i32, i32, String)>, String) {
    let mut hint = String::new();
    if !elems.is_empty() {
        if let Ok(r) = llm::ask_agent(cfg, ink::point_prompt(&screen::listing(&elems), said), Vec::new()) {
            let (n, _, h) = ink::point_reply(&r);
            hint = h;
            if let Some(e) = n.and_then(|n| elems.get(n - 1)) {
                return (Some((e.x, e.y, e.name.clone())), hint);
            }
        }
    }
    let Some((x, y, w, h, rgba)) = shot.or_else(native::capture_cursor_monitor_rect) else { return (None, hint) };
    let Some(b64) = clip::encode_rgba(w, h, rgba) else { return (None, hint) };
    let Ok(r) = llm::ask_agent(cfg, ink::point_vision_prompt(said), vec![b64]) else { return (None, hint) };
    let (_, at, hnt) = ink::point_reply(&r);
    if !hnt.is_empty() {
        hint = hnt;
    }
    let found = at.map(|(px, py)| (x + (px / 1000.0 * w as f32) as i32, y + (py / 1000.0 * h as f32) as i32, what.to_string()));
    (found, hint)
}

/// A step in a few words for the card: "нажать «Далее»".
/// "Нажал: X" while it is not seen yet: "Нажимаю: X".
fn doing(note: &str) -> String {
    note.replacen("Нажал:", "Нажимаю:", 1).replacen("Написал:", "Пишу:", 1)
}

/// "Открываю: X" once it is seen there: "Открыл: X".
fn did(note: &str) -> String {
    for (now, then) in [("Открываю", "Открыл"), ("Закрываю", "Закрыл"), ("Включаю", "Включил"), ("Переключаюсь", "Переключился"), ("Ищу:", "Нашёл:")] {
        if let Some(rest) = note.strip_prefix(now) {
            return format!("{then}{rest}");
        }
    }
    note.to_string()
}

/// Where a button, a link or a tab of the window in front is, by its spoken name: by the names
/// Windows gives, then the AI picks one of them, then by a picture. Off the window's thread.
fn find_button(cfg: &Config, target: &str, said: &str) -> Result<(i32, i32, String), String> {
    let elems = screen::elements(screen::foreground());
    let t = command::normalize(target);
    let fg = screen::foreground();
    let general = ["поле", "поле ввода", "строку", "строку поиска", "поиск", "строку ввода", "поисковую строку", "поле поиска", "текстовое поле", "окно ввода"];
    if general.contains(&t.as_str()) {
        let field = if t.contains("поиск") { "поиск" } else { "поле" };
        // a terminal is all one field: its lower part, where the line being typed is
        if field == "поле" && native::is_terminal(&native::window_class(fg), &native::process_name(fg)) {
            let (x, y, w, h) = native::window_rect(fg).ok_or("окно пропало")?;
            return Ok((x + w as i32 / 2, y + h as i32 - 70, String::new()));
        }
        if let Some((e, _)) = screen::field_for(&elems, field, "") {
            return Ok((e.x, e.y, e.name.clone()));
        }
    }
    if let Some(e) = screen::find(&elems, target, false) {
        return Ok((e.x, e.y, e.name.clone()));
    }
    if !elems.is_empty() {
        let n = llm::ask_agent(cfg, screen::pick_prompt(&elems, said), Vec::new()).ok().and_then(|r| r.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).and_then(|s| s.parse::<usize>().ok()));
        if let Some(e) = n.and_then(|n| n.checked_sub(1)).and_then(|i| elems.get(i)) {
            return Ok((e.x, e.y, e.name.clone()));
        }
    }
    // nothing named so: what the screen looks like
    let (x, y, w, h, rgba) = native::capture_cursor_monitor_rect().ok_or("не получилось снять экран")?;
    let b64 = clip::encode_rgba(w, h, rgba).ok_or("не получилось снять экран")?;
    let p = llm::ask_agent(cfg, screen::vision_prompt(said), vec![b64]).ok().and_then(|r| screen::vision_point(&r, (x, y, w, h)));
    p.map(|p| (p.0, p.1, target.to_string())).ok_or_else(|| "на экране такого нет".to_string())
}

/// The video meant, on the page in front; a page just opened gets the time to fill.
fn pick_video(how: &quick::Pick, id: u64, wait: bool) -> Option<(i32, i32, String)> {
    let here = pick_here(how, id, wait);
    let fg = screen::foreground();
    if here.is_some() || command::site_in_front(&wintext::title(fg)) != "youtube" {
        return here;
    }
    // the results begin with an advertisement and a row of Shorts: the videos themselves are lower
    const STEP: i32 = 5;
    let mut all = screen::elements(fg);
    let at = |list: &[screen::Elem], name: &str| list.iter().find(|e| e.name == name).map(|e| (e.x, e.y, e.name.clone()));
    for down in 1..=3 {
        let gone = || proof::CHAIN_ID.load(std::sync::atomic::Ordering::SeqCst) != id || screen::foreground() != fg;
        if gone() || screen::scroll(-STEP).is_err() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(350));
        if gone() {
            return None;
        }
        let now = screen::elements(fg);
        for e in &now {
            if !all.iter().any(|a| a.name == e.name) {
                all.push(e.clone());
            }
        }
        let Some(name) = quick::choose(&all, how).map(|e| e.name.clone()) else { continue };
        if at(&now, &name).is_none() {
            // it was higher up
            let _ = screen::scroll(STEP * down);
        }
        // the page has stopped: the place is the last one
        std::thread::sleep(Duration::from_millis(250));
        return at(&screen::elements(fg), &name);
    }
    None
}

/// Among the videos seen now.
fn pick_here(how: &quick::Pick, id: u64, wait: bool) -> Option<(i32, i32, String)> {
    let t0 = Instant::now();
    let limit = Duration::from_millis(if wait { 7000 } else { 900 });
    let mut last: Option<(i32, i32, String)> = None;
    loop {
        let fg = screen::foreground();
        let elems = screen::elements(fg);
        // the list still grows or moves: the same one at the same place twice in a row
        let found = quick::choose(&elems, how).map(|e| (e.x, e.y, e.name.clone()));
        if found.is_some() && found == last {
            return found;
        }
        // the title is still the address: the page has only begun to load
        let title = wintext::title(fg);
        let loading = title.contains("results?search_query=") || proof::blank(&title);
        let over = t0.elapsed() > limit + Duration::from_millis(if found.is_some() { 3000 } else if loading { 9000 } else { 0 });
        if over || proof::CHAIN_ID.load(std::sync::atomic::Ordering::SeqCst) != id {
            return found;
        }
        last = found;
        std::thread::sleep(Duration::from_millis(if last.is_some() { 180 } else { 400 }));
    }
}

/// "На весь экран": the player's own button, its key, or the window itself.
fn full_screen(on: bool) -> command::Cmd {
    use command::Cmd;
    let fg = screen::foreground();
    let elems = screen::elements(fg);
    let has = |list: &[&str]| elems.iter().find(|e| e.role == "button" && list.iter().any(|w| e.name.to_lowercase().starts_with(w)));
    let out = has(&["выйти из полноэкранного", "выход из полноэкранного", "exit full", "свернуть видео"]);
    let into = has(&["во весь экран", "на весь экран", "полноэкранный режим", "полный экран", "full screen", "fullscreen", "enter full"]);
    let click = |e: &screen::Elem| Cmd::ClickAt { x: e.x, y: e.y, name: e.name.clone(), how: 0, risky: false };
    match (on, into, out) {
        (true, Some(e), _) | (false, _, Some(e)) => click(e),
        (true, None, Some(_)) => Cmd::Done(true, "Уже на весь экран".into()),
        // a video leaves the full screen by Esc, the browser itself (F11) only by F11
        (false, _, None) if proof::in_browser(fg) && native::covers_monitor(fg) => {
            command::press(&[0x1B], 1);
            let left = (0..9).any(|_| {
                std::thread::sleep(Duration::from_millis(80));
                !native::covers_monitor(fg)
            });
            if left || screen::foreground() != fg { Cmd::Done(true, "Готово".into()) } else { Cmd::Combo(vec![0x7A], 1) }
        }
        (false, _, None) => Cmd::Combo(vec![0x1B], 1),
        // F11 once more would leave it
        (true, None, None) if proof::in_browser(fg) && native::covers_monitor(fg) => Cmd::Done(true, "Уже на весь экран".into()),
        (true, None, None) if proof::in_browser(fg) => Cmd::Combo(vec![0x7A], 1),
        (true, None, None) => Cmd::Maximize,
    }
}

fn step_words(c: &command::Cmd) -> String {
    use command::Cmd;
    match c {
        Cmd::Pick(how) => format!("включить {}", how.words()),
        Cmd::Skip => "пропустить".into(),
        Cmd::Full(true) => "развернуть на весь экран".into(),
        Cmd::Full(false) => "выйти из полного экрана".into(),
        Cmd::Click { target, .. } => format!("нажать «{target}»"),
        Cmd::ClickAt { name, .. } if !name.is_empty() => format!("нажать «{}»", screen::short(name, 60)),
        Cmd::ClickAt { .. } | Cmd::ClickMark => "нажать".into(),
        Cmd::ClickNumber(n) => format!("нажать {n}"),
        Cmd::TypeAt { text, .. } | Cmd::TypeInto { text, .. } | Cmd::Type(text) => format!("написать «{}»", text.chars().take(30).collect::<String>()),
        Cmd::Url(u) => format!("открыть {}", u.trim_start_matches("https://").trim_start_matches("www.").split('/').next().unwrap_or(u)),
        Cmd::Open(n) | Cmd::Focus(n) => format!("открыть {n}"),
        Cmd::Search { query, .. } => format!("найти «{query}»"),
        Cmd::Play(q) => format!("включить «{q}»"),
        Cmd::CloseTab(n) => format!("закрыть вкладку {n}"),
        Cmd::Scroll(_) => "прокрутить".into(),
        Cmd::Send => "отправить".into(),
        Cmd::Close(n) => format!("закрыть {n}"),
        Cmd::PlaySc(q) => format!("включить «{q}» на SoundCloud"),
        Cmd::Similar | Cmd::SimilarTo { .. } => "включить похожее".into(),
        Cmd::CloseOthers(_) => "закрыть остальные вкладки".into(),
        Cmd::MouseCenter => "поставить курсор в центр".into(),
        Cmd::Project { .. } => "открыть проект".into(),
        Cmd::Volume { set: Some(v), .. } => format!("громкость {v}%"),
        Cmd::Volume { .. } => "поменять громкость".into(),
        Cmd::Media(_) => "управлять плеером".into(),
        Cmd::Keys(..) | Cmd::Combo(..) => "нажать клавиши".into(),
        _ => "следующий шаг".into(),
    }
}

/// "#ff3b30", "#fff", "#7c5cffcc" → a colour.
/// A message about something that did not work: the card says so in orange and stays longer.
/// The voice helper is switched on (for the search in the settings).
static HELPER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Решил 7 вопросов: 1. A; …" → "Тест решён, ответов: 7": how many is seen at once when some were skipped.
fn solved(text: &str) -> String {
    let n = text.strip_prefix("Решил ").and_then(|t| t.split(' ').next()).filter(|n| n.chars().all(|c| c.is_ascii_digit()));
    n.map_or("Тест решён".to_string(), |n| format!("Тест решён, ответов: {n}"))
}

fn like_button(elems: Vec<screen::Elem>, part: Option<(i32, i32, i32, i32)>) -> Option<screen::Elem> {
    // the shorts above and below the one on the screen have buttons of their own
    let seen = |e: &screen::Elem| part.is_none_or(|(l, t, r, b)| e.x > l && e.x < r && e.y > t && e.y < b);
    elems.into_iter().filter(|e| (e.role == "button" || e.role == "check") && seen(e)).find_map(|mut e| {
        let n = e.name.to_lowercase();
        let comment = n.contains("комментари") || n.contains("comment");
        let set = n.starts_with("убрать отметку") || n.starts_with("unlike") || n.starts_with("remove like");
        let like = (n.contains("нравится") || n.starts_with("like") || n.contains("like this")) && !n.contains("не нравится") && !n.contains("dislike");
        if set && !n.contains("не нравится") {
            e.on = Some(true);
        }
        ((like || e.on == Some(true) && set) && !comment).then_some(e)
    })
}

/// Left, top, right, bottom of the page in the browser, or of the window, no further than the screen.
fn screen_part(h: isize) -> Option<(i32, i32, i32, i32)> {
    let page = if proof::in_browser(h) { tabs::page_area(h) } else { None };
    let (l, t, r, b) = page.or_else(|| native::window_rect(h).map(|(x, y, w, h)| (x, y, x + w as i32, y + h as i32)))?;
    let wa = native::work_area_at((l + r) / 2, (t + b) / 2);
    Some((l.max(wa.0), t.max(wa.1), r.min(wa.0 + wa.2), b.min(wa.1 + wa.3)))
}

fn is_problem(text: &str) -> bool {
    ["Не ", "Нет ", "Ошибка", "Сначала", "Пока нечего", "Нечего", "Память и так", "В этом окне", "Ты двигал", "Ты взял", "Браузер не", "Лимит", "Windows не", "Номера"].iter().any(|p| text.starts_with(p))
}

fn parse_color(hex: &str) -> Option<slint::Color> {
    let h = hex.trim().strip_prefix('#')?;
    let full: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    let v = u32::from_str_radix(&full, 16).ok()?;
    match full.len() {
        6 => Some(slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)),
        8 => Some(slint::Color::from_argb_u8(v as u8, (v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8)),
        _ => None,
    }
}

#[cfg(test)]
mod where_live {
    use super::*;

    /// "Где кнопка Далее?" about a chosen area: the ring lands on the button, by its buttons and by
    /// the picture alone. `cargo test where_live -- --ignored --nocapture` (Edge InPrivate, quiz.html)
    #[test]
    #[ignore]
    fn where_live() {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let page = std::fs::canonicalize("../dev-tools/quiz.html").unwrap();
        let url = format!("file:///{}", page.display().to_string().trim_start_matches(r"\\?\").replace('\\', "/"));
        let dir = std::env::temp_dir().join("nortex-quiz-edge");
        crate::study::close_test_edge();
        let mut child = std::process::Command::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")
            .args(["--inprivate", "--disable-sync", "--no-first-run", "--new-window", "--window-size=1100,800", "--window-position=80,60"])
            .arg(format!("--user-data-dir={}", dir.display()))
            .arg(&url)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(4));
        unsafe extern "system" fn each(h: HWND, out: LPARAM) -> windows::core::BOOL {
            (*(out.0 as *mut Vec<isize>)).push(h.0 as isize);
            true.into()
        }
        let mut all: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        let h = all.into_iter().find(|h| crate::wintext::title(*h).contains("Тест Nortex")).expect("no quiz window");
        native::focus_window(h);
        std::thread::sleep(Duration::from_millis(800));
        // Edge's tree is not ready at once
        let mut elems = Vec::new();
        for _ in 0..10 {
            elems = screen::elements(h);
            if elems.iter().any(|e| e.name == "Далее") {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        let next = elems.iter().find(|e| e.name == "Далее").expect("no Далее").clone();
        let (wx, wy, ww, wh) = native::window_rect(h).unwrap();
        let (mx, my, mw, _mh, rgba) = native::capture_cursor_monitor_rect().unwrap();
        // the area: the window, cut out of the monitor's picture
        let (l, t) = (wx.max(mx), wy.max(my));
        let (cw, ch) = (ww.min((mx + mw as i32 - l) as u32), wh);
        let mut crop = Vec::with_capacity((cw * ch * 4) as usize);
        for y in t..t + ch as i32 {
            let i = (((y - my) as usize) * mw as usize + (l - mx) as usize) * 4;
            crop.extend_from_slice(&rgba[i..i + cw as usize * 4]);
        }
        let cfg = Config::default();
        let q = "где кнопка далее?";
        assert!(ink::is_where(q));
        let t0 = Instant::now();
        let (a, hint_a) = locate(&cfg, q, q, elems.clone(), Some((l, t, cw, ch, crop.clone())));
        println!("by buttons: {a:?} «{hint_a}» in {} ms; Далее at ({}, {})", t0.elapsed().as_millis(), next.x, next.y);
        let t0 = Instant::now();
        let (b, hint_b) = locate(&cfg, q, q, Vec::new(), Some((l, t, cw, ch, crop)));
        println!("by picture: {b:?} «{hint_b}» in {} ms", t0.elapsed().as_millis());
        let _ = child.kill();
        crate::study::close_test_edge();
        let near = |p: Option<(i32, i32, String)>| p.is_some_and(|(x, y, _)| (x - next.x).abs() < 80 && (y - next.y).abs() < 40);
        assert!(near(a) && near(b));
    }
}

#[cfg(test)]
mod play_eye_live {
    use super::*;

    /// The last way: the Play button found on a picture of the screen.
    /// `cargo test play_by_eye_live -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn play_by_eye_live() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let url = command::sc_track("bato debo").expect("no track");
        let mut child = media::test_browser::open(false, &url);
        std::thread::sleep(Duration::from_secs(8));
        if let Some((w, h, px)) = native::capture_cursor_monitor() {
            if let Some(img) = image::RgbaImage::from_raw(w, h, px) {
                let _ = img.save(std::env::temp_dir().join("nortex-eye.png"));
            }
        }
        let t = Instant::now();
        let res = play_by_eye(&Config::default());
        println!("play_by_eye → {res:?} in {} ms, now {:?}, cursor {:?}", t.elapsed().as_millis(), media::now().map(|n| n.say()), screen::cursor());
        if let Some((w, h, px)) = native::capture_cursor_monitor() {
            if let Some(img) = image::RgbaImage::from_raw(w, h, px) {
                let _ = img.save(std::env::temp_dir().join("nortex-eye-after.png"));
            }
        }
        let _ = media::act(media::Act::Pause);
        let _ = child.kill();
        study::close_test_edge();
        assert!(res.is_some());
    }
}
