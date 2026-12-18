//! Voice commands: hold the right Shift, say what to do, let go. Simple phrases are carried out
//! right here, without any AI; whatever is not in the list goes to the AI as an ordinary question.
//! New commands are added to `EXACT`, `ALIASES` and `parse`.

use crate::config::Provider;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, PostMessageW, SetWindowsHookExW, ShowWindow, KBDLLHOOKSTRUCT, LLKHF_INJECTED, SW_MAXIMIZE,
    SW_MINIMIZE, SW_SHOWNORMAL, WH_KEYBOARD_LL, WM_CLOSE, WM_KEYDOWN, WM_SYSKEYDOWN,
};


/// A command is short; this also ends the recording before Windows offers its "filter keys"
/// (the right Shift held for 8 seconds).
pub const MAX_SECONDS: u64 = 7;

/// How long the key has to be held alone before it counts: capital letters are quicker.
const HOLD: Duration = Duration::from_millis(250);

/// The keys chosen in the settings (`set_keys`): hold to speak, tap to listen, the test.
static HOLD_VK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xA1);
static TAP_VK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xA1);
static TEST_VK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x78);
static HOLD_ON: AtomicBool = AtomicBool::new(true);
static TAP_ON: AtomicBool = AtomicBool::new(true);
/// Our key went down alone: its release is ours too (a non-modifier key is kept from the window).
static OWN_DOWN: AtomicBool = AtomicBool::new(false);

/// From the settings: which ways of speaking are on and on which keys (0 for the test: none).
pub fn set_keys(hold_on: bool, tap_on: bool, hold_vk: u32, tap_vk: u32, test_vk: u32) {
    HOLD_ON.store(hold_on, Ordering::SeqCst);
    TAP_ON.store(tap_on, Ordering::SeqCst);
    HOLD_VK.store(hold_vk, Ordering::SeqCst);
    TAP_VK.store(tap_vk, Ordering::SeqCst);
    TEST_VK.store(test_vk, Ordering::SeqCst);
}
use crate::phrases::{self, ALIASES, EXACT, KEY_NAMES, MODIFIERS, SITES, VK_ALT, VK_CTRL, VK_SHIFT, VK_TAB};

/// How the card and the "N" sign look: changed by voice, kept in memory.bin.
#[derive(Debug, Clone, PartialEq)]
pub enum LookCmd {
    /// the card's background colour ("" back to the theme's)
    Bg(String),
    /// how solid the background is: set (0.15–1) or changed by
    BgAlpha { set: Option<f32>, by: f32 },
    DotColor(String),
    /// -1 smaller, 1 bigger, 0 as usual
    DotSize(i8),
    /// where the "N" stands ("" back above the card)
    DotPlace(String),
    /// everything as it was at first
    Reset,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// In a call: 0 the microphone, 1 the camera, 2 the sound (Discord), 3 hang up, 4 raise a hand.
    /// The keys depend on the program in front.
    Call(u8),
    /// "Минти, время 30": after a command, this many seconds without the name.
    FollowSecs(u32),
    /// A program, a site or a folder by its spoken name.
    Open(String),
    /// Keys pressed together; `times` repeats them.
    Keys(&'static [u8], u32),
    Scroll(i32),
    Type(String),
    Search { query: String, youtube: bool },
    Switch(Provider, Option<&'static str>),
    Minimize,
    Maximize,
    CloseWindow,
    Time,
    Date,
    Lock,
    /// The first video YouTube finds (chosen by the AI for "play …").
    Play(String),
    /// A web page (chosen by the AI).
    Url(String),
    /// Something bigger: handed to Claude Code, which works in its own terminal window.
    Task(String),
    /// A short answer the AI gave straight away.
    Say(String),
    /// A program closed by its name ("закрой браузер").
    Close(String),
    /// Said without the name and not meant for the assistant.
    Ignore,
    /// A project opened in Unity and/or with Claude Code; `None`: the most recent one.
    Project { unity: bool, claude: bool, name: Option<String> },
    /// The sound level: set to a value, or changed by some percent (0: say what it is).
    Volume { set: Option<u8>, by: i32 },
    Brightness { set: Option<u8>, by: i32 },
    Battery,
    /// 0 shut down, 1 restart, 2 sleep, 3 sign out.
    Power(u8),
    /// The Delete key: asked about first.
    Delete,
    /// Enter that sends a message: asked about first.
    Send,
    /// Keys made up of the spoken names ("нажми контрол шифт т").
    Combo(Vec<u8>, u32),
    /// A program's window brought to the front (opened when it is not running).
    Focus(String),
    FindInPage(String),
    Timer { secs: u64, label: String },
    TimerCancel,
    TimerLeft,
    /// The same as the last time.
    Repeat,
    /// A button, a link, a tab by its name: 0 click, 1 double click, 2 right click.
    Click { target: String, how: u8 },
    /// The place found for a click (asked about first when `risky`).
    ClickAt { x: i32, y: i32, name: String, how: u8, risky: bool },
    /// Numbers on everything that can be clicked, and a click by such a number.
    ShowLabels,
    HideLabels,
    ClickNumber(u32),
    /// Into a field by its name: "напиши в поиске котики".
    TypeInto { field: String, text: String },
    /// "Где тут настроить язык": the place ringed on the screen.
    Point(String),
    /// A click where the last ring is ("нажми туда").
    ClickMark,
    /// Something drawn over the windows by the AI.
    Draw(String),
    InkUndo,
    InkClear,
    /// The card with the answer: its text colour ("" = as before), place, staying, going.
    CardColor(String),
    /// any player, through Windows: pause, next, seek…
    Media(crate::media::Act),
    /// "что играет"
    NowPlaying,
    /// "включи похожее": a YouTube mix of what plays, or a SoundCloud station
    Similar,
    /// "лайк": the like button of the page in front
    Like,
    /// a song from SoundCloud
    PlaySc(String),
    /// the card's background and the "N" sign, by voice
    Look(LookCmd),
    CardPlace(String),
    CardPin(bool),
    CardHide,
    CardShow,
    Remember(String),
    ListMemory,
    Forget(String),
    ForgetLast,
    ForgetAll,
    /// The last minutes' conversation forgotten.
    ForgetTalk,
    /// A site's tab closed ("закрой ютуб"), not the whole browser.
    CloseTab(String),
    /// What was just typed erased (`true`: the whole field).
    Erase(bool),
    /// The card's text: 1 bigger, -1 smaller, 0 as usual, 9 across the whole screen.
    CardSize(i8),
    /// Text typed into a field found on the screen (by the AI, by its number), Enter after it when asked.
    TypeAt { x: i32, y: i32, text: String, enter: bool },
    /// The card's text by pixels: changed by `px`, or set to it.
    CardPx { px: i32, set: bool },
    /// A file by its spoken name ("" = the one just made); `with`: a program, "run", "" as usual.
    OpenFile { name: String, ext: String, place: String, with: String },
    /// A new empty file ("dir": a folder), opened in `with` or where it fits.
    NewFile { name: String, ext: String, place: String, with: String },
    /// The last change of the assistant's own taken back ("верни обратно"); none: Ctrl+Z.
    Undo,
    /// Not understood: a question back to the user.
    Ask(String),
    /// Not sure: "да / нет" first, then these.
    Confirm(String, Vec<Cmd>),
}

/// Lower case, ё as е, no punctuation, no polite filler words.
pub fn normalize(text: &str) -> String {
    const FILLER: [&str; 16] = [
        "пожалуйста", "мне", "ка", "ну", "давай", "нортекс", "nortex", "слушай", "минти", "минте", "минт", "мятный", "эй", "плиз", "please", "быстро",
    ];
    let clean: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c == 'ё' { 'е' } else if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    clean.split_whitespace().filter(|w| !FILLER.contains(w)).collect::<Vec<_>>().join(" ")
}

fn model_of(name: &str) -> Option<(Provider, Option<&'static str>)> {
    // English names in Russian speech come out in many ways: "клот", "клоуд", "плод"; the consonants stay
    // "открой SoundCloud": a site, not Claude
    if ["soundcloud", "саундклауд", "саунд", "sound", "icloud", "cloudflare"].iter().any(|w| name.contains(w)) {
        return None;
    }
    let sounds: Vec<String> = name.split(' ').map(skeleton).collect();
    let sounds_like = |list: &[&str]| sounds.iter().any(|s| list.contains(&s.as_str()));
    let has = |list: &[&str]| list.iter().any(|w| name.contains(w));
    if has(&["хайк", "хаик", "хайко", "haiku", "хаку"]) || sounds_like(&["hk"]) {
        return Some((Provider::Claude, Some("haiku")));
    }
    if has(&["сонет", "соннет", "сонэт", "sonnet", "sonet"]) || sounds_like(&["snt"]) {
        return Some((Provider::Claude, Some("sonnet")));
    }
    if has(&["опус", "opus", "обус", "опуз"]) {
        return Some((Provider::Claude, Some("opus")));
    }
    if has(&["клод", "claude", "клауд", "клот", "клоуд", "клаут", "cloud", "claud", "клоду", "клода"]) || sounds_like(&["kld", "klt"]) {
        return Some((Provider::Claude, None));
    }
    if has(&["кодекс", "кодэкс", "codex", "codecs", "кодек", "чат gpt", "чатгпт", "джипити"]) || sounds_like(&["kdks", "kdk"]) {
        return Some((Provider::Codex, None));
    }
    let has = |list: &[&str]| list.iter().any(|w| name.contains(w));
    Some(if has(&["хайку", "haiku"]) {
        (Provider::Claude, Some("haiku"))
    } else if has(&["соннет", "сонет", "sonnet"]) {
        (Provider::Claude, Some("sonnet"))
    } else if has(&["опус", "opus"]) {
        (Provider::Claude, Some("opus"))
    } else if has(&["клод", "claude", "клауд"]) {
        (Provider::Claude, None)
    } else if has(&["кодекс", "codex", "gpt", "джипити", "гпт"]) {
        (Provider::Codex, None)
    } else if has(&["гемини 4", "джемини 4", "gemini 4", "антигравити", "гемини четыре", "джемини четыре", "четвертый", "четвертую"]) {
        (Provider::Agy, None)
    } else if has(&["гемини", "джемини", "джимини", "gemini", "джеминай", "жемини", "гемене"]) || sounds_like(&["gmn", "dzhmn", "zhmn"]) {
        (Provider::Gemini, None)
    } else if has(&["квен", "квин", "qwen", "грок", "groq", "грог", "квэн", "куэн"]) || sounds_like(&["kvn"]) {
        (Provider::Groq, None)
    } else if name == "свою" || name == "своя" {
        (Provider::Custom, None)
    } else {
        return None;
    })
}

fn after<'a>(text: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts.iter().find_map(|s| text.strip_prefix(s).and_then(|r| r.strip_prefix(' ')))
}

/// Phrases that differ only in their Russian endings ("почту" / "почта", "википедию" / "википедия").
pub fn same_words(a: &str, b: &str) -> bool {
    let (wa, wb): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    wa.len() == wb.len()
        && wa.iter().zip(&wb).all(|(x, y)| {
            x == y || {
                let (cx, cy) = (x.chars().count(), y.chars().count());
                let cut = |w: &str, n: usize| w.chars().take(n).collect::<String>();
                cx >= 4 && cy >= 4 && cx.abs_diff(cy) <= 1 && cut(x, cx.min(cy) - 1) == cut(y, cx.min(cy) - 1)
            }
        })
}

fn exact(t: &str) -> Option<Cmd> {
    EXACT.iter().find(|(phrases, _)| phrases.contains(&t)).map(|(_, c)| c.clone())
}

/// "3 раза", "два раза", "пять раз" at the end: (the phrase without it, the count).
fn times(t: &str) -> (String, u32) {
    let words: Vec<&str> = t.split(' ').collect();
    if words.len() >= 3 && ["раз", "раза"].contains(words.last().unwrap()) {
        for start in (0..words.len() - 1).rev() {
            if let Some((n, used)) = phrases::number(&words[start..words.len() - 1]) {
                if start + used == words.len() - 1 && (1..=50).contains(&n) {
                    let rest = words[..start].join(" ");
                    let rest = rest.strip_suffix(" на").unwrap_or(&rest).to_string();
                    return (rest, n as u32);
                }
            }
        }
    }
    (t.to_string(), 1)
}

fn repeated(cmd: Cmd, n: u32) -> Cmd {
    match cmd {
        Cmd::Keys(k, t) => Cmd::Keys(k, t * n),
        Cmd::Combo(k, t) => Cmd::Combo(k, t * n),
        Cmd::Scroll(s) => Cmd::Scroll(s * n as i32),
        Cmd::Volume { set: None, by } => Cmd::Volume { set: None, by: by * n as i32 },
        Cmd::Brightness { set: None, by } => Cmd::Brightness { set: None, by: by * n as i32 },
        c => c,
    }
}

/// A key or a combination by spoken names: "энтер", "контрол шифт т", "ctrl c", "эф 5", "f5".
fn combo(t: &str) -> Option<Vec<u8>> {
    if let Some((_, vk)) = KEY_NAMES.iter().find(|(names, _)| names.contains(&t)) {
        return Some(vec![*vk]);
    }
    let mut keys = Vec::new();
    let words: Vec<&str> = t.split(' ').filter(|w| !["плюс", "и"].contains(w)).collect();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        if let Some((_, vk)) = MODIFIERS.iter().find(|(n, _)| n.contains(&w)) {
            keys.push(*vk);
            i += 1;
            continue;
        }
        // "f5", "ф5", "эф 5"
        let mut f = w.strip_prefix('f').or_else(|| w.strip_prefix('ф')).filter(|r| !r.is_empty()).map(String::from);
        if f.is_none() && ["эф", "ф", "f"].contains(&w) {
            f = words.get(i + 1).map(|x| x.to_string());
            if f.is_some() {
                i += 1;
            }
        }
        if let Some(n) = f.and_then(|r| r.parse::<u8>().ok()).filter(|n| (1..=12).contains(n)) {
            keys.push(0x6F + n);
            i += 1;
            continue;
        }
        let rest = words[i..].join(" ");
        if let Some((_, vk)) = KEY_NAMES.iter().find(|(names, _)| names.contains(&rest.as_str())) {
            keys.push(*vk);
            break;
        }
        // one Latin letter or digit, also said in Russian: "т", "си", "эс", "икс"
        const NAMES: [(&str, char); 22] = [
            ("би", 'b'), ("си", 'c'), ("ди", 'd'), ("джи", 'g'), ("эйч", 'h'), ("ай", 'i'), ("джей", 'j'), ("кей", 'k'), ("эл", 'l'), ("эм", 'm'),
            ("эн", 'n'), ("пи", 'p'), ("ар", 'r'), ("эс", 's'), ("ти", 't'), ("ви", 'v'), ("икс", 'x'), ("зет", 'z'), ("вай", 'y'), ("кью", 'q'),
            ("дабл ю", 'w'), ("ю", 'u'),
        ];
        const RU: &str = "абвгдезийклмнопрстуфхцэя";
        const EN: &str = "abvgdezijklmnoprstufxcea";
        let c = match NAMES.iter().find(|(n, _)| *n == w) {
            Some((_, c)) => *c,
            None => {
                let mut chars = w.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else { return None };
                RU.chars().position(|r| r == c).and_then(|k| EN.chars().nth(k)).unwrap_or(c)
            }
        };
        match c {
            'a'..='z' => keys.push(c.to_ascii_uppercase() as u8),
            '0'..='9' => keys.push(c as u8),
            _ => return None,
        }
        i += 1;
    }
    // a bare letter is typing, not a key press
    (keys.len() >= 2 || keys.first().is_some_and(|k| !(0x30..=0x5A).contains(k))).then_some(keys)
}

/// What to do about the phrase; `None` means it is a question for the AI.
pub fn parse(text: &str) -> Option<Cmd> {
    let t = normalize(text);
    if t.is_empty() {
        return None;
    }
    if let Some(c) = exact(&t) {
        return Some(c);
    }
    if let Some(n) = follow_phrase(&t) {
        return Some(Cmd::FollowSecs(n));
    }
    if let Some(c) = screen_and_memory(&t, text) {
        return Some(c);
    }
    if let Some(c) = file_phrase(&t) {
        return Some(c);
    }
    let (base, n) = times(&t);
    if n > 1 {
        if let Some(c) = exact(&base).or_else(|| after(&base, &["нажми"]).and_then(combo).map(|k| Cmd::Combo(k, 1))) {
            return Some(repeated(c, n));
        }
    }
    if let Some(p) = project_phrase(&t) {
        return Some(p);
    }
    const SWITCH: [&str; 14] = [
        "смени модель на", "смени нейросеть на", "смени на", "смена на", "сменить на", "поменяй модель на", "поменяй на",
        "переключи модель на", "переключись на", "переключи на", "перейди на", "включи модель", "используй", "включи",
    ];
    if let Some((p, m)) = after(&t, &SWITCH).filter(|r| r.split(' ').count() <= 3).and_then(model_of) {
        return Some(Cmd::Switch(p, m));
    }
    // the verb is often lost by the recognition: "на кодекс", or just the name
    const BARE: [&str; 14] = [
        "кодекс", "codex", "гемини", "джемини", "gemini", "квен", "qwen", "клод", "claude", "клод хайку", "клод соннет", "клод опус",
        "антигравити", "чат gpt",
    ];
    let named = after(&t, &["на"])
        .filter(|r| r.split(' ').count() <= 2)
        .or_else(|| (BARE.contains(&t.as_str()) || (t.split(' ').count() <= 2 && model_of(&t).is_some() && t.chars().count() >= 4)).then_some(t.as_str()));
    if let Some((p, m)) = named.and_then(model_of) {
        return Some(Cmd::Switch(p, m));
    }
    if let Some(c) = numbers_and_time(&t) {
        return Some(c);
    }
    if let Some(c) = clicks(&t) {
        return Some(c);
    }
    // a named song plays at once; with a site in the phrase ("на вк …") the AI sorts it out
    if let Some(c) = seek_phrase(&t) {
        return Some(c);
    }
    const SC: [&str; 12] = [
        "включи на саундклауде", "поставь на саундклауде", "найди на саундклауде", "открой на саундклауде", "включи в саундклауде", "найди в саундклауде",
        "саундклауд", "на саундклауде", "включи на soundcloud", "найди на soundcloud", "включи на саунде", "найди на саунде",
    ];
    if let Some(q) = after(&t, &SC).filter(|q| !q.is_empty()) {
        return Some(Cmd::PlaySc(q.trim_start_matches("песню ").trim_start_matches("трек ").into()));
    }
    // "включи песню X на ютубе": the site at the end
    for (site, sc) in [(" на саундклауде", true), (" на soundcloud", true), (" на ютубе", false), (" на youtube", false)] {
        if let Some(head) = t.strip_suffix(site) {
            if let Some(q) = after(head, &["включи песню", "включи трек", "включи", "поставь", "найди", "поставь песню", "найди песню", "включи видео"]).filter(|q| !q.is_empty()) {
                return Some(if sc { Cmd::PlaySc(q.into()) } else { Cmd::Play(q.into()) });
            }
        }
    }
    const SONG: [&str; 16] = [
        "открой песню", "включи песню", "включи песни", "включи трек", "поставь песню", "поставь трек", "вруби песню", "вруби трек", "сыграй песню",
        "включи видео", "поставь видео", "открой видео", "включи ролик", "включи клип", "поставь клип", "включи музыку",
    ];
    if let Some(q) = after(&t, &SONG).filter(|q| !q.split(' ').any(|w| ["на", "в"].contains(&w))) {
        return Some(Cmd::Play(q.into()));
    }
    const YT: [&str; 9] = ["найди на ютубе", "найди в ютубе", "поищи на ютубе", "найди на youtube", "найди видео", "найди ролик", "найди видос", "поищи видео", "ютуб"];
    if let Some(q) = after(&t, &YT) {
        return Some(Cmd::Search { query: q.into(), youtube: true });
    }
    const WEB: [&str; 8] = ["найди в интернете", "поищи в интернете", "загугли", "найди в гугле", "погугли", "поищи в гугле", "гугл", "поиск"];
    if let Some(q) = after(&t, &WEB) {
        return Some(Cmd::Search { query: q.into(), youtube: false });
    }
    if let Some(q) = after(&t, &["найди в википедии", "поищи в википедии", "что пишет википедия про"]) {
        return Some(Cmd::Url(format!("https://ru.wikipedia.org/w/index.php?search={}", encode_query(q))));
    }
    const MAP: [&str; 7] = ["покажи на карте", "найди на карте", "найди на картах", "где находится", "маршрут до", "как доехать до", "как добраться до"];
    if let Some(q) = after(&t, &MAP) {
        return Some(Cmd::Url(format!("https://www.google.com/maps/search/{}", encode_query(q))));
    }
    if let Some(q) = after(&t, &["найди на странице", "найди на этой странице", "поищи на странице"]) {
        return Some(Cmd::FindInPage(q.into()));
    }
    if let Some(q) = after(&t, &["переведи на английский", "переведи на русский"]) {
        let to = if t.contains("на английский") { "en" } else { "ru" };
        return Some(Cmd::Url(format!("https://translate.google.com/?sl=auto&tl={to}&text={}&op=translate", encode_query(q))));
    }
    // typed as it was said, with its capitals and punctuation
    let mut words = text.split_whitespace();
    let first = words.next().map(normalize).unwrap_or_default();
    if ["напечатай", "введи", "набери", "впиши", "напиши"].contains(&first.as_str()) {
        let rest: Vec<&str> = words.collect();
        // "напиши в поиске котики": the field, then the text
        if rest.len() >= 3 && ["в", "во"].contains(&normalize(rest[0]).as_str()) {
            let field = normalize(rest[1]);
            let text = rest[2..].join(" ");
            if !text.is_empty() && !field.is_empty() {
                return Some(Cmd::TypeInto { field, text });
            }
        }
        // "напечатай …" types where the cursor is
        if first != "напиши" && !rest.is_empty() {
            return Some(Cmd::Type(rest.join(" ")));
        }
        // "напиши бато": into the field in front; "напиши, что игра не понравилась", "напиши стих": the AI words it
        const COMPOSE: [&str; 22] = [
            "что", "о", "об", "про", "стих", "стихи", "сочинение", "письмо", "код", "текст", "программу", "рассказ", "песню", "эссе", "отзыв",
            "ответ", "комментарий", "сообщение", "мне", "как", "пост", "статью",
        ];
        if first == "напиши" && !rest.is_empty() && rest.len() <= 6 && !COMPOSE.contains(&normalize(rest[0]).as_str()) {
            return Some(Cmd::TypeInto { field: String::new(), text: rest.join(" ").trim_matches(|c: char| c == ',' || c == ' ').to_string() });
        }
    }
    const ERASE: [&str; 9] = ["сотри", "стери", "стереть", "удали", "убери", "очисти", "сотрите", "удалить", "стирай"];
    if ERASE.contains(&first.as_str()) && ["написал", "написала", "написанное", "напечатал", "текст", "поле", "введенное", "набрал"].iter().any(|w| t.split(' ').any(|x| x == *w)) {
        let all = ["весь", "все", "всё", "поле"].iter().any(|w| t.split(' ').any(|x| x == *w));
        return Some(Cmd::Erase(all));
    }
    let words = t.split(' ').count();
    if (words >= 3 && ["сделай", "задача", "клод", "создай", "создать", "сделать"].contains(&first.as_str())) || (words >= 2 && first == "поручи") {
        return Some(Cmd::Task(text.trim().to_string()));
    }
    if let Some(name) = after(&t, &["закрой", "закрыть", "выключи", "выйди из", "заверши"]).filter(|n| n.split(' ').count() <= 2) {
        if site_word(name).is_some() {
            return Some(Cmd::CloseTab(name.into()));
        }
        return Some(Cmd::Close(name.into()));
    }
    const FOCUS: [&str; 9] = ["переключись на", "переключи на", "перейди в", "перейди на", "вернись в", "вернись к", "покажи", "переключись в", "открой окно"];
    if let Some(name) = after(&t, &FOCUS).filter(|n| n.split(' ').count() <= 3) {
        return Some(Cmd::Focus(name.into()));
    }
    // "открой habr.com": the address as it was written
    if ["открой", "зайди", "перейди"].contains(&first.as_str()) {
        let words = text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '/').to_lowercase());
        if let Some(d) = words.filter(|w| is_domain(w)).next() {
            return Some(Cmd::Url(format!("https://{d}")));
        }
    }
    const OPEN: [&str; 11] = ["открой", "запусти", "открыть", "запустить", "зайди на", "зайди в", "включи", "поиграем в", "давай поиграем в", "хочу поиграть в", "поиграть в"];
    let name = after(&t, &OPEN)?;
    // "включи альбом …", "открой плейлист …": music to find, not a program to start
    if ["альбом", "плейлист", "трек", "песню", "песни", "исполнителя", "группу", "радио"].contains(&name.split(' ').next().unwrap_or("")) {
        return None;
    }
    // a long tail is a request to the AI ("открой тему подробнее…"), not a program name
    // "открой ютуб на телефоне", "включи песню на вк": more than a name, for the AI
    (name.split(' ').count() <= 4 && !name.split(' ').any(|w| ["на", "в", "во", "с"].contains(&w))).then(|| Cmd::Open(name.into()))
}

/// The card, drawings over the screen, "где тут …", memory.
fn screen_and_memory(t: &str, raw: &str) -> Option<Cmd> {
    let is = |list: &[&str]| list.contains(&t);
    // memory first: "запомни, что я люблю рок" is not a command to carry out
    if let Some(rest) = after(t, &["запомни что", "запомни", "запиши в память", "запомни пожалуйста что"]) {
        // the words as they were said, after the verb
        let raw_rest = raw.trim();
        let cut = raw_rest
            .char_indices()
            .find(|(i, _)| normalize(&raw_rest[..*i]).ends_with("запомни") || normalize(&raw_rest[..*i]).ends_with("в память"))
            .map(|(i, _)| raw_rest[i..].trim_start_matches([',', ':', ' ', '—', '-']))
            .unwrap_or(rest);
        let cut = cut.strip_prefix("что ").or_else(|| cut.strip_prefix("Что ")).unwrap_or(cut).trim();
        return Some(Cmd::Remember(if cut.is_empty() { rest.to_string() } else { cut.to_string() }));
    }
    if is(&["что ты помнишь", "что ты обо мне знаешь", "что ты обо знаешь", "что ты знаешь обо", "что ты про знаешь", "что знаешь обо", "что ты запомнила", "что ты запомнил", "покажи память", "что в памяти", "что ты знаешь обо мне", "что помнишь"]) {
        return Some(Cmd::ListMemory);
    }
    if is(&["забудь все", "очисти память", "сотри память", "забудь всё что знаешь"]) {
        return Some(Cmd::ForgetAll);
    }
    if is(&["забудь последнее", "забудь это", "не запоминай это", "забудь последнее что запомнила"]) {
        return Some(Cmd::ForgetLast);
    }
    if is(&["забудь разговор", "начнем заново", "новый разговор", "забудь о чем мы говорили", "начни заново"]) {
        return Some(Cmd::ForgetTalk);
    }
    if let Some(rest) = after(t, &["забудь про", "забудь о", "забудь что", "забудь"]) {
        return Some(Cmd::Forget(rest.into()));
    }
    // the card
    if is(&["закрепи", "закрепи текст", "закрепи ответ", "закрепи карточку", "не убирай", "оставь", "оставь текст", "оставь на экране", "закрепи это", "закрепи там", "закрепи тут", "закрепи здесь", "закрепи окно ответа", "оставь там", "оставь здесь", "оставь тут"]) {
        return Some(Cmd::CardPin(true));
    }
    if is(&["открепи", "открепи текст", "открепи ответ", "открепи карточку", "открепи окно ответа", "можешь убрать"]) {
        return Some(Cmd::CardPin(false));
    }
    if is(&[
        "убери", "убери текст", "убери ответ", "убери карточку", "скрой", "скрой текст", "скрой ответ", "спрячь", "спрячь текст", "закрой карточку",
        "закрой текст", "закрой ответ", "убери окно ответа", "закрой окно ответа", "скрой окно ответа", "понятно", "понял", "поняла", "спасибо", "все понятно", "ясно", "хорошо спасибо",
    ]) {
        return Some(Cmd::CardHide);
    }
    if is(&["покажи еще раз", "повтори ответ", "покажи ответ", "что ты сказала", "что ты сказал", "верни текст", "верни ответ", "покажи снова"]) {
        return Some(Cmd::CardShow);
    }
    if let Some(c) = look_phrase(t) {
        return Some(Cmd::Look(c));
    }
    const COLOR: [&str; 12] = [
        "сделай текст", "перекрась текст в", "перекрась в", "перекрась текст", "перекрась", "покрась текст в", "покрась в", "цвет текста",
        "текст", "сделай карточку", "сделай буквы", "смени цвет на",
    ];
    if let Some(rest) = after(t, &COLOR).filter(|r| r.split(' ').count() <= 3) {
        if let Some(c) = crate::memory::color_of(rest) {
            return Some(Cmd::CardColor(c.into()));
        }
        if ["обычным", "обычный", "как было", "по умолчанию", "стандартным"].iter().any(|w| rest.contains(w)) {
            return Some(Cmd::CardColor(String::new()));
        }
    }
    if is(&["верни цвет", "обычный цвет", "верни обычный цвет"]) {
        return Some(Cmd::CardColor(String::new()));
    }
    if let Some(c) = card_size(t) {
        return Some(c);
    }
    const MOVE: [&str; 12] = [
        "перенеси текст", "перенеси карточку", "перенеси ответ", "перенеси", "подвинь текст", "подвинь карточку", "подвинь", "передвинь", "сдвинь",
        "поставь текст", "поставь карточку", "текст",
    ];
    // "по умолчанию встань", "верни карточку на место", "встань на место"
    {
        let ws = t.split(' ').count();
        let usual = ["по умолчанию", "на место", "на свое место", "как было по умолчанию", "в обычное место", "на обычное место"].iter().any(|w| t.contains(w));
        let what = ["встань", "вернись", "верни", "поставь", "перенеси", "иди", "подвинь", "карточк", "ответ", "окно", "текст", "плашк"].iter().any(|w| t.contains(w));
        if usual && what && ws <= 7 && look_phrase(t).is_none() {
            return Some(Cmd::CardPlace(String::new()));
        }
    }
    if let Some(rest) = after(t, &MOVE) {
        // "перенеси окно ответа в левый верхний угол": what is moved, then where
        const WHAT: [&str; 14] = [
            "окно ответа", "окно с ответом", "окошко ответа", "окошко с ответом", "окно ответов", "карточку ответа", "ответ", "ответы", "карточку",
            "плашку", "надпись", "подсказку", "текст ответа", "окошко",
        ];
        let rest = after(rest, &WHAT).unwrap_or(rest);
        if rest.split(' ').count() <= 5 && crate::memory::place_of(rest, (0, 1)).is_some() {
            return Some(Cmd::CardPlace(rest.into()));
        }
    }
    // "отправь окно ответа в левый угол", "в левый верхний угол окно ответа": any verb, the card is named
    if ["окно ответа", "окна ответа", "окошко ответа", "карточку ответа", "окно с ответом"].iter().any(|w| t.contains(w))
        && t.split(' ').count() <= 12
        && !["почему", "зачем", "как", "где", "что", "не"].iter().any(|w| t.split(' ').any(|x| x == *w))
        && crate::memory::place_of(t, (0, 1)).is_some()
    {
        return Some(Cmd::CardPlace(t.into()));
    }
    // the screen: rings, drawings
    if is(&["нажми туда", "нажми на нее", "нажми на него", "кликни туда", "нажми здесь", "нажми там", "туда нажми", "нажми на это", "кликни на нее", "нажми на метку"]) {
        return Some(Cmd::ClickMark);
    }
    if is(&["убери последнее", "сотри последнее", "отмени рисунок", "убери последний рисунок", "убери последнюю"]) {
        return Some(Cmd::InkUndo);
    }
    if is(&[
        "убери рисунок", "убери рисунки", "сотри рисунок", "сотри рисунки", "убери надпись", "сотри надпись", "убери надписи", "убери слово",
        "убери с экрана", "убери это с экрана", "убери текст с экрана", "сотри с экрана", "убери нарисованное", "очисти рисунки", "сотри все", "очисти экран", "убери все с экрана", "убери метку", "убери метки",
        "убери стрелку", "убери стрелки", "убери круг", "убери все", "убери рисование", "убери каракули",
    ]) {
        return Some(Cmd::InkClear);
    }
    if let Some(rest) = after(t, &["где тут", "где здесь", "покажи где", "куда нажать", "куда тут нажать", "куда здесь нажать", "как тут", "как здесь", "где на экране", "где в этом окне", "покажи куда нажать"]) {
        return Some(Cmd::Point(rest.into()));
    }
    let first = t.split(' ').next().unwrap_or("");
    if ["нарисуй", "обведи", "подчеркни", "зачеркни", "нарисовать"].contains(&first)
        || after(t, &["покажи стрелкой", "выдели на экране", "напиши на экране", "отметь на экране", "покажи на экране"]).is_some()
    {
        return Some(Cmd::Draw(raw.trim().to_string()));
    }
    None
}

/// "перемотай на 30 секунд вперед", "назад на минуту", "перемотай на 1 30", "на 2 минуты".
fn seek_phrase(t: &str) -> Option<Cmd> {
    use crate::media::Act;
    let rest = after(t, &["перемотай на", "промотай на", "мотни на", "перемотай", "отмотай на", "вперед на", "назад на", "включи с", "поставь на", "перейди на"])?;
    let back = t.contains("назад") || t.starts_with("отмотай");
    let fwd = t.contains("вперед");
    let clean: String = rest.split(' ').filter(|w| !["вперед", "назад", "минуте", "секунде"].contains(w)).collect::<Vec<_>>().join(" ");
    let words: Vec<&str> = clean.split(' ').filter(|w| !w.is_empty()).collect();
    // "1 30" (1:30), "минуту тридцать", "2 минуты" …
    let secs = match words.as_slice() {
        [m, s] if m.chars().all(|c| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit()) && s.len() == 2 => m.parse::<u64>().ok()? * 60 + s.parse::<u64>().ok()?,
        _ => match phrases::duration(&clean) {
            Some(s) => s,
            None => {
                // "минуту тридцать", "две минуты двадцать"
                let at = words.iter().position(|w| w.starts_with("минут"))?;
                let m = if at == 0 { 1 } else { phrases::number(&words[..at]).map(|(n, _)| n)? };
                let s = phrases::number(&words[at + 1..]).map(|(n, _)| n).unwrap_or(0);
                m * 60 + s
            }
        },
    };
    let secs = secs.min(6 * 3600) as i32;
    Some(Cmd::Media(if back {
        Act::SeekBy(-secs)
    } else if fwd {
        Act::SeekBy(secs)
    } else {
        Act::SeekTo(secs as u32)
    }))
}

/// "сделай фон синим", "фон прозрачнее", "прозрачность фона 50 процентов", "букву эн красной",
/// "увеличь значок", "перенеси букву н вправо", "верни всё по умолчанию".
fn look_phrase(t: &str) -> Option<LookCmd> {
    let w: Vec<&str> = t.split(' ').collect();
    let has = |l: &[&str]| l.iter().any(|x| t.contains(x));
    if [
        "верни все по умолчанию", "верни все как было", "сбрось вид", "сбрось внешний вид", "стандартный вид", "верни стандартный вид", "все по умолчанию",
        "верни вид по умолчанию", "верни вид", "сбрось все", "сбрось оформление", "верни оформление", "все как было по умолчанию",
    ]
    .contains(&t)
    {
        return Some(LookCmd::Reset);
    }
    if w.len() > 10 {
        return None;
    }
    const MASCOT: [&str; 12] = ["маскот", "паук", "паучк", "паучок", "огонек", "огонька", "огоньк", "ежик", "ежика", "робот", "мыш", "летуч"];
    let dot = w.iter().any(|x| ["n", "эн", "значок", "кружок", "кружочек", "буковку", "логотип", "лого"].contains(x) || MASCOT.iter().any(|m| x.starts_with(m)))
        || (has(&["букв"]) && w.iter().any(|x| *x == "н"));
    let usual = has(&["обычн", "по умолчанию", "как было", "стандартн", "на место", "на свое место"]);
    if dot {
        if let Some(c) = crate::memory::color_of(t) {
            return Some(LookCmd::DotColor(c.into()));
        }
        let up = has(&["больше", "крупн", "увеличь", "побольше"]);
        let down = has(&["меньше", "мельче", "уменьши", "поменьше"]);
        if up || down {
            return Some(LookCmd::DotSize(if up { 1 } else { -1 }));
        }
        if usual {
            return Some(LookCmd::DotPlace(String::new()));
        }
        if crate::memory::place_of(t, (0, 1)).is_some() && has(&["перенес", "подвин", "передвин", "сдвин", "постав", "перемест", "встань", "иди", "уйди", "отойди"]) {
            return Some(LookCmd::DotPlace(t.into()));
        }
        return None;
    }
    if !w.iter().any(|x| x.starts_with("фон")) {
        return None;
    }
    if has(&["непрозрачн", "плотн", "сплошн"]) {
        return Some(LookCmd::BgAlpha { set: Some(1.0), by: 0.0 });
    }
    if has(&["прозрачн"]) {
        // "прозрачность фона 50 процентов"
        let num = (0..w.len()).find_map(|i| crate::phrases::number(&w[i..]).filter(|(n, _)| (0..=100).contains(n)).map(|(n, _)| n));
        if let Some(n) = num.filter(|_| has(&["процент", "%"])) {
            // "прозрачность 70 %": seen through by 70 %
            return Some(LookCmd::BgAlpha { set: Some(1.0 - n as f32 / 100.0), by: 0.0 });
        }
        let less = has(&["менее", "меньше", "поменьше"]);
        return Some(LookCmd::BgAlpha { set: None, by: if less { 0.2 } else { -0.2 } });
    }
    if let Some(c) = crate::memory::color_of(t) {
        return Some(LookCmd::Bg(c.into()));
    }
    if usual {
        return Some(LookCmd::Bg(String::new()));
    }
    None
}

/// "сделай текст больше", "на весь экран", "шрифт поменьше", "обычный размер",
/// "размер текста на 20 пикселей меньше", "шрифт 30 пикселей".
fn card_size(t: &str) -> Option<Cmd> {
    let about_text = ["текст", "шрифт", "буквы", "карточку", "ответ", "надпись", "кегль"].iter().any(|w| t.split(' ').any(|x| x.starts_with(w)));
    let first = t.split(' ').next().unwrap_or("");
    let verb = ["сделай", "увеличь", "уменьши", "растяни", "покажи", "текст", "шрифт", "поставь", "давай", "размер"].contains(&first);
    // another program named: its own text, not the card's ("в ворде", "в клод коде")
    let elsewhere = t.split(' ').any(|w| ["в", "во"].contains(&w)) && !t.contains("в карточке") && !t.contains("в ответе") && !t.contains("на экране");
    if !(about_text || verb) || t.split(' ').count() > 11 || elsewhere && !t.contains("весь экран") {
        return None;
    }
    let has = |l: &[&str]| l.iter().any(|w| t.contains(w));
    let up = has(&["больше", "крупн", "увеличь", "побольше", "крупнее", "покрупнее", "жирн", "прибавь"]);
    let down = has(&["меньше", "мельче", "уменьши", "поменьше", "помельче", "маленьк", "убавь"]);
    // pixels, points: "на 20 пикселей", "20 px", "до 30"
    if about_text && has(&["пиксел", "пикс", "px", "пт", "пункт", "точек", "размер"]) {
        let words: Vec<&str> = t.split(' ').collect();
        let num = (0..words.len()).find_map(|i| phrases::number(&words[i..]).filter(|(n, _)| (1..=200).contains(n)).map(|(n, _)| (i, n as i32)));
        if let Some((i, n)) = num {
            let by = i > 0 && words[i - 1] == "на";
            if up || down {
                return Some(Cmd::CardPx { px: if down { -n } else { n }, set: false });
            }
            if !by || words.get(i.wrapping_sub(1)) == Some(&"до") {
                return Some(Cmd::CardPx { px: n, set: true });
            }
        }
    }
    if has(&["весь экран", "во весь экран", "на экран", "огромн", "гигант", "максимальн", "полный экран", "на всю"]) {
        return Some(Cmd::CardSize(9));
    }
    if !about_text {
        return None;
    }
    if has(&["обычн", "нормальн", "стандартн", "как было", "по умолчанию"]) && has(&["размер", "текст", "шрифт"]) {
        return Some(Cmd::CardSize(0));
    }
    if up {
        return Some(Cmd::CardSize(1));
    }
    if down {
        return Some(Cmd::CardSize(-1));
    }
    None
}

/// "открой калькулятор пай в вс код", "запусти калькулятор пай", "открой его",
/// "создай новый файл с расширением пай", "создай папку проекты на рабочем столе".
fn file_phrase(t: &str) -> Option<Cmd> {
    use crate::files::{editor_of, ext_of, place_of};
    let mut words: Vec<&str> = t.split(' ').collect();
    let verb = words[0];
    let run = ["запусти", "выполни", "запустить"].contains(&verb);
    let open = run || ["открой", "открыть", "покажи", "отрой", "откроет", "открою", "откройте"].contains(&verb);
    let create = ["создай", "сделай", "создать", "сделать"].contains(&verb);
    if !(open || create) || words.len() < 2 {
        return None;
    }
    words.remove(0);
    const IT: [&str; 14] = [
        "его", "ее", "это", "файл", "результат", "этот файл", "созданный файл", "что получилось", "сделанное", "то что получилось", "то что сделал",
        "то что ты сделал", "что сделал", "новый файл",
    ];
    let with_of = |run: bool| if run { "run".to_string() } else { String::new() };
    if open && IT.contains(&words.join(" ").as_str()) {
        return Some(Cmd::OpenFile { name: String::new(), ext: String::new(), place: String::new(), with: with_of(run) });
    }
    // where: "с рабочего стола", "на рабочем столе", "из загрузок"
    let mut place = "";
    if let Some(k) = (0..words.len()).find(|&k| ["с", "со", "из", "на", "в"].contains(&words[k]) && place_of(&words[k + 1..(k + 3).min(words.len())].join(" ")).is_some()) {
        let span = words[k + 1..(k + 3).min(words.len())].join(" ");
        place = place_of(&span).unwrap_or("");
        let n = if words.get(k + 1).is_some_and(|w| w.starts_with("рабоч")) { 3 } else { 2 };
        words.drain(k..(k + n).min(words.len()));
    }
    // in what: "в вс код", "в блокноте", "через пайчарм"
    let mut with = with_of(run);
    if let Some(k) = (0..words.len()).find(|&k| ["в", "во", "через"].contains(&words[k]) && editor_of(&words[k + 1..].join(" ")).is_some_and(|e| e != "browser")) {
        with = editor_of(&words[k + 1..].join(" ")).unwrap_or("").to_string();
        words.truncate(k);
    }
    // the extension: "калькулятор пай", "точка пай", "с расширением пай", "на питоне"
    let mut ext = String::new();
    let mut said_file = false;
    let mut name: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let last = i + 1 == words.len();
        if ["файл", "файлик", "новый", "новую", "пустой", "пустую"].contains(&w) {
            said_file |= w.starts_with("файл");
        } else if ["папку", "папка", "папочку"].contains(&w) && create {
            ext = "dir".into();
            said_file = true;
        } else if ["расширением", "расширения", "формата", "формат", "точка", "типа"].contains(&w) {
            if let Some(e) = words.get(i + 1).and_then(|x| ext_of(x)) {
                ext = e.into();
                i += 1;
            }
        } else if w == "на" && words.get(i + 1).is_some_and(|x| ["питоне", "пайтоне", "python"].contains(x)) {
            ext = "py".into();
            i += 1;
        } else if ["с", "под", "назови", "названием", "называется", "именем", "имя"].contains(&w) {
        } else if (last || words.get(i + 1).is_some_and(|x| ["в", "на", "с"].contains(x))) && i > 0 && ext.is_empty() && ext_of(w).filter(|e| e.len() >= 2 || w.len() == 1).is_some() {
            ext = ext_of(w).unwrap_or("").into();
        } else {
            name.push(w);
        }
        i += 1;
    }
    let name = name.join(" ");
    // "открой его в вс код": the file just made, in the program named
    if open && (IT.contains(&name.as_str()) || name.is_empty() && said_file) && (!with.is_empty() || !place.is_empty() || said_file) {
        return Some(Cmd::OpenFile { name: String::new(), ext, place: place.into(), with });
    }
    if create {
        // "создай калькулятор": a program to write, not an empty file
        let work = name.split(' ').any(|w| ["код", "программ", "котор", "чтобы", "игр", "скрипт", "сайт", "функци"].iter().any(|s| w.starts_with(s)));
        if !said_file || work || name.split(' ').count() > 4 {
            return None;
        }
        return Some(Cmd::NewFile { name, ext, place: place.into(), with });
    }
    // a file only when something says so; "открой калькулятор" is the program
    // "запусти" alone is not an editor: "запусти песню" must not run a file whose name sounds alike
    let editor = !with.is_empty() && with != "run";
    if ["песню", "песня", "музыку", "трек", "видео", "плейлист", "игру", "фильм", "радио"].iter().any(|m| name.split(' ').next() == Some(*m)) {
        return None;
    }
    if name.is_empty() || name.split(' ').count() > 5 || !(said_file || !ext.is_empty() || editor || !place.is_empty()) {
        return None;
    }
    Some(Cmd::OpenFile { name, ext, place: place.into(), with })
}

/// The word in a browser tab's title for a site said by its name: "ютуб" → "youtube".
pub fn site_word(name: &str) -> Option<String> {
    let n = normalize(name);
    // "браузер", "телеграм": programs, even when they also have a site
    if n.is_empty() || (!n.is_ascii() && !exe_names(&n).is_empty()) {
        return None;
    }
    let (_, url) = SITES.iter().find(|(said, _)| said.iter().any(|w| same_words(w, &n)))?;
    let host = url.split("//").nth(1)?.split('/').next()?;
    let parts: Vec<&str> = host.split('.').filter(|p| !["www", "m", "ru", "com", "org", "net", "md", "io", "tv", "me", "app"].contains(p)).collect();
    parts.first().map(|p| p.to_string())
}

/// The tab with the site in a browser: found by its title (the browser is gone through tab by tab)
/// and closed with Ctrl+W. Runs off the UI thread.
pub fn close_tab(word: &str) -> Result<String, String> {
    const BROWSERS: [&str; 7] = ["chrome", "msedge", "firefox", "opera", "browser", "brave", "vivaldi"];
    let w = word.to_lowercase();
    let browsers: Vec<(isize, String, String)> =
        crate::system::windows().into_iter().filter(|(_, exe, _)| BROWSERS.iter().any(|b| exe.trim_end_matches(".exe") == *b)).collect();
    if browsers.is_empty() {
        return Err("Браузер не открыт".into());
    }
    let shows = |h: isize| crate::wintext::title(h).to_lowercase().contains(&w);
    // the active tab of some window already shows it
    if let Some((h, ..)) = browsers.iter().find(|(h, ..)| shows(*h)) {
        crate::native::focus_window(*h);
        std::thread::sleep(Duration::from_millis(250));
        press(&[VK_CTRL, 0x57], 1);
        return Ok(format!("Закрыл вкладку {word}"));
    }
    // otherwise through the tabs of each window, back to where it started
    for (h, ..) in &browsers {
        crate::native::focus_window(*h);
        std::thread::sleep(Duration::from_millis(250));
        let start = crate::wintext::title(*h);
        for _ in 0..25 {
            press(&[VK_CTRL, VK_TAB], 1);
            std::thread::sleep(Duration::from_millis(220));
            if shows(*h) {
                press(&[VK_CTRL, 0x57], 1);
                return Ok(format!("Закрыл вкладку {word}"));
            }
            if crate::wintext::title(*h) == start {
                break;
            }
        }
    }
    Err(format!("Не нашёл вкладку {word}"))
}

fn is_domain(w: &str) -> bool {
    let w = w.trim_end_matches('/');
    let Some((name, tld)) = w.rsplit_once('.') else { return false };
    !name.is_empty()
        && (2..=6).contains(&tld.len())
        && tld.chars().all(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// Volume and brightness by numbers, timers, sums.
fn numbers_and_time(t: &str) -> Option<Cmd> {
    let num_after = |rest: &str| {
        let words: Vec<&str> = rest.split(' ').filter(|w| !["на", "в", "до", "процентов", "процента", "процент"].contains(w)).collect();
        let (n, used) = phrases::number(&words)?;
        (used == words.len() && n <= 100).then_some(n as u8)
    };
    const VOLUME: [&str; 9] = [
        "громкость", "поставь громкость", "сделай громкость", "звук", "сделай звук", "поставь звук", "установи громкость", "громкость звука", "выставь громкость",
    ];
    if let Some(n) = after(t, &VOLUME).and_then(num_after) {
        return Some(Cmd::Volume { set: Some(n), by: 0 });
    }
    if let Some(n) = after(t, &["громче на", "прибавь на", "прибавь громкость на", "увеличь громкость на"]).and_then(num_after) {
        return Some(Cmd::Volume { set: None, by: n as i32 });
    }
    if let Some(n) = after(t, &["тише на", "убавь на", "убавь громкость на", "уменьши громкость на"]).and_then(num_after) {
        return Some(Cmd::Volume { set: None, by: -(n as i32) });
    }
    if let Some(n) = after(t, &["яркость", "поставь яркость", "сделай яркость", "установи яркость", "выставь яркость"]).and_then(num_after) {
        return Some(Cmd::Brightness { set: Some(n), by: 0 });
    }
    if let Some(n) = after(t, &["ярче на", "прибавь яркость на"]).and_then(num_after) {
        return Some(Cmd::Brightness { set: None, by: n as i32 });
    }
    if let Some(n) = after(t, &["темнее на", "убавь яркость на"]).and_then(num_after) {
        return Some(Cmd::Brightness { set: None, by: -(n as i32) });
    }
    // timers: "таймер на 5 минут", "засеки 3 минуты", "напомни через 10 минут выключить чайник"
    const TIMER: [&str; 10] = [
        "поставь таймер на", "поставь таймер", "таймер на", "таймер", "засеки", "заведи таймер на", "запусти таймер на", "включи таймер на",
        "поставь будильник через", "разбуди через",
    ];
    if let Some(secs) = after(t, &TIMER).and_then(phrases::duration) {
        return Some(Cmd::Timer { secs, label: String::new() });
    }
    if let Some(rest) = after(t, &["напомни через", "напомни"]) {
        // the time, then what to remind of: the longest start that reads as a time
        let words: Vec<&str> = rest.split(' ').collect();
        for k in (1..=words.len().min(5)).rev() {
            if let Some(secs) = phrases::duration(&words[..k].join(" ")) {
                let label = words[k..].join(" ");
                let label = label.strip_prefix("что ").or_else(|| label.strip_prefix("чтобы ")).unwrap_or(&label).to_string();
                return Some(Cmd::Timer { secs, label });
            }
        }
    }
    let sum = after(t, &["сколько будет", "посчитай", "вычисли", "сколько", "реши"]).unwrap_or(t);
    phrases::calc(sum).map(|r| Cmd::Say(format!("{} = {r}", sum.trim())))
}

/// "нажми на подписаться", "кликни по настройкам", "правый клик по файлу", "нажми 5", "нажми контрол c".
fn clicks(t: &str) -> Option<Cmd> {
    const CLICK: [&str; 16] = [
        "нажми на кнопку", "нажми кнопку", "нажми на", "кликни по", "кликни на", "кликни", "клик по", "клик на", "щелкни по", "щелкни на",
        "ткни на", "ткни в", "ткни", "выбери", "нажми по", "нажми",
    ];
    const DOUBLE: [&str; 4] = ["двойной клик по", "двойной клик на", "дважды кликни по", "дважды нажми на"];
    const RIGHT: [&str; 6] = [
        "правый клик по", "правый клик на", "нажми правой кнопкой на", "нажми правой кнопкой по", "кликни правой кнопкой по", "правой кнопкой по",
    ];
    if let Some(x) = after(t, &RIGHT) {
        return Some(Cmd::Click { target: x.into(), how: 2 });
    }
    if let Some(x) = after(t, &DOUBLE) {
        return Some(Cmd::Click { target: x.into(), how: 1 });
    }
    let target = after(t, &CLICK)?;
    // "нажми 5", "нажми номер пять"
    let words: Vec<&str> = target.split(' ').filter(|w| *w != "номер").collect();
    if let Some((n, used)) = phrases::number(&words) {
        if used == words.len() && n > 0 {
            return Some(Cmd::ClickNumber(n as u32));
        }
    }
    if let Some(k) = combo(target) {
        return Some(Cmd::Combo(k, 1));
    }
    (target.split(' ').count() <= 6).then(|| Cmd::Click { target: target.into(), how: 0 })
}

/// Several commands in one breath: "открой ютуб и прокрути вниз", "громче, потом следующий трек".
/// Only when every part is a ready command; otherwise the whole phrase is taken as one.
pub fn parse_all(text: &str) -> Option<Vec<Cmd>> {
    let whole = parse(text);
    if matches!(whole, Some(Cmd::Project { .. }) | Some(Cmd::TypeInto { .. }) | Some(Cmd::Type(_)) | Some(Cmd::Task(_)) | Some(Cmd::Say(_))) {
        return whole.map(|c| vec![c]);
    }
    let splitter = regex::Regex::new(r"(?i)\s*[,;]?\s+(?:а потом|и потом|потом|затем|после этого|и ещё|и еще|и)\s+|\s*[,;]\s+").ok()?;
    let parts: Vec<&str> = splitter.split(text).map(str::trim).filter(|p| !p.is_empty()).collect();
    if (2..=6).contains(&parts.len()) {
        let cmds: Option<Vec<Cmd>> = parts.iter().map(|p| parse(p)).collect();
        if let Some(c) = cmds {
            return Some(c);
        }
    }
    whole.map(|c| vec![c])
}

// ---------- what the list does not cover: the AI says what was meant ----------

/// "Stop listening."
pub fn is_stop(text: &str) -> bool {
    ["хватит слушать", "не слушай", "перестань слушать", "отбой"].contains(&normalize(text).as_str())
}

/// Record the name anew.
pub fn is_new_voice(text: &str) -> bool {
    ["перезапиши голос", "новое имя", "смени имя", "запиши голос заново"].contains(&normalize(text).as_str())
}

/// "Не то", "не туда", "ты не понял": what was just done was not what was meant.
pub fn is_wrong(text: &str) -> bool {
    const WRONG: [&str; 18] = [
        "не то", "не так", "не туда", "не это", "это не то", "неправильно", "не правильно", "не то сделал", "ты не понял", "ты не поняла", "не тот",
        "не та", "не туда нажал", "нет не то", "нет не так", "не то открыл", "это не то что я просил", "я не это просил",
    ];
    WRONG.contains(&normalize(text).as_str())
}

/// Asks for something to be done, so it is worth asking the AI what exactly.
#[allow(dead_code)]
pub fn is_request(text: &str) -> bool {
    const VERBS: [&str; 12] = ["открой", "открыть", "запусти", "включи", "поставь", "найди", "поищи", "покажи", "сыграй", "зайди", "перейди", "вруби"];
    normalize(text).split(' ').next().is_some_and(|w| VERBS.contains(&w))
}

/// Puts right what was just done: "нет, …", "а теперь …".
#[allow(dead_code)]
pub fn is_correction(text: &str) -> bool {
    const FIRST: [&str; 8] = ["нет", "не", "а", "лучше", "теперь", "еще", "только", "другое"];
    normalize(text).split(' ').next().is_some_and(|w| FIRST.contains(&w))
}

/// Said without the name right after something was done: is it meant for the assistant at all,
/// or is it a video or a conversation in the room?
#[allow(dead_code)]
pub fn is_follow_up(text: &str) -> bool {
    const QUESTION: [&str; 10] = ["что", "как", "почему", "зачем", "сколько", "кто", "где", "когда", "какой", "объясни"];
    parse(text).is_some() || is_request(text) || is_correction(text) || is_stop(text) || normalize(text).split(' ').next().is_some_and(|w| QUESTION.contains(&w))
}

/// Claude Code without a window: it works on its own (its "auto" mode lets the safe steps through
/// and stops the risky ones without asking anyone) and its last words are the result.
/// Blocks until it is done: run it off the UI thread.
pub fn run_task(task: &str, model: &str, session: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let exe = crate::llm::claude_exe().ok_or("Claude Code не установлен")?;
    let dir = crate::files::tasks_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let show = |p: Option<PathBuf>| p.map_or(String::from("?"), |p| p.display().to_string());
    let about = format!(
        "Задачу продиктовали голосом по-русски: слова могут быть распознаны с ошибками, понимай по смыслу. \
         Ты работаешь в фоне на Windows-компьютере пользователя: он не видит тебя и не может ответить, поэтому ничего не спрашивай — \
         доведи задачу до конца сам, выбирая разумные варианты. Рабочий стол: {desk}. Документы: {docs}. Загрузки: {down}. \
         Если место не названо, сохраняй результат на рабочий стол. Не удаляй и не перезаписывай чужие файлы, ничего не отправляй \
         и не покупай. Проверь, что сделанное работает (например, запусти скрипт на синтаксис), если это быстро. \
         В конце 1–2 предложениями по-русски скажи, что сделал, а последней строкой напиши \
         FILES: полные пути созданных или изменённых файлов через | (или FILES: -).",
        desk = show(dirs::desktop_dir()),
        docs = show(dirs::document_dir()),
        down = show(dirs::download_dir()),
    );
    let about = if crate::i18n::is_en() { format!("{about} {}", crate::llm::AGENT_IN_ENGLISH) } else { about };
    let go = |mode: &str| {
        let mut c = std::process::Command::new(&exe);
        c.args(["-p", "--model", model, "--permission-mode", mode, "--session-id", session, "--output-format", "json", "--append-system-prompt", &about]);
        for d in [dirs::desktop_dir(), dirs::document_dir(), dirs::download_dir()].into_iter().flatten() {
            c.arg("--add-dir").arg(d);
        }
        if mode != "auto" {
            c.arg("--allowedTools").args(["Read", "Write", "Edit", "Glob", "Grep", "Bash(python:*)", "Bash(py:*)", "Bash(pip:*)", "Bash(mkdir:*)", "Bash(dir:*)", "Bash(ls:*)"]);
        }
        c.arg("--disallowedTools").args(["Bash(rm:*)", "Bash(del:*)", "Bash(rmdir:*)", "Bash(rd:*)", "Bash(format:*)", "Bash(shutdown:*)", "Bash(git push:*)"]);
        c.arg("--").arg(task).current_dir(&dir).stdin(std::process::Stdio::null()).creation_flags(NO_WINDOW).output()
    };
    let mut out = go("auto").map_err(|e| e.to_string())?;
    let said = |o: &std::process::Output| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok();
    // an account without the auto mode: edits only, the rest is refused
    if said(&out).is_none() && String::from_utf8_lossy(&out.stderr).to_lowercase().contains("auto") {
        out = go("acceptEdits").map_err(|e| e.to_string())?;
    }
    let v = said(&out).ok_or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect::<String>();
        if err.is_empty() { "Claude Code не ответил".to_string() } else { crate::llm::explain_cli("Claude Code", &err).unwrap_or(err) }
    })?;
    let text = v["result"].as_str().unwrap_or("").trim().to_string();
    if v["is_error"].as_bool() == Some(true) {
        return Err(if text.is_empty() { "Claude Code не справился".into() } else { crate::llm::explain_cli("Claude Code", &text).unwrap_or(text) });
    }
    Ok(text)
}

/// The result's last line "FILES: a | b": the files, and the words without it.
pub fn task_files(result: &str) -> (String, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut words = Vec::new();
    for line in result.lines() {
        let l = line.trim().trim_start_matches(['*', '`']);
        match l.strip_prefix("FILES:").or_else(|| l.strip_prefix("Files:")) {
            Some(list) => files.extend(
                list.split('|').map(|p| p.trim().trim_matches(['`', '*', '"', ' '])).filter(|p| p.len() > 3).map(PathBuf::from),
            ),
            None => words.push(line),
        }
    }
    (words.join("\n").trim().to_string(), files)
}

/// The program files a spoken name stands for.
pub fn exe_names(name: &str) -> Vec<String> {
    const KNOWN: &[(&[&str], &[&str])] = &[
        (&["браузер", "интернет"], &["chrome", "msedge", "firefox", "opera", "browser", "brave", "vivaldi"]),
        (&["хром", "chrome"], &["chrome"]),
        (&["эдж", "edge"], &["msedge"]),
        (&["телеграм", "телеграмм"], &["telegram"]),
        (&["дискорд"], &["discord"]),
        (&["стим"], &["steam"]),
        (&["спотифай"], &["spotify"]),
        (&["блокнот"], &["notepad"]),
        (&["калькулятор"], &["calculator"]),
        (&["проводник"], &["explorer"]),
        (&["юнити"], &["unity"]),
        (&["блендер"], &["blender"]),
        (&["ворд"], &["winword"]),
        (&["эксель"], &["excel"]),
        (&["пауэрпоинт"], &["powerpnt"]),
        (&["вс код", "код", "вижуал студио код"], &["code"]),
        (&["обс"], &["obs64", "obs"]),
        (&["вотсап", "ватсап"], &["whatsapp"]),
        (&["вайбер"], &["viber"]),
        (&["зум"], &["zoom"]),
        (&["фотошоп"], &["photoshop"]),
        (&["диспетчер задач"], &["taskmgr"]),
        (&["паинт", "пейнт", "пэйнт"], &["mspaint"]),
        (&["терминал", "консоль"], &["windowsterminal", "cmd", "powershell"]),
        (&["настройки", "параметры"], &["systemsettings"]),
        (&["эпик", "эпик геймс"], &["epicgameslauncher"]),
        (&["торрент"], &["qbittorrent", "utorrent"]),
        (&["оперу", "опера"], &["opera"]),
        (&["файрфокс"], &["firefox"]),
        (&["яндекс браузер"], &["browser"]),
    ];
    match KNOWN.iter().find(|(said, _)| said.iter().any(|w| same_words(w, name))) {
        Some((_, exes)) => exes.iter().map(|e| e.to_string()).collect(),
        None if name.is_ascii() && name.len() >= 3 => vec![name.replace(' ', "")],
        None => Vec::new(),
    }
}

/// Asks every window of the program to close (it may still ask about unsaved work).
fn close_app(name: &str) -> usize {
    use windows::core::BOOL;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};
    let exes = exe_names(name);
    if exes.is_empty() {
        return 0;
    }
    let mut found: Vec<HWND> = Vec::new();
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lp.0 as *mut Vec<HWND>) };
        if unsafe { IsWindowVisible(h) }.as_bool() {
            list.push(h);
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    let mut closed = 0;
    for h in found {
        let exe = crate::native::process_name(h.0 as isize);
        // "explorer" also draws the taskbar and the desktop: only its folder windows
        if exe == "explorer.exe" && crate::wintext::title(h.0 as isize).is_empty() {
            continue;
        }
        if exes.iter().any(|e| exe.trim_end_matches(".exe") == e || (e.len() > 4 && exe.contains(e.as_str()))) {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            closed += 1;
        }
    }
    closed
}

// ---------- projects ----------

fn project_phrase(t: &str) -> Option<Cmd> {
    let unity = t.contains("юнити") || t.contains("unity");
    let claude = ["клод код", "клауд код", "claude code", "клод коде", "клодкод"].iter().any(|c| t.contains(c));
    let latest = t.contains("последн");
    // "сделай новый проект в юнити" is work for Claude, not opening
    if ["сделай", "создай", "задача", "поручи", "напиши"].iter().any(|w| t.starts_with(w)) {
        return None;
    }
    if !(unity || claude) || !(latest || t.contains("проект") || t.contains("папк")) {
        return None;
    }
    // the words after "проект"/"папке", without the program names
    const SKIP: [&str; 14] = ["в", "и", "с", "юнити", "unity", "клод", "клауд", "код", "коде", "claude", "code", "нем", "открой", "запусти"];
    let name = (!latest)
        .then(|| {
            let at = t.find("проект").or_else(|| t.find("папк"))?;
            let tail = t[at..].split_once(' ').map(|x| x.1).unwrap_or("");
            let words: Vec<&str> = tail.split(' ').take_while(|w| !SKIP.contains(w)).collect();
            (!words.is_empty()).then(|| words.join(" "))
        })
        .flatten();
    Some(Cmd::Project { unity, claude, name })
}

#[derive(Clone, Debug)]
pub struct Project {
    pub title: String,
    pub path: PathBuf,
    /// the Unity version it was made in (not a Unity project: none)
    pub unity: Option<String>,
    modified: u64,
}

/// Unity Hub's projects, then the other folders next to them; the newest first.
pub fn projects() -> Vec<Project> {
    let mut list: Vec<Project> = Vec::new();
    let hub = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"UnityHub\projects-v1.json"));
    let json: serde_json::Value = hub.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if let Some(map) = json["data"].as_object() {
        for v in map.values() {
            let (Some(title), Some(path)) = (v["title"].as_str(), v["path"].as_str()) else { continue };
            list.push(Project {
                title: title.into(),
                path: path.into(),
                unity: v["version"].as_str().map(String::from),
                modified: v["lastModified"].as_u64().unwrap_or(0),
            });
        }
    }
    let parents: std::collections::BTreeSet<PathBuf> = list.iter().filter_map(|p| p.path.parent().map(Path::to_path_buf)).collect();
    for dir in parents {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if !path.is_dir() || list.iter().any(|p| p.path == path) {
                continue;
            }
            let modified = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
            list.push(Project { title: e.file_name().to_string_lossy().into(), path, unity: None, modified });
        }
    }
    list.sort_by(|a, b| b.modified.cmp(&a.modified));
    list
}

/// Russian letters as Latin ones, then only the consonants: "кор хантер" and "CoreHunter" both
/// give "krhntr".
pub fn skeleton(s: &str) -> String {
    const RU: [(char, &str); 33] = [
        ('а', "a"), ('б', "b"), ('в', "v"), ('г', "g"), ('д', "d"), ('е', "e"), ('ё', "e"), ('ж', "zh"), ('з', "z"), ('и', "i"), ('й', "y"),
        ('к', "k"), ('л', "l"), ('м', "m"), ('н', "n"), ('о', "o"), ('п', "p"), ('р', "r"), ('с', "s"), ('т', "t"), ('у', "u"), ('ф', "f"),
        ('х', "h"), ('ц', "ts"), ('ч', "ch"), ('ш', "sh"), ('щ', "sch"), ('ъ', ""), ('ы', "y"), ('ь', ""), ('э', "e"), ('ю', "yu"), ('я', "ya"),
    ];
    let latin: String = s.to_lowercase().chars().map(|c| RU.iter().find(|(r, _)| *r == c).map_or(c.to_string(), |(_, l)| l.to_string())).collect();
    let latin = latin.replace("ph", "f").replace("ck", "k").replace('c', "k").replace('q', "k").replace('w', "v").replace('x', "ks");
    let mut out = String::new();
    for ch in latin.chars().filter(|c| c.is_ascii_alphanumeric() && !"aeiouy".contains(*c)) {
        if !out.ends_with(ch) {
            out.push(ch);
        }
    }
    out
}

/// The project meant: the newest one, or the one whose name sounds the same.
pub fn find_project(list: &[Project], name: Option<&str>, unity: bool) -> Option<Project> {
    let fits = |p: &&Project| !unity || p.unity.is_some();
    let Some(name) = name else { return list.iter().find(fits).cloned() };
    let want = skeleton(name);
    if want.len() < 2 {
        return None;
    }
    list.iter().filter(fits).find(|p| skeleton(&p.title) == want).or_else(|| list.iter().filter(fits).find(|p| want.len() >= 3 && skeleton(&p.title).contains(&want))).cloned()
}

pub fn pick_prompt(list: &[Project], said: &str) -> String {
    let names: Vec<String> = list.iter().take(30).enumerate().map(|(i, p)| format!("{}. {}", i + 1, p.title)).collect();
    format!("Проекты на компьютере:\n{}\nГолосом (с ошибками распознавания) сказано: «{said}». Какой проект имелся в виду? Ответь только его номером, или 0, если ни один не подходит.", names.join("\n"))
}

pub fn picked(list: &[Project], reply: &str) -> Option<Project> {
    let n: usize = reply.trim().split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty())?.parse().ok()?;
    list.get(n.checked_sub(1)?).cloned()
}

fn unity_editor(version: &str) -> Option<PathBuf> {
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"].iter().filter_map(std::env::var_os).map(|p| PathBuf::from(p).join(r"Unity\Hub\Editor")).collect();
    roots.iter().flat_map(|r| [r.join(version), r.join(format!("{version}-x86_64"))]).map(|d| d.join(r"Editor\Unity.exe")).find(|p| p.is_file())
}

pub fn open_in_unity(p: &Project) -> Result<(), String> {
    let version = p.unity.as_deref().ok_or_else(|| format!("«{}» — не проект Unity", p.title))?;
    let exe = unity_editor(version).ok_or_else(|| format!("Не нашёл Unity {version}"))?;
    std::process::Command::new(exe).arg("-projectPath").arg(&p.path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Claude Code in its own terminal, in the project's folder: an ordinary session of the user's.
pub fn open_claude_in(p: &Project, session: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = crate::llm::claude_exe().ok_or("Claude Code не установлен")?;
    std::process::Command::new(exe).args(["--session-id", session]).current_dir(&p.path).creation_flags(0x10).spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---------- asking first ----------

/// What to ask before doing it, when it cannot be undone easily.
pub fn confirm_question(cmd: &Cmd) -> Option<String> {
    match cmd {
        Cmd::Close(name) => Some(format!("Закрыть «{name}»?")),
        Cmd::Lock => Some("Заблокировать компьютер?".into()),
        Cmd::Confirm(q, _) => Some(q.clone()),
        Cmd::ForgetAll => Some("Забыть всё, что я помню о тебе?".into()),
        Cmd::Power(k) => Some(["Выключить компьютер?", "Перезагрузить компьютер?", "Перевести компьютер в сон?", "Выйти из системы?"][(*k as usize).min(3)].into()),
        Cmd::Delete => Some("Удалить выделенное?".into()),
        Cmd::Send => Some("Отправить?".into()),
        Cmd::ClickAt { name, risky: true, .. } => Some(format!("Нажать «{name}»?")),
        _ => None,
    }
}

fn first_word(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).unwrap_or("").replace('ё', "е")
}

pub fn is_yes(text: &str) -> bool {
    // "да нет", "давай не надо", "можно не сейчас": a no after all
    let lower = text.to_lowercase().replace('ё', "е");
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().skip(1).any(|w| ["нет", "не", "ненадо", "отмена", "стоп", "no", "not"].contains(w)) {
        return false;
    }
    ["да", "ага", "угу", "конечно", "давай", "подтверждаю", "делай", "верно", "можно", "ок", "окей", "yes", "закрывай", "выполняй"].contains(&first_word(text).as_str())
}

pub fn is_no(text: &str) -> bool {
    ["нет", "не", "отмена", "отмени", "стоп", "неа", "no", "погоди", "подожди"].contains(&first_word(text).as_str())
}

/// What the AI is told about the screen: the window, the field with the cursor, what can be clicked.
pub struct Screen<'a> {
    pub title: &'a str,
    pub exe: &'a str,
    pub focused: &'a str,
    pub elems: &'a [crate::screen::Elem],
    /// what is drawn over the screen now ("" = nothing)
    pub drawn: &'a str,
}

/// "Открой стим и найди …": the Steam store inside the Steam app, not in the browser (when Steam
/// is installed: it owns `steam://` links). "Open Steam" then is not needed: the link opens it.
pub fn steam_in_app(cmds: &mut Vec<Cmd>, said: &str) {
    let t = normalize(said);
    let named = t.split(' ').any(|w| w.starts_with("стим") || w.starts_with("steam"));
    let installed = winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT).open_subkey("steam").is_ok();
    if !named || !installed || !cmds.iter().any(|c| matches!(c, Cmd::Url(u) if u.contains("store.steampowered.com"))) {
        return;
    }
    cmds.retain(|c| !matches!(c, Cmd::Open(n) if n.to_lowercase().contains("steam") || n.to_lowercase().contains("стим")));
    for c in cmds.iter_mut() {
        if let Cmd::Url(u) = c {
            if u.contains("store.steampowered.com") && !u.starts_with("steam://") {
                *u = format!("steam://openurl/{u}");
            }
        }
    }
}

/// "Реши это", "какой тут правильный ответ", "переведи этот абзац": about what is on the screen —
/// a picture of the screen goes to the AI, which answers on the card.
pub fn is_screen_task(text: &str) -> bool {
    let t = normalize(text);
    let w: Vec<&str> = t.split(' ').filter(|w| !w.is_empty()).collect();
    let first = w.first().copied().unwrap_or("");
    // "нажми на правильный ответ": solved and clicked; "нажми далее" is only a click
    if ["нажми", "кликни", "ткни", "тыкни", "клацни", "отметь"].contains(&first) {
        return t.contains("правильн") || t.contains("верн");
    }
    // "продолжай решать", "решай дальше"
    if t.contains("продолж") && t.contains("реш") {
        return true;
    }
    // "пройди тест", "пройди этот опрос"
    if first == "пройди" && (t.contains("тест") || t.contains("опрос") || t.contains("задани")) {
        return true;
    }
    const ABOUT: [&str; 25] = [
        "это", "этот", "эту", "эти", "тут", "здесь", "экране", "экран", "экрана", "задание", "задачу", "задача", "задачи", "задания", "вопрос", "вопросы",
        "тест", "пример", "примеры", "уравнение", "абзац", "текст", "страницу", "картинку", "правильный",
    ];
    let about = w.iter().any(|x| ABOUT.contains(x));
    // Whisper hears "реши" as "решит", "решите", "решай"
    let solve = first.starts_with("реш");
    let verb = solve || ["ответь", "объясни", "переведи", "прочитай", "прочти", "сделай", "посмотри", "выбери"].contains(&first);
    (verb && about && w.len() <= 10)
        || (w.len() <= 3 && solve)
        || (t.contains("выбери правильн"))
        || t.contains("правильный ответ")
        || t.contains("какой ответ")
        || t.contains("какой тут ответ")
        || (t.contains("какой") && t.contains("вариант") && (t.contains("тут") || t.contains("здесь") || t.contains("правильн")))
}

/// "Убери привет", "сотри надпись", "очисти": said while something is drawn, it means the drawing.
/// Said without the name: does it look like a request or a question at all? Plain talk in the room
/// ("я вчера ходил в магазин") is let go here, without spending the AI's limit on it. Loose on
/// "время 30", "время тридцать секунд", "без имени минуту": the follow-up window, in seconds.
fn follow_phrase(t: &str) -> Option<u32> {
    let rest = after(t, &["время без имени", "время после команды", "время", "слушай без имени", "без имени"])?;
    let words: Vec<&str> = rest.split(' ').filter(|w| !w.is_empty()).collect();
    let minutes = words.iter().any(|w| w.starts_with("минут"));
    let n = words.first().and_then(|w| w.parse::<u64>().ok()).or_else(|| phrases::number(&words).map(|(n, _)| n));
    let n = match n {
        Some(n) => n,
        None if minutes => 1,
        None => return None,
    };
    Some(((if minutes { n * 60 } else { n }) as u32).min(600))
}

/// The keys of a call program: Discord, Teams, Zoom, Google Meet, Skype; other programs get the
/// microphone key of Windows 11 (Win+Alt+K), which the call programs that support it understand.
pub fn call_keys(exe: &str, title: &str, what: u8) -> Option<&'static [u8]> {
    use crate::phrases::{VK_ALT, VK_CTRL, VK_SHIFT, VK_WIN};
    let meet = title.contains("meet") && is_browser_exe(exe);
    if exe.contains("discord") {
        return match what {
            0 => Some(&[VK_CTRL, VK_SHIFT, 0x4D]),
            2 => Some(&[VK_CTRL, VK_SHIFT, 0x44]),
            _ => None,
        };
    }
    if exe.contains("teams") {
        return match what {
            0 => Some(&[VK_CTRL, VK_SHIFT, 0x4D]),
            1 => Some(&[VK_CTRL, VK_SHIFT, 0x4F]),
            3 => Some(&[VK_CTRL, VK_SHIFT, 0x48]),
            4 => Some(&[VK_CTRL, VK_SHIFT, 0x4B]),
            _ => None,
        };
    }
    if exe.contains("zoom") {
        return match what {
            0 => Some(&[VK_ALT, 0x41]),
            1 => Some(&[VK_ALT, 0x56]),
            3 => Some(&[VK_ALT, 0x51]),
            4 => Some(&[VK_ALT, 0x59]),
            _ => None,
        };
    }
    if meet {
        return match what {
            0 => Some(&[VK_CTRL, 0x44]),
            1 => Some(&[VK_CTRL, 0x45]),
            4 => Some(&[VK_CTRL, VK_ALT, 0x48]),
            _ => None,
        };
    }
    if exe.contains("skype") {
        return match what {
            0 => Some(&[VK_CTRL, 0x4D]),
            1 => Some(&[VK_CTRL, VK_SHIFT, 0x4B]),
            3 => Some(&[VK_CTRL, VK_SHIFT, 0x48]),
            _ => None,
        };
    }
    (what == 0).then_some(&[VK_WIN, VK_ALT, 0x4B])
}

/// purpose: a request in the imperative, a question, "хочу / нужно / можешь …" pass.
pub fn looks_addressed(text: &str) -> bool {
    if text.contains('?') {
        return true;
    }
    let t = normalize(text);
    let words: Vec<&str> = t.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() || words.len() > 25 {
        return false;
    }
    // a question starts with its word ("что такое…", "а сколько…"); in the middle "что" is a link word
    const QUESTION: [&str; 19] = [
        "что", "как", "какой", "какая", "какое", "какие", "сколько", "где", "когда", "почему", "зачем", "кто", "куда", "откуда", "чем", "who", "what", "how", "where",
    ];
    const WANT: [&str; 11] = ["хочу", "хочется", "нужно", "нужна", "нужен", "надо", "можешь", "сможешь", "можно", "помоги", "давай"];
    const NOT_ASKING: [&str; 12] = ["очень", "есть", "здесь", "опять", "день", "мои", "твои", "свои", "они", "мы", "вы", "и"];
    // "открой", "погромче", and the infinitive of a request: "включить музыку", "открыть ютуб"
    const NOT_DOING: [&str; 8] = ["есть", "быть", "путь", "мать", "сеть", "пусть", "часть", "опять"];
    let imperative = |w: &str| {
        w.chars().count() >= 3
            && !NOT_ASKING.contains(&w)
            && !NOT_DOING.contains(&w)
            // the past ("были", "говорили", "сказали"), not "удали"
            && !(["ыли", "или", "ели", "ули", "яли"].iter().any(|e| w.ends_with(e)) || (w.ends_with("али") && w.chars().count() >= 6))
            && ["й", "и", "ь", "те", "че", "ше", "ее", "ть", "ться"].iter().any(|e| w.ends_with(e))
    };
    // two or three words with something in them: "погода на завтра", "курс доллара"; not "да ладно"
    const FILLER: [&str; 22] = [
        "да", "нет", "ага", "угу", "ладно", "ок", "окей", "хорошо", "понятно", "спасибо", "блин", "так", "вот", "это", "ясно", "ну", "а", "о", "ой", "эх", "хм", "ого",
    ];
    let short = words.len() <= 3 && words.iter().any(|w| !FILLER.contains(w) && w.chars().count() >= 4);
    let start = &words[..words.len().min(2)];
    let first = &words[..words.len().min(4)];
    short || start.iter().any(|w| QUESTION.contains(w)) || first.iter().any(|w| imperative(w)) || words.iter().any(|w| WANT.contains(w))
}

pub fn bare_next(text: &str) -> bool {
    ["следующий", "следующая", "следующее", "следующую", "пропусти", "скип", "скипни", "некст", "next", "дальше"].contains(&normalize(text).as_str())
}

pub fn is_wipe(text: &str) -> bool {
    let t = normalize(text);
    let first = t.split(' ').next().unwrap_or("");
    ["убери", "сотри", "стери", "удали", "очисти", "убрать", "стереть", "скрой", "спрячь"].contains(&first) && t.split(' ').count() <= 6
}

pub fn ai_prompt(said: &str, before: Option<(&str, &str)>, unaddressed: bool, context: &str, scr: &Screen) -> String {
    let unaddressed = if unaddressed {
        "Фраза могла быть сказана не помощнику. Если это явно не просьба и не вопрос к нему (разговор с другим человеком, звук из видео, мысли вслух), верни {\"do\":\"ignore\"}. Всё, что похоже на команду, — выполняй. Просьба в повелительном наклонении (реши, ответь, открой, включи, найди, переведи, сделай…) — всегда команда, не ignore.\n"
    } else {
        ""
    };
    let before = before.map_or(String::new(), |(asked, did)| {
        format!("Только что просили: «{asked}», и было сделано: «{did}». Новая фраза может продолжать или поправлять это — тогда сделай то, что имелось в виду.\n")
    });
    let drawn = if scr.drawn.is_empty() { String::new() } else { format!("Поверх экрана сейчас нарисовано: {}. Убрать — ink_clear.\n", scr.drawn) };
    let focused = if scr.focused.is_empty() { String::new() } else { format!("Курсор ввода сейчас в поле: {}.\n", scr.focused) };
    let elems = if scr.elems.is_empty() {
        "Элементы окна Windows не отдаёт (их можно найти только по снимку экрана: click с target).\n".to_string()
    } else {
        format!("Элементы окна (номер, тип, название; для click и type указывай номер n):\n{}\n", crate::screen::listing(scr.elems))
    };
    format!(
        "Разбери голосовую команду и реши, что сделать на компьютере с Windows.\n\
         Речь распознана с ошибками: угадывай по смыслу и по контексту. Английские названия (исполнители, песни, альбомы, \
         сайты, нейросети) часто записаны русскими буквами («бато» = bato, «алармист» = Alarmist, «клот» = Claude) — в запросах \
         пиши их в оригинале латиницей. Слова «на английском» значат «пиши латиницей», в запрос их не добавляй.\n\n\
         Правила:\n\
         - Открыт сайт и просят найти, включить, открыть что-то — делай это НА ЭТОМ ЖЕ сайте: поле поиска этого окна \
         (type с n поля и enter:true) или адрес поиска сайта (url). Другой сайт (YouTube и т.п.) — только если его назвали.\n\
         - Адреса поиска: SoundCloud https://soundcloud.com/search?q=… (альбомы: /search/albums?q=…, исполнители: /search/people?q=…), \
         VK https://vk.com/audio?q=…, Spotify https://open.spotify.com/search/…, YouTube https://www.youtube.com/results?search_query=…, \
         Steam https://store.steampowered.com/search/?term=…\n\
         - Игры в Steam ищи по точному английскому названию («контр страйк два» → Counter-Strike 2, «дота» → Dota 2).\n\
         - Распознавание пишет имена кириллицей и с ошибками. Исполнителей, треки, игры, программы ищи так, как их пишут \
         в оригинале: латиницей, если имя не русское («бато» → bato, «скриптонит» — по-русски); похожее на слово с ошибкой \
         («батл» рядом с музыкой) — вероятнее имя (bato). Сомневаешься — ищи латиницей.\n\
         - После type с enter:true или url страница меняется, старые номера элементов не годятся: в steps после такого \
         шага не добавляй click по номерам — только ожидание результата (следующую команду пользователь скажет сам), \
         либо click с target по описанию.\n\
         - «Закрой ютуб / сайт / эту страницу» — это вкладка: close_tab. close — только для программы целиком.\n\
         - Нажать кнопку, ссылку, поле — click с номером n из списка. Если в списке нет — click с target (найду по снимку экрана).\n\
         - Написать текст: в поле из списка — type с n; в поле, где уже стоит курсор, — type без n. Если просят «напиши, что …» или \
         «оставь отзыв, что …» — сам составь нормальный текст от лица пользователя (по-русски, без кавычек) и напиши его.\n\
         - «Сотри / удали, что написал» — erase.\n\
         - Несколько действий — steps по порядку (до 8): например, click по полю, потом type.\n\
         - «Текст / шрифт / размер текста / цвет текста», «верни обратно» без названия другой программы — это КАРТОЧКА помощника \
         с ответами (card / undo), а не окно на экране. Клавиши ctrl+plus/ctrl+minus — только если явно назвали программу или страницу.\n\
         - «Верни обратно / как было / отмени» — undo (вернёт последнее изменение помощника).\n\
         - «Окно ответа / карточка / персонаж / маскот» — тоже КАРТОЧКА помощника: двигать её — card с place (слова: слева, справа, \
         вверху, внизу, в центре), вернуть на обычное место — card с place \"default\". Клавиши win+стрелки двигают чужое окно — \
         только если просят про него.\n\
         - Файлы: «открой X.py», «открой калькулятор в VS Code» — open_file (имя как сказано или полный путь из списка недавних файлов; \
         with: code, notepad, run — запустить, \"\" — как обычно). Создать пустой файл — new_file. Написать программу, сделать что-то \
         с файлами или проектом — task: её сделает Claude Code в фоне и сообщит результат, спрашивать разрешения не нужно.\n\
         - Не выдумывай и не делай наугад. Не понял слово или просьбу — ask с конкретным вопросом («Что значит „бла-бла“?», \
         «Открыть calculator.py в VS Code или запустить?»). Понял, но есть два разумных смысла или действие заметное — confirm \
         с вопросом «да/нет» и действием в then. Уверен — просто делай.\n\n\
         Ответь ТОЛЬКО одним JSON-объектом без пояснений:\n\
         {{\"do\":\"click\",\"n\":12}} или {{\"do\":\"click\",\"target\":\"подпись на экране\"}} (\"how\":\"double\" или \"right\" — двойной или правый клик);\n\
         {{\"do\":\"type\",\"n\":5,\"text\":\"…\",\"enter\":false}} — напечатать в поле (без n — туда, где курсор); enter:true — нажать Enter после (для поиска);\n\
         {{\"do\":\"erase\",\"all\":false}} — стереть только что написанное (all:true — всё поле);\n\
         {{\"do\":\"keys\",\"keys\":\"ctrl+w\"}} — клавиши: {keys};\n\
         {{\"do\":\"scroll\",\"amount\":-5}} — прокрутить (минус — вниз, плюс — вверх);\n\
         {{\"do\":\"url\",\"url\":\"https://…\"}} — открыть страницу или поиск на сайте;\n\
         {{\"do\":\"play\",\"query\":\"…\"}} — включить первое видео YouTube (только когда нужен YouTube);\n\
         {{\"do\":\"open\",\"name\":\"…\"}} — запустить программу или игру;\n\
         {{\"do\":\"focus\",\"name\":\"…\"}} — переключиться на открытую программу;\n\
         {{\"do\":\"close\",\"name\":\"…\"}} — закрыть программу; {{\"do\":\"close_tab\",\"name\":\"youtube\"}} — закрыть вкладку сайта (name — слово из заголовка вкладки);\n\
         {{\"do\":\"switch\",\"model\":\"claude|sonnet|opus|haiku|codex|gemini|gemini4|qwen\"}} — сменить нейросеть помощника;\n\
         {{\"do\":\"card\",\"color\":\"red\",\"size\":\"bigger|smaller|full|normal\",\"px\":-20,\"place\":\"вверху слева\"}} — вид карточки с ответами (любые из полей; px — изменить размер текста на столько пикселей);\n\
         {{\"do\":\"undo\"}} — вернуть как было последнее изменение (карточка, громкость, написанный текст);\n\
         {{\"do\":\"open_file\",\"name\":\"calculator.py\",\"with\":\"code\"}} — открыть файл; {{\"do\":\"new_file\",\"name\":\"\",\"ext\":\"py\",\"place\":\"desktop\",\"with\":\"code\"}} — создать пустой файл;\n\
         {{\"do\":\"ask\",\"text\":\"…\"}} — переспросить, если не понял;\n\
         {{\"do\":\"confirm\",\"text\":\"Уменьшить текст карточки на 20 px?\",\"then\":{{…действие…}}}} — спросить «да/нет» перед действием;\n\
         {{\"do\":\"answer\",\"text\":\"…\"}} — ответить коротко (1–3 предложения), только то, в чём уверен;\n\
         {{\"do\":\"question\"}} — вопрос, на который нужен поиск в интернете или длинный ответ;\n\
         {{\"do\":\"task\"}} — большая задача на компьютере (написать программу, сделать файлы, проекты, настройка) — её сделает Claude Code в фоне;\n\
         {{\"do\":\"remember\",\"text\":\"…\"}} — запомнить надолго то, что пользователь сообщил о себе;\n\
         {{\"do\":\"draw\",\"text\":\"…\"}} — нарисовать или написать что-то поверх экрана;\n\
         {{\"do\":\"ink_clear\"}} — убрать всё нарисованное поверх экрана; {{\"do\":\"ink_undo\"}} — убрать последний рисунок;\n\
         {{\"do\":\"point\",\"text\":\"…\"}} — показать на экране, где находится кнопка или настройка;\n\
         {{\"do\":\"steps\",\"steps\":[{{…}},{{…}}]}} — несколько действий по порядку.\n\
         В ответ добавь \"say\": что делаешь, 2–7 слов по-русски («Ищу Alarmist на SoundCloud»).\n\n\
         === Сейчас ===\n\
         {context}\
         Окно на переднем плане: «{title}» (программа {exe}).\n\
         {focused}{drawn}{elems}\n\
         {before}{unaddressed}\
         Команда: «{said}»",
        title = scr.title.trim(),
        exe = scr.exe.trim_end_matches(".exe"),
        keys = KEY_SETS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "),
    )
}

/// What the AI says it is doing ("say"), to show while it is done.
pub fn ai_say(reply: &str) -> Option<String> {
    let json = reply.get(reply.find('{')?..)?;
    let v: serde_json::Value = serde_json::Deserializer::from_str(json).into_iter().next()?.ok()?;
    v["say"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// The AI's answer as commands (several for "steps").
pub fn from_ai_all(reply: &str, elems: &[crate::screen::Elem]) -> Option<Vec<Cmd>> {
    let json = reply.get(reply.find('{')?..)?;
    let v: serde_json::Value = serde_json::Deserializer::from_str(json).into_iter().next()?.ok()?;
    if v["do"].as_str() == Some("steps") {
        let mut steps: Vec<Cmd> = steps_of(&v, elems)?;
        // a search or a new address changes the page: clicks by the old list would hit something else
        if let Some(i) = steps.iter().position(|c| matches!(c, Cmd::TypeAt { enter: true, .. } | Cmd::Url(_))) {
            let mut rest = steps.split_off(i + 1);
            rest.retain(|c| !matches!(c, Cmd::ClickAt { .. } | Cmd::TypeAt { .. }));
            steps.extend(rest);
        }
        return (!steps.is_empty()).then_some(steps);
    }
    one_from_ai(&v, elems).filter(|c| !c.is_empty())
}

/// All the steps or none: half of the work would end with a "done" that is not true.
fn steps_of(v: &serde_json::Value, elems: &[crate::screen::Elem]) -> Option<Vec<Cmd>> {
    let mut out = Vec::new();
    for s in v["steps"].as_array()?.iter().take(8) {
        // words between the actions
        if matches!(s["do"].as_str(), Some("wait" | "ignore" | "answer")) {
            continue;
        }
        out.extend(one_from_ai(s, elems)?);
    }
    Some(out)
}

/// The AI chose an action, only not one that can be carried out (and did not ask for a long answer).
pub fn is_unknown_action(reply: &str) -> bool {
    let v = reply.find('{').and_then(|i| serde_json::Deserializer::from_str(&reply[i..]).into_iter::<serde_json::Value>().next()).and_then(|v| v.ok());
    v.is_some_and(|v| v["do"].as_str().is_some_and(|d| d != "question"))
}

/// "Okay", "угу" by themselves: a sound in the room or a nod, nothing to do about it.
pub fn is_nod(text: &str) -> bool {
    const NODS: [&str; 18] = [
        "okay", "ok", "окей", "ок", "yeah", "yes", "mm", "hmm", "угу", "ага", "да", "хорошо", "ладно", "м", "хм", "так", "отлично", "супер",
    ];
    let t = text.to_lowercase();
    let mut words = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).peekable();
    words.peek().is_some() && words.all(|w| NODS.contains(&w))
}

/// Right after the card was moved: "влево", "ещё выше" are about it.
pub fn bare_place(text: &str) -> Option<Cmd> {
    let t = normalize(text);
    let w: Vec<&str> = t.split(' ').filter(|w| !["еще", "чуть", "немного", "теперь", "и", "в", "на"].contains(w)).collect();
    let dir = |w: &&str| ["лев", "влев", "налев", "прав", "вправ", "направ", "верх", "вверх", "наверх", "выше", "вниз", "низ", "ниже", "центр", "середин", "посередин", "угол", "углу"].iter().any(|s| w.starts_with(s));
    (!w.is_empty() && w.len() <= 3 && w.iter().all(dir)).then(|| Cmd::CardPlace(t.replace("выше", "вверх").replace("ниже", "вниз")))
}

#[cfg(test)]
fn from_ai(reply: &str) -> Option<Cmd> {
    from_ai_all(reply, &[]).and_then(|mut v| (v.len() == 1).then(|| v.remove(0)))
}

fn one_from_ai(v: &serde_json::Value, elems: &[crate::screen::Elem]) -> Option<Vec<Cmd>> {
    let field = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    // an element of the window by its number in the list
    let elem = v["n"].as_u64().or_else(|| v["n"].as_str()?.trim().parse().ok()).and_then(|n| elems.get((n as usize).checked_sub(1)?));
    let how = match v["how"].as_str().unwrap_or("") {
        "double" => 1,
        "right" => 2,
        _ => 0,
    };
    Some(match v["do"].as_str()? {
        "click" => match elem {
            Some(e) => vec![Cmd::ClickAt { x: e.x, y: e.y, name: e.name.clone(), how, risky: crate::screen::is_risky(&e.name) }],
            None => vec![Cmd::Click { target: field("target")?, how }],
        },
        "type" => {
            let text = v["text"].as_str().map(|t| t.trim_end_matches('\n').to_string()).filter(|t| !t.trim().is_empty())?;
            let enter = v["enter"].as_bool().unwrap_or(false);
            match elem {
                Some(e) => vec![Cmd::TypeAt { x: e.x, y: e.y, text, enter }],
                None => {
                    let mut c = vec![Cmd::TypeInto { field: field("field").unwrap_or_default(), text }];
                    if enter {
                        c.push(Cmd::Keys(&[0x0D], 1));
                    }
                    c
                }
            }
        }
        "erase" => vec![Cmd::Erase(v["all"].as_bool().unwrap_or(false))],
        "ink_clear" => vec![Cmd::InkClear],
        "ink_undo" => vec![Cmd::InkUndo],
        "scroll" => vec![Cmd::Scroll(v["amount"].as_i64().unwrap_or(-5).clamp(-30, 30) as i32)],
        "close_tab" => vec![Cmd::CloseTab(field("name")?)],
        "switch" => {
            let m = field("model")?.to_lowercase();
            let (p, model) = match m.as_str() {
                "gemini4" | "gemini 4" => (Provider::Agy, None),
                "qwen" | "groq" => (Provider::Groq, None),
                other => model_of(other)?,
            };
            vec![Cmd::Switch(p, model)]
        }
        "card" => {
            let mut c = Vec::new();
            if let Some(col) = field("color") {
                c.push(Cmd::CardColor(crate::memory::color_of(&col).map(String::from).unwrap_or_default()));
            }
            if let Some(sz) = field("size") {
                c.push(Cmd::CardSize(match sz.as_str() {
                    "bigger" => 1,
                    "smaller" => -1,
                    "full" => 9,
                    _ => 0,
                }));
            }
            if let Some(px) = v["px"].as_i64().filter(|p| *p != 0) {
                c.push(Cmd::CardPx { px: px.clamp(-100, 100) as i32, set: false });
            }
            if let Some(pl) = field("place") {
                c.push(Cmd::CardPlace(if ["default", "normal", "по умолчанию"].contains(&pl.as_str()) { String::new() } else { pl }));
            }
            c
        }
        "confirm" => {
            let q = field("text")?;
            let then = &v["then"];
            let cmds = if then["do"].as_str() == Some("steps") {
                steps_of(then, elems)?
            } else {
                one_from_ai(then, elems)?
            };
            // nothing to do after "да", or asked about asking: the question alone
            if cmds.is_empty() || cmds.iter().any(|c| matches!(c, Cmd::Confirm(..) | Cmd::Ask(_))) {
                return Some(vec![Cmd::Ask(q)]);
            }
            vec![Cmd::Confirm(if q.ends_with('?') { q } else { format!("{q}?") }, cmds)]
        }
        "open_file" | "new_file" => {
            let s = |k: &str| field(k).unwrap_or_default();
            let mut name = s("name");
            let mut ext = s("ext").trim_start_matches('.').to_lowercase();
            // "calculator.py": the name and its extension
            if ext.is_empty() && !Path::new(&name).is_absolute() {
                if let Some((stem, e)) = name.rsplit_once('.').filter(|(_, e)| (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric())) {
                    ext = e.to_lowercase();
                    name = stem.to_string();
                }
            }
            let with = s("with").to_lowercase();
            let with = crate::files::editor_of(&with).map(String::from).unwrap_or(match with.as_str() {
                "vscode" | "vs code" | "code" => "code".into(),
                w => w.to_string(),
            });
            let place = s("place");
            if v["do"].as_str() == Some("open_file") {
                vec![Cmd::OpenFile { name, ext, place, with }]
            } else {
                vec![Cmd::NewFile { name, ext, place, with }]
            }
        }
        _ => vec![one_simple(v)?],
    })
}

fn one_simple(v: &serde_json::Value) -> Option<Cmd> {
    let field = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    match v["do"].as_str()? {
        "focus" => field("name").map(|n| Cmd::Focus(normalize(&n))),
        "remember" => field("text").map(Cmd::Remember),
        "draw" => field("text").map(Cmd::Draw),
        "point" => field("text").map(Cmd::Point),
        "click" => field("target").map(|t| Cmd::Click { target: t, how: 0 }),
        "type" => Some(Cmd::TypeInto { field: field("field").unwrap_or_default(), text: field("text")? }),
        // "play" without a name: what stands on the page
        "play" => Some(field("query").map(Cmd::Play).unwrap_or(Cmd::Media(crate::media::Act::Play))),
        // web pages only: nothing that would start a program or a file
        "url" => field("url").filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(Cmd::Url),
        "task" => Some(Cmd::Task(String::new())),
        "answer" => field("text").map(Cmd::Say),
        "ask" => field("text").map(Cmd::Ask),
        "undo" => Some(Cmd::Undo),
        "ignore" => Some(Cmd::Ignore),
        "close" => field("name").map(|n| if site_word(&n).is_some() { Cmd::CloseTab(normalize(&n)) } else { Cmd::Close(normalize(&n)) }),
        "keys" => field("keys").and_then(|k| keys_of(&k)).map(|k| Cmd::Keys(k, v["times"].as_u64().unwrap_or(1).clamp(1, 30) as u32)),
        "open" => field("name").map(|n| Cmd::Open(normalize(&n))),
        _ => None,
    }
}

/// "ctrl+shift+t" → keys, from a fixed set (so the AI cannot press anything it likes).
const KEY_SETS: &[(&str, &[u8])] = &[
        ("ctrl+a", &[VK_CTRL, 0x41]), ("ctrl+c", &[VK_CTRL, 0x43]), ("ctrl+v", &[VK_CTRL, 0x56]), ("ctrl+z", &[VK_CTRL, 0x5A]),
        ("backspace", &[0x08]), ("ctrl+backspace", &[VK_CTRL, 0x08]), ("tab", &[VK_TAB]), ("shift+tab", &[VK_SHIFT, VK_TAB]),
        ("up", &[0x26]), ("down", &[0x28]), ("win", &[0x5B]), ("space", &[0x20]), ("enter", &[0x0D]), ("esc", &[0x1B]),
        ("ctrl+w", &[VK_CTRL, 0x57]), ("ctrl+t", &[VK_CTRL, 0x54]), ("ctrl+shift+t", &[VK_CTRL, VK_SHIFT, 0x54]),
        ("ctrl+tab", &[VK_CTRL, VK_TAB]), ("ctrl+shift+tab", &[VK_CTRL, VK_SHIFT, VK_TAB]), ("ctrl+l", &[VK_CTRL, 0x4C]),
        ("ctrl+f", &[VK_CTRL, 0x46]), ("ctrl+plus", &[VK_CTRL, 0xBB]), ("ctrl+minus", &[VK_CTRL, 0xBD]), ("ctrl+0", &[VK_CTRL, 0x30]),
        ("alt+left", &[VK_ALT, 0x25]), ("alt+right", &[VK_ALT, 0x27]), ("pagedown", &[0x22]), ("pageup", &[0x21]),
        ("home", &[0x24]), ("end", &[0x23]), ("escape", &[0x1B]), ("f5", &[0x74]),
        ("f11", &[0x7A]), ("k", &[0x4B]), ("f", &[0x46]), ("m", &[0x4D]), ("j", &[0x4A]), ("l", &[0x4C]),
        ("shift+n", &[VK_SHIFT, 0x4E]), ("shift+p", &[VK_SHIFT, 0x50]), ("left", &[0x25]), ("right", &[0x27]),
        ("win+left", &[0x5B, 0x25]), ("win+right", &[0x5B, 0x27]), ("win+up", &[0x5B, 0x26]), ("win+down", &[0x5B, 0x28]),
        ("win+d", &[0x5B, 0x44]), ("win+e", &[0x5B, 0x45]), ("win+tab", &[0x5B, VK_TAB]), ("alt+tab", &[VK_ALT, VK_TAB]),
        ("ctrl+s", &[VK_CTRL, 0x53]), ("ctrl+n", &[VK_CTRL, 0x4E]), ("ctrl+y", &[VK_CTRL, 0x59]), ("ctrl+p", &[VK_CTRL, 0x50]),
        ("ctrl+home", &[VK_CTRL, 0x24]), ("ctrl+end", &[VK_CTRL, 0x23]), ("ctrl+shift+n", &[VK_CTRL, VK_SHIFT, 0x4E]),
    ];

fn keys_of(spec: &str) -> Option<&'static [u8]> {
    let s = spec.to_lowercase().replace(' ', "");
    KEY_SETS.iter().find(|(name, _)| *name == s).map(|(_, k)| *k)
}

/// Finds the first video for the query and opens it; the search page when that fails.
fn play(query: String) {
    std::thread::spawn(move || {
        let search = format!("https://www.youtube.com/results?search_query={}", encode_query(&query));
        let page = ureq::get(&search).timeout(Duration::from_secs(6)).call().ok().and_then(|r| r.into_string().ok());
        let video = page.as_deref().and_then(first_video);
        shell_open(&video.map_or(search, |id| format!("https://www.youtube.com/watch?v={id}")));
    });
}

/// Pause, next, seek… through Windows; the media keys when the player does not take it.
pub(crate) fn media(a: crate::media::Act) -> Result<String, String> {
    use crate::media::Act;
    let words = match a {
        Act::Pause => "Пауза".to_string(),
        Act::Play | Act::Toggle => "Играю".into(),
        Act::Next => "Следующий".into(),
        Act::Prev => "Предыдущий".into(),
        Act::SeekBy(s) if s < 0 => format!("Назад на {}", crate::phrases::say_duration((-s) as u64)),
        Act::SeekBy(s) => format!("Вперёд на {}", crate::phrases::say_duration(s as u64)),
        Act::SeekTo(0) => "С начала".into(),
        Act::SeekTo(s) => format!("На {}:{:02}", s / 60, s % 60),
    };
    if crate::media::act(a) {
        return Ok(words);
    }
    // the keys: the system ones for any player, YouTube's own for seeking (to the window in front)
    match a {
        Act::Pause | Act::Play | Act::Toggle => {
            // pausing what does not play would start it
            if a == Act::Pause && crate::media::now().is_some_and(|n| !n.playing) {
                return Ok("Уже на паузе".into());
            }
            press(&[0xB3], 1)
        }
        Act::Next => press(&[0xB0], 1),
        Act::Prev => press(&[0xB1], 1),
        Act::SeekBy(s) => seek_keys(s),
        Act::SeekTo(0) => press(&[0x30], 1),
        // where it is now is known: the difference by the keys
        Act::SeekTo(t) => match crate::media::now() {
            Some(n) if n.length > 0 => seek_keys(t as i32 - n.position as i32),
            _ => return Err("Этот плеер не даёт перемотать на время".into()),
        },
    }
    Ok(words)
}

/// "Включи": started, and seen to play. Windows first, then the page's own Play button (a
/// SoundCloud or YouTube page with nothing started yet: Windows does not know it), then the key.
/// Blocks up to ~4 s: not on the window's thread.
pub fn play_now() -> Result<String, String> {
    use crate::media::{act, now, Act};
    let playing = || now().is_some_and(|n| n.playing);
    let wait = || (0..16).any(|_| {
        std::thread::sleep(Duration::from_millis(250));
        playing()
    });
    if playing() {
        return Ok(now().map(|n| format!("Уже играет: {}", n.say())).unwrap_or("Уже играет".into()));
    }
    if act(Act::Play) && wait() {
        return Ok(now().map(|n| format!("Играю: {}", n.say())).unwrap_or("Играю".into()));
    }
    let fg = crate::screen::foreground();
    let sc = crate::wintext::title(fg).to_lowercase().contains("soundcloud");
    // SoundCloud's own key: the space plays what the page offers first
    if sc {
        press(&[0x20], 1);
        if wait() {
            return Ok(now().map(|n| format!("Играю: {}", n.say())).unwrap_or("Играю".into()));
        }
    }
    const PLAY: [&str; 6] = ["play", "воспроизвести", "слушать", "смотреть", "play (k)", "воспроизвести (k)"];
    // a browser shows its page to other programs a moment after it is first asked
    for _ in 0..3 {
        let elems = crate::screen::elements(fg);
        if let Some(b) = elems.iter().find(|e| e.role == "button" && PLAY.iter().any(|n| e.name.to_lowercase() == *n || e.name.to_lowercase().starts_with(&format!("{n} ")))) {
            crate::logging::trace(&format!("  включаю кнопкой страницы «{}»", b.name));
            if crate::screen::uia_do(fg, &b.name, b.role, (b.x, b.y), crate::screen::Uia::Press) && wait() {
                return Ok(now().map(|n| format!("Играю: {}", n.say())).unwrap_or("Играю".into()));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    // the last way: the play key (a player Windows does not list)
    press(&[0xB3], 1);
    if wait() {
        return Ok("Играю".into());
    }
    Err("Не включилось: на странице нечего играть. Скажи, что включить — «включи песню …» или «включи на саундклауде …»".into())
}

/// YouTube's keys in the window in front: J/L by 10 s, the arrows by 5 s.
fn seek_keys(secs: i32) {
    let (tens, fives) = (secs.unsigned_abs() / 10, secs.unsigned_abs() % 10 / 5);
    let (ten, five): (&[u8], &[u8]) = if secs < 0 { (&[0x4A], &[0x25]) } else { (&[0x4C], &[0x27]) };
    for _ in 0..tens.min(120) {
        press(ten, 1);
        std::thread::sleep(Duration::from_millis(20));
    }
    press(five, fives);
}

/// The first track SoundCloud finds (its search page without scripts lists them).
pub fn sc_track(query: &str) -> Option<String> {
    let url = format!("https://soundcloud.com/search/sounds?q={}", encode_query(query));
    let page = ureq::get(&url).set("User-Agent", "Mozilla/5.0").timeout(Duration::from_secs(6)).call().ok()?.into_string().ok()?;
    sc_first(&page)
}

fn sc_first(page: &str) -> Option<String> {
    const NOT: [&str; 14] = ["search", "discover", "stream", "you", "upload", "pages", "terms-of-use", "jobs", "imprint", "charts", "people", "mobile", "settings", "notifications"];
    page.split("href=\"/").skip(1).filter_map(|h| h.split('"').next()).find(|h| {
        let parts: Vec<&str> = h.split('/').collect();
        parts.len() == 2 && !parts[0].is_empty() && !parts[0].contains('.') && !NOT.contains(&parts[0]) && !parts[1].is_empty() && !h.contains('?') && !["sets", "albums", "tracks", "likes", "reposts", "followers", "following", "popular-tracks", "playlists"].contains(&parts[1])
    }).map(|h| format!("https://soundcloud.com/{h}"))
}

/// A track opens on its page, and starts: SoundCloud does not play by itself.
fn play_sc(query: String) {
    std::thread::spawn(move || {
        let Some(url) = sc_track(&query) else {
            shell_open(&format!("https://soundcloud.com/search/sounds?q={}", encode_query(&query)));
            return;
        };
        shell_open(&url);
        sc_start();
    });
}

/// After a SoundCloud page opened: its big Play button, once the page is there (up to 8 s).
pub fn sc_start() {
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        if crate::media::now().is_some_and(|n| n.playing) {
            return;
        }
        let fg = crate::screen::foreground();
        if !crate::wintext::title(fg).to_lowercase().contains("soundcloud") {
            continue;
        }
        let elems = crate::screen::elements(fg);
        if let Some(b) = elems.iter().find(|e| e.role == "button" && ["Play", "Воспроизвести", "Слушать"].iter().any(|n| e.name.eq_ignore_ascii_case(n))) {
            let _ = crate::screen::uia_do(fg, &b.name, &b.role, (b.x, b.y), crate::screen::Uia::Press);
            std::thread::sleep(Duration::from_millis(900));
            if crate::media::now().is_some_and(|n| n.playing) {
                return;
            }
        }
    }
}

/// "Включи похожее": on SoundCloud its station of the track, anywhere else a YouTube mix of the song.
fn similar(now: &crate::media::Now) {
    let q = if now.artist.is_empty() || now.title.contains(&now.artist) { now.title.clone() } else { format!("{} {}", now.artist, now.title) };
    let sc = crate::wintext::title(crate::screen::foreground()).to_lowercase().contains("soundcloud");
    std::thread::spawn(move || {
        if sc {
            if let Some(url) = sc_track(&q) {
                // the track's own station: more of the same, one after another
                if let Some(id) = ureq::get(&url).set("User-Agent", "Mozilla/5.0").timeout(Duration::from_secs(6)).call().ok().and_then(|r| r.into_string().ok()).and_then(|p| sc_id(&p)) {
                    shell_open(&format!("https://soundcloud.com/discover/sets/track-stations:{id}"));
                    sc_start();
                    return;
                }
            }
        }
        let search = format!("https://www.youtube.com/results?search_query={}", encode_query(&q));
        let page = ureq::get(&search).timeout(Duration::from_secs(6)).call().ok().and_then(|r| r.into_string().ok());
        match page.as_deref().and_then(first_video) {
            // YouTube's own mix of a song: it, then similar ones
            Some(id) => shell_open(&format!("https://www.youtube.com/watch?v={id}&list=RD{id}")),
            None => shell_open(&search),
        };
    });
}

fn sc_id(page: &str) -> Option<String> {
    let at = page.find("soundcloud://sounds:")? + "soundcloud://sounds:".len();
    let id: String = page[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    (!id.is_empty()).then_some(id)
}

fn first_video(page: &str) -> Option<String> {
    let at = page.find("\"videoRenderer\":{\"videoId\":\"")?;
    let id: String = page[at..].split('"').nth(5)?.into();
    (id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(id)
}

// ---------- doing ----------

fn key(vk: u8, up: bool) {
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    // arrows, Home/End and the Windows key are "extended": without the flag they act as the keypad
    if matches!(vk, 0x21..=0x28 | 0x5B) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    unsafe { keybd_event(vk, 0, flags, 0) }
}

pub fn press(keys: &[u8], times: u32) {
    for _ in 0..times {
        keys.iter().for_each(|&k| key(k, false));
        keys.iter().rev().for_each(|&k| key(k, true));
    }
}

pub fn type_text(text: &str) {
    // the recognizer ends every phrase with a full stop: dictated "привет." is meant as "привет"
    // ("?" and "!" stay, and "…" or "т.д." keep theirs)
    let text = match text.strip_suffix('.') {
        Some(t) if !t.ends_with('.') && !t.ends_with(" т.д") && !t.ends_with(" т.п") => t,
        _ => text,
    };
    let inputs: Vec<INPUT> = text
        .encode_utf16()
        .flat_map(|unit| {
            [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
            })
        })
        .collect();
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn shell_open(target: &str) -> bool {
    let t = wide(target);
    let h = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(t.as_ptr()), None, None, SW_SHOWNORMAL) };
    h.0 as isize > 32
}

fn shortcuts(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    for e in list.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 3 {
                shortcuts(&p, depth + 1, out);
            }
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| ["lnk", "url", "appref-ms"].iter().any(|k| x.eq_ignore_ascii_case(k))) {
            out.push(p);
        }
    }
}

/// The shortcut whose name fits best: the same, then starting with it, then containing it.
pub fn best_match<'a>(name: &str, paths: &'a [PathBuf]) -> Option<&'a PathBuf> {
    let owned = normalize(name);
    let name = owned.as_str();
    let sound = skeleton(name);
    paths
        .iter()
        .filter_map(|p| {
            let stem = normalize(p.file_stem()?.to_str()?);
            if stem.contains("uninstall") || stem.contains("удал") {
                return None;
            }
            let rank = if stem == name {
                0
            } else if stem.starts_with(name) {
                1
            } else if sound.len() >= 3 && skeleton(&stem) == sound {
                1
            } else if name.chars().count() >= 3 && stem.contains(name) {
                2
            } else if sound.len() >= 4 && skeleton(&stem).starts_with(&sound) {
                3
            } else {
                return None;
            };
            Some(((rank, stem.len()), p))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, p)| p)
}

pub fn installed_path(name: &str) -> Option<PathBuf> {
    installed(name)
}

/// A program (or its shortcut) started with arguments.
pub fn shell_open_args(target: &str, args: &str) -> bool {
    let (t, a) = (wide(target), wide(args));
    let h = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(t.as_ptr()), PCWSTR(a.as_ptr()), None, SW_SHOWNORMAL) };
    h.0 as isize > 32
}

/// Programs and games from the Start menu and the desktop.
fn installed(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["APPDATA", "ProgramData"]
        .iter()
        .filter_map(|v| std::env::var_os(v))
        .map(|v| PathBuf::from(v).join(r"Microsoft\Windows\Start Menu\Programs"))
        .collect();
    dirs.extend(dirs::desktop_dir());
    dirs.extend(std::env::var_os("PUBLIC").map(|v| PathBuf::from(v).join("Desktop")));
    let mut found = Vec::new();
    dirs.iter().for_each(|d| shortcuts(d, 0, &mut found));
    best_match(name, &found).cloned()
}

pub fn open(name: &str) -> bool {
    let alias = ALIASES.iter().find(|(said, ..)| said.iter().any(|w| same_words(w, name)));
    if let Some((_, search, fallback)) = alias {
        if !search.is_empty() {
            if let Some(p) = installed(search) {
                return shell_open(&p.to_string_lossy());
            }
            if let Some(app) = crate::system::start_app(search) {
                return shell_open(&app);
            }
        }
        return !fallback.is_empty() && shell_open(fallback);
    }
    if let Some((_, url)) = SITES.iter().find(|(said, _)| said.iter().any(|w| same_words(w, name))) {
        return shell_open(url);
    }
    if let Some(p) = installed(name) {
        return shell_open(&p.to_string_lossy());
    }
    if let Some(app) = crate::system::start_app(name) {
        return shell_open(&app);
    }
    false
}

pub fn encode_query(q: &str) -> String {
    q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Carry out a command (all but `Switch`, which is the app's own). `Ok` is what the pill says.
pub fn run(cmd: &Cmd) -> Result<String, String> {
    // the recording may have ended by time with the key still down
    let hold_vk = HOLD_VK.load(Ordering::SeqCst);
    if matches!(hold_vk, 0xA0..=0xA5) && unsafe { GetAsyncKeyState(hold_vk as i32) } < 0 {
        key(hold_vk as u8, true);
    }
    let done = String::from("Готово");
    Ok(match cmd {
        Cmd::Open(name) => {
            if !open(name) {
                return Err(format!("Не нашёл «{name}»"));
            }
            format!("Открываю: {name}")
        }
        Cmd::Keys(keys, times) => {
            press(keys, *times);
            done
        }
        Cmd::Call(what) => {
            let h = unsafe { GetForegroundWindow() }.0 as isize;
            let exe = crate::native::process_name(h).to_lowercase();
            let title = crate::wintext::title(h).to_lowercase();
            let Some(keys) = call_keys(&exe, &title, *what) else {
                return Err("Здесь так не умею: открой окно звонка".into());
            };
            press(keys, 1);
            done
        }
        Cmd::Scroll(notches) => {
            use windows::Win32::UI::Input::KeyboardAndMouse::{mouse_event, MOUSEEVENTF_WHEEL};
            unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, notches * 120, 0) };
            done
        }
        Cmd::Type(text) => {
            type_text(text);
            done
        }
        Cmd::Search { query, youtube } => {
            let base = if *youtube { "https://www.youtube.com/results?search_query=" } else { "https://www.google.com/search?q=" };
            shell_open(&format!("{base}{}", encode_query(query)));
            format!("Ищу: {query}")
        }
        Cmd::Minimize | Cmd::Maximize | Cmd::CloseWindow => unsafe {
            let h = GetForegroundWindow();
            match cmd {
                Cmd::Minimize => _ = ShowWindow(h, SW_MINIMIZE),
                Cmd::Maximize => _ = ShowWindow(h, SW_MAXIMIZE),
                // a polite request: the program still asks about unsaved work
                _ => _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)),
            }
            done
        },
        Cmd::Play(query) => {
            play(query.clone());
            format!("Включаю: {query}")
        }
        Cmd::PlaySc(query) => {
            play_sc(query.clone());
            format!("Ищу на SoundCloud: {query}")
        }
        Cmd::Media(a) => media(*a)?,
        Cmd::NowPlaying => crate::media::now().map(|n| n.say()).ok_or("Сейчас ничего не играет")?,
        Cmd::Similar => {
            let now = crate::media::now().ok_or("Сейчас ничего не играет — не от чего искать похожее")?;
            similar(&now);
            format!("Включаю похожее на «{}»", now.title)
        }
        // the app finds the button: it knows the window in front
        Cmd::Like => done,
        Cmd::Url(url) => {
            shell_open(url);
            "Открываю".into()
        }
        Cmd::Time => format!("Сейчас {}", chrono::Local::now().format("%H:%M")),
        Cmd::Date => {
            const DAYS: [&str; 7] = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
            const MONTHS: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
            use chrono::Datelike;
            let n = chrono::Local::now();
            format!("{} {}, {}", n.day(), MONTHS[n.month0() as usize], DAYS[n.weekday().num_days_from_monday() as usize])
        }
        Cmd::Lock => {
            crate::native::run_detached("rundll32.exe user32.dll,LockWorkStation");
            done
        }
        // both need the app's settings
        Cmd::Switch(..) | Cmd::Task(_) | Cmd::FollowSecs(_) => done,
        Cmd::Say(t) => t.clone(),
        Cmd::Ignore | Cmd::Project { .. } => String::new(),
        Cmd::Close(name) => {
            if close_app(name) == 0 {
                return Err(format!("Не нашёл открытое окно «{name}»"));
            }
            format!("Закрываю: {name}")
        }
        Cmd::Volume { set, by } => {
            let now = crate::system::volume().ok_or("Не получилось узнать громкость")?;
            if set.is_none() && *by == 0 {
                return Ok(format!("Громкость {now}%"));
            }
            let want = set.map(|v| v as i32).unwrap_or(now as i32 + by).clamp(0, 100) as u8;
            let got = crate::system::set_volume(want).ok_or("Не получилось поменять громкость")?;
            format!("Громкость {got}%")
        }
        Cmd::Brightness { set, by } => {
            crate::system::brightness(*set, *by);
            match set {
                Some(v) => format!("Яркость {v}%"),
                None if *by > 0 => "Ярче".into(),
                None => "Темнее".into(),
            }
        }
        Cmd::Battery => crate::system::battery(),
        Cmd::Power(k) => {
            crate::system::power(*k);
            done
        }
        Cmd::Delete => {
            press(&[0x2E], 1);
            "Удалено".into()
        }
        Cmd::Send => {
            press(&[0x0D], 1);
            "Отправлено".into()
        }
        Cmd::Combo(keys, times) => {
            press(keys, *times);
            done
        }
        Cmd::Focus(name) => {
            if crate::system::focus(&exe_names(name), name) {
                format!("Переключаюсь: {name}")
            } else if open(name) {
                format!("Открываю: {name}")
            } else {
                return Err(format!("Не нашёл «{name}»"));
            }
        }
        Cmd::FindInPage(text) => {
            press(&[VK_CTRL, 0x46], 1);
            std::thread::sleep(Duration::from_millis(250));
            type_text(text);
            format!("Ищу на странице: {text}")
        }
        Cmd::ClickAt { x, y, name, how, .. } => {
            if !crate::screen::click(*x, *y, *how) {
                return Err("Ты взял мышь — не нажимаю".into());
            }
            format!("Нажал: {name}")
        }
        Cmd::TypeAt { x, y, text, enter } => {
            if !crate::screen::click(*x, *y, 0) {
                return Err("Ты взял мышь — не пишу".into());
            }
            std::thread::sleep(Duration::from_millis(250));
            type_text(text);
            if *enter {
                std::thread::sleep(Duration::from_millis(80));
                press(&[0x0D], 1);
            }
            format!("Написал: {text}")
        }
        // the app's own: timers, clicks by name, numbers on the screen, repeating
        Cmd::Point(_) | Cmd::ClickMark | Cmd::Draw(_) | Cmd::InkUndo | Cmd::InkClear | Cmd::CardColor(_) | Cmd::Look(_) | Cmd::CardPlace(_) | Cmd::CardPin(_) | Cmd::CardHide
        | Cmd::CardShow | Cmd::Remember(_) | Cmd::ListMemory | Cmd::Forget(_) | Cmd::ForgetLast | Cmd::ForgetAll | Cmd::ForgetTalk => done,
        Cmd::CloseTab(_) | Cmd::Erase(_) | Cmd::CardSize(_) | Cmd::CardPx { .. } | Cmd::OpenFile { .. } | Cmd::NewFile { .. } | Cmd::Undo => done,
        Cmd::Ask(q) => q.clone(),
        Cmd::Confirm(..) => done,
        Cmd::Timer { .. } | Cmd::TimerCancel | Cmd::TimerLeft | Cmd::Repeat | Cmd::Click { .. } | Cmd::ShowLabels | Cmd::HideLabels | Cmd::ClickNumber(_) | Cmd::TypeInto { .. } => done,
    })
}

// ---------- the right Shift ----------

static HELD: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static PRESS: AtomicU64 = AtomicU64::new(0);
/// `PRESS` as the key went down: unchanged on release means nothing else was pressed meanwhile.
static ALONE: AtomicU64 = AtomicU64::new(0);
static EVENTS: std::sync::OnceLock<fn(Key)> = std::sync::OnceLock::new();

#[derive(Clone, Copy)]
pub enum Key {
    Down,
    Up,
    /// Another key came while recording: it was typing after all.
    Abort,
    /// A short press on its own: waiting for the name on or off.
    Tap,
    /// F9: solve the test on the screen to the end; pause; go on.
    Study,
    /// Esc while a test is being solved.
    StudyStop,
}

static F9_DOWN: AtomicBool = AtomicBool::new(false);
/// A game is on the whole screen: the right Shift and F9 are the game's, nothing is listened to.
pub static GAMING: AtomicBool = AtomicBool::new(false);

fn send(k: Key) {
    if let Some(&f) = EVENTS.get() {
        let _ = slint::invoke_from_event_loop(move || f(k));
    }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if k.flags.0 & LLKHF_INJECTED.0 == 0 && !GAMING.load(Ordering::SeqCst) {
            // F9 alone is the app's only for a test: while one is solved or paused, or in a browser
            // (in VS Code / Visual Studio it is a breakpoint, in Excel a recalculation)
            let test = TEST_VK.load(Ordering::SeqCst);
            if test != 0 && k.vkCode == test && (F9_DOWN.load(Ordering::SeqCst) || f9_ours()) && ![0xA0, 0xA1, 0x11, 0x12, 0x5B, 0x5C].iter().any(|&v| unsafe { GetAsyncKeyState(v) } < 0) {
                if down && !F9_DOWN.swap(true, Ordering::SeqCst) {
                    send(Key::Study);
                }
                if !down {
                    F9_DOWN.store(false, Ordering::SeqCst);
                }
                return LRESULT(1);
            }
            if k.vkCode == 0x1B && down && (crate::study::running() || crate::study::paused() || crate::screen::CHAIN.load(Ordering::SeqCst)) {
                send(Key::StudyStop);
            }
            if key_event(k.vkCode, down) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Returns true when the key is kept from the window (a chosen Caps Lock / F-key / Pause…).
fn key_event(vk: u32, down: bool) -> bool {
    let hold = HOLD_ON.load(Ordering::SeqCst) && vk == HOLD_VK.load(Ordering::SeqCst);
    let tap = TAP_ON.load(Ordering::SeqCst) && vk == TAP_VK.load(Ordering::SeqCst);
    // Shift, Ctrl and Alt still do their job; other keys given to the voice are the app's alone
    let keep = !matches!(vk, 0xA0..=0xA5);
    if !hold && !tap {
        if down && HELD.load(Ordering::SeqCst) {
            PRESS.fetch_add(1, Ordering::SeqCst);
            if STARTED.swap(false, Ordering::SeqCst) {
                send(Key::Abort);
            }
        }
        return false;
    }
    if !down {
        HELD.store(false, Ordering::SeqCst);
        let before = PRESS.fetch_add(1, Ordering::SeqCst);
        if STARTED.swap(false, Ordering::SeqCst) {
            send(Key::Up);
        } else if tap && before == ALONE.load(Ordering::SeqCst) {
            send(Key::Tap);
        }
        return OWN_DOWN.swap(false, Ordering::SeqCst) && keep;
    }
    if HELD.swap(true, Ordering::SeqCst) {
        return OWN_DOWN.load(Ordering::SeqCst) && keep; // auto-repeat
    }
    // together with another modifier it is someone else's shortcut (Ctrl+Insert, Shift+F10…)
    let mods = [0xA0u32, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];
    if mods.iter().filter(|&&m| m != vk).any(|&m| unsafe { GetAsyncKeyState(m as i32) } < 0) {
        OWN_DOWN.store(false, Ordering::SeqCst);
        return false;
    }
    OWN_DOWN.store(true, Ordering::SeqCst);
    let press = PRESS.fetch_add(1, Ordering::SeqCst) + 1;
    ALONE.store(press, Ordering::SeqCst);
    if hold {
        std::thread::spawn(move || {
            std::thread::sleep(HOLD);
            if PRESS.load(Ordering::SeqCst) == press {
                STARTED.store(true, Ordering::SeqCst);
                send(Key::Down);
            }
        });
    }
    keep
}

/// F9 goes to the app: a test or a chain of actions is running or paused, or a browser is in front.
fn f9_ours() -> bool {
    if crate::study::running() || crate::study::paused() || crate::screen::CHAIN.load(Ordering::SeqCst) {
        return true;
    }
    let exe = crate::native::process_name(crate::native::foreground());
    is_browser_exe(&exe)
}

pub fn is_browser_exe(exe: &str) -> bool {
    const BROWSERS: [&str; 9] = ["chrome", "msedge", "firefox", "opera", "browser", "brave", "vivaldi", "yandex", "arc"];
    let e = exe.trim_end_matches(".exe");
    BROWSERS.iter().any(|b| e == *b || e.starts_with(&format!("{b}_")))
}

/// A mouse button or the wheel while the right Shift is held: a Shift+click (selecting text or
/// files), not a voice command.
unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_XBUTTONDOWN};
    if code >= 0
        && HELD.load(Ordering::SeqCst)
        && matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL)
    {
        PRESS.fetch_add(1, Ordering::SeqCst);
        if STARTED.swap(false, Ordering::SeqCst) {
            send(Key::Abort);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// The thread with the hooks (0: not watching).
static HOOK_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(debug_assertions)]
pub fn watching() -> bool {
    HOOK_THREAD.load(Ordering::SeqCst) != 0
}

/// The helper is switched off: the keyboard and the mouse are not watched at all.
pub fn unwatch() {
    let id = HOOK_THREAD.swap(0, Ordering::SeqCst);
    if id != 0 {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(id, windows::Win32::UI::WindowsAndMessaging::WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Watch the right Shift (and the mouse while it is held). The hooks live on a thread of their
/// own: a busy window thread would make Windows drop them (and slow the mouse down).
pub fn watch(on_key: fn(Key)) -> Result<(), String> {
    if HOOK_THREAD.load(Ordering::SeqCst) != 0 {
        return Ok(());
    }
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG, WH_MOUSE_LL};
    let _ = EVENTS.set(on_key);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0).map(|_| ()).map_err(|e| e.to_string());
        let ok = kb.is_ok();
        if ok {
            HOOK_THREAD.store(windows::Win32::System::Threading::GetCurrentThreadId(), Ordering::SeqCst);
        }
        let _ = tx.send(kb);
        if !ok {
            return;
        }
        if let Err(e) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0) {
            crate::logging::log_err(&format!("mouse hook: {e}"));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // the hooks go with their thread
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| Err("no answer from the hook thread".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_phrases() {
        assert_eq!(parse("Сделай громче, пожалуйста."), Some(Cmd::Volume { set: None, by: 10 }));
        assert_eq!(parse("Открой калькулятор!"), Some(Cmd::Open("калькулятор".into())));
        assert_eq!(parse("Напечатай Привет, как дела?"), Some(Cmd::Type("Привет, как дела?".into())));
        assert_eq!(parse("найди на ютубе лоу-фай"), Some(Cmd::Search { query: "лоу фай".into(), youtube: true }));
    }

    #[test]
    fn yes_with_a_no_inside_is_no() {
        assert!(is_yes("Да"));
        assert!(is_yes("давай, закрывай"));
        assert!(!is_yes("да нет"));
        assert!(!is_yes("давай не надо"));
        assert!(!is_yes("можно не сейчас"));
    }

    #[test]
    fn talk_in_the_room_is_let_go() {
        assert!(looks_addressed("открой ютуб"));
        assert!(looks_addressed("сделай погромче"));
        assert!(looks_addressed("какая погода завтра"));
        assert!(looks_addressed("хочу послушать что-нибудь спокойное"));
        assert!(looks_addressed("а теперь вкладку закрой"));
        assert!(!looks_addressed("я вчера ходил в магазин"));
        assert!(!looks_addressed("он сказал что придёт позже"));
        assert!(looks_addressed("включить музыку на ютубе"));
        assert!(looks_addressed("погода на завтра"));
        assert!(looks_addressed("курс доллара"));
        assert!(!looks_addressed("да ладно"));
        assert!(!looks_addressed("ну это понятно"));
        assert!(!looks_addressed("мы вчера были у бабушки дома"));
    }

    #[test]
    fn call_and_office_phrases() {
        assert_eq!(parse("Выключи микрофон"), Some(Cmd::Call(0)));
        assert_eq!(parse("положи трубку"), Some(Cmd::Call(3)));
        assert_eq!(parse("следующий слайд"), Some(Cmd::Keys(&[0x22], 1)));
        assert_eq!(call_keys("discord.exe", "", 0), Some(&[0x11u8, 0x10, 0x4D][..]));
        assert_eq!(call_keys("chrome.exe", "meet - abc", 1), Some(&[0x11u8, 0x45][..]));
        assert_eq!(call_keys("notepad.exe", "", 1), None);
        assert_eq!(call_keys("notepad.exe", "", 0), Some(&[0x5Bu8, 0x12, 0x4B][..]));
    }

    #[test]
    fn follow_seconds() {
        assert_eq!(parse("Время 30"), Some(Cmd::FollowSecs(30)));
        assert_eq!(parse("время тридцать секунд"), Some(Cmd::FollowSecs(30)));
        assert_eq!(parse("без имени минуту"), Some(Cmd::FollowSecs(60)));
        assert_eq!(parse("время"), Some(Cmd::Time));
    }

    #[test]
    fn bare_next_words() {
        assert!(bare_next("Следующий."));
        assert!(bare_next("пропусти"));
        assert!(!bare_next("следующий трек"));
    }

    #[test]
    fn browsers_for_f9() {
        assert!(is_browser_exe("chrome.exe"));
        assert!(is_browser_exe("msedge.exe"));
        assert!(!is_browser_exe("code.exe"));
        assert!(!is_browser_exe("excel.exe"));
    }

    #[test]
    fn switching_the_ai() {
        assert_eq!(parse("Смени на Гемини."), Some(Cmd::Switch(Provider::Gemini, None)));
        assert_eq!(parse("Переключись на Квен"), Some(Cmd::Switch(Provider::Groq, None)));
        assert_eq!(parse("смена на кодекс"), Some(Cmd::Switch(Provider::Codex, None)));
        assert_eq!(parse("включи клод хайку"), Some(Cmd::Switch(Provider::Claude, Some("haiku"))));
        // English names said the Russian way
        assert_eq!(parse("смени на клот"), Some(Cmd::Switch(Provider::Claude, None)));
        assert_eq!(parse("смени на клоуд"), Some(Cmd::Switch(Provider::Claude, None)));
        assert_eq!(parse("Клауд."), Some(Cmd::Switch(Provider::Claude, None)));
        assert_eq!(parse("смени на сонет"), Some(Cmd::Switch(Provider::Claude, Some("sonnet"))));
        assert_eq!(parse("переключись на кодэкс"), Some(Cmd::Switch(Provider::Codex, None)));
        assert_eq!(parse("смени на джеминай"), Some(Cmd::Switch(Provider::Gemini, None)));
        assert_eq!(parse("смени на гемини четыре"), Some(Cmd::Switch(Provider::Agy, None)));
    }

    /// The real agent (Claude Code, if installed): `cargo test agent_live -- --ignored --nocapture`.
    /// A test picture, not the screen.
    #[test]
    #[ignore]
    fn agent_live() {
        use base64::Engine;
        let cfg = crate::config::Config::default();
        let elems = vec![
            crate::screen::Elem { name: "Search".into(), role: "field", x: 600, y: 40, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Home".into(), role: "link", x: 100, y: 40, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "bato".into(), role: "link", x: 300, y: 300, w: 0, h: 0, on: None },
        ];
        let scr = Screen { title: "Search results for “bato” on SoundCloud — Mozilla Firefox", exe: "firefox.exe", focused: "", elems: &elems, drawn: "" };
        for said in ["включи альбом алармист", "нажми на поле ввода и напиши бато", "закрой ютуб", "смени на клот"] {
            let t = std::time::Instant::now();
            let r = crate::llm::ask_agent(&cfg, ai_prompt(said, None, false, "", &scr), Vec::new()).unwrap();
            println!("{said} ({:.1} s): {r}\n  → {:?}", t.elapsed().as_secs_f32(), from_ai_all(&r, &elems));
        }
        let img = std::fs::read("../dev-tools/test-image.png").unwrap();
        let t = std::time::Instant::now();
        let r = crate::llm::ask_agent(&cfg, crate::ink::draw_prompt("обведи красным первый вопрос", 1366, 768), vec![base64::engine::general_purpose::STANDARD.encode(img)]).unwrap();
        let d = crate::ink::from_ai(&r, (1366.0, 768.0));
        println!("draw ({:.1} s): {} shapes", t.elapsed().as_secs_f32(), d.as_ref().map_or(0, |d| d.0.shapes.len() + d.0.labels.len()));
        assert!(d.is_some(), "{r}");
    }

    /// Speed and sense of the quick brains (Groq) against Claude Code, cold and started in advance.
    /// Takes the keys from the real settings, read only:
    /// `cargo test --features test-copy agent_speed_live -- --ignored --nocapture --test-threads=1`.
    #[cfg(feature = "test-copy")]
    #[test]
    #[ignore]
    fn agent_speed_live() {
        let mut cfg = crate::config::Config::default();
        // NORTEX_NO_GROQ: Claude Code only, the real settings are not read at all
        let no_groq = std::env::var_os("NORTEX_NO_GROQ").is_some();
        if !no_groq {
            crate::config::import_real_keys(&mut cfg);
            assert!(!cfg.groq_key.trim().is_empty(), "no Groq key in the real settings");
        }
        let sc = vec![
            crate::screen::Elem { name: "Search".into(), role: "field", x: 600, y: 40, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Home".into(), role: "link", x: 100, y: 40, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Upload".into(), role: "link", x: 900, y: 40, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "bato".into(), role: "link", x: 300, y: 300, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Play".into(), role: "button", x: 200, y: 300, w: 0, h: 0, on: None },
        ];
        let rv = vec![
            crate::screen::Elem { name: "Написать отзыв".into(), role: "field", x: 500, y: 600, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Опубликовать".into(), role: "button", x: 800, y: 700, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Рекомендую".into(), role: "check", x: 400, y: 550, w: 0, h: 0, on: None },
        ];
        let sc_scr = Screen { title: "Search results for “bato” on SoundCloud — Mozilla Firefox", exe: "firefox.exe", focused: "", elems: &sc, drawn: "" };
        let rv_scr = Screen { title: "Hollow Knight — отзыв — Steam", exe: "steam.exe", focused: "", elems: &rv, drawn: "" };
        // phrase, its screen, said to nobody in particular, the actions that make sense
        let cases: Vec<(&str, &Screen, bool, &[&str])> = vec![
            ("включи альбом алармист", &sc_scr, false, &["url", "type", "steps", "click"]),
            ("нажми на поле ввода и напиши бато", &sc_scr, false, &["steps", "type"]),
            ("закрой ютуб", &sc_scr, false, &["close_tab"]),
            ("смени на клот", &sc_scr, false, &["switch"]),
            ("сделай текст покрупнее", &sc_scr, false, &["card"]),
            ("открой калькулятор.пай в вс коде", &sc_scr, false, &["open_file"]),
            ("полистай вниз", &sc_scr, false, &["scroll"]),
            ("напиши программу которая считает до ста и сохрани на рабочий стол", &sc_scr, false, &["task"]),
            ("какая столица австралии", &sc_scr, false, &["answer"]),
            ("бла бла кракозябра шмяк", &sc_scr, false, &["ask", "ignore"]),
            ("найди трек линкин парк намб", &sc_scr, false, &["url", "type", "steps"]),
            ("переключись на телеграм", &sc_scr, false, &["focus"]),
            ("напиши, что игра мне не понравилась, слишком сложная", &rv_scr, false, &["type", "steps"]),
            ("мам, я скоро приду, подожди", &sc_scr, true, &["ignore"]),
            ("подвинь своё окошко с ответом куда-нибудь налево", &sc_scr, false, &["card"]),
            ("верни своё окошко как было сначала", &sc_scr, false, &["card", "undo"]),
            ("поставь браузер на правую половину экрана", &sc_scr, false, &["keys", "steps"]),
        ];
        let kind = |r: &str| -> String {
            let Some(i) = r.find('{') else { return "-".into() };
            serde_json::Deserializer::from_str(&r[i..]).into_iter::<serde_json::Value>().next().and_then(|v| v.ok()).and_then(|v| v["do"].as_str().map(String::from)).unwrap_or_else(|| "-".into())
        };
        let mut table: Vec<(String, Vec<f32>, usize, usize)> = Vec::new(); // name, times, right, passed on
        // `pause` after each phrase, not counted: Groq's free limit, or the time to start the next Claude
        let mut run = |name: &str, pause: u64, ask: &mut dyn FnMut(&str) -> Result<String, String>| {
            println!("\n== {name}");
            let (mut times, mut right, mut hard) = (Vec::new(), 0, 0);
            for (said, scr, unaddressed, ok) in &cases {
                let prompt = ai_prompt(said, None, *unaddressed, "", scr);
                let t = std::time::Instant::now();
                let r = ask(&prompt);
                let s = t.elapsed().as_secs_f32();
                std::thread::sleep(std::time::Duration::from_secs(pause));
                match r {
                    Ok(r) => {
                        let k = kind(&r);
                        let good = ok.contains(&k.as_str()) && from_ai_all(&r, scr.elems).is_some();
                        right += good as usize;
                        times.push(s);
                        println!("{} {s:4.2} s  {said} → {k}  {}", if good { "✓" } else { "✗" }, r.replace('\n', " ").chars().take(150).collect::<String>());
                    }
                    Err(e) => {
                        hard += 1;
                        println!("→ {s:4.2} s  {said} → передано дальше / ошибка: {}", e.chars().take(120).collect::<String>());
                    }
                }
            }
            table.push((name.to_string(), times, right, hard));
        };
        // the very first request opens the connection; in the app warm_up does it while the user speaks
        crate::llm::warm_up(&cfg);
        std::thread::sleep(std::time::Duration::from_secs(6));
        // NORTEX_AGENT_MODELS="a,b": other Groq models to compare; NORTEX_NO_CLAUDE: Groq only
        let models: Vec<String> = std::env::var("NORTEX_AGENT_MODELS").map(|m| m.split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_else(|_| crate::llm::FAST_AGENT_MODELS.iter().map(|m| m.to_string()).collect());
        for model in models.iter().filter(|_| !no_groq) {
            // the free limit: about 8000 tokens a minute per model
            run(model, 10, &mut |p| crate::llm::fast_agent(&cfg, model, p));
        }
        if std::env::var_os("NORTEX_NO_CLAUDE").is_none() && crate::llm::cli_installed(crate::config::Provider::Claude) {
            let mut no_groq = cfg.clone();
            no_groq.groq_key.clear();
            crate::llm::claude_spare_stop();
            run("Claude Sonnet, запуск на каждую фразу (как было)", 0, &mut |p| {
                crate::llm::claude_spare_stop();
                crate::llm::ask_agent(&no_groq, p.to_string(), Vec::new())
            });
            crate::llm::claude_spare_stop();
            crate::llm::warm_up(&no_groq);
            std::thread::sleep(std::time::Duration::from_secs(5));
            // the next one starts during the pause, as while the user says the next phrase
            run("Claude Sonnet, запущен заранее", 5, &mut |p| crate::llm::ask_agent(&no_groq, p.to_string(), Vec::new()));
            crate::llm::claude_spare_stop();
        }
        println!("\n{:<52} {:>8} {:>8} {:>8} {:>10}", "", "средн.", "медиана", "верно", "передано");
        for (name, mut t, right, hard) in table {
            t.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let avg = if t.is_empty() { 0.0 } else { t.iter().sum::<f32>() / t.len() as f32 };
            let med = t.get(t.len() / 2).copied().unwrap_or(0.0);
            println!("{name:<52} {avg:>7.2}s {med:>7.2}s {right:>5}/{} {hard:>10}", cases.len());
        }
    }

    #[test]
    fn typing_erasing_tabs_and_the_card() {
        assert_eq!(parse("напиши бато"), Some(Cmd::TypeInto { field: String::new(), text: "бато".into() }));
        assert_eq!(parse("Напиши, что игра не очень понравилась"), None);
        assert_eq!(parse("напиши стих про осень"), None);
        assert_eq!(parse("сотри"), Some(Cmd::Erase(false)));
        assert_eq!(parse("сотри то что ты написал"), Some(Cmd::Erase(false)));
        assert_eq!(parse("сотри весь текст"), Some(Cmd::Erase(true)));
        assert_eq!(parse("закрой ютуб"), Some(Cmd::CloseTab("ютуб".into())));
        assert_eq!(parse("закрой браузер"), Some(Cmd::Close("браузер".into())));
        assert_eq!(site_word("ютуб").as_deref(), Some("youtube"));
        assert_eq!(site_word("саундклауд").as_deref(), Some("soundcloud"));
        assert_eq!(parse("сделай текст на весь экран"), Some(Cmd::CardSize(9)));
        assert_eq!(parse("сделай текст побольше"), Some(Cmd::CardSize(1)));
        assert_eq!(parse("текст меньше"), Some(Cmd::CardSize(-1)));
        assert_eq!(parse("сделай текст красным"), Some(Cmd::CardColor("#ff3b30".into())));
        let parts = parse_all("Нажми на поле ввода и напиши бато").unwrap();
        assert_eq!(parts[1], Cmd::TypeInto { field: String::new(), text: "бато".into() });
        // the AI picks elements by their numbers
        let elems = vec![
            crate::screen::Elem { name: "Search".into(), role: "field", x: 10, y: 20, w: 0, h: 0, on: None },
            crate::screen::Elem { name: "Delete".into(), role: "button", x: 30, y: 40, w: 0, h: 0, on: None },
        ];
        let got = from_ai_all("{\"do\":\"steps\",\"steps\":[{\"do\":\"click\",\"n\":2},{\"do\":\"type\",\"n\":1,\"text\":\"bato\",\"enter\":true},{\"do\":\"click\",\"n\":2}]}", &elems).unwrap();
        assert_eq!(got[0], Cmd::ClickAt { x: 30, y: 40, name: "Delete".into(), how: 0, risky: true });
        assert_eq!(got[1], Cmd::TypeAt { x: 10, y: 20, text: "bato".into(), enter: true });
        // after the search the page is new: the click by the old list is dropped
        assert_eq!(got.len(), 2);
        assert_eq!(from_ai_all("{\"do\":\"close\",\"name\":\"youtube\"}", &[]), Some(vec![Cmd::CloseTab("youtube".into())]));
        assert_eq!(from_ai_all("{\"do\":\"switch\",\"model\":\"sonnet\"}", &[]), Some(vec![Cmd::Switch(Provider::Claude, Some("sonnet"))]));
        assert_eq!(from_ai_all("{\"do\":\"card\",\"size\":\"full\"}", &[]), Some(vec![Cmd::CardSize(9)]));
        let p = ai_prompt("найди альбом", None, false, "", &Screen { title: "bato | SoundCloud", exe: "firefox.exe", focused: "", elems: &elems, drawn: "" });
        assert!(p.contains("1. [field] Search") && p.contains("SoundCloud"));
    }

    #[test]
    fn the_card_and_unknown_actions() {
        for s in ["Отправь окно ответа в левый верхний угол.", "В левый верхний угол окно ответа и самого персонажа над окном ответа.", "Перенеси окно ответа в левый верхний углу."] {
            let Some(Cmd::CardPlace(p)) = parse(s) else { panic!("{s}: {:?}", parse(s)) };
            assert_eq!(crate::memory::place_of(&p, (0, 1)), Some((-1, -1)), "{s}");
        }
        for s in ["Поставь окно ответа по умолчанию.", "Верни окно ответа по умолчанию."] {
            assert_eq!(parse(s), Some(Cmd::CardPlace(String::new())), "{s}");
        }
        assert_eq!(parse("Закрепи там."), Some(Cmd::CardPin(true)));
        assert!(!matches!(parse("Почему окно ответа также в левом верхнем углу?"), Some(Cmd::CardPlace(_))));
        assert!(matches!(bare_place("Влево."), Some(Cmd::CardPlace(_))) && matches!(bare_place("ещё выше"), Some(Cmd::CardPlace(_))));
        assert_eq!(bare_place("влево поверни"), None);
        assert!(is_nod("Okay.") && is_nod("да, хорошо") && !is_nod("да, открой") && !is_nod(""));
        let win = from_ai_all("{\"do\":\"steps\",\"steps\":[{\"do\":\"keys\",\"keys\":\"win+left\"},{\"do\":\"keys\",\"keys\":\"win+up\"}]}", &[]).unwrap();
        assert_eq!(win.len(), 2);
        // a step nobody can do: nothing is done instead of a half
        let half = "{\"do\":\"steps\",\"steps\":[{\"do\":\"scroll\"},{\"do\":\"fly\"}]}";
        assert_eq!(from_ai_all(half, &[]), None);
        assert!(is_unknown_action(half) && !is_unknown_action("{\"do\":\"question\"}") && !is_unknown_action("просто текст"));
        assert_eq!(from_ai_all("{\"do\":\"card\",\"place\":\"default\"}", &[]), Some(vec![Cmd::CardPlace(String::new())]));
        // the beginning of the request is the same for every phrase and window
        let a = ai_prompt("раз", None, true, "память", &Screen { title: "А", exe: "a.exe", focused: "", elems: &[], drawn: "" });
        let b = ai_prompt("два", Some(("x", "y")), false, "", &Screen { title: "Б", exe: "b.exe", focused: "f", elems: &[], drawn: "" });
        let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        assert!(same as f32 > a.chars().count() as f32 * 0.85, "{same} of {}", a.chars().count());
    }

    #[test]
    fn questions_are_not_commands() {
        for q in ["Что такое гемини?", "Как открыть банку?", "Открой мне секрет того как учить английский быстро и легко", "напиши стих"] {
            assert_eq!(parse(q), None, "{q}");
        }
    }

    #[test]
    fn lost_verb_still_switches() {
        assert_eq!(parse("На кодекс."), Some(Cmd::Switch(Provider::Codex, None)));
        assert_eq!(parse("Квен."), Some(Cmd::Switch(Provider::Groq, None)));
    }

    #[test]
    fn wrong_and_aliases() {
        assert!(is_wrong("Не то."));
        assert!(is_wrong("нет, не так"));
        assert!(!is_wrong("не то чтобы"));
    }

    #[test]
    fn look_by_voice() {
        let l = |s: &str| match parse(s) {
            Some(Cmd::Look(c)) => Some(c),
            _ => None,
        };
        assert_eq!(l("Сделай фон синим."), Some(LookCmd::Bg("#2f6bff".into())));
        assert_eq!(l("фон прозрачнее"), Some(LookCmd::BgAlpha { set: None, by: -0.2 }));
        assert_eq!(l("прозрачность фона 70 процентов"), Some(LookCmd::BgAlpha { set: Some(0.3), by: 0.0 }));
        assert_eq!(l("сделай фон непрозрачным"), Some(LookCmd::BgAlpha { set: Some(1.0), by: 0.0 }));
        assert_eq!(l("Сделай букву эн красной"), Some(LookCmd::DotColor("#ff3b30".into())));
        assert_eq!(l("увеличь значок"), Some(LookCmd::DotSize(1)));
        assert_eq!(l("перенеси букву N в правый нижний угол"), Some(LookCmd::DotPlace("перенеси букву n в правый нижний угол".into())));
        assert_eq!(l("Верни всё по умолчанию."), Some(LookCmd::Reset));
        assert_eq!(l("перенеси паука в левый верхний угол"), Some(LookCmd::DotPlace("перенеси паука в левый верхний угол".into())));
        assert_eq!(l("ёжик встань на место"), Some(LookCmd::DotPlace(String::new())));
        assert_eq!(l("сделай текст красным"), None);
    }

    #[test]
    fn tasks_and_follow_ups() {
        assert!(matches!(parse("Сделай мне новый проект в юнити"), Some(Cmd::Task(_))));
        assert_eq!(parse("Сделай громче"), Some(Cmd::Volume { set: None, by: 10 }));
        assert!(model_of("soundcloud").is_none());
        assert!(!matches!(parse("запусти песню"), Some(Cmd::OpenFile { .. })));
        assert!(!matches!(parse("включи песню"), Some(Cmd::OpenFile { .. })));
        assert!(is_screen_task("Нажми на правильный вариант ответа"));
        assert!(!is_screen_task("Нажми далее"));
        assert!(is_screen_task("Пройди тест"));
        assert!(is_screen_task("Реши весь тест"));
        for s in ["Решит задачу с экрана.", "Некрайняя задача, с четырьмя вариантами ответа. Выбери правильный.", "Реши это", "реши задание", "Какой тут правильный ответ?", "переведи этот абзац", "Реши.", "какой вариант правильный"] {
            assert!(is_screen_task(s), "{s}");
        }
        for s in ["открой ютуб", "включи первый трек", "реши за меня, что поесть на ужин сегодня вечером дома одному"] {
            assert!(!is_screen_task(s), "{s}");
        }
        assert!(is_follow_up("Нет, открой список видео по доте 2"));
        assert!(!is_follow_up("Всем привет, с вами снова я"));
        assert_eq!(parse("Полистай вниз."), Some(Cmd::Scroll(-6)));
        assert_eq!(parse("Закрой браузер."), Some(Cmd::Close("браузер".into())));
        assert_eq!(from_ai("{\"do\":\"keys\",\"keys\":\"Ctrl+W\"}"), Some(Cmd::Keys(&[VK_CTRL, 0x57], 1)));
        assert_eq!(from_ai("{\"do\":\"keys\",\"keys\":\"alt+f4+del\"}"), None);
    }

    #[test]
    fn projects_by_voice() {
        assert_eq!(parse("Открой юнити в последнем проекте и клод код в нём"), Some(Cmd::Project { unity: true, claude: true, name: None }));
        assert_eq!(parse("Открой клод код в проекте кор хантер"), Some(Cmd::Project { unity: false, claude: true, name: Some("кор хантер".into()) }));
        let list = vec![
            Project { title: "notes".into(), path: "D:/p/notes".into(), unity: None, modified: 3 },
            Project { title: "CoreHunter".into(), path: "D:/p/CoreHunter".into(), unity: Some("6000".into()), modified: 2 },
        ];
        assert_eq!(find_project(&list, Some("кор хантер"), false).map(|p| p.title), Some("CoreHunter".into()));
        assert_eq!(find_project(&list, None, true).map(|p| p.title), Some("CoreHunter".into()));
        assert_eq!(find_project(&list, None, false).map(|p| p.title), Some("notes".into()));
        assert_eq!(picked(&list, "Номер 2.").map(|p| p.title), Some("CoreHunter".into()));
        assert!(picked(&list, "0").is_none());
    }

    /// Reads this computer's Unity Hub list and the microphone state (nothing is changed).
    #[test]
    #[ignore]
    fn live_lookup() {
        let list = projects();
        println!("{} projects, newest: {:?}", list.len(), list.iter().take(5).map(|p| (&p.title, &p.unity)).collect::<Vec<_>>());
        let last = find_project(&list, None, true).expect("a Unity project");
        println!("newest Unity: {} -> editor {:?}", last.title, unity_editor(last.unity.as_deref().unwrap()));
        println!("mic busy elsewhere: {}", crate::voice::mic_busy_elsewhere());
    }

    /// A wide sample of what people say, and what each must turn into.
    #[test]
    fn many_phrases() {
        use crate::phrases::{VK_CTRL, VK_SHIFT, VK_TAB};
        let cases: Vec<(&str, Cmd)> = vec![
            ("Покажи кнопки", Cmd::ShowLabels),
            ("Нажми 5", Cmd::ClickNumber(5)),
            ("нажми номер двенадцать", Cmd::ClickNumber(12)),
            ("Нажми энтер", Cmd::Keys(&[0x0D], 1)),
            ("нажми контрол шифт т", Cmd::Combo(vec![VK_CTRL, VK_SHIFT, 0x54], 1)),
            ("Нажми Ctrl+C", Cmd::Combo(vec![VK_CTRL, 0x43], 1)),
            ("нажми f5", Cmd::Combo(vec![0x74], 1)),
            ("Нажми подписаться", Cmd::Click { target: "подписаться".into(), how: 0 }),
            ("кликни по настройкам", Cmd::Click { target: "настройкам".into(), how: 0 }),
            ("правый клик по файлу", Cmd::Click { target: "файлу".into(), how: 2 }),
            ("Громкость 30", Cmd::Volume { set: Some(30), by: 0 }),
            ("громкость на 50 процентов", Cmd::Volume { set: Some(50), by: 0 }),
            ("звук на двадцать", Cmd::Volume { set: Some(20), by: 0 }),
            ("тише на 15", Cmd::Volume { set: None, by: -15 }),
            ("Яркость 70", Cmd::Brightness { set: Some(70), by: 0 }),
            ("Поставь таймер на 5 минут", Cmd::Timer { secs: 300, label: String::new() }),
            ("Напомни через 10 минут выключить чайник", Cmd::Timer { secs: 600, label: "выключить чайник".into() }),
            ("засеки полчаса", Cmd::Timer { secs: 1800, label: String::new() }),
            ("Сколько будет 15 умножить на 7?", Cmd::Say("15 умножить на 7 = 105".into())),
            ("Прокрути вниз 3 раза", Cmd::Scroll(-18)),
            ("следующая вкладка два раза", Cmd::Keys(&[VK_CTRL, VK_TAB], 2)),
            ("Открой habr.com", Cmd::Url("https://habr.com".into())),
            ("Переключись на телеграм", Cmd::Focus("телеграм".into())),
            ("Открой почту", Cmd::Open("почту".into())),
            ("Напиши в поиске котики смешные", Cmd::TypeInto { field: "поиске".into(), text: "котики смешные".into() }),
            ("найди на странице цена", Cmd::FindInPage("цена".into())),
            ("Выключи компьютер", Cmd::Power(0)),
            ("Закрой телеграм", Cmd::Close("телеграм".into())),
            ("Минти, который час?", Cmd::Time),
            ("Сколько заряда", Cmd::Battery),
            ("Повтори", Cmd::Repeat),
            ("включи дота 2", Cmd::Open("дота 2".into())),
            ("Отправь", Cmd::Send),
            ("Сверни все", Cmd::Keys(&[crate::phrases::VK_WIN, 0x44], 1)),
            ("Отмени таймер", Cmd::TimerCancel),
            ("найди видео обновление доты", Cmd::Search { query: "обновление доты".into(), youtube: true }),
        ];
        let more: Vec<(&str, Cmd)> = vec![
            ("Минти, где тут настроить язык?", Cmd::Point("настроить язык".into())),
            ("Нажми туда", Cmd::ClickMark),
            ("Нарисуй кота", Cmd::Draw("Нарисуй кота".into())),
            ("Обведи кнопку подписаться", Cmd::Draw("Обведи кнопку подписаться".into())),
            ("Убери рисунок", Cmd::InkClear),
            ("Сделай текст красным", Cmd::CardColor("#ff3b30".into())),
            ("перекрась в зелёный", Cmd::CardColor("#34c759".into())),
            ("Перенеси в левый верхний угол", Cmd::CardPlace("в левый верхний угол".into())),
            ("Перенеси окно ответа в левый верхний угол", Cmd::CardPlace("в левый верхний угол".into())),
            ("По умолчанию встань", Cmd::CardPlace(String::new())),
            ("верни карточку на место", Cmd::CardPlace(String::new())),
            ("передвинь карточку ответа вправо вниз", Cmd::CardPlace("вправо вниз".into())),
            ("подвинь вверх", Cmd::CardPlace("вверх".into())),
            ("Закрепи", Cmd::CardPin(true)),
            ("Убери", Cmd::CardHide),
            ("Запомни, что мой кот — Барсик.", Cmd::Remember("мой кот — Барсик.".into())),
            ("Что ты обо мне знаешь?", Cmd::ListMemory),
            ("Забудь про кота", Cmd::Forget("кота".into())),
            ("Забудь всё", Cmd::ForgetAll),
        ];
        for (said, want) in more {
            assert_eq!(parse(said), Some(want), "{said}");
        }
        for (said, want) in cases {
            assert_eq!(parse(said), Some(want), "{said}");
        }
        assert_eq!(parse_all("Открой ютуб и прокрути вниз").map(|v| v.len()), Some(2));
        assert_eq!(parse_all("громче, потом следующий трек").map(|v| v.len()), Some(2));
        assert_eq!(parse_all("Включи песню Том и Джерри").map(|v| v.len()), Some(1));
        for q in ["Сколько лет Земле?", "Почему небо голубое", "Расскажи анекдот", "Напиши стих про осень", "Открой ютуб на телефоне"] {
            assert_eq!(parse(q), None, "{q}");
        }
    }

    #[test]
    fn files_undo_and_asking() {
        let of = |name: &str, ext: &str, place: &str, with: &str| Cmd::OpenFile { name: name.into(), ext: ext.into(), place: place.into(), with: with.into() };
        assert_eq!(parse("Открой калькулятор.py в Visual Studio Code"), Some(of("калькулятор", "py", "", "code")));
        assert_eq!(parse("Отрой калькулятор.py с рабочего стола"), Some(of("калькулятор", "py", "desktop", "")));
        assert_eq!(parse("открой calculator.py"), Some(of("calculator", "py", "", "")));
        assert_eq!(parse("открой калькулятор пай в висуал студиа код"), Some(of("калькулятор", "py", "", "code")));
        assert_eq!(parse("Открой его в вс код"), Some(of("", "", "", "code")));
        assert_eq!(parse("Запусти его"), Some(of("", "", "", "run")));
        assert_eq!(parse("запусти калькулятор пай"), Some(of("калькулятор", "py", "", "run")));
        // the program, not a file
        assert_eq!(parse("Открой калькулятор"), Some(Cmd::Open("калькулятор".into())));
        assert_eq!(
            parse("Создай новый файл с расширением .py"),
            Some(Cmd::NewFile { name: String::new(), ext: "py".into(), place: String::new(), with: String::new() })
        );
        assert_eq!(
            parse("создай папку проекты на рабочем столе"),
            Some(Cmd::NewFile { name: "проекты".into(), ext: "dir".into(), place: "desktop".into(), with: String::new() })
        );
        assert!(matches!(parse("Создай мне калькулятор на пайтон и сохрани его на рабочем столе"), Some(Cmd::Task(_))));
        assert!(matches!(parse_all("Создай мне калькулятор на пайтон и сохрани его на рабочем столе").as_deref(), Some([Cmd::Task(_)])));
        assert_eq!(parse("Верни обратно"), Some(Cmd::Undo));
        assert_eq!(parse("отмени"), Some(Cmd::Undo));
        assert_eq!(parse("Увеличь размер текста на 20 пикселей"), Some(Cmd::CardPx { px: 20, set: false }));
        assert_eq!(parse("Сделай размер текста на 20 пикселей меньше"), Some(Cmd::CardPx { px: -20, set: false }));
        assert_eq!(parse("размер текста 30 пикселей"), Some(Cmd::CardPx { px: 30, set: true }));
        // another program's text is not the card's
        assert!(!matches!(parse("сделай текст больше в ворде"), Some(Cmd::CardSize(_) | Cmd::CardPx { .. })));
        assert_eq!(from_ai("{\"do\":\"ask\",\"text\":\"Что значит «бла»?\"}"), Some(Cmd::Ask("Что значит «бла»?".into())));
        assert_eq!(from_ai("{\"do\":\"undo\"}"), Some(Cmd::Undo));
        assert_eq!(
            from_ai("{\"do\":\"confirm\",\"text\":\"Уменьшить текст карточки\",\"then\":{\"do\":\"card\",\"px\":-20}}"),
            Some(Cmd::Confirm("Уменьшить текст карточки?".into(), vec![Cmd::CardPx { px: -20, set: false }]))
        );
        assert_eq!(from_ai("{\"do\":\"open_file\",\"name\":\"calculator.py\",\"with\":\"vscode\"}"), Some(of("calculator", "py", "", "code")));
        assert_eq!(confirm_question(&Cmd::Task("x".into())), None);
        let (words, files) = task_files("Сделал калькулятор.\nFILES: C:\\Users\\a\\Desktop\\calculator.py | C:\\b.txt");
        assert_eq!(words, "Сделал калькулятор.");
        assert_eq!(files.len(), 2);
    }

    /// Claude Code in the background, no window, no questions:
    /// `cargo test task_live -- --ignored --nocapture`. Writes into "Документы\Nortex задачи" only.
    #[test]
    #[ignore]
    fn task_live() {
        let dir = crate::files::tasks_dir();
        let t = std::time::Instant::now();
        let r = run_task(&format!("создай файл nortex_check.py в папке {} с программой, которая печатает 2+2", dir.display()), "haiku", &crate::claudewatch::new_id());
        println!("({:.0} s) {r:?}", t.elapsed().as_secs_f32());
        let (words, files) = task_files(&r.unwrap());
        println!("words: {words}\nfiles: {files:?}");
        assert!(files.iter().any(|f| f.is_file()));
        for f in files.iter().filter(|f| f.starts_with(&dir)) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// The agent asked about unclear phrases: `cargo test agent_asks_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn agent_asks_live() {
        let cfg = crate::config::Config::default();
        let scr = Screen { title: "main.py - Visual Studio Code", exe: "Code.exe", focused: "", elems: &[], drawn: "" };
        for (said, before) in [
            ("Создай новый файл с расширением пай", None),
            ("бабла бла сделай флюгегехайм", None),
            ("на 20 пикселей меньше", Some(("увеличь размер текста на 20 пикселей", "изменил размер текста карточки помощника: 14 → 34 px"))),
            ("Открой калькулятор.py в визуал студио код", None),
        ] {
            let r = crate::llm::ask_agent(&cfg, ai_prompt(said, before, false, "", &scr), Vec::new()).unwrap();
            println!("{said}: {r}\n  → {:?}", from_ai_all(&r, &[]));
        }
    }

    #[test]
    fn yes_and_no() {
        assert!(is_yes("Да, закрывай."));
        assert!(is_no("Нет."));
        assert!(!is_yes("Нет, не надо"));
    }

    #[test]
    fn ai_reply() {
        assert!(is_request("Открой на SK песню bato"));
        assert_eq!(from_ai("```json\n{\"do\":\"play\",\"query\":\"bato\"}\n```\n<<<NEXT>>> a"), Some(Cmd::Play("bato".into())));
        assert_eq!(from_ai("{\"do\":\"url\",\"url\":\"file:///C:/x.exe\"}"), None);
        assert_eq!(from_ai("{\"do\":\"question\"}"), None);
        let page = "x\"videoRenderer\":{\"videoId\":\"dQw4w9WgXcQ\",\"a\":1}";
        assert_eq!(first_video(page), Some("dQw4w9WgXcQ".into()));
    }

    #[test]
    fn songs() {
        use crate::media::Act;
        assert_eq!(parse("Включи песню."), Some(Cmd::Media(Act::Play)));
        assert_eq!(parse("Пауза."), Some(Cmd::Media(Act::Pause)));
        assert_eq!(parse("Включи песню Bato"), Some(Cmd::Play("bato".into())));
        assert_eq!(parse("включи песню bato на вк"), None);
        assert_eq!(parse("Что сейчас играет?"), Some(Cmd::NowPlaying));
        assert_eq!(parse("Включи похожее"), Some(Cmd::Similar));
        assert_eq!(parse("Поставь лайк"), Some(Cmd::Like));
        assert_eq!(parse("Включи на саундклауде bato miura"), Some(Cmd::PlaySc("bato miura".into())));
        assert_eq!(parse("включи песню bato на саундклауде"), Some(Cmd::PlaySc("bato".into())));
        assert_eq!(parse("Включи bato на ютубе"), Some(Cmd::Play("bato".into())));
        assert_eq!(parse("Перемотай на 30 секунд вперёд"), Some(Cmd::Media(Act::SeekBy(30))));
        assert_eq!(parse("Отмотай на минуту назад"), Some(Cmd::Media(Act::SeekBy(-60))));
        assert_eq!(parse("Перемотай на 1:30"), Some(Cmd::Media(Act::SeekTo(90))));
        assert_eq!(parse("Перемотай на минуту тридцать"), Some(Cmd::Media(Act::SeekTo(90))));
        assert_eq!(parse("Включи сначала"), Some(Cmd::Media(Act::SeekTo(0))));
        assert_eq!(parse("Перемотай вперёд"), Some(Cmd::Media(Act::SeekBy(10))));
    }

    #[test]
    fn soundcloud_page() {
        let page = r#"<link href="//style.sndcdn.com"><a href="/search/sounds">x</a><a href="/discover">d</a><a href="/rusyarapscene/sets">s</a><a href="/rusyarapscene/bato-miura">t</a>"#;
        assert_eq!(sc_first(page), Some("https://soundcloud.com/rusyarapscene/bato-miura".into()));
        assert_eq!(sc_id("x soundcloud://sounds:123456\" y"), Some("123456".into()));
    }

    #[test]
    fn best_shortcut() {
        let list: Vec<PathBuf> = ["Steam Support.url", "Steam.lnk", "Uninstall Steam.lnk"].iter().map(PathBuf::from).collect();
        assert_eq!(best_match("steam", &list), Some(&list[1]));
        assert_eq!(best_match("дота", &list), None);
    }
}

#[cfg(test)]
mod typed_probe {
    #[test]
    fn youtube_video_phrase() {
        let t = "открой ютуб видео балаган безумия дота 2";
        // not a ready command, but a request: it goes to the agent, not to the chat
        assert!(super::is_request(t));
    }
}
