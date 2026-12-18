use crate::config::data_dir;
use crate::crypto::{self, Store};
use crate::llm::Request;
use crate::logging::log_err;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX: usize = 300;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub t: i64,
    pub q: String,
    pub a: String,
    /// 1 liked, -1 not
    #[serde(default, skip_serializing_if = "unrated")]
    pub r: i8,
}

fn unrated(r: &i8) -> bool {
    *r == 0
}

pub struct History {
    store: Arc<Store>,
    items: Option<Vec<Entry>>,
}

fn path() -> PathBuf {
    data_dir().join("history.bin")
}

/// Short human-readable form of a request: the question, or "[скриншот]" plus the instruction.
pub fn describe(req: &Request) -> String {
    let n = req.images.len();
    let mut q = if n > 0 {
        if n > 1 { crate::i18n::trf("[скриншот x{n}]", &[("n", &n.to_string())]) } else { crate::i18n::tr("[скриншот]") }
    } else {
        req.text.clone()
    };
    if !req.extra.is_empty() {
        q.push_str(" - ");
        q.push_str(&req.extra);
    }
    if !req.files.is_empty() {
        let names: Vec<&str> = req.files.iter().take(3).map(|f| f.name.as_str()).collect();
        let list = names.join(", ");
        q.push_str(&if req.files.len() > 3 {
            crate::i18n::trf(" [файлы: {names} и ещё {n}]", &[("names", &list), ("n", &(req.files.len() - 3).to_string())])
        } else {
            crate::i18n::trf(" [файлы: {names}]", &[("names", &list)])
        });
    }
    q
}

impl History {
    pub fn new(store: Arc<Store>) -> Self {
        History { store, items: None }
    }

    fn save(&self) {
        let Some(items) = &self.items else { return };
        let res = serde_json::to_vec(items)
            .map_err(|e| e.to_string())
            .and_then(|j| self.store.encrypt(&j))
            .and_then(|b| std::fs::write(path(), b).map_err(|e| e.to_string()));
        if let Err(e) = res {
            log_err(&format!("history save: {e}"));
        }
    }

    fn load(&mut self) -> &mut Vec<Entry> {
        if self.items.is_none() {
            let p = path();
            let items = match std::fs::read(&p) {
                Err(_) => Vec::new(),
                Ok(raw) => {
                    let parsed = if crypto::is_encrypted(&raw) {
                        self.store.decrypt(&raw).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
                    } else {
                        Err("history: unknown format".to_string())
                    };
                    parsed.unwrap_or_else(|e| {
                        log_err(&e);
                        crypto::backup(&p);
                        Vec::new()
                    })
                }
            };
            self.items = Some(items);
        }
        self.items.as_mut().unwrap()
    }

    /// Everything saved, the newest first.
    pub fn all(&mut self) -> &[Entry] {
        self.load()
    }

    pub fn get(&mut self, id: i64) -> Option<Entry> {
        self.load().iter().find(|e| e.id == id).cloned()
    }

    pub fn remove(&mut self, id: i64) {
        self.load().retain(|e| e.id != id);
        self.save();
    }

    pub fn rate(&mut self, id: i64, r: i8) {
        if let Some(e) = self.load().iter_mut().find(|e| e.id == id) {
            e.r = r;
            self.save();
        }
    }

    /// Saves a question (as it should be listed, see `describe`) with its answer; returns the entry's id.
    pub fn add(&mut self, enabled: bool, title: &str, answer: &str) -> Option<i64> {
        if !enabled {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let list = self.load();
        // two saves within the same millisecond still get different ids
        let id = list.first().map_or(now, |e| now.max(e.id + 1));
        let q: String = title.chars().take(300).collect();
        list.insert(0, Entry { id, t: now, q, a: answer.to_string(), r: 0 });
        list.truncate(MAX);
        self.save();
        Some(id)
    }

    /// "Другой вариант": the new answer takes the place of the old one. False if that entry is gone.
    pub fn replace(&mut self, id: i64, title: &str, answer: &str) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let list = self.load();
        let Some(e) = list.iter_mut().find(|e| e.id == id) else { return false };
        e.q = title.chars().take(300).collect();
        e.a = answer.to_string();
        e.t = now;
        e.r = 0;
        self.save();
        true
    }

    pub fn clear(&mut self) {
        self.items = Some(Vec::new());
        self.save();
    }
}
