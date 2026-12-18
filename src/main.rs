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
mod ink;
mod memory;
mod files;
mod study;
mod media;
mod local_stt;

#[cfg(debug_assertions)]
mod demo;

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
/// Size of a window that has never been resized (logical px).
const NORMAL_SIZE: (f32, f32) = (400.0, 460.0);
/// The settings, the history and the first start need room: a smaller window grows to this size
/// while they are open (and goes back when they close; the bigger size is never remembered).
const PANEL_SIZE: (f32, f32) = (680.0, 560.0);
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
    shots: usize,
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
    /// the explanation under the answer is open (None: as the question asks)
    more: Option<bool>,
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
    resize: bool,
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
    recent_ids: Vec<i64>,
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
    watched: Option<(Rect, Instant)>,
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
    /// the window size before the settings made it taller
    pre_settings: Option<Rect>,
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
    ear_dot: Option<EarDot>,
    /// the mascot was last needed then (heard, worked, answered): it hides a while after
    mascot_seen: Instant,
    mascot_timer: Timer,
    /// the newest drawing has room for the mascot by it; it is new: drawn stroke by stroke
    ink_guide: bool,
    ink_fresh: bool,
    /// the last thing done by voice (what was asked, what was done, when): a correction refers to it
    last_action: Option<(String, String, Instant)>,
    /// how many letters were typed by voice last, and when: "сотри" takes them back
    last_typed: Option<(usize, Instant)>,
    /// a button's place is being looked up again before the next step presses it
    refreshing: bool,
    /// asked "да или нет?" about this command (what was said, when)
    confirm: Option<(command::Cmd, String, Instant)>,
    /// what the two buttons on the card do now
    card_buttons: CardButtons,
    /// a phrase heard without the key is being turned into words: the "N" shows it (no window)
    ear_busy: Option<Instant>,
    /// the chain of actions under way: its number (a stop or a new request makes the old timers idle)
    chain_id: u64,
    /// the chain is one ready phrase: an unknown program then goes to the AI
    chain_list: bool,
    /// a chain stopped because the user took the mouse: what is left of it
    chain_paused: Option<(Vec<command::Cmd>, String)>,
    /// "не то": what was asked and done, until the user says what was meant
    correcting: Option<(String, Instant)>,
    /// what the voice did last ("повтори")
    /// the last voice commands and when: "ещё / повтори" repeats them only for a while
    last_cmds: Vec<command::Cmd>,
    last_cmds_at: Option<Instant>,
    /// running timers: id, when it rings, what to remind of
    timers: Vec<(u64, Instant, String)>,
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
    ink_seq: u64,
    /// the last ring: where "нажми туда" clicks, and what is there
    mark_at: Option<(i32, i32, String)>,
    /// Claude Code's session being told about
    task_watch: Option<claudewatch::Watch>,
    task_win: Option<TaskCard>,
    task_timer: Timer,
    task_lines: Vec<String>,
    task_state: (i32, String),
    task_quiet: Option<Instant>,
    /// a task Claude Code does in the background: what was said; the files it wrote
    task_bg: Option<String>,
    task_files: Vec<std::path::PathBuf>,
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

fn with_app(f: impl FnOnce(&mut App)) {
    let rc = APP.with(|a| a.borrow().clone());
    if let Some(rc) = rc {
        match rc.try_borrow_mut() {
            Ok(mut app) => f(&mut app),
            Err(_) => log_err("re-entrant access to app state ignored"),
        }
    }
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

/// How many pieces of an answer are shown at once: the answer itself with its formula. The rest goes
/// under "Подробнее", unless it is too short to hide or has code in it (then everything is shown).
fn fold_at(blocks: &[BlockItem]) -> usize {
    let formula = md::Kind::Formula as i32;
    let keep = 1 + blocks.iter().skip(1).take_while(|b| b.kind == formula).count();
    let rest = &blocks[keep.min(blocks.len())..];
    let letters: usize = rest.iter().map(|b| b.text.chars().count()).sum();
    if rest.iter().any(|b| b.kind == md::Kind::Code as i32) || (rest.len() <= 2 && letters <= 120) {
        blocks.len()
    } else {
        keep
    }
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
            self.tick_timer.start(TimerMode::Repeated, Duration::from_millis(120), || with_app(|a| a.tick()));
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
                Timer::single_shot(Duration::from_millis(80), || with_app(|a| a.place_window()));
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
                Timer::single_shot(Duration::from_millis(ms), || with_app(|a| a.force_focus_if_lost()));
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
        let r = clamp_rect(self.cfg.bounds.unwrap_or_else(|| self.default_rect()), wa);
        self.apply_rect(r);
        ui.set_win_opacity(1.0);
    }

    /// Where the regular window opens when it has never been moved: bottom right corner.
    fn default_rect(&self) -> Rect {
        let scale = self.ui().window().scale_factor();
        let wa = native::work_area(self.hwnd());
        let (lw, lh) = normal_size();
        let (w, h) = ((lw * scale) as u32, (lh * scale) as u32);
        let m = (16.0 * scale) as i32;
        Rect { x: wa.0 + wa.2 - w as i32 - m, y: wa.1 + wa.3 - h as i32 - m, w, h }
    }

    /// The overlay opens at the top left corner of the regular chat window (wherever the user
    /// left it) and is exactly as big as its text: it grows right and down while the answer streams in.
    fn fit_overlay(&self) {
        if !self.overlay_view || !self.visible {
            return;
        }
        let ui = self.ui();
        let scale = ui.window().scale_factor();
        let anchor = self.cfg.bounds.unwrap_or_else(|| self.default_rect());
        let wa = native::work_area_at(anchor.x, anchor.y);
        let (w, h) = ((ui.get_ov_want_w() * scale).ceil() as u32, (ui.get_ov_want_h() * scale).ceil() as u32);
        let r = clamp_rect(Rect { x: anchor.x, y: anchor.y, w, h }, wa);
        if self.window_rect() != r {
            self.apply_rect(r);
        }
    }

    /// Light letters over a dark page, dark ones over a light page.
    fn overlay_ink(&self) {
        let anchor = self.cfg.bounds.unwrap_or_else(|| self.default_rect());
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
        if let Some(w) = &self.ear_dot {
            w.global::<Theme>().set_dark(dark);
        }
        if let Some(w) = &self.task_win {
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
            with_app(|a| {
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
        self.flash_pill(&i18n::tr("Запомнено как режим «Свой»"));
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
        self.watched = None;
        self.esc_sync();
        self.last_hide = Instant::now();
        self.tick_timer.stop();
        Self::trim_memory_soon();
    }

    /// While the app only waits for a hotkey, hand its memory back to Windows.
    fn trim_memory_soon() {
        Timer::single_shot(Duration::from_secs(3), || {
            with_app(|a| {
                if !a.visible && a.voice.is_none() {
                    native::trim_memory();
                }
            })
        });
    }

    fn drag_start(&mut self, resize: bool) {
        self.drag = Some(DragState { resize, cursor: native::cursor_pos(), rect: self.window_rect() });
    }

    fn drag_move(&mut self) {
        let Some(d) = &self.drag else { return };
        let (cx, cy) = native::cursor_pos();
        let (dx, dy) = (cx - d.cursor.0, cy - d.cursor.1);
        let r = d.rect;
        let next = if d.resize {
            let scale = self.ui().window().scale_factor();
            let (min_w, min_h) = ((self.ui().get_min_w() * scale) as i64, (self.ui().get_min_h() * scale) as i64);
            Rect { w: (r.w as i64 + dx as i64).max(min_w) as u32, h: (r.h as i64 + dy as i64).max(min_h) as u32, ..r }
        } else {
            Rect { x: r.x + dx, y: r.y + dy, ..r }
        };
        self.apply_rect(next);
    }

    /// Called from a 120 ms timer: hides on focus loss and persists the window geometry.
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
        {
            self.hide_window();
            return;
        }
        if self.pre_settings.is_some() {
            return; // the taller settings size is not remembered
        }
        let now = self.window_rect();
        if now.w == 0 || now.h == 0 {
            return;
        }
        match &self.watched {
            Some((r, since)) if *r == now => {
                if since.elapsed() > Duration::from_millis(400) && self.cfg.bounds != Some(now) {
                    self.cfg.bounds = Some(now);
                    self.save_now();
                }
            }
            _ => self.watched = Some((now, Instant::now())),
        }
    }

    // ---------- the dialog ----------

    /// Short notice at the bottom of the window that goes away by itself.
    fn toast(&mut self, text: &str) {
        self.toast_gen += 1;
        let gen = self.toast_gen;
        self.ui().set_toast_text(text.into());
        Timer::single_shot(TOAST_TIME, move || {
            with_app(|a| {
                if a.toast_gen == gen {
                    a.ui().set_toast_text("".into());
                }
            })
        });
    }

    /// The answer's pieces for the screen, and whether it starts with the answer itself.
    fn blocks_of(text: &str, accent: &str) -> (Vec<BlockItem>, bool) {
        let (parts, lead) = lead_split(md::parse(text));
        let list = parts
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
        (list, lead)
    }

    fn feed_item(&self, t: &Answer, accent: &str) -> FeedItem {
        let text = md::without_mark(&t.text);
        let (mut blocks, lead) = if t.is_error {
            (vec![BlockItem { kind: 0, text: text.as_str().into(), rich: slint::StyledText::from_plain_text(&text), label: "".into() }], false)
        } else {
            Self::blocks_of(&text, accent)
        };
        let more_open = t.more.unwrap_or_else(|| llm::wants_explanation(&t.question));
        let fold = if lead { fold_at(&blocks) } else { blocks.len() };
        let more = fold < blocks.len();
        if !more_open {
            blocks.truncate(fold);
        }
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
            next: ModelRc::new(VecModel::from(next)),
            q: question_line(&t.question).into(),
            shots: t.shots as i32,
            files: t.files.as_str().into(),
            blocks: ModelRc::new(VecModel::from(blocks)),
            note: note.into(),
            error: t.is_error,
            action: t.action.as_str().into(),
            action_text: action_text.into(),
            open: t.open,
            preview: first_line(&md::plain(&text)).into(),
            waiting: t.waiting,
            more_open,
            more,
            rate: t.rate as i32,
            fresh: t.fresh,
        }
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
        if self.turns.is_empty() && !self.overlay_view {
            self.refresh_recent();
        }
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
            with_app(|a| {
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

    fn toggle_more(&mut self, i: usize) {
        if let Some(t) = self.turns.get_mut(i) {
            t.more = Some(!t.more.unwrap_or_else(|| llm::wants_explanation(&t.question)));
            self.render();
        }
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
            with_app(|a| {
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
                with_app(|a| a.files_picked(picked));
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
            shots: req.images.len(),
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
                with_app(|a| a.turns.iter_mut().for_each(|t| t.fresh = false))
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
        std::thread::spawn(move || {
            let on_chunk = |t: &str| {
                let t = t.to_string();
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.on_chunk(id, &t)));
            };
            let result = llm::ask(&cfg, &req, &on_chunk, &|| live.load(Ordering::SeqCst) != id);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.on_done(id, req, result, record_q)));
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
        if was_busy && self.pinned {
            return;
        }
        // one step at a time: the settings, the history, the chat itself
        if self.ui().get_settings_open() {
            return self.close_settings();
        }
        if self.hist_open {
            return self.hide_hist();
        }
        self.hide_window();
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
        self.shrink_back();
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
        ui.set_history_blocks(ModelRc::new(VecModel::from(Self::blocks_of(&md::without_mark(&e.a), &self.accent_hex()).0)));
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

    /// The last talks for the empty window.
    fn refresh_recent(&mut self) {
        let last: Vec<(i64, HistItem)> = self.history.all().iter().take(3).map(|e| (e.id, Self::hist_item(e, true))).collect();
        self.recent_ids = last.iter().map(|f| f.0).collect();
        self.ui().set_recent(ModelRc::new(VecModel::from(last.into_iter().map(|f| f.1).collect::<Vec<_>>())));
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
        self.grow_for_panel();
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
            shots: 0,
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
                with_app(|a| {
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
                with_app(|a| {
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.finish_overlay_screenshot(image, my)));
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
        let token = self.snip_token.clone();
        // the one-key Alt+W always opens the area picker: drag an area for the panel,
        // click or Enter for the whole screen at once
        let mode = if self.shot_auto { 0 } else { self.cfg.shot_mode_index() };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            if mode == 0 {
                // freeze the screen now; the picker shows this picture while the user selects
                let cap = native::capture_cursor_monitor_rect();
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.open_picker(cap, my, was_visible)));
                return;
            }
            let raw = if mode == 1 { native::capture_cursor_monitor() } else { clip::snip(&token, my) };
            let image = raw.and_then(|(w, h, px)| clip::prepare_shot(w, h, px));
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.finish_screenshot(image, my, was_visible)));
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
        win.on_whole_window(|| with_app(|a| a.ask_whole_window()));
        win.on_done(|fx, fy, fw, fh| with_app(|a| a.picker_closed(Some([fx, fy, fw, fh]))));
        win.on_act(|kind, text, fx, fy, fw, fh| with_app(|a| a.picker_act(kind, text.to_string(), [fx, fy, fw, fh])));
        win.on_cancelled(|| with_app(|a| a.picker_closed(None)));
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
                    let _ = slint::invoke_from_event_loop(move || with_app(|a| a.finish_screenshot(image, my, was_visible)));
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.window_text_ready(title, text, my)));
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
                    let _ = slint::invoke_from_event_loop(move || with_app(|a| a.point_found(id, found, hint, &q)));
                });
            }
            if kind == 2 {
                let found = ocr::recognize(cw, ch, &cpx);
                let shot = if found.is_none() { clip::prepare_shot(cw, ch, cpx) } else { None };
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.area_text(found, shot, my)));
                return;
            }
            let shot = clip::prepare_shot(cw, ch, cpx);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.ask_about_area(kind, text, shot, my)));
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
        self.flash_pill(&note);
    }

    /// A short message: on the card, and gone by itself.
    fn flash_pill(&mut self, text: &str) {
        if self.voice.is_some() {
            return;
        }
        let state = if is_problem(text) { 2 } else { 1 };
        // about a voice command: on its card, done or not
        if self.heard().is_some() || self.card_pinned {
            return self.live(state, text);
        }
        self.put_card(state, text, "");
        self.card_timer(if state == 2 { 8 } else { 3 + text.chars().count() as u64 / 30 });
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
            return self.flash_pill(&format!("{name}: нет ключа или программы"));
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
        self.voice_timer.start(TimerMode::Repeated, Duration::from_millis(80), || with_app(|a| a.voice_tick()));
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
            self.mascot_apply(2, loud);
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
            let res = if voice::is_silent(&samples) { Ok(String::new()) } else { voice::transcribe(&cfg, &samples) };
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.voice_done(id, res)));
        });
    }

    fn voice_done(&mut self, id: u64, res: Result<String, String>) {
        self.ear_busy = None;
        let Some(v) = self.voice.take() else { return };
        if v.id != id {
            self.voice = Some(v);
            return;
        }
        self.voice_timer.stop();
        let ui = self.ui();
        ui.set_recording(false);
        ui.set_transcribing(false);
        // the right Shift held without a word (selecting with the mouse): nothing to say about it
        if v.command && matches!(&res, Ok(t) if t.trim().is_empty()) {
            return self.hide_pill();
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
        self.hide_pill();
        if v.command {
            if let Some(ear) = &mut self.ear {
                ear.learn_name();
            }
            if let Some((cmd, said, at)) = self.confirm.take() {
                if at.elapsed() < Duration::from_secs(20) {
                    if command::is_yes(&text) {
                        return self.do_cmd(cmd, &said, false, true);
                    }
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
        let text = if v.command { self.own_words(text) } else { text };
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
            }
        }
        if v.command && command::is_stop(&text) {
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
        let parsed = v.command.then(|| command::parse_all(&text)).flatten();
        if v.command {
            crate::logging::trace("");
            crate::logging::trace(&format!("ФРАЗА «{text}» → {}", parsed.as_ref().map_or("не готовая команда, к нейросети".into(), |c| format!("готовая: {c:?}"))));
        }
        match parsed {
            // a bare "следующий / пропусти" with nothing playing: likely the next question of a test or a
            // page — the AI looks at the screen instead of switching a track
            Some(_) if command::bare_next(&text) && !media::now().is_some_and(|n| n.playing) => return self.ask_to_act(text, false),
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
        self.show_pill(2, "Думаю…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        // what it knows about the user and the last minutes' talk go along, not into the history
        let memory = self.memory.for_prompt();
        let history = self.recent_turns();
        std::thread::spawn(move || {
            let req = Request { text: text.clone(), voice: true, ..Default::default() };
            let ask = Request { text: if memory.is_empty() { text.clone() } else { format!("{memory}\n{text}") }, history, ..req.clone() };
            let reply = llm::ask(&cfg, &ask, &|_| {}, &|| false);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.card_done(id, text, req, reply)));
        });
    }

    /// "Реши это", "какой тут ответ": a picture of the screen (where the mouse is) and the request go
    /// to the chosen AI; the answer comes on the card, its first line being the answer itself.
    fn screen_task(&mut self, text: String) {
        self.live_heard = Some((text.clone(), Instant::now()));
        self.live(0, "Смотрю на экран…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        let memory = self.memory.for_prompt();
        std::thread::spawn(move || {
            let t = Instant::now();
            let shot = native::capture_cursor_monitor().and_then(|(w, h, rgba)| clip::encode_rgba_fit(w, h, rgba, 1600)).map(|s| s.0);
            let Some(b64) = shot else {
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.live(2, "Не получилось снять экран")));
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.card_done(id, text, req, reply)));
        });
    }

    /// "Реши это", "реши весь тест": solved and ticked on the screen (`study`), the card tells how it goes.
    fn study(&mut self, text: String, mode: study::Mode) {
        self.live_heard = Some((text.clone(), Instant::now()));
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let ui = |u: study::Ui| {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| match u {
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.study_done(text, out)));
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

    fn card_button(&mut self, yes: bool) {
        match std::mem::replace(&mut self.card_buttons, CardButtons::None) {
            CardButtons::Pause if yes => {
                study::resume();
            }
            CardButtons::Pause => {
                study::stop();
                self.live(1, "Остановил решение");
            }
            CardButtons::Do(cmd, said) if yes => {
                self.confirm = None;
                self.do_cmd(cmd, &said, false, true);
            }
            CardButtons::Do(cmd, _) => {
                self.confirm = None;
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
                    Some((_, p)) if whole => format!("Тест решён. Проверь: {p}"),
                    _ if whole => text.lines().find(|l| l.starts_with("Осталось нажать")).map_or("Тест решён ✓".to_string(), |l| format!("Тест решён. {l}")),
                    _ => text.clone(),
                };
                self.live(if whole { 1 } else { 3 }, &short);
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
                self.card_with_buttons(3, &format!("Тест решён.{problems}"), &format!("{} ✓", name), "Не отправлять", CardButtons::Do(cmd, said));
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
        // a step went wrong and said so: the chain stops there, no second message about it
        if state == 2 && screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst) {
            self.chain_id += 1;
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        let heard = self.heard().unwrap_or_default();
        crate::logging::trace(&format!("  карточка [{}]: {}", ["работает", "готово", "проблема", "ответ"].get(state as usize).unwrap_or(&"?"), text.replace('\n', " / ")));
        self.last_card = (text.to_string(), state, heard.clone());
        self.put_card(state, text, &heard);
        if state == 0 {
            // long work: the card says it is still going, so that silence is not taken for a hang
            self.card_id += 1;
            let (card, base) = (self.card_id, text.to_string());
            for (secs, more) in [(5u64, "ещё думаю"), (12, "долго, но работаю"), (30, "почти… задача непростая")] {
                let base = base.clone();
                Timer::single_shot(Duration::from_secs(secs), move || {
                    with_app(|a| {
                        if a.card_id == card && a.last_card.1 == 0 && a.voice.is_none() {
                            let heard = a.last_card.2.clone();
                            a.put_card(0, &format!("{base} · {more} ({secs} с)"), &heard);
                        }
                    })
                });
            }
            return;
        }
        self.card_timer(match state {
            1 => 3,
            2 => 8,
            _ if text.chars().count() <= 90 => 12,
            _ => 25,
        });
    }

    fn put_card(&mut self, state: i32, text: &str, heard: &str) {
        self.card_buttons = CardButtons::None;
        // a drawing or the numbers are the answer themselves: no card over them saying "done"
        if state == 1 && !self.card_pinned && (!self.ink.is_empty() || self.labels.is_some()) {
            if let Some(p) = &self.pill {
                let _ = p.hide();
            }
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
        // one mascot on the screen: it is on the card now
        self.mascot_apply(0, 0.0);
        self.guide_sync();
        self.esc_sync();
    }

    /// Ask the chosen AI which action the phrase means; when it is none, it is a question.
    /// `unaddressed`: said without the name, maybe not to us at all.
    fn ask_to_act(&mut self, text: String, unaddressed: bool) {
        // whatever chain was under way is over: a new request
        self.chain_id += 1;
        screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
        self.show_pill(2, "Думаю…");
        let (id, cfg) = (self.voice_id, self.cfg.clone());
        let before = self.before();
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
            let prompt = command::ai_prompt(&text, before.as_ref().map(|(a, d)| (a.as_str(), d.as_str())), unaddressed, &context, &scr);
            crate::logging::trace(&format!("  окно «{title}» ({exe}), элементов {}, поле: «{focused}», промпт {} знаков", elems.len(), prompt.chars().count()));
            let reply = llm::ask_agent(&cfg, prompt, Vec::new()).map(|text| llm::Reply { text, fallback: None });
            let mut cmds = reply.as_ref().ok().and_then(|r| command::from_ai_all(&r.text, &elems));
            if let Some(c) = cmds.as_mut() {
                command::steam_in_app(c, &text);
            }
            crate::logging::trace(&format!("  → {}", cmds.as_ref().map_or("не разобрал ответ — уходит вопросом".into(), |c| format!("{c:?}"))));
            // which actions were chosen (not the words): enough to see why something went wrong
            if let Some(c) = &cmds {
                let kinds: Vec<String> = c.iter().map(|c| format!("{c:?}").split(['(', ' ', '{']).next().unwrap_or("").to_string()).collect();
                log_err(&format!("agent chose: {}", kinds.join(", ")));
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    // a new recording started meanwhile: this one is outdated
                    if a.voice.is_some() || a.voice_id != id {
                        return;
                    }
                    a.hide_pill();
                    match reply {
                        Ok(r) => match cmds {
                            Some(cmds) if matches!(cmds.as_slice(), [command::Cmd::Ignore]) => {
                                // talk in the room: no card about it
                                if unaddressed {
                                    a.live_heard = None;
                                }
                            }
                            Some(cmds) => {
                                let talk = matches!(cmds.as_slice(), [command::Cmd::Ask(_)] | [command::Cmd::Confirm(..)] | [command::Cmd::Say(_)]);
                                if let Some(say) = command::ai_say(&r.text).filter(|_| !talk) {
                                    a.live(0, &say);
                                }
                                a.run_voice(cmds, &text, false)
                            }
                            // it meant to do something we cannot: said so, never answered as if it were done
                            None if command::is_unknown_action(&r.text) => {
                                a.acted(&text, "не понял, как это сделать; ничего не сделано");
                                a.live(2, "Не понял, как это сделать. Скажи иначе или по шагам")
                            }
                            None => a.card_question(text),
                        },
                        Err(e) => a.flash_pill(&e),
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
            c => c,
        };
        if !matches!(cmd, Cmd::Ask(_)) {
            self.asked = None;
        }
        if !confirmed {
            if let Some(q) = command::confirm_question(&cmd) {
                return self.ask_confirm(cmd, said, &q);
            }
            // Claude Code works by itself, with files: asked first, unless switched off in the settings
            if matches!(cmd, Cmd::Task(_)) && !self.cfg.task_no_ask && llm::claude_exe().is_some() {
                return self.ask_confirm(cmd, said, "Отдать задачу Claude? Он сам создаст и изменит файлы");
            }
        }
        match cmd {
            Cmd::Ignore => {}
            Cmd::Switch(p, m) => {
                self.switch_by_voice(p, m);
                self.acted(said, "сменили нейросеть");
            }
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
            Cmd::Timer { secs, label } => self.start_timer(secs, label),
            Cmd::TimerCancel => {
                let n = self.timers.len();
                self.timers.clear();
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
                self.flash_pill(&text);
            }
            Cmd::Click { target, how } => self.click_by_name(target, how, said),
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
            Cmd::InkClear if self.ink.is_empty() && command::normalize(said).starts_with("сотри") => {
                return self.do_cmd(Cmd::Erase(true), said, false, true);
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
            Cmd::TypeInto { field, text } => self.type_into(field, text),
            Cmd::CloseTab(name) => {
                let word = command::site_word(&name).unwrap_or_else(|| name.clone());
                self.show_pill(2, "Ищу вкладку…");
                let (id, said) = (self.voice_id, said.to_string());
                std::thread::spawn(move || {
                    let res = command::close_tab(&word);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| {
                            if a.voice.is_some() || a.voice_id != id {
                                return;
                            }
                            match res {
                                Ok(t) => {
                                    a.flash_pill(&t);
                                    a.acted(&said, &t);
                                }
                                Err(t) => a.flash_pill(&t),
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
            Cmd::Confirm(_, cmds) => self.run_voice(cmds, said, false),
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
            Cmd::Play(q) if wintext::title(screen::foreground()).to_lowercase().contains("soundcloud") => self.do_cmd(Cmd::PlaySc(q), said, from_list, confirmed),
            Cmd::Like => self.like(said),
            // "включи": done off the window's thread, and only "играю" when it really plays
            Cmd::Media(media::Act::Play) => {
                self.live(0, "Включаю…");
                let said = said.to_string();
                let cfg = self.cfg.clone();
                std::thread::spawn(move || {
                    let res = command::play_now().or_else(|e| play_by_eye(&cfg).ok_or(e));
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| match res {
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
                    with_app(|a| {
                        a.hide_labels();
                        let risky = screen::is_risky(&e.name);
                        a.do_cmd(Cmd::ClickAt { x: e.x, y: e.y, name: e.name, how: 0, risky }, &said, false, false);
                    })
                });
            }
            cmd => match {
                // the volume before, for "верни как было"
                if let Cmd::Volume { set, by } = &cmd {
                    if set.is_some() || *by != 0 {
                        if let Some(v) = system::volume() {
                            self.undo = Some((Change::Volume(v), Instant::now()));
                        }
                    }
                }
                command::run(&cmd)
            } {
                Ok(note) => {
                    match &cmd {
                        Cmd::Type(t) | Cmd::TypeAt { text: t, .. } => {
                            self.last_typed = Some((t.chars().count(), Instant::now()));
                            self.undo = Some((Change::Typed(t.chars().count()), Instant::now()));
                        }
                        _ => {}
                    }
                    self.flash_pill(&note);
                    // what exactly was done matters for a correction
                    self.acted(said, &format!("{note} ({cmd:?})"));
                }
                Err(_) if from_list && matches!(cmd, Cmd::Open(_)) => self.ask_to_act(said.to_string(), false),
                Err(note) => self.flash_pill(&note),
            },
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
                with_app(|a| {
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
            let session = claudewatch::new_id();
            match command::open_claude_in(&p, &session) {
                Ok(()) => {
                    done.push("Claude Code");
                    self.task_begin(session, &format!("проект «{}»", p.title));
                }
                Err(e) => errors.push(e),
            }
        }
        let note = if done.is_empty() { errors.join("; ") } else { format!("«{}»: открываю {}", p.title, done.join(" и ")) };
        self.flash_pill(&note);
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
        self.hide_pill();
        let ui = self.ui();
        ui.set_recording(false);
        ui.set_transcribing(false);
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
                shots: 0,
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
            self.mascot_wake();
            return self.esc_sync();
        }
        if phase == 2 {
            let heard = self.heard().unwrap_or_default();
            let state = if message.ends_with('…') { 0 } else if is_problem(message) { 2 } else { 1 };
            return self.put_card(state, message, &heard);
        }
        if self.pill.is_none() {
            match VoicePill::new() {
                Ok(p) => {
                    p.on_dismiss(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(|a| a.hide_pill()));
                    });
                    p.on_act(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(|a| a.card_button(true)));
                    });
                    p.on_stop(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(|a| a.card_button(false)));
                    });
                    p.on_open_chat(|| {
                        let _ = slint::invoke_from_event_loop(|| with_app(|a| a.card_to_chat()));
                    });
                    // moved at once: a delayed move would add up the same shift twice
                    p.on_drag(|dx, dy| with_app(|a| a.card_drag(dx, dy)));
                    p.on_dropped(|| with_app(|a| a.memory.save()));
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
                with_app(|a| {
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
                with_app(|a| {
                    if a.voice.is_some() || a.voice_id != voice || a.card_id != card || a.card_pinned {
                        return;
                    }
                    if a.pill.as_ref().is_some_and(|p| p.get_hovered()) {
                        return wait(card, voice, 2);
                    }
                    a.live_heard = None;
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
            && (self.voice.as_ref().is_some_and(|v| v.popup) || !self.ink.is_empty() || self.labels.is_some() || (self.visible && self.overlay_view) || self.card_visible());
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

    fn esc_step(&mut self) {
        if self.voice.is_some() {
            self.voice_cancel();
        } else if self.labels.is_some() || !self.ink.is_empty() {
            self.hide_labels();
            self.ink.clear();
            self.mark_at = None;
            self.ink_show();
        } else if self.visible && self.overlay_view {
            self.hide_window();
        } else if self.card_visible() {
            self.card_pinned = false;
            self.live_heard = None;
            self.hide_pill();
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
                native::set_no_activate(h, true);
                native::set_window_rect(h, x, y, w, ht);
            }
            // just shown for the first time: Windows has no window for it yet
            None => Timer::single_shot(Duration::from_millis(30), || with_app(|a| a.place_pill())),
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
        // by the name without a recorded name: record it first, the switch goes on after that
        if name && wake::Profile::load(&config::data_dir()).is_none() {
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
        if let Err(e) = command::watch(|k| with_app(|a| a.command_key(k))) {
            log_err(&format!("right shift: {e}"));
        }
        if !self.game_timer.running() {
            self.game_timer.start(TimerMode::Repeated, Duration::from_secs(2), || with_app(|a| a.game_check()));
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
        match (&self.ear, profile) {
            (None, Some(p)) => {
                self.ear_start(EarState::Waiting(p));
            }
            (Some(Ear { state: EarState::Waiting(_) | EarState::Request(..), .. }), None) => self.ear_off_quiet(),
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
            with_app(|a| {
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
        Timer::single_shot(Duration::from_millis(60), move || with_app(|a| a.ui().global::<Guide>().set_flash(name.into())));
        Timer::single_shot(Duration::from_millis(2600), move || {
            with_app(|a| {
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

    /// The window goes back to the size it had before the settings or the history.
    fn shrink_back(&mut self) {
        if let Some(r) = self.pre_settings.take() {
            self.apply_rect(r);
            self.watched = None;
        }
    }

    // ---- the very first start: who answers, then the mascot ----

    fn setup_start(&mut self) {
        self.open_chat();
        self.fill_settings();
        self.grow_for_panel();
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
        self.shrink_back();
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
        self.grow_for_panel();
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
        self.shrink_back();
        ui.set_api_key("".into());
        self.smart_explain = false;
        ui.set_smart_explain(false);
        ui.set_has_key(self.cfg.has_key());
        self.refresh_hints();
        if self.composer.is_some() {
            self.focus_input_soon();
        }
    }

    /// A small window grows for the settings and the history: upwards when it sits in the lower half of the
    /// screen, so its bottom edge stays where it was.
    fn grow_for_panel(&mut self) {
        if self.pre_settings.is_some() || self.overlay_view {
            return;
        }
        let cur = self.window_rect();
        if cur.w == 0 || cur.h == 0 {
            return;
        }
        let scale = self.ui().window().scale_factor();
        let wa = native::work_area(self.hwnd());
        let w = cur.w.max((PANEL_SIZE.0 * scale) as u32);
        let h = cur.h.max((PANEL_SIZE.1 * scale) as u32);
        if (w, h) == (cur.w, cur.h) {
            return;
        }
        let x = if cur.x + cur.w as i32 / 2 > wa.0 + wa.2 / 2 { cur.x + cur.w as i32 - w as i32 } else { cur.x };
        let y = if cur.y + cur.h as i32 / 2 > wa.1 + wa.3 / 2 { cur.y + cur.h as i32 - h as i32 } else { cur.y };
        self.pre_settings = Some(cur);
        self.apply_rect(clamp_rect(Rect { x, y, w, h }, wa));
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
            Timer::single_shot(Duration::from_millis(500), || with_app(|a| a.fill_stt()));
        }
    }

    fn stt_get(&mut self) {
        if matches!(local_stt::get::state(), local_stt::get::State::Loading { .. }) {
            local_stt::get::stop();
        } else {
            local_stt::get::start();
        }
        Timer::single_shot(Duration::from_millis(100), || with_app(|a| a.fill_stt()));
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
            with_app(|a| {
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
                with_app(|a| {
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
                with_app(|a| {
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
                with_app(|a| {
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
                Err(e) => with_app(|a| {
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

/// The regular window size; debug builds can try others (NORTEX_SIZE=420x560) for screenshots.
fn normal_size() -> (f32, f32) {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("NORTEX_SIZE") {
        if let Some((w, h)) = s.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.trim().parse::<f32>(), h.trim().parse::<f32>()) {
                return (w, h);
            }
        }
    }
    NORMAL_SIZE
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.files_dropped(path)));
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
        recent_ids: Vec::new(),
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
        watched: None,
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
        pre_settings: None,
        had_focus: false,
        voice: None,
        voice_id: 0,
        card_id: 0,
        ear: None,
        ear_timer: Timer::default(),
        game_timer: Timer::default(),
        ear_dot: None,
        mascot_seen: Instant::now(),
        mascot_timer: Timer::default(),
        ink_guide: false,
        ink_fresh: false,
        last_action: None,
        last_typed: None,
        refreshing: false,
        confirm: None,
        card_buttons: CardButtons::None,
        ear_busy: None,
        chain_id: 0,
        chain_list: false,
        chain_paused: None,
        correcting: None,
        last_cmds: Vec::new(),
        last_cmds_at: None,
        timers: Vec::new(),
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
        ink_seq: 0,
        mark_at: None,
        task_watch: None,
        task_win: None,
        task_timer: Timer::default(),
        task_lines: Vec::new(),
        task_state: (0, String::new()),
        task_quiet: None,
        task_bg: None,
        task_files: Vec::new(),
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
    ui.on_submit(|text| with_app(|a| a.submit(text.to_string())));
    ui.on_stop(|| with_app(|a| a.stop()));
    ui.on_next_clicked(|q| with_app(|a| a.ask_next(q.to_string())));
    ui.on_translate_answer(|| with_app(|a| a.translate_answer()));
    ui.on_retry(|| with_app(|a| a.retry()));
    ui.on_copy_turn(|i| with_app(|a| a.copy_turn(i.max(0) as usize)));
    ui.on_rate_answer(|i, v| with_app(|a| a.rate_answer(i.max(0) as usize, v.signum() as i8)));
    ui.on_toggle_more(|i| with_app(|a| a.toggle_more(i.max(0) as usize)));
    ui.on_model_row_picked(|i| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.model_row_picked(i.max(0) as usize)));
    });
    ui.on_recent_picked(|i| {
        with_app(|a| {
            let id = a.recent_ids.get(i.max(0) as usize).copied();
            a.history_go_on(id)
        })
    });
    ui.on_notice_agreed(|| with_app(|a| a.notice_answer(true)));
    ui.on_notice_declined(|| with_app(|a| a.notice_answer(false)));
    ui.on_history_search(|| with_app(|a| a.refresh_history()));
    ui.on_history_go_on(|| with_app(|a| a.history_go_on(a.hist_sel)));
    ui.on_history_copy(|| with_app(|a| a.history_copy()));
    ui.on_history_delete(|| with_app(|a| a.history_delete()));
    ui.on_settings_ask(|t| with_app(|a| a.settings_ask(&t)));
    ui.on_news_try(|go| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.news_try(&go)));
    });
    ui.on_setup_next(|| with_app(|a| a.setup_next()));
    ui.on_ov_visible_changed(|v| with_app(|a| a.set_overlay_visible(v)));
    ui.on_copy_code(|t| clip::set_text(&t));
    ui.on_toggle_sources(|i| with_app(|a| a.toggle_sources(i.max(0) as usize)));
    ui.on_web_toggle(|| with_app(|a| a.toggle_web()));
    ui.on_open_source(|url| {
        let url = url.to_string();
        if url.starts_with("https://") || url.starts_with("http://") {
            native::open_url(&url);
        }
    });
    ui.on_turn_action(|s| with_app(|a| a.turn_action(&s)));
    ui.on_mic_clicked(|| with_app(|a| a.mic_clicked()));
    ui.on_attach_pick(|folder| with_app(|a| a.attach_pick(folder)));
    ui.on_remove_file(|i| with_app(|a| a.remove_file(i.max(0) as usize)));
    ui.on_paste_image(|| {
        let mut handled = false;
        with_app(|a| handled = a.paste_image());
        handled
    });
    ui.on_remove_image(|i| with_app(|a| a.remove_image(i.max(0) as usize)));
    ui.on_toggle_history(|| with_app(|a| a.toggle_history()));
    ui.on_new_chat(|| with_app(|a| a.new_chat_clicked()));
    ui.on_history_selected(|i| with_app(|a| a.history_show(i.max(0) as usize)));
    ui.on_clear_history(|| with_app(|a| a.clear_history()));
    ui.on_toggle_settings(|| with_app(|a| a.toggle_settings()));
    ui.on_mode_picked(|i| with_app(|a| a.pick_mode(i)));
    ui.on_mode_save_own(|| with_app(|a| a.save_own_mode()));
    ui.on_toggle_pin(|| {
        with_app(|a| {
            a.pinned = !a.pinned;
            a.ui().set_pinned(a.pinned);
        })
    });
    ui.on_hide_window(|| {
        with_app(|a| {
            if a.voice.is_some() || a.busy {
                return a.close_pressed();
            }
            a.hide_window();
        })
    });
    ui.on_escape_pressed(|| with_app(|a| a.close_pressed()));
    // Moving/resizing is done by following the cursor ourselves rather than via the native
    // modal loop, which swallows the mouse-up and leaves the toolkit's buttons unresponsive.
    ui.on_drag_start(|| with_app(|a| a.drag_start(false)));
    ui.on_drag_move(|| with_app(|a| a.drag_move()));
    ui.on_resize_start(|| with_app(|a| a.drag_start(true)));
    ui.on_resize_move(|| with_app(|a| a.drag_move()));
    // settings
    ui.on_provider_picked(|i| with_app(|a| a.provider_picked(i.max(0) as usize)));
    ui.on_key_edited(|_| with_app(|a| a.key_edited()));
    ui.on_key_done(|| with_app(|a| a.key_done()));
    ui.on_open_key_link(|| {
        with_app(|a| {
            native::open_url(match a.cfg.provider() {
                Provider::Groq => "https://console.groq.com/keys",
                _ => "https://aistudio.google.com/app/apikey",
            })
        })
    });
    ui.on_model_picked(|| with_app(|a| a.model_picked()));
    ui.on_custom_url_done(|| with_app(|a| a.custom_url_done()));
    ui.on_custom_model_picked(|| with_app(|a| a.custom_model_picked()));
    ui.on_cli_model_picked(|i| {
        with_app(|a| {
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
    ui.on_auto_switch_changed(|| with_app(|a| a.auto_switch_changed()));
    ui.on_key_mode_picked(|smart| with_app(|a| a.set_key_mode(smart)));
    ui.on_explain_done(|| {
        with_app(|a| {
            a.smart_explain = false;
            a.ui().set_smart_explain(false);
        })
    });
    ui.on_hotkey_key(|i, t, c, al, s, m| with_app(|a| a.hotkey_key(i.max(0) as usize, &t, c, al, s, m)));
    ui.on_hotkey_cancelled({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_focus_root();
            }
        }
    });
    ui.on_reset_hotkeys(|| with_app(|a| a.reset_hotkeys()));
    ui.on_stt_get(|| with_app(|a| a.stt_get()));
    ui.on_voice_modes_changed(|| {
        let _ = slint::invoke_from_event_loop(|| with_app(|a| a.voice_modes_changed()));
    });
    ui.on_wake_record(|| with_app(|a| a.wake_setup_open()));
    ui.on_mascot_picked(|k| {
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|a| {
                a.cfg.mascot = Some(k.clamp(0, 7) as u8);
                a.save_now();
            })
        });
    });
    ui.on_memory_add(|t| {
        with_app(|a| {
            a.memory.remember(&t);
            a.ui().set_memory_new("".into());
            a.fill_memory_ui();
        })
    });
    ui.on_memory_edit(|k, i, t| {
        let t = t.to_string();
        // the list is rebuilt after the edit: not from inside the field's own callback
        let _ = slint::invoke_from_event_loop(move || with_app(|a| {
            a.memory.edit(k, i, &t);
            a.fill_memory_ui();
        }));
    });
    ui.on_memory_delete(|k, i| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| {
            a.memory.delete(k, i);
            a.fill_memory_ui();
        }));
    });
    ui.on_memory_clear(|| with_app(|a| {
        a.memory.clear_everything();
        a.fill_memory_ui();
    }));
    // deferred: the key field also loses its focus while the app itself redraws the rows
    ui.on_hotkey_capture(|on| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.hotkey_capture(on)));
    });
    ui.on_style_picked(|i| with_app(|a| a.style_picked(i.max(0) as usize)));
    ui.on_prompt_saved(|| with_app(|a| a.prompt_saved()));
    ui.on_theme_picked(|i| with_app(|a| a.theme_picked(i.max(0) as usize)));
    ui.on_accent_picked(|name| with_app(|a| a.pick_accent(&name)));
    ui.on_custom_color_picked(|c| with_app(|a| a.custom_color_picked(c)));
    ui.on_custom_text_edited(|t| with_app(|a| a.custom_text_edited(&t)));
    ui.on_opacity_changed(|v| with_app(|a| a.set_opacity(v)));
    ui.on_text_scale_changed(|i| with_app(|a| a.set_text_scale_index(i.max(0) as usize)));
    ui.on_overlay_changed(|| with_app(|a| a.overlay_changed()));
    ui.on_setting_changed(|| with_app(|a| a.setting_changed()));
    ui.on_check_updates(|| with_app(|a| a.check_updates()));
    ui.on_toggle_lang(|| with_app(|a| a.toggle_language()));
    ui.on_exit_app(|| {
        with_app(|a| a.close_settings());
        let _ = slint::quit_event_loop();
    });
    ui.on_uninstall_ask(|| with_app(|a| a.uninstall_ask()));
    ui.on_uninstall_cancel(|| with_app(|a| a.uninstall_cancel()));
    ui.on_uninstall_confirm(|| with_app(|a| a.uninstall_confirmed()));
    ui.window().on_close_requested(|| {
        with_app(|a| {
            if a.ui().get_settings_open() {
                a.close_settings();
            }
            a.visible = false;
            a.watched = None;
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
            Timer::single_shot(Duration::from_millis(1500), move || with_app(|a| a.flash_pill(&text)));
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
    let tray_image = image::load_from_memory(include_bytes!("../ui/icon.png"))
        .map(|i| image::imageops::resize(&i.to_rgba8(), 32, 32, image::imageops::FilterType::Lanczos3))
        .expect("embedded icon decodes");
    let tray = tray_icon::Icon::from_rgba(tray_image.into_raw(), 32, 32)
        .map_err(|e| e.to_string())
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
    }
    let (open_id, settings_id, quit_id) = (open_item.id().clone(), settings_item.id().clone(), quit_item.id().clone());

    // Hotkey and tray events arrive on the UI thread through the Win32 message loop; forward each
    // one to the Slint event loop instead of polling, so the idle app does not wake up at all.
    GlobalHotKeyEvent::set_event_handler(Some(|ev: GlobalHotKeyEvent| {
        let id = ev.id;
        let pressed = ev.state == HotKeyState::Pressed;
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|a| {
                if let Some(&slot) = a.hot_ids.get(&id) {
                    a.on_hotkey(slot, pressed);
                }
            })
        });
    }));
    // once the windows are up
    Timer::single_shot(Duration::from_millis(1500), || with_app(|a| a.apply_voice_modes()));
    TrayIconEvent::set_event_handler(Some(|ev: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.tray_open()));
        }
    }));
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if ev.id == open_id {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.tray_open()));
        } else if ev.id == settings_id {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.tray_settings()));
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
                            with_app(|a| {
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

    slint::run_event_loop_until_quit().expect("event loop");
    llm::claude_spare_stop();
}

#[cfg(test)]
mod tests {
    use super::short_title;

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
}

impl Ear {
    fn learn_name(&mut self) {
        let Some(f) = self.heard_name.take() else { return };
        if let EarState::Waiting(p) | EarState::Request(p, _) = &mut self.state {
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
    Waiting(wake::Profile),
    /// the name was heard: the next phrase is the request
    Request(wake::Profile, Instant),
    /// every phrase counts, no name needed (the right Shift tapped once)
    Open,
}

impl App {
    fn ear_toggle(&mut self) {
        let name_on = self.cfg.voice_name;
        match self.ear.as_ref().map(|e| matches!(e.state, EarState::Open)) {
            // open listening off: back to waiting for the name, when that way is on
            Some(true) => match wake::Profile::load(&config::data_dir()).filter(|_| name_on) {
                Some(p) => {
                    if let Some(ear) = self.ear.as_mut() {
                        ear.state = EarState::Waiting(p.clone());
                        ear.follow = None;
                    }
                    self.flash_pill(&format!("Слушаю только после «{}»", p.name));
                }
                None => self.ear_off(),
            },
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
        self.mascot_hide();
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
                self.ear = Some(Ear { rec: Some(rec), cut: wake::Segmenter::new(), state, follow: None, heard_name: None, mic_busy: false, ticks: 0, name_at: None });
                if let Some(t) = &self.tray {
                    let _ = t.set_tooltip(Some(i18n::tr("Nortex Assist · слушаю")));
                }
                self.ear_timer.start(TimerMode::Repeated, Duration::from_millis(100), || with_app(|a| a.ear_tick()));
                // no speech model yet: once a run, say where to get it
                static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if local_stt::library() && !local_stt::available_now() && !TOLD.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    self.flash_pill("Слушаю. Для быстрого распознавания без интернета скачай модель: настройки → Помощник.");
                }
                true
            }
            Err(e) => {
                self.flash_pill(&e);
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
            w.on_record(|name| with_app(|a| a.wake_record(&name)));
            w.on_cancel(|| {
                let _ = slint::invoke_from_event_loop(|| with_app(|a| a.wake_setup_close()));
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
                self.mascot_hide();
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
                        Err(e) => log_err(&format!("microphone after the game: {e}")),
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
        if ear.ticks % 20 == 1 {
            let now = voice::mic_busy_elsewhere();
            if now != ear.mic_busy {
                log_err(if now { "wake: the microphone is used by another program, pausing" } else { "wake: the microphone is free again" });
            }
            ear.mic_busy = now;
        }
        let recognizing = self.ear_busy.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        if busy || ear.mic_busy || command::GAMING.load(std::sync::atomic::Ordering::SeqCst) {
            ear.cut = wake::Segmenter::new();
            return self.mascot_apply(if recognizing { 3 } else { 0 }, 0.0);
        }
        // a pause of 0.6 s ends a phrase said to the assistant (0.2 s while waiting for the name)
        ear.cut.pause = if matches!(ear.state, EarState::Request(..) | EarState::Open) { 60 } else { 20 };
        let phrases = ear.cut.feed(&sound);
        let open = matches!(ear.state, EarState::Open);
        let listening = matches!(ear.state, EarState::Request(..)) || ear.follow.is_some_and(|(until, left)| left > 0 && Instant::now() < until);
        let speaking = ear.cut.speaking();
        let state = if (open || listening) && speaking {
            2
        } else if recognizing {
            3
        } else if open {
            1
        } else if listening {
            2
        } else {
            0
        };
        // how loud: the ring around the "N" breathes with the voice
        let level = if sound.is_empty() { 0.0 } else { ((sound.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / sound.len() as f64).sqrt() / 3000.0).min(1.0) as f32 };
        let named = matches!(ear.state, EarState::Request(..));
        if named || (state == 2 && speaking) {
            self.mascot_seen = Instant::now();
        }
        let level = if speaking { level } else { 0.0 };
        if matches!(ear.state, EarState::Learning { .. }) {
            if let Some(w) = &self.wake_setup {
                w.set_level(level);
            }
        } else {
            self.mascot_apply(state, level);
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

    fn ear_phrase(&mut self, sound: Vec<i16>) {
        // "да" is short: too short for the usual "is it speech" check
        let confirming = self.confirm.is_some();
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
            EarState::Learning { name, got } => {
                let f = wake::features(&sound);
                // a cough or a click: too short or too long for a name
                if !(20..=200).contains(&f.len()) {
                    return;
                }
                got.push(f);
                let (name, count) = (name.clone(), got.len());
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
                ear.state = EarState::Waiting(profile);
                // the name recorded: listening by the name is on from now on
                self.cfg.voice_name = true;
                self.save_now();
                self.wake_setup_close();
                if self.ui().get_settings_open() {
                    self.fill_voice_ui();
                }
                self.flash_pill(&format!("Готово. Скажи «{name}» и говори"));
            }
            EarState::Waiting(p) => {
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
                        ear.state = EarState::Waiting(p);
                        return self.voice_from_ear(rest);
                    }
                    ear.state = EarState::Request(p, Instant::now());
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
                    let secs = sound.len() as f32 / voice::RATE as f32;
                    let Some(p) = wake::Profile::load(&config::data_dir()) else {
                        crate::logging::trace(&format!("пропущено {secs:.1} с звука: играет звук, имя не записано"));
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

    fn card_drag(&mut self, dx: f32, dy: f32) {
        let Some(p) = &self.pill else { return };
        let Some(h) = hwnd_of(p.window()) else { return };
        let Some((x, y, w, ht)) = native::window_rect(h) else { return };
        let scale = p.window().scale_factor();
        let (x, y) = (x + (dx * scale) as i32, y + (dy * scale) as i32);
        native::set_window_rect(h, x, y, w, ht);
        self.memory.look.card_xy = Some((x, y));
    }

    /// The mascot by the pointer: shown only while it hears the user or works the words out.
    fn mascot_show(&mut self) {
        if self.ear_dot.is_none() {
            let Ok(d) = EarDot::new() else { return log_err("mascot window") };
            d.global::<Theme>().set_dark(self.dark);
            self.ear_dot = Some(d);
        }
        self.dot_look();
        let Some(d) = &self.ear_dot else { return };
        if !d.window().is_visible() {
            // at the pointer from the first moment: Windows has no window to move yet
            let (cx, cy) = native::cursor_pos();
            let m = (16.0 * d.window().scale_factor()) as i32;
            d.window().set_position(slint::PhysicalPosition::new(cx + m, cy + m));
            let _ = d.show();
            // the pointer is followed only while there is something to show
            self.mascot_timer.start(TimerMode::Repeated, Duration::from_millis(33), || with_app(|a| a.mascot_follow()));
        }
        self.place_ear_dot();
    }

    fn mascot_hide(&mut self) {
        self.mascot_timer.stop();
        if let Some(d) = self.ear_dot.as_ref().filter(|d| d.window().is_visible()) {
            let _ = d.hide();
        }
    }

    fn mascot_follow(&mut self) {
        let busy = self.ear_busy.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        if self.voice.is_none() && !busy && self.mascot_seen.elapsed() > Duration::from_millis(700) {
            self.mascot_hide();
            return self.guide_sync();
        }
        self.place_ear_dot();
    }

    fn place_ear_dot(&mut self) {
        let Some(d) = self.ear_dot.as_ref().filter(|d| d.window().is_visible()) else { return };
        let Some(h) = hwnd_of(d.window()) else { return };
        // clicks go through it, and it never takes the focus
        native::set_click_through(h);
        let (cx, cy) = native::cursor_pos();
        let wa = native::work_area_at(cx, cy);
        let scale = d.window().scale_factor();
        let zoom = self.memory.look.dot_zoom.clamp(0.6, 3.0);
        let (w, ht) = (((34.0 * zoom + 66.0) * scale) as i32, ((34.0 * zoom + 14.0) * scale) as i32);
        let m = (16.0 * scale) as i32;
        let (x, y) = match self.memory.look.dot_place {
            // a place of its own, chosen by voice: a corner or an edge of the screen
            Some((px, py)) => {
                let x = match px {
                    -1 => wa.0 + m,
                    1 => wa.0 + wa.2 - w - m,
                    _ => wa.0 + (wa.2 - w) / 2,
                };
                let y = match py {
                    -1 => wa.1 + m,
                    0 => wa.1 + (wa.3 - ht) / 2,
                    _ => wa.1 + wa.3 - ht - m,
                };
                (x, y)
            }
            // by the pointer; on its other side near the edge of the screen
            None => {
                let x = if cx + m + w > wa.0 + wa.2 { cx - w - m / 2 } else { cx + m };
                let y = if cy + m + ht > wa.1 + wa.3 { cy - ht - m / 2 } else { cy + m };
                (x, y)
            }
        };
        native::set_window_rect(h, x, y, w as u32, ht as u32);
    }

    fn dot_look(&mut self) {
        let Some(d) = &self.ear_dot else { return };
        d.set_tint(parse_color(&self.memory.look.dot_color).unwrap_or(if self.dark { slint::Color::from_rgb_u8(169, 157, 255) } else { slint::Color::from_rgb_u8(107, 92, 240) }));
        d.set_zoom(self.memory.look.dot_zoom.clamp(0.6, 3.0));
        d.set_kind(self.cfg.mascot() as i32);
        d.set_quiet(self.cfg.overlay_mode);
    }

    /// What the mascot by the pointer shows now. `base`: 2 hears a phrase, 3 works the words out.
    fn mascot_apply(&mut self, base: i32, level: f32) {
        let recording = self.voice.as_ref().is_some_and(|v| v.popup && !v.transcribing);
        let transcribing = self.voice.as_ref().is_some_and(|v| v.popup && v.transcribing) || self.ear_busy.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        let state = if recording {
            2
        } else if transcribing {
            3
        } else {
            base
        };
        if state >= 2 {
            self.mascot_seen = Instant::now();
        }
        // a pause between two words does not make it blink; one mascot on the screen at a time
        let lingers = self.mascot_seen.elapsed() < Duration::from_millis(700);
        if !recording && !transcribing && (!lingers || self.card_visible()) {
            return self.mascot_hide();
        }
        self.mascot_show();
        self.guide_sync();
        if let Some(d) = &self.ear_dot {
            d.set_state(state.max(2));
            d.set_level(level);
        }
    }

    fn mascot_wake(&mut self) {
        if command::GAMING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.mascot_seen = Instant::now();
        self.mascot_show();
        self.guide_sync();
    }

    /// The mascot by a drawing stands there only while it is nowhere else.
    fn guide_sync(&self) {
        let Some(w) = &self.ink_win else { return };
        let elsewhere = self.card_visible() || self.ear_dot.as_ref().is_some_and(|d| d.window().is_visible());
        w.set_guide(self.ink_guide && !elsewhere && !self.cfg.overlay_mode);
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
            L::DotSize(k) => {
                look.dot_zoom = match k {
                    0 => 1.0,
                    1 => (look.dot_zoom * 1.3).min(3.0),
                    _ => (look.dot_zoom / 1.3).max(0.6),
                };
                "Значок теперь такой".to_string()
            }
            L::DotPlace(where_) => {
                look.dot_place = if where_.is_empty() { None } else { memory::place_of(&where_, look.dot_place.unwrap_or((0, 1))) };
                look.dot_xy = None;
                if where_.is_empty() { "Встал на место" } else { "Я здесь" }.to_string()
            }
            L::Reset => {
                *look = memory::Look::default();
                "Всё как по умолчанию".to_string()
            }
        };
        self.memory.save();
        self.acted(said, &format!("поменял вид: {note}"));
        // the mascot itself, for a look at what changed
        if ["Значок", "Я здесь", "Встал"].iter().any(|p| note.starts_with(p)) {
            self.mascot_wake();
        }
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
                with_app(|a| {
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
        self.acted(said, "делаю эту задачу в фоне (Claude Code), результат будет позже");
        self.task_bg = Some(said.to_string());
        self.task_files.clear();
        self.task_begin(session.clone(), task);
        std::thread::spawn(move || {
            let res = command::run_task(&task_text, &model, &session);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.task_finished(session, said_s, res)));
        });
    }

    /// The background task is over: its result on the card, its files remembered for "открой его".
    fn task_finished(&mut self, session: String, said: String, res: Result<String, String>) {
        let ours = self.task_watch.as_ref().is_some_and(|w| w.id == session);
        if ours {
            // the last lines of its record (the files it wrote) before the watch stops
            self.task_tick();
            self.task_watch = None;
            self.task_timer.stop();
            self.task_bg = None;
            if let Some(w) = &self.task_win {
                let _ = w.hide();
            }
            self.task_state.1.clear();
        }
        match res {
            Ok(text) => {
                let (words, mut made) = command::task_files(&text);
                if ours {
                    made.extend(self.task_files.drain(..));
                }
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
                self.voice_id += 1;
                self.live_heard = Some((said.clone(), Instant::now()));
                self.live(3, &format!("✓ Готово: {summary}{hint}"));
                let files: Vec<String> = made.iter().map(|p| p.display().to_string()).collect();
                self.acted(&said, &format!("задача сделана: {summary}. Файлы: {}", if files.is_empty() { "-".into() } else { files.join(" | ") }));
            }
            Err(e) => {
                self.voice_id += 1;
                self.live_heard = Some((said.clone(), Instant::now()));
                self.live(2, &format!("Задача не сделана: {e}"));
                self.acted(&said, &format!("задача не получилась: {e}"));
            }
        }
    }

    /// A phrase without the name: recognised quietly, and dropped unless it is meant for us.
    fn follow_up(&mut self, sound: Vec<i16>) {
        self.ear_busy = Some(Instant::now());
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let res = voice::transcribe(&cfg, &sound);
            if let Err(e) = &res {
                crate::logging::trace(&format!("не распознано за {} мс: {e}", t0.elapsed().as_millis()));
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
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
                    if a.voice.is_some() || a.ear.is_none() || text.trim().is_empty() {
                        return;
                    }
                    let text = a.own_words(text);
                    if a.chain_words(&text) {
                        return;
                    }
                    // not one of the ready commands: the AI tells a request from talk in the room
                    if command::parse(&text).is_none() && !command::is_screen_task(&text) && a.confirm.is_none() && a.label_number(&text).is_none() {
                        crate::logging::trace("");
                        crate::logging::trace(&format!("ФРАЗА без Shift «{text}» → к нейросети"));
                        a.live_heard = Some((text.clone(), Instant::now()));
                        // an answer to the assistant's own question is meant for it
                        let answering = a.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
                        // right after an action a phrase is likely a correction: the AI decides
                        let following = a.ear.as_ref().is_some_and(|e| e.follow.is_some_and(|(until, _)| Instant::now() < until));
                        if !answering && !following && !command::looks_addressed(&text) {
                            crate::logging::trace("  похоже на разговор, не на просьбу — пропущено без нейросети");
                            return;
                        }
                        return a.ask_to_act(text, !answering);
                    }
                    a.voice_id += 1;
                    let id = a.voice_id;
                    a.voice = Some(VoiceRun { rec: None, started: Instant::now(), popup: true, by_key: false, command: true, selection: Arc::default(), transcribing: true, id });
                    a.voice_done(id, Ok(text));
                })
            });
        });
    }

    /// The card again, as it was, in its new colour or place (or with a word, when there was none).
    fn reshow_card(&mut self, fallback: &str) {
        let (text, state, heard) = self.last_card.clone();
        if text.is_empty() || state == 0 {
            return self.live(1, fallback);
        }
        self.put_card(state, &text, &heard);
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
        self.ink_fresh = true;
        self.ink_show();
        // nobody keeps a drawing over the screen for long: it goes after five minutes
        self.ink_seq += 1;
        let seq = self.ink_seq;
        Timer::single_shot(Duration::from_secs(300), move || {
            with_app(|a| {
                if a.ink_seq == seq && !a.ink.is_empty() {
                    a.ink.clear();
                    a.mark_at = None;
                    a.ink_show();
                }
            })
        });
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
        self.ink_crosses();
        if self.ink.is_empty() {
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
        self.guide_sync();
        self.esc_sync();
    }

    /// A cross at the top right corner of each drawing; the one clicked takes its drawing away.
    fn ink_crosses(&mut self) {
        let Some(area) = self.ink_area else { return };
        let boxes: Vec<Option<(i32, i32, i32, i32)>> = self.ink.iter().map(|d| ink::drawing_box(d, &area)).collect();
        while self.ink_closes.len() > boxes.len() {
            if let Some(w) = self.ink_closes.pop() {
                let _ = w.hide();
            }
        }
        while self.ink_closes.len() < boxes.len() {
            let i = self.ink_closes.len();
            let Ok(w) = InkClose::new() else { return log_err("ink cross") };
            w.on_erase(move || {
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.ink_erase(i)));
            });
            self.ink_closes.push(w);
        }
        for (i, b) in boxes.into_iter().enumerate() {
            let w = &self.ink_closes[i];
            match b {
                Some(_) => {
                    let _ = w.show();
                }
                None => {
                    let _ = w.hide();
                }
            }
        }
        self.ink_cross_place(0);
    }

    fn ink_cross_place(&mut self, attempt: u32) {
        let Some(area) = self.ink_area else { return };
        let mut missing = false;
        for (i, w) in self.ink_closes.iter().enumerate() {
            let Some(b) = self.ink.get(i).and_then(|d| ink::drawing_box(d, &area)) else { continue };
            let Some(h) = hwnd_of(w.window()) else {
                missing = true;
                continue;
            };
            let side = (26.0 * w.window().scale_factor()) as i32;
            // just outside the top right corner, kept on the screen
            let x = (b.2 + 4).clamp(area.x, area.x + area.w as i32 - side);
            let y = (b.1 - side - 4).clamp(area.y, area.y + area.h as i32 - side);
            native::set_no_activate(h, true);
            native::set_window_rect(h, x, y, side as u32, side as u32);
        }
        if missing && attempt < 40 {
            Timer::single_shot(Duration::from_millis(25), move || with_app(|a| a.ink_cross_place(attempt + 1)));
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
                Timer::single_shot(Duration::from_millis(25), move || with_app(|a| a.ink_place(attempt + 1)));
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
        native::set_click_through(h);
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
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.point_found(id, found, hint, &said)));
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
            with_app(|a| {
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
            with_app(|a| {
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
                with_app(|a| {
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

    // ---------- Claude Code, told about ----------

    fn task_begin(&mut self, session: String, what: &str) {
        self.task_watch = Some(claudewatch::Watch::new(session));
        self.task_lines.clear();
        self.task_quiet = None;
        self.task_show(0, "запускается", &format!("Задача: {what}"));
        self.task_timer.start(TimerMode::Repeated, Duration::from_millis(900), || with_app(|a| a.task_tick()));
    }

    fn task_tick(&mut self) {
        let Some(w) = &mut self.task_watch else { return self.task_timer.stop() };
        let events = w.poll();
        let waiting = w.waiting_for_user().map(String::from);
        for e in events {
            self.task_quiet = None;
            match e {
                claudewatch::Event::Step(s) => {
                    self.task_lines.push(format!("→ {s}"));
                    self.task_state = (0, "работает".into());
                    // a background task: what Claude does now, on the card at the bottom
                    if self.task_bg.is_some() && self.voice.is_none() {
                        let heard = self.task_bg.clone().unwrap_or_default();
                        self.live_heard = Some((heard, Instant::now()));
                        self.live(0, &format!("Claude: {s}"));
                    }
                }
                claudewatch::Event::Says(t) => {
                    self.task_lines.push(t);
                    self.task_state = (0, "работает".into());
                }
                claudewatch::Event::Done(t) => {
                    if !t.is_empty() {
                        self.task_lines.push(t);
                    }
                    self.task_state = (2, "закончил · ждёт следующего".into());
                    self.task_quiet = Some(Instant::now());
                }
                claudewatch::Event::File(f) => self.task_files.push(f.into()),
            }
        }
        // in the background nobody is asked: a step without a result is just a long one
        if let Some(step) = waiting.filter(|_| self.task_bg.is_none()) {
            self.task_state = (1, "ждёт твоего разрешения".into());
            if self.task_lines.last().map(|l| !l.starts_with('⚠')).unwrap_or(true) {
                self.task_lines.push(format!("⚠ Разреши в окне Claude Code: {step}"));
            }
        }
        if self.task_lines.len() > 6 {
            let cut = self.task_lines.len() - 6;
            self.task_lines.drain(..cut);
        }
        let (state, status) = self.task_state.clone();
        if !status.is_empty() {
            let body = self.task_lines.join("\n");
            self.task_show(state, &status, &body);
        }
        // finished and quiet for a while: the card goes, the session is still listened to
        if self.task_quiet.is_some_and(|t| t.elapsed() > Duration::from_secs(25)) {
            if let Some(w) = &self.task_win {
                let _ = w.hide();
            }
            self.task_state.1.clear();
        }
    }

    fn task_show(&mut self, state: i32, status: &str, body: &str) {
        // a background task shows only its result, on the card
        if self.task_bg.is_some() {
            return;
        }
        if self.task_win.is_none() {
            match TaskCard::new() {
                Ok(w) => {
                    w.on_dismiss(|| {
                        let _ = slint::invoke_from_event_loop(|| {
                            with_app(|a| {
                                if let Some(w) = &a.task_win {
                                    let _ = w.hide();
                                }
                                a.task_state.1.clear();
                            })
                        });
                    });
                    let t = w.global::<Theme>();
                    t.set_dark(self.dark);
                    set_custom_theme(&t, self.cfg.custom_rgb());
                    t.set_accent_name(self.cfg.accent().into());
                    self.task_win = Some(w);
                }
                Err(e) => return log_err(&format!("task card: {e}")),
            }
        }
        let Some(w) = &self.task_win else { return };
        w.set_state(state);
        w.set_status(i18n::say(status).into());
        w.set_body_text(i18n::say(body).into());
        let _ = w.show();
        if let Some(h) = hwnd_of(w.window()) {
            native::set_no_activate(h, true);
            let (cx, cy) = native::cursor_pos();
            let wa = native::work_area_at(cx, cy);
            let scale = w.window().scale_factor();
            let (ww, hh) = ((360.0 * scale) as u32, (w.window().size().height as f32).max(80.0 * scale) as u32);
            let margin = (20.0 * scale) as i32;
            native::set_window_rect(h, wa.0 + wa.2 - ww as i32 - margin, wa.1 + wa.3 - hh as i32 - margin, ww, hh);
        }
    }

    /// Voice commands as said: remembered for "повтори", then carried out in turn.
    fn run_voice(&mut self, cmds: Vec<command::Cmd>, said: &str, from_list: bool) {
        use command::Cmd;
        let remember = !cmds.iter().any(|c| matches!(c, Cmd::Repeat | Cmd::Ignore | Cmd::Say(_) | Cmd::Switch(..) | Cmd::TimerLeft | Cmd::Task(_)));
        if remember {
            self.last_cmds = cmds.clone();
            self.last_cmds_at = Some(Instant::now());
        }
        if cmds.len() == 1 && !expects_change(&cmds[0]) {
            let c = cmds.into_iter().next().unwrap();
            return self.do_cmd(c, said, from_list, false);
        }
        // a new chain: the mouse is the user's where it is now
        self.chain_id += 1;
        self.chain_paused = None;
        self.chain_list = from_list && cmds.len() == 1;
        screen::mark_mouse();
        self.do_cmds(cmds, said);
    }

    /// "Лайк": the like button of the page in front (YouTube, SoundCloud), pressed and checked.
    fn like(&mut self, said: &str) {
        let fg = screen::foreground();
        let said = said.to_string();
        self.live(0, "Ищу кнопку лайка…");
        std::thread::spawn(move || {
            let elems = screen::elements(fg);
            let found = elems
                .into_iter()
                .filter(|e| e.role == "button" || e.role == "check")
                .find(|e| {
                    let n = e.name.to_lowercase();
                    (n.contains("нравится") || n.starts_with("like") || n.contains("like this")) && !n.contains("не нравится") && !n.contains("dislike")
                });
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| match found {
                    Some(e) if e.on == Some(true) => a.live(1, "Лайк уже стоит"),
                    Some(e) => a.run_voice(vec![command::Cmd::ClickAt { x: e.x, y: e.y, name: e.name, how: 0, risky: false }], &said, false),
                    None => a.live(2, "Не нашёл кнопку лайка — открой страницу видео или трека (и войди в аккаунт)"),
                })
            });
        });
    }

    /// The rectangles of the assistant's own little windows: left out when the screen is compared.
    fn our_rects(&self) -> Vec<(i32, i32, u32, u32)> {
        let mut v = Vec::new();
        let rect = |w: &slint::Window| hwnd_of(w).filter(|_| w.is_visible()).and_then(native::window_rect);
        if let Some(r) = self.pill.as_ref().and_then(|p| rect(p.window())) {
            v.push(r);
        }
        if let Some(r) = self.ear_dot.as_ref().and_then(|p| rect(p.window())) {
            v.push(r);
        }
        if let Some(r) = self.task_win.as_ref().and_then(|p| rect(p.window())) {
            v.push(r);
        }
        v
    }

    /// After a step: the user took the mouse → a pause; nothing changed → once more, then a stop
    /// with a question; otherwise the next step.
    fn step_after(&mut self, id: u64, step: command::Cmd, rest: Vec<command::Cmd>, said: String, before: screen::Seen, again: bool) {
        if id != self.chain_id || self.confirm.is_some() {
            return;
        }
        let after = screen::seen(&self.our_rects());
        let changed = before.changed(&after, screen::cursor());
        if screen::user_moved() {
            // the step not seen to work is done again after the pause
            let mut left = if changed { Vec::new() } else { vec![step] };
            left.extend(rest);
            if left.is_empty() {
                screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
                return;
            }
            return self.chain_pause(left, said);
        }
        if !changed && expects_change(&step) {
            crate::logging::trace(&format!("  шаг {step:?}: на экране ничего не поменялось{}", if again { " (и после повтора)" } else { "" }));
            if !again && retryable(&step) {
                let wait = step_wait(&step);
                self.do_cmd(step.clone(), &said, false, true);
                return Timer::single_shot(Duration::from_millis(wait), move || with_app(|a| a.step_after(id, step, rest, said, before, true)));
            }
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            let what = step_words(&step);
            self.acted(&said, &format!("не получилось: {what} — на экране ничего не изменилось, остальные шаги не делал"));
            self.asked = Some(Instant::now());
            if let Some(ear) = &mut self.ear {
                ear.follow = Some((Instant::now() + Duration::from_secs(40), 4));
            }
            return self.live(2, &format!("Не вышло {what} — на экране ничего не поменялось. Скажи, как сделать иначе"));
        }
        self.do_cmds(rest, &said);
    }

    fn chain_pause(&mut self, left: Vec<command::Cmd>, said: String) {
        let n = left.len();
        let next = step_words(&left[0]);
        self.chain_paused = Some((left, said));
        screen::CHAIN.store(true, std::sync::atomic::Ordering::SeqCst);
        let steps = if n == 1 { "Остался 1 шаг".to_string() } else { format!("Осталось шагов: {n}") };
        self.card_with_buttons(2, &format!("Пауза — ты взял мышь. {steps}, следующий: {next}. F9 или «продолжай» — дальше"), "Продолжить", "Стоп", CardButtons::Chain);
    }

    fn chain_resume(&mut self) {
        let Some((left, said)) = self.chain_paused.take() else { return };
        self.chain_id += 1;
        screen::mark_mouse();
        self.live_heard = Some((said.clone(), Instant::now()));
        self.live(0, "Продолжаю…");
        self.do_cmds(left, &said);
    }

    fn chain_stop(&mut self) {
        let was = self.chain_paused.take().is_some() || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst);
        self.chain_id += 1;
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
        let answering = self.confirm.is_some() || self.chain_paused.is_some() || study::paused() || self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(90));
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
        self.chain_paused.is_some() || screen::CHAIN.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// One after another, with a pause for windows and pages to open.
    fn do_cmds(&mut self, mut cmds: Vec<command::Cmd>, said: &str) {
        use command::Cmd;
        if cmds.is_empty() {
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        let first = cmds.remove(0);
        // a button found before the previous step may have moved (the page changed after the
        // click): its place is looked up again by its name just before pressing it
        if let Cmd::ClickAt { x, y, name, how, risky } = &first {
            if !name.is_empty() && !self.refreshing {
                let (x, y, name, how, risky) = (*x, *y, name.clone(), *how, *risky);
                let fg = screen::foreground();
                let said = said.to_string();
                self.refreshing = true;
                std::thread::spawn(move || {
                    let elems = screen::elements(fg);
                    let near = elems.iter().filter(|e| e.name == name).min_by_key(|e| (e.x - x).abs() + (e.y - y).abs()).map(|e| (e.x, e.y));
                    let (nx, ny) = near.unwrap_or((x, y));
                    if (nx, ny) != (x, y) {
                        crate::logging::trace(&format!("  «{name}» сдвинулась: ({x},{y}) → ({nx},{ny})"));
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| {
                            let mut all = vec![Cmd::ClickAt { x: nx, y: ny, name, how, risky }];
                            all.extend(cmds);
                            a.do_cmds(all, &said);
                            a.refreshing = false;
                        })
                    });
                });
                return;
            }
        }
        let wait = step_wait(&first);
        let id = self.chain_id;
        // the user took the mouse between two steps: wait for them
        if screen::user_moved() {
            let mut left = vec![first];
            left.extend(cmds);
            return self.chain_pause(left, said.to_string());
        }
        let check = expects_change(&first);
        let before = if check { screen::seen(&self.our_rects()) } else { screen::Seen::default() };
        screen::CHAIN.store(true, std::sync::atomic::Ordering::SeqCst);
        let from_list = std::mem::take(&mut self.chain_list);
        self.do_cmd(first.clone(), said, from_list, false);
        // it asked "да или нет?": the rest waits for nobody
        if self.confirm.is_some() {
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        let said = said.to_string();
        if check {
            return Timer::single_shot(Duration::from_millis(wait), move || with_app(|a| a.step_after(id, first, cmds, said, before, false)));
        }
        if cmds.is_empty() {
            screen::CHAIN.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        Timer::single_shot(Duration::from_millis(wait), move || {
            with_app(|a| {
                if a.chain_id == id {
                    a.do_cmds(cmds, &said)
                }
            })
        });
    }

    fn start_timer(&mut self, secs: u64, label: String) {
        self.timer_seq += 1;
        let id = self.timer_seq;
        self.timers.push((id, Instant::now() + Duration::from_secs(secs), label.clone()));
        Timer::single_shot(Duration::from_secs(secs), move || with_app(|a| a.timer_done(id)));
        let what = if label.is_empty() { "Таймер".to_string() } else { format!("Напомню «{label}»") };
        self.flash_pill(&format!("{what} через {}", phrases::say_duration(secs)));
    }

    fn timer_done(&mut self, id: u64) {
        let Some(i) = self.timers.iter().position(|t| t.0 == id) else { return };
        let (_, _, label) = self.timers.remove(i);
        use std::os::windows::process::CommandExt;
        let sound = r"(New-Object Media.SoundPlayer 'C:\Windows\Media\Alarm01.wav').PlaySync()";
        let _ = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", sound]).creation_flags(0x0800_0000).spawn();
        self.voice_id += 1;
        self.show_card(&if label.is_empty() { "⏰ Время вышло".to_string() } else { format!("⏰ Напоминание: {label}") });
    }

    /// A button, a link, a tab by its name in the window in front: by the names Windows gives,
    /// then by asking the AI which of them was meant, then by a screenshot.
    fn click_by_name(&mut self, target: String, how: u8, said: &str) {
        let (start, fg) = (screen::cursor(), screen::foreground());
        self.show_pill(2, "Ищу на экране…");
        let (id, cfg, said) = (self.voice_id, self.cfg.clone(), said.to_string());
        std::thread::spawn(move || {
            let elems = screen::elements(fg);
            let t = command::normalize(&target);
            let general = ["поле", "поле ввода", "строку", "строку поиска", "поиск", "строку ввода", "поисковую строку", "поле поиска", "текстовое поле", "окно ввода"];
            let field = general.contains(&t.as_str()).then(|| screen::find(&elems, &target, true).or_else(|| elems.iter().find(|e| e.is_field()))).flatten();
            let mut found: Result<(i32, i32, String), String> = match field.or_else(|| screen::find(&elems, &target, false)) {
                Some(e) => Ok((e.x, e.y, e.name.clone())),
                None => Err(format!("Не нашёл «{target}» на экране")),
            };
            if found.is_err() && !elems.is_empty() {
                let n = llm::ask_agent(&cfg, screen::pick_prompt(&elems, &said), Vec::new()).ok().and_then(|r| r.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).and_then(|s| s.parse::<usize>().ok()));
                if let Some(e) = n.and_then(|n| n.checked_sub(1)).and_then(|i| elems.get(i)) {
                    found = Ok((e.x, e.y, e.name.clone()));
                }
            }
            // nothing named: what the screen looks like
            if found.is_err() {
                if let Some((x, y, w, h, rgba)) = native::capture_cursor_monitor_rect() {
                    if let Some(b64) = clip::encode_rgba(w, h, rgba) {
                        if let Some(p) = llm::ask_agent(&cfg, screen::vision_prompt(&said), vec![b64]).ok().and_then(|r| screen::vision_point(&r, (x, y, w, h))) {
                            found = Ok((p.0, p.1, target.clone()));
                        }
                    }
                }
            }
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.click_found(id, found, how, start, &said)));
        });
    }

    fn click_found(&mut self, id: u64, found: Result<(i32, i32, String), String>, how: u8, start: (i32, i32), said: &str) {
        if self.voice.is_some() || self.voice_id != id {
            return;
        }
        self.hide_pill();
        let (x, y, name) = match found {
            Ok(f) => f,
            Err(e) => return self.flash_pill(&e),
        };
        // the user took the mouse meanwhile: their hand wins
        let now = screen::cursor();
        if (now.0 - start.0).abs() > 40 || (now.1 - start.1).abs() > 40 {
            return self.flash_pill("Ты двигал мышь — не нажимаю");
        }
        let risky = screen::is_risky(&name);
        self.do_cmd(command::Cmd::ClickAt { x, y, name, how, risky }, said, false, false);
    }

    fn type_into(&mut self, field: String, text: String) {
        let fg = screen::foreground();
        self.show_pill(2, "Ищу поле…");
        let id = self.voice_id;
        std::thread::spawn(move || {
            // "напиши бато": the field with the cursor, as it is
            if field.is_empty() {
                // a terminal (cmd, PowerShell, Windows Terminal) tells Windows of no field: it takes
                // what is typed into it as it is
                let terminal = native::is_terminal(&native::window_class(fg), &native::process_name(fg));
                if terminal || screen::focused().is_some() {
                    command::type_text(&text);
                    let n = text.chars().count();
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| {
                            a.last_typed = Some((n, Instant::now()));
                            if a.voice.is_none() && a.voice_id == id {
                                a.hide_pill();
                            }
                        })
                    });
                    return;
                }
            }
            let elems = screen::elements(fg);
            let fields: Vec<&screen::Elem> = elems.iter().filter(|e| e.is_field()).collect();
            // "в поиске" when the field is called something else: the first field of the window
            let general = ["поиск", "поиске", "поисковой", "поисковую", "строку", "строке", "поле", "чат", "сообщение", "сообщения"];
            let hit = screen::find(&elems, &field, true).or_else(|| (field.is_empty() || general.contains(&field.as_str()) || fields.len() == 1).then(|| fields.first().copied()).flatten()).cloned();
            let typed = text.chars().count();
            let res = match hit {
                Some(e) => {
                    screen::click(e.x, e.y, 0);
                    std::thread::sleep(Duration::from_millis(200));
                    command::type_text(&text);
                    Ok(format!("Написал: {text}"))
                }
                None if field.is_empty() => Err("Не вижу, куда писать: нажми на поле или скажи «нажми на поле поиска»".to_string()),
                None => Err(format!("Не нашёл поле «{field}»")),
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    if res.is_ok() {
                        a.last_typed = Some((typed, Instant::now()));
                    }
                    if a.voice.is_none() && a.voice_id == id {
                        let (Ok(t) | Err(t)) = res;
                        a.flash_pill(&t);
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
        std::thread::spawn(move || {
            let mut elems = screen::elements(fg);
            elems.truncate(120);
            let rect = native::window_rect(fg);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.labels_ready(id, elems, rect)));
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
        self.labels_seq += 1;
        let seq = self.labels_seq;
        // they would go stale: the page scrolls, windows move
        Timer::single_shot(Duration::from_secs(40), move || {
            with_app(|a| {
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
                Timer::single_shot(Duration::from_millis(25), move || with_app(|a| a.labels_place(x, y, w, h, attempt + 1)));
            }
            return;
        };
        win.window().with_winit_window(|ww| {
            let _ = ww.set_cursor_hittest(false);
        });
        native::set_window_rect(hw, x, y, w, h);
        native::set_click_through(hw);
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
        self.show_pill(1, "");
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            let res = voice::transcribe(&cfg, &sound);
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.voice_done(id, res)));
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

/// A step that must leave a mark on the screen: checked after it is done.
fn expects_change(c: &command::Cmd) -> bool {
    use command::Cmd;
    matches!(
        c,
        Cmd::Click { .. } | Cmd::ClickAt { .. } | Cmd::ClickNumber(_) | Cmd::ClickMark | Cmd::TypeAt { .. } | Cmd::TypeInto { .. } | Cmd::Url(_) | Cmd::Open(_) | Cmd::Search { .. } | Cmd::Play(_) | Cmd::CloseTab(_) | Cmd::Focus(_)
    )
}

/// Done again when nothing came of it (a missed click); typing twice would leave the text twice.
fn retryable(c: &command::Cmd) -> bool {
    use command::Cmd;
    matches!(c, Cmd::Click { .. } | Cmd::ClickAt { .. } | Cmd::ClickNumber(_) | Cmd::ClickMark)
}

/// How long a step takes to show: windows and pages open slowly, a click is quick.
fn step_wait(c: &command::Cmd) -> u64 {
    use command::Cmd;
    match c {
        Cmd::Open(_) | Cmd::Url(_) | Cmd::Play(_) | Cmd::Search { .. } | Cmd::Focus(_) | Cmd::Project { .. } => 2000,
        Cmd::Click { .. } | Cmd::TypeInto { .. } | Cmd::ShowLabels | Cmd::CloseTab(_) => 2500,
        Cmd::ClickAt { .. } | Cmd::TypeAt { .. } | Cmd::ClickNumber(_) | Cmd::ClickMark => 900,
        _ => 350,
    }
}

/// A step in a few words for the card: "нажать «Далее»".
fn step_words(c: &command::Cmd) -> String {
    use command::Cmd;
    match c {
        Cmd::Click { target, .. } => format!("нажать «{target}»"),
        Cmd::ClickAt { name, .. } if !name.is_empty() => format!("нажать «{name}»"),
        Cmd::ClickAt { .. } | Cmd::ClickMark => "нажать".into(),
        Cmd::ClickNumber(n) => format!("нажать {n}"),
        Cmd::TypeAt { text, .. } | Cmd::TypeInto { text, .. } | Cmd::Type(text) => format!("написать «{}»", text.chars().take(30).collect::<String>()),
        Cmd::Url(u) => format!("открыть {}", u.trim_start_matches("https://").trim_start_matches("www.").split('/').next().unwrap_or(u)),
        Cmd::Open(n) | Cmd::Focus(n) => format!("открыть {n}"),
        Cmd::Search { query, .. } => format!("найти «{query}»"),
        Cmd::Play(q) => format!("включить «{q}»"),
        Cmd::CloseTab(n) => format!("закрыть вкладку {n}"),
        Cmd::Scroll(_) => "прокрутить".into(),
        _ => "следующий шаг".into(),
    }
}

/// "#ff3b30", "#fff", "#7c5cffcc" → a colour.
/// A message about something that did not work: the card says so in orange and stays longer.
/// The voice helper is switched on (for the search in the settings).
static HELPER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn is_problem(text: &str) -> bool {
    ["Не ", "Нет ", "Ошибка", "Сначала", "Пока нечего", "В этом окне", "Ты двигал", "Windows не", "Номера"].iter().any(|p| text.starts_with(p))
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
