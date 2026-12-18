//! What the assistant remembers: for good ("запомни, что …"), kept encrypted in `memory.bin`,
//! and how the user wants its card to look (colour, place). The short memory of the last minutes
//! lives in the app itself (`Recent`).

use crate::crypto::{self, Store};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Beyond this the oldest facts go.
pub const MAX_FACTS: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Fact {
    pub text: String,
    /// seconds since 1970
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Look {
    /// the card's text colour ("" = as the theme says)
    #[serde(default)]
    pub color: String,
    /// where the card stands: -1 left/top, 0 middle, 1 right/bottom
    #[serde(default = "bottom")]
    pub place: (i8, i8),
    /// the card's text size: 1 as usual, 3 across the whole screen
    #[serde(default = "one")]
    pub zoom: f32,
    /// the card's background colour ("" = as the theme says) and how solid it is (0.15–1)
    #[serde(default)]
    pub bg: String,
    #[serde(default = "solid")]
    pub bg_alpha: f32,
    /// the "N" listening sign: colour, size, place (None: above the card)
    #[serde(default)]
    pub dot_color: String,
    #[serde(default = "one")]
    pub dot_zoom: f32,
    #[serde(default)]
    pub dot_place: Option<(i8, i8)>,
    /// pulled by the mouse: the top left corner on the screen, in pixels (None: as `place` says)
    #[serde(default)]
    pub card_xy: Option<(i32, i32)>,
    #[serde(default)]
    pub dot_xy: Option<(i32, i32)>,
}

impl Default for Look {
    fn default() -> Look {
        Look { color: String::new(), place: bottom(), zoom: 1.0, bg: String::new(), bg_alpha: solid(), dot_color: String::new(), dot_zoom: 1.0, dot_place: None, card_xy: None, dot_xy: None }
    }
}

fn solid() -> f32 {
    1.0
}

fn bottom() -> (i8, i8) {
    (0, 1)
}

fn one() -> f32 {
    1.0
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    facts: Vec<Fact>,
    #[serde(default)]
    look: Look,
    #[serde(default)]
    aliases: Vec<(String, String)>,
}

/// How many "когда я говорю X, это значит Y" are kept.
const MAX_ALIASES: usize = 100;

pub struct Memory {
    store: Arc<Store>,
    pub facts: Vec<Fact>,
    pub look: Look,
    /// the user's own words: a phrase (normalized) and what it turned out to mean
    pub aliases: Vec<(String, String)>,
}

fn path() -> std::path::PathBuf {
    crate::config::data_dir().join("memory.bin")
}

impl Memory {
    pub fn load(store: Arc<Store>) -> Memory {
        let p = path();
        let saved: Saved = std::fs::read(&p)
            .ok()
            .and_then(|raw| {
                let plain = store.decrypt(&raw).ok().filter(|_| crypto::is_encrypted(&raw));
                if plain.is_none() {
                    crypto::backup(&p);
                }
                serde_json::from_slice(&plain?).ok()
            })
            .unwrap_or_default();
        Memory { store, facts: saved.facts, look: saved.look, aliases: saved.aliases }
    }

    pub fn save(&self) {
        let saved = Saved { facts: self.facts.clone(), look: self.look.clone(), aliases: self.aliases.clone() };
        let res = serde_json::to_vec(&saved)
            .map_err(|e| e.to_string())
            .and_then(|j| self.store.encrypt(&j))
            .and_then(|b| std::fs::write(path(), b).map_err(|e| e.to_string()));
        if let Err(e) = res {
            crate::logging::log_err(&format!("memory save: {e}"));
        }
    }

    /// "Не то" and then what was meant: next time the same words mean that.
    pub fn learn_alias(&mut self, said: &str, meant: &str) {
        let key = crate::command::normalize(said);
        let meant = meant.trim().to_string();
        if key.is_empty() || meant.is_empty() || crate::command::normalize(&meant) == key {
            return;
        }
        self.aliases.retain(|(k, _)| *k != key);
        self.aliases.push((key, meant));
        while self.aliases.len() > MAX_ALIASES {
            self.aliases.remove(0);
        }
        self.save();
    }

    /// The user's own meaning of these exact words, if they taught one.
    pub fn alias(&self, said: &str) -> Option<String> {
        let key = crate::command::normalize(said);
        self.aliases.iter().rev().find(|(k, _)| *k == key).map(|(_, m)| m.clone())
    }

    pub fn remember(&mut self, text: &str) {
        let text = text.trim().trim_end_matches('.').to_string();
        if text.is_empty() {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        // the same said again: the newer words win
        self.facts.retain(|f| !same(&f.text, &text));
        self.facts.push(Fact { text, at: now });
        while self.facts.len() > MAX_FACTS {
            self.facts.remove(0);
        }
        self.save();
    }

    /// Forgets the facts that have the spoken words in them; how many went.
    pub fn forget(&mut self, about: &str) -> usize {
        let words: Vec<String> = stems(about);
        if words.is_empty() {
            return 0;
        }
        let before = self.facts.len();
        self.facts.retain(|f| {
            let have = stems(&f.text);
            !words.iter().all(|w| have.iter().any(|h| h == w))
        });
        let gone = before - self.facts.len();
        if gone > 0 {
            self.save();
        }
        gone
    }

    pub fn forget_last(&mut self) -> Option<Fact> {
        let f = self.facts.pop();
        self.save();
        f
    }

    pub fn forget_all(&mut self) {
        self.facts.clear();
        self.save();
    }

    /// The settings' list: the facts (newest first), then the learnt meanings, as editable lines.
    pub fn items(&self) -> Vec<(i32, i32, String)> {
        let facts = self.facts.iter().enumerate().rev().map(|(i, f)| (0, i as i32, f.text.clone()));
        let aliases = self.aliases.iter().enumerate().rev().map(|(i, (k, m))| (1, i as i32, format!("«{k}» → {m}")));
        facts.chain(aliases).collect()
    }

    /// A line changed in the settings; an empty one is forgotten.
    pub fn edit(&mut self, kind: i32, index: i32, text: &str) {
        let text = text.trim();
        let i = index as usize;
        match kind {
            0 if i < self.facts.len() => {
                if text.is_empty() {
                    self.facts.remove(i);
                } else {
                    self.facts[i].text = text.to_string();
                }
            }
            1 if i < self.aliases.len() => match parse_alias(text) {
                Some((k, m)) => self.aliases[i] = (k, m),
                None => {
                    self.aliases.remove(i);
                }
            },
            _ => return,
        }
        self.save();
    }

    pub fn delete(&mut self, kind: i32, index: i32) {
        self.edit(kind, index, "");
    }

    /// "Очистить всё" in the settings: the facts and the learnt meanings.
    pub fn clear_everything(&mut self) {
        self.facts.clear();
        self.aliases.clear();
        self.save();
    }

    /// For the AI: what it knows about the user.
    pub fn for_prompt(&self) -> String {
        if self.facts.is_empty() {
            return String::new();
        }
        let list: Vec<String> = self.facts.iter().map(|f| format!("- {}", f.text)).collect();
        format!("Что пользователь просил запомнить (учитывай, если относится к делу):\n{}\n", list.join("\n"))
    }

    pub fn listing(&self) -> String {
        if self.facts.is_empty() {
            return "Пока ничего не помню. Скажи «запомни, что …»".into();
        }
        let list: Vec<String> = self.facts.iter().rev().take(12).map(|f| format!("• {}", f.text)).collect();
        let more = if self.facts.len() > 12 { format!("\n…и ещё {}", self.facts.len() - 12) } else { String::new() };
        format!("Помню:\n{}{more}", list.join("\n"))
    }
}

/// "«фраза» → что значит" back into its two parts (the phrase normalized).
fn parse_alias(text: &str) -> Option<(String, String)> {
    let (a, b) = text.split_once('→').or_else(|| text.split_once("->"))?;
    let k = crate::command::normalize(a.trim().trim_matches(|c| c == '«' || c == '»' || c == '"'));
    let m = b.trim().to_string();
    (!k.is_empty() && !m.is_empty()).then_some((k, m))
}

/// Word stems: endings do not matter ("кота" / "кот").
fn stems(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !["что", "это", "про", "мой", "моя", "мое", "мои", "меня"].contains(w))
        .map(|w| w.chars().take(w.chars().count().saturating_sub(1).max(3)).collect())
        .collect()
}

fn same(a: &str, b: &str) -> bool {
    let (x, y) = (stems(a), stems(b));
    !x.is_empty() && x == y
}

/// What was said and done in the last minutes: the AI sees it, so "а теперь второе" makes sense.
#[derive(Default)]
pub struct Recent {
    items: VecDeque<(String, String, Instant)>,
}

impl Recent {
    const KEEP: Duration = Duration::from_secs(30 * 60);

    pub fn push(&mut self, said: &str, result: &str) {
        let result: String = result.chars().take(300).collect();
        self.items.push_back((said.to_string(), result, Instant::now()));
        while self.items.len() > 8 {
            self.items.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn for_prompt(&self) -> String {
        let fresh: Vec<String> = self
            .items
            .iter()
            .filter(|i| i.2.elapsed() < Self::KEEP)
            .map(|(s, r, at)| format!("- {} мин назад: «{s}» → {r}", at.elapsed().as_secs() / 60))
            .collect();
        if fresh.is_empty() {
            String::new()
        } else {
            format!("Недавний разговор (старое сверху):\n{}\n", fresh.join("\n"))
        }
    }
}

/// Colour names said in Russian (any ending) → hex.
pub fn color_of(word: &str) -> Option<&'static str> {
    const COLORS: [(&str, &str); 17] = [
        ("красн", "#ff3b30"),
        ("оранжев", "#ff9500"),
        ("желт", "#ffcc00"),
        ("зелен", "#34c759"),
        ("салатов", "#a3e635"),
        ("голуб", "#5ac8fa"),
        ("бирюзов", "#2dd4bf"),
        ("син", "#2f6bff"),
        ("фиолетов", "#7c5cff"),
        ("сирен", "#b67cff"),
        ("розов", "#ff5fa2"),
        ("бел", "#ffffff"),
        ("черн", "#111111"),
        ("сер", "#9a9aa2"),
        ("коричнев", "#a0522d"),
        ("золот", "#e6b422"),
        ("red", "#ff3b30"),
    ];
    let w = word.trim().to_lowercase().replace('ё', "е");
    let en = [("green", "#34c759"), ("blue", "#2f6bff"), ("yellow", "#ffcc00"), ("white", "#ffffff"), ("black", "#111111"), ("purple", "#7c5cff"), ("pink", "#ff5fa2"), ("orange", "#ff9500")];
    COLORS.iter().chain(en.iter()).find(|(stem, _)| w.split(' ').any(|x| x.starts_with(stem))).map(|(_, c)| *c)
}

/// "в левый верхний угол", "вверх", "в центр", "направо" → (x, y) from -1 to 1. `now`: where it stands.
pub fn place_of(text: &str, now: (i8, i8)) -> Option<(i8, i8)> {
    let t = text.to_lowercase().replace('ё', "е");
    let has = |stems: &[&str]| t.split(' ').any(|w| stems.iter().any(|s| w.starts_with(s)));
    let left = has(&["лев", "влев", "налев"]);
    let right = has(&["прав", "вправ", "направ"]);
    let up = has(&["верх", "вверх", "наверх"]);
    let down = has(&["низ", "вниз", "книз"]);
    let middle = has(&["центр", "середин", "посередин"]);
    if !(left || right || up || down || middle) {
        return None;
    }
    let corner = has(&["угол", "углу"]);
    let mut p = if middle && !(left || right || up || down) { (0, 0) } else { now };
    if left {
        p.0 = -1;
    } else if right {
        p.0 = 1;
    } else if corner || middle {
        p.0 = 0;
    }
    if up {
        p.1 = -1;
    } else if down {
        p.1 = 1;
    } else if middle && !corner {
        p.1 = 0;
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    #[test]
    fn alias_lines() {
        assert_eq!(super::parse_alias("«включи мою» → включи плейлист Chill"), Some(("включи мою".into(), "включи плейлист Chill".into())));
        assert_eq!(super::parse_alias("без стрелки"), None);
    }
    use super::*;

    #[test]
    fn words_and_places() {
        assert_eq!(color_of("красным"), Some("#ff3b30"));
        assert_eq!(color_of("в зелёный"), Some("#34c759"));
        assert_eq!(color_of("синего"), Some("#2f6bff"));
        assert_eq!(color_of("громче"), None);
        assert_eq!(place_of("в левый верхний угол", (0, 1)), Some((-1, -1)));
        assert_eq!(place_of("вверх", (0, 1)), Some((0, -1)));
        assert_eq!(place_of("направо", (0, 1)), Some((1, 1)));
        assert_eq!(place_of("в центр", (1, 1)), Some((0, 0)));
        assert_eq!(place_of("куда-нибудь", (0, 1)), None);
        assert!(same("мой кот Барсик", "Мой кот — Барсик."));
        let mut r = Recent::default();
        r.push("открой ютуб", "Открыл YouTube");
        assert!(r.for_prompt().contains("открой ютуб"));
    }
}
