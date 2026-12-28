//! Persistent settings (encrypted on disk) and validation of values coming from the UI.

use crate::crypto::{self, Store};
use crate::logging::log_err;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// "custom" is the user's own colour, kept in `accent_custom`.
pub const ACCENTS: [&str; 8] = ["violet", "blue", "green", "pink", "orange", "red", "graphite", "custom"];
pub const DEFAULT_CUSTOM: (u8, u8, u8) = (0x8f, 0x80, 0xf7);
pub const GROQ_MODEL: &str = "qwen/qwen3.8-27b";
/// Lowest window opacity (10 %): below this the window is too easy to lose.
pub const MIN_OPACITY: f32 = 0.10;
/// Text sizes (px) offered for the game-overlay window; the window itself fits the text.
pub const OVERLAY_FONTS: [u32; 8] = [12, 14, 16, 18, 20, 24, 28, 32];
pub const DEFAULT_OVERLAY_FONT: u32 = 16;
/// Answer text sizes (percent) the A− / A+ buttons step through.
pub const TEXT_SCALES: [u32; 6] = [85, 100, 115, 130, 150, 175];
pub const MAX_PROMPT: usize = 8000;
pub const SHOT_MODES: [&str; 3] = ["select", "full", "snip"];
/// Hotkey slots (indices into `Hotkeys`).
pub const HK_ASK: usize = 0;
pub const HK_SHOT: usize = 1;
pub const HK_CHAT: usize = 2;
pub const HK_RETRY: usize = 3;
pub const HK_VOICE: usize = 4;
pub const HK_NOTE: usize = 5;
/// "Одна клавиша на всё": the selection or the screen, asked at once.
pub const HK_SMART: usize = 6;
pub const DEFAULT_VOICE_KEY: &str = "F8";

// `default` keeps configs saved before the newer hotkeys existed readable.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Hotkeys {
    /// "Спросить": the selection (smart mode: or a screenshot when nothing is selected)
    pub selection: String,
    pub screenshot: String,
    /// free question / the chat window
    pub free: String,
    pub retry: String,
    /// hold to talk; one key without modifiers by default
    pub voice: String,
    /// smart mode: like "ask", but the window waits for a note before sending
    pub note: String,
    /// smart mode: the one key (selection or screen, asked at once)
    pub ask: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            selection: "Alt+Q".into(),
            screenshot: "Alt+W".into(),
            free: "Alt+E".into(),
            retry: "Alt+S".into(),
            voice: DEFAULT_VOICE_KEY.into(),
            note: "Alt+Shift+W".into(),
            ask: "Alt+W".into(),
        }
    }
}

impl Hotkeys {
    pub fn get(&self, i: usize) -> &str {
        match i {
            0 => &self.selection,
            1 => &self.screenshot,
            2 => &self.free,
            3 => &self.retry,
            4 => &self.voice,
            5 => &self.note,
            _ => &self.ask,
        }
    }
    pub fn set(&mut self, i: usize, v: String) {
        match i {
            0 => self.selection = v,
            1 => self.screenshot = v,
            2 => self.free = v,
            3 => self.retry = v,
            4 => self.voice = v,
            5 => self.note = v,
            _ => self.ask = v,
        }
    }
    /// The slots that are registered in a key mode.
    pub fn active(smart: bool) -> Vec<usize> {
        if smart {
            vec![HK_SMART, HK_CHAT, HK_NOTE, HK_RETRY, HK_VOICE]
        } else {
            vec![HK_ASK, HK_SHOT, HK_CHAT, HK_RETRY, HK_VOICE]
        }
    }
}


#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    /// The voice helper as a whole: off until the user switches it on (None). Off, nothing of it runs:
    /// no watching of the keyboard, no microphone, no timers.
    pub helper: Option<bool>,
    /// Big tasks go to Claude Code without the "yes / no"
    pub task_no_ask: bool,
    /// Voice commands: "hold and speak" and "tap — listen" are on unless switched off;
    /// "by the name" is off until chosen. They can be combined or all switched off.
    pub voice_no_hold: bool,
    pub voice_no_tap: bool,
    pub voice_name: bool,
    /// Who shows that it listens: 0 the letter "N", 1 spider, 2 wisp, 3 hedgehog, 4 robot, 5 bat, 6 owl, 7 cat (None = spider)
    pub mascot: Option<u8>,
    /// By the name: after a command it hears this many seconds without the name (None = 30)
    pub voice_follow: Option<u32>,
    /// Timers and reminders still to ring (when, Unix seconds; of what): kept over a restart
    pub reminders: Vec<(i64, String)>,
    /// The keys (virtual-key codes; None = the right Shift for both, F9 for a test)
    pub voice_hold_vk: Option<u32>,
    pub voice_tap_vk: Option<u32>,
    pub test_vk: Option<u32>,
    pub gemini_key: String,
    pub groq_key: String,
    pub provider: String,
    pub model: String,
    pub hotkeys: Option<Hotkeys>,
    pub history: Option<bool>,
    pub autostart: bool,
    /// Game-overlay mode: answers appear in a small click-through window that never takes focus.
    pub overlay_mode: bool,
    /// Text size of the game-overlay window in px (one of OVERLAY_FONTS); None = 16.
    pub overlay_font: Option<u32>,
    /// How well the answer on top of other windows is seen (0.2–1); None = 0.6.
    pub overlay_visible: Option<f32>,
    /// Screenshot hotkey grabs the whole monitor at once instead of opening the Windows snipping tool.
    pub full_screenshot: bool,
    /// Screenshot hotkey: "select" (own area picker), "full" (whole monitor) or "snip" (Windows snipping tool).
    pub shot_mode: String,
    /// Automatic update checks are on unless this is set.
    pub no_update_check: bool,
    /// The tray icon is shown unless this is set.
    pub hide_tray: bool,
    /// the program (its path) whose icon was already put by the clock: once, the user may hide it again
    pub tray_placed: String,
    pub theme: String,
    pub accent: String,
    /// Own accent colour as "#RRGGBB" (used when `accent` is "custom").
    pub accent_custom: String,
    pub opacity: Option<f32>,
    /// the top left corner of the chat window, once dragged
    pub chat_at: Option<(i32, i32)>,
    /// Own system prompt; empty means the built-in one.
    pub prompt: String,
    /// "smart" (one key does it all, the default for new installs) or "classic" (separate keys,
    /// as in 1.3); empty in configs from before 1.4.
    pub key_mode: String,
    /// The offer of the smart key mode to users who updated from 1.3: "" none, "pending", "done".
    pub smart_offer: String,
    /// The version whose "what's new" the user has seen (shown once after an update).
    pub seen_version: String,
    /// Size of the answer text in percent (one of TEXT_SCALES); None = 100.
    pub text_scale: Option<u32>,
    /// Interface language: "en" for English, anything else is Russian.
    pub lang: String,
    /// "Своя нейросеть": any OpenAI-compatible service.
    pub custom_key: String,
    /// Its address up to /v1 ("https://api.openai.com/v1").
    pub custom_url: String,
    pub custom_model: String,
    /// What the service turned out to be ("OpenAI", "Claude"...), shown on its card.
    pub custom_name: String,
    /// The question goes to another service when the chosen one cannot answer; None = on.
    pub auto_switch: Option<bool>,
    /// "Свой режим": the look the user saved to switch back to in one click.
    pub own_mode: Option<ModeSet>,
    /// "Claude" card (test copy only): haiku, sonnet or opus through the local Claude Code.
    pub claude_model: String,
    /// "ChatGPT" card: a model of the local Codex, signed in with ChatGPT.
    pub codex_model: String,
    /// "Gemini 4" card: a model of the local Antigravity CLI.
    pub agy_model: String,
}

/// What a mode ("Повседневный", "Для тестов", "Свой") sets.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ModeSet {
    pub overlay_mode: bool,
    pub opacity: f32,
    pub overlay_font: u32,
    #[serde(default)]
    pub overlay_visible: Option<f32>,
    pub text_scale: u32,
    pub theme: String,
}

/// How well the answer on top of other windows is seen unless set otherwise.
pub const OVERLAY_VISIBLE: f32 = 0.6;

/// Keys that can be given to the voice and the test: (code, name in the settings).
pub const VOICE_KEYS: [(u32, &str); 12] = [
    (0xA1, "Правый Shift"),
    (0xA3, "Правый Ctrl"),
    (0xA5, "Правый Alt"),
    (0x14, "Caps Lock"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x79, "F10"),
    (0x7A, "F11"),
    (0x7B, "F12"),
    (0x13, "Pause"),
    (0x91, "Scroll Lock"),
    (0x2D, "Insert"),
];
/// The seconds offered for "hears without the name after a command".
pub const FOLLOW_STEPS: [u32; 8] = [0, 10, 20, 30, 60, 120, 180, 300];

impl Config {
    pub fn mascot(&self) -> u8 {
        self.mascot.unwrap_or(1).min(7)
    }
    pub fn helper(&self) -> bool {
        self.helper.unwrap_or(cfg!(feature = "test-copy"))
    }
    pub fn voice_hold(&self) -> bool {
        !self.voice_no_hold
    }
    pub fn voice_tap(&self) -> bool {
        !self.voice_no_tap
    }
    pub fn follow_secs(&self) -> u32 {
        self.voice_follow.unwrap_or(30).min(600)
    }
    pub fn hold_vk(&self) -> u32 {
        self.voice_hold_vk.filter(|v| VOICE_KEYS.iter().any(|k| k.0 == *v)).unwrap_or(0xA1)
    }
    pub fn tap_vk(&self) -> u32 {
        self.voice_tap_vk.filter(|v| VOICE_KEYS.iter().any(|k| k.0 == *v)).unwrap_or(0xA1)
    }
    /// 0: no key for the test (only by voice)
    pub fn test_vk(&self) -> u32 {
        self.test_vk.filter(|v| *v == 0 || VOICE_KEYS.iter().any(|k| k.0 == *v)).unwrap_or(0x78)
    }

    /// The current look as a mode.
    pub fn mode_set(&self) -> ModeSet {
        ModeSet {
            overlay_mode: self.overlay_mode,
            opacity: self.opacity(),
            overlay_font: self.overlay_font(),
            overlay_visible: Some(self.overlay_visible()),
            text_scale: self.text_scale(),
            theme: self.theme_mode().to_string(),
        }
    }

    /// 0 "Повседневный", 1 "Для тестов", 2 "Свой", -1 none of them (changed by hand).
    pub fn mode_index(&self) -> i32 {
        let close = |a: f32, b: f32| (a - b).abs() < 0.005;
        // the own mode first: it pins more settings, so it is the more exact match
        if let Some(m) = &self.own_mode {
            if m.overlay_mode == self.overlay_mode && close(m.opacity, self.opacity()) && m.overlay_font == self.overlay_font() && m.overlay_visible.is_none_or(|v| close(v, self.overlay_visible())) && m.text_scale == self.text_scale() && m.theme == self.theme_mode() {
                return 2;
            }
        }
        if !self.overlay_mode && close(self.opacity(), 1.0) {
            0
        } else if self.overlay_mode && close(self.overlay_visible(), OVERLAY_VISIBLE) {
            1
        } else {
            -1
        }
    }
}

/// A service a question can be sent to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Gemini,
    Groq,
    Custom,
    /// The owner's Claude Code subscription, through the local `claude` program.
    Claude,
    /// The owner's ChatGPT account, through the Codex program.
    Codex,
    /// The owner's Google account, through the Antigravity CLI (agy).
    Agy,
}

/// The cards without a key (Claude, ChatGPT, Gemini 4): on in every build since 1.5.2.
/// Whether their programs are installed is checked when the card is picked.
pub const CLAUDE_ON: bool = true;
pub const CLAUDE_MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];
pub const CODEX_MODELS: [&str; 3] = ["gpt-6-luna", "gpt-6.2-sol", "gpt-6.2-astra"];
pub const AGY_MODELS: [&str; 3] = ["gemini-4-hydrogen-low", "gemini-4-hydrogen-medium", "gemini-4-hydrogen-high"];

/// The order of the spare services when the chosen one cannot answer.
pub const SWITCH_ORDER: [Provider; 6] = [Provider::Groq, Provider::Gemini, Provider::Custom, Provider::Claude, Provider::Codex, Provider::Agy];

impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            Provider::Gemini => "gemini",
            Provider::Groq => "groq",
            Provider::Custom => "custom",
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Agy => "agy",
        }
    }
    pub fn from_id(s: &str) -> Provider {
        match s {
            "groq" => Provider::Groq,
            "custom" => Provider::Custom,
            "claude" if CLAUDE_ON => Provider::Claude,
            "codex" if CLAUDE_ON => Provider::Codex,
            "agy" if CLAUDE_ON => Provider::Agy,
            _ => Provider::Gemini,
        }
    }
    /// Index of its card in the settings.
    pub fn index(self) -> i32 {
        match self {
            Provider::Gemini => 0,
            Provider::Groq => 1,
            Provider::Custom => 2,
            Provider::Claude => 3,
            Provider::Codex => 4,
            Provider::Agy => 5,
        }
    }
    pub fn from_index(i: usize) -> Provider {
        match i {
            1 => Provider::Groq,
            2 => Provider::Custom,
            3 if CLAUDE_ON => Provider::Claude,
            4 if CLAUDE_ON => Provider::Codex,
            5 if CLAUDE_ON => Provider::Agy,
            _ => Provider::Gemini,
        }
    }
}

impl Config {
    pub fn provider(&self) -> Provider {
        Provider::from_id(&self.provider)
    }
    pub fn key_of(&self, p: Provider) -> &str {
        match p {
            Provider::Gemini => &self.gemini_key,
            Provider::Groq => &self.groq_key,
            Provider::Custom => &self.custom_key,
            // no key: the subscription Claude Code is signed in with
            Provider::Claude => if CLAUDE_ON { "claude" } else { "" },
            Provider::Codex => if CLAUDE_ON { "codex" } else { "" },
            Provider::Agy => if CLAUDE_ON { "agy" } else { "" },
        }
    }
    pub fn set_key_of(&mut self, p: Provider, k: String) {
        match p {
            Provider::Gemini => self.gemini_key = k,
            Provider::Groq => self.groq_key = k,
            Provider::Custom => self.custom_key = k,
            Provider::Claude | Provider::Codex | Provider::Agy => {}
        }
    }
    /// A key is there (and for an own service also its address and model).
    pub fn usable(&self, p: Provider) -> bool {
        !self.key_of(p).trim().is_empty() && (p != Provider::Custom || (!self.custom_url.trim().is_empty() && !self.custom_model.trim().is_empty()))
    }
    /// The name shown to the user.
    pub fn name_of(&self, p: Provider) -> String {
        match p {
            Provider::Gemini => "Gemini".into(),
            Provider::Groq => "Groq".into(),
            Provider::Custom if !self.custom_name.trim().is_empty() => self.custom_name.trim().to_string(),
            Provider::Custom => crate::i18n::tr("Своя нейросеть"),
            Provider::Claude => "Claude".into(),
            Provider::Codex => "ChatGPT".into(),
            Provider::Agy => "Gemini 4".into(),
        }
    }
    pub fn claude_model(&self) -> &str {
        let m = self.claude_model.trim();
        if CLAUDE_MODELS.contains(&m) { m } else { CLAUDE_MODELS[0] }
    }
    pub fn codex_model(&self) -> &str {
        let m = self.codex_model.trim();
        if CODEX_MODELS.contains(&m) { m } else { CODEX_MODELS[0] }
    }
    pub fn agy_model(&self) -> &str {
        let m = self.agy_model.trim();
        if AGY_MODELS.contains(&m) { m } else { AGY_MODELS[1] }
    }
    /// The service is a program on this computer signed in with the owner's account (no key).
    pub fn is_local_cli(p: Provider) -> bool {
        matches!(p, Provider::Claude | Provider::Codex | Provider::Agy)
    }
    /// The models of a local program's card, and the chosen one's index.
    pub fn cli_models(&self, p: Provider) -> (&'static [&'static str], usize) {
        let (list, cur): (&'static [&'static str], &str) = match p {
            Provider::Codex => (&CODEX_MODELS, self.codex_model()),
            Provider::Agy => (&AGY_MODELS, self.agy_model()),
            _ => (&CLAUDE_MODELS, self.claude_model()),
        };
        (list, list.iter().position(|m| *m == cur).unwrap_or(0))
    }
    pub fn auto_switch(&self) -> bool {
        self.auto_switch != Some(false)
    }
    /// The services a question goes to, in order, when the chosen one cannot answer.
    pub fn spares(&self) -> Vec<Provider> {
        if !self.auto_switch() {
            return Vec::new();
        }
        let main = self.provider();
        // a card without a key is a spare only when its program is on this computer
        SWITCH_ORDER.iter().copied().filter(|p| *p != main && self.usable(*p) && crate::llm::cli_installed(*p)).collect()
    }
    pub fn hotkeys(&self) -> Hotkeys {
        self.hotkeys.clone().unwrap_or_default()
    }
    pub fn history_on(&self) -> bool {
        self.history != Some(false)
    }
    pub fn opacity(&self) -> f32 {
        self.opacity.filter(|o| o.is_finite()).map(|o| o.clamp(MIN_OPACITY, 1.0)).unwrap_or(1.0)
    }
    pub fn overlay_visible(&self) -> f32 {
        self.overlay_visible.filter(|o| o.is_finite()).map(|o| o.clamp(0.2, 1.0)).unwrap_or(OVERLAY_VISIBLE)
    }
    pub fn overlay_font(&self) -> u32 {
        self.overlay_font.filter(|f| OVERLAY_FONTS.contains(f)).unwrap_or(DEFAULT_OVERLAY_FONT)
    }
    pub fn overlay_font_index(&self) -> usize {
        OVERLAY_FONTS.iter().position(|&f| f == self.overlay_font()).unwrap_or(2)
    }
    pub fn is_en(&self) -> bool {
        self.lang == "en"
    }
    pub fn smart_keys(&self) -> bool {
        self.key_mode != "classic"
    }
    /// "system" (follow Windows, the default), "dark" or "light".
    pub fn theme_mode(&self) -> &str {
        match self.theme.as_str() {
            "dark" => "dark",
            "light" => "light",
            _ => "system",
        }
    }
    pub fn text_scale(&self) -> u32 {
        self.text_scale.filter(|s| TEXT_SCALES.contains(s)).unwrap_or(100)
    }
    pub fn dark(&self) -> bool {
        match self.theme_mode() {
            "dark" => true,
            "light" => false,
            _ => crate::native::windows_dark(),
        }
    }
    pub fn accent(&self) -> &str {
        if ACCENTS.contains(&self.accent.as_str()) { &self.accent } else { "violet" }
    }
    pub fn custom_rgb(&self) -> (u8, u8, u8) {
        parse_color(&self.accent_custom).unwrap_or(DEFAULT_CUSTOM)
    }
    /// 0 = own area picker, 1 = whole monitor, 2 = Windows snipping tool.
    pub fn shot_mode_index(&self) -> usize {
        match self.shot_mode.as_str() {
            "select" => 0,
            "full" => 1,
            "snip" => 2,
            // configs from before the choice existed
            _ => if self.full_screenshot { 1 } else { 0 },
        }
    }

    pub fn has_key(&self) -> bool {
        !self.key_of(self.provider()).is_empty()
    }
}

/// Reads a colour typed by the user: "#4FD1C5", "4fd1c5", "#4FD", "79, 209, 197", "79 209 197" or "rgb(79,209,197)".
pub fn parse_color(text: &str) -> Option<(u8, u8, u8)> {
    let t = text.trim().to_lowercase();
    let t = t.strip_prefix("rgb").map(|r| r.trim().trim_start_matches('(').trim_end_matches(')').to_string()).unwrap_or(t);
    let parts: Vec<&str> = t.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if parts.len() == 3 {
        let mut v = [0u8; 3];
        for (i, p) in parts.iter().enumerate() {
            v[i] = p.parse::<u8>().ok()?;
        }
        return Some((v[0], v[1], v[2]));
    }
    let hex = t.trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match hex.len() {
        6 => Some((byte(&hex[0..2])?, byte(&hex[2..4])?, byte(&hex[4..6])?)),
        3 => {
            let d = |i: usize| byte(&hex[i..i + 1]).map(|x| x * 17);
            Some((d(0)?, d(1)?, d(2)?))
        }
        _ => None,
    }
}

pub fn hex_color((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// The real data folder of the installed program.
pub fn real_data_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("NortexAssist")
}

/// Test copy: the API keys (and the chosen service and model) from the user's real settings,
/// read without changing them.
#[cfg(feature = "test-copy")]
pub fn import_real_keys(cfg: &mut Config) {
    // the checks never touch the real settings
    if cfg!(feature = "lab") {
        return;
    }
    let dir = real_data_dir();
    let Some(store) = crate::crypto::Store::open_read_only(&dir) else { return };
    let Ok(raw) = std::fs::read(dir.join("config.bin")) else { return };
    let plain = if crypto::is_encrypted(&raw) { store.decrypt(&raw).ok() } else { Some(raw) };
    let Some(real) = plain.and_then(|p| serde_json::from_slice::<Config>(&p).ok()) else { return };
    cfg.gemini_key = real.gemini_key;
    cfg.groq_key = real.groq_key;
    cfg.provider = real.provider;
    cfg.model = real.model;
    cfg.custom_key = real.custom_key;
    cfg.custom_url = real.custom_url;
    cfg.custom_model = real.custom_model;
    cfg.custom_name = real.custom_name;
}

pub fn data_dir() -> PathBuf {
    // the personal copy: its own folder, on the first start a copy of the installed program's
    // settings, keys and history (same Windows user, so the DPAPI-protected master.bin still opens)
    #[cfg(feature = "personal")]
    {
        let d = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("NortexAssistPersonal");
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            if !d.join("config.bin").exists() {
                let _ = std::fs::create_dir_all(&d);
                let real = real_data_dir();
                for f in ["master.bin", "config.bin", "history.bin"] {
                    if real.join(f).exists() {
                        let _ = std::fs::copy(real.join(f), d.join(f));
                    }
                }
            }
        });
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    // the test copy keeps its own settings and history next to its exe
    #[cfg(all(feature = "test-copy", not(feature = "personal")))]
    {
        let d = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("test-data"))).unwrap_or_else(|| PathBuf::from("test-data"));
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    // debug builds can use an isolated data folder for tests
    #[cfg(debug_assertions)]
    if let Ok(custom) = std::env::var("NORTEX_DATA_DIR") {
        let d = PathBuf::from(custom);
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    #[allow(unreachable_code)]
    {
        let d = real_data_dir();
        let _ = std::fs::create_dir_all(&d);
        d
    }
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.bin")
}

/// False before the very first start (no settings saved yet).
pub fn exists() -> bool {
    config_path().exists()
}

pub fn load(store: &Store) -> Config {
    let path = config_path();
    let raw = match std::fs::read(&path) {
        Ok(r) => r,
        Err(_) => return Config::default(),
    };
    let parsed = if crypto::is_encrypted(&raw) {
        store.decrypt(&raw).and_then(|p| serde_json::from_slice::<Config>(&p).map_err(|e| e.to_string()))
    } else {
        serde_json::from_slice::<Config>(&raw).map_err(|e| e.to_string())
    };
    match parsed {
        Ok(c) => c,
        Err(e) => {
            log_err(&format!("config load: {e}"));
            crypto::backup(&path); // do not silently overwrite what could not be read
            Config::default()
        }
    }
}

pub fn save(store: &Store, cfg: &Config) -> bool {
    let write = || -> Result<(), String> {
        let json = serde_json::to_vec(cfg).map_err(|e| e.to_string())?;
        let blob = store.encrypt(&json)?;
        let path = config_path();
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, blob).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    };
    match write() {
        Ok(()) => true,
        Err(e) => {
            log_err(&format!("config save: {e}"));
            false
        }
    }
}

/// An API key as pasted: a single word of reasonable length.
pub fn key_looks_valid(k: &str) -> bool {
    let k = k.trim();
    (10..=500).contains(&k.chars().count()) && !k.chars().any(char::is_whitespace)
}

pub fn valid_gemini_model(m: &str) -> bool {
    Regex::new(r"(?i)^gemini-[a-z0-9.\-]+$").unwrap().is_match(m.trim())
}

/// A model name of an OpenAI-compatible service: "gpt-5", "anthropic/claude-x:free", "llama3.2:3b".
pub fn valid_model_name(m: &str) -> bool {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/@+\-]{0,199}$").unwrap().is_match(m.trim())
}

/// The address of an own service, tidied: "https://host/v1" without a trailing slash or
/// "/chat/completions". None when it is not an http(s) address.
pub fn normalize_url(u: &str) -> Option<String> {
    let mut u = u.trim().trim_end_matches('/').to_string();
    for tail in ["/chat/completions", "/completions", "/models"] {
        if let Some(s) = u.strip_suffix(tail) {
            u = s.trim_end_matches('/').to_string();
        }
    }
    let ok = Regex::new(r"(?i)^https?://[A-Za-z0-9.\-\[\]:]+(/[\w.\-~/%]*)?$").unwrap().is_match(&u);
    ok.then_some(u)
}

/// "Alt+Q", "Ctrl+Shift+F5", "F8", "Numpad5"...
pub fn valid_accel(a: &str) -> bool {
    Regex::new(r"^(?:(?:Ctrl|Alt|Shift|Super)\+){0,4}[\w`\-=,./;'\[\]]{1,20}$").unwrap().is_match(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#4FD1C5"), Some((0x4f, 0xd1, 0xc5)));
        assert_eq!(parse_color(" 4fd1c5 "), Some((0x4f, 0xd1, 0xc5)));
        assert_eq!(parse_color("#fff"), Some((255, 255, 255)));
        assert_eq!(parse_color("79, 209, 197"), Some((79, 209, 197)));
        assert_eq!(parse_color("rgb(79 209 197)"), Some((79, 209, 197)));
        assert_eq!(parse_color("300, 0, 0"), None);
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("зелёный"), None);
        assert_eq!(hex_color((79, 209, 197)), "#4FD1C5");
    }
}

