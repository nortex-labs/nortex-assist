//! What Claude Code is doing in its own window, told in plain words: its session is started
//! with a known id, and its record (`~/.claude/projects/*/<id>.jsonl`) is read as it grows.

use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A fresh session id (UUID v4).
pub fn new_id() -> String {
    use aes_gcm::aead::{rand_core::RngCore, OsRng};
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// What happened in the session since the last look.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// what it is doing now
    Step(String),
    /// its words to the user
    Says(String),
    /// the turn is over: its last words
    Done(String),
    /// a file written or changed
    File(String),
}

pub struct Watch {
    pub id: String,
    file: Option<PathBuf>,
    read: u64,
    rest: String,
    /// a tool asked for, with no result yet: maybe waiting for the user's permission
    pub pending: Option<(String, Instant)>,
    last_text: String,
    /// the turn ended on a part without words: they may still come
    ending: Option<Instant>,
}

impl Watch {
    pub fn new(id: String) -> Watch {
        Watch { id, file: None, read: 0, rest: String::new(), pending: None, last_text: String::new(), ending: None }
    }

    fn find(&self) -> Option<PathBuf> {
        let root = dirs::home_dir()?.join(".claude").join("projects");
        let name = format!("{}.jsonl", self.id);
        std::fs::read_dir(root).ok()?.flatten().map(|d| d.path().join(&name)).find(|p| p.exists())
    }

    /// New lines of the record, as events.
    pub fn poll(&mut self) -> Vec<Event> {
        if self.file.is_none() {
            self.file = self.find();
        }
        let mut out = Vec::new();
        if self.ending.is_some_and(|t| t.elapsed() > Duration::from_millis(1500)) {
            self.ending = None;
            out.push(Event::Done(first_lines(&self.last_text)));
        }
        let Some(path) = &self.file else { return out };
        let Ok(mut f) = std::fs::File::open(path) else { return out };
        if f.seek(SeekFrom::Start(self.read)).is_err() {
            return out;
        }
        let mut buf = Vec::new();
        let Ok(n) = f.read_to_end(&mut buf) else { return out };
        self.read += n as u64;
        self.rest.push_str(&String::from_utf8_lossy(&buf));
        while let Some(end) = self.rest.find('\n') {
            let line: String = self.rest.drain(..=end).collect();
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                self.read_entry(&v, &mut out);
            }
        }
        out
    }

    fn read_entry(&mut self, v: &Value, out: &mut Vec<Event>) {
        if v["isSidechain"].as_bool() == Some(true) {
            return;
        }
        let msg = &v["message"];
        match v["type"].as_str() {
            Some("assistant") => {
                let mut words = false;
                for part in msg["content"].as_array().into_iter().flatten() {
                    match part["type"].as_str() {
                        Some("text") => {
                            let t = part["text"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                words = true;
                                self.ending = None;
                                self.last_text = t.to_string();
                                out.push(Event::Says(first_lines(t)));
                            }
                        }
                        Some("tool_use") => {
                            if ["Write", "Edit", "MultiEdit", "NotebookEdit"].contains(&part["name"].as_str().unwrap_or("")) {
                                if let Some(f) = part["input"]["file_path"].as_str().filter(|f| !f.is_empty()) {
                                    out.push(Event::File(f.to_string()));
                                }
                            }
                            let step = describe(part["name"].as_str().unwrap_or(""), &part["input"]);
                            self.pending = Some((step.clone(), Instant::now()));
                            out.push(Event::Step(step));
                        }
                        _ => {}
                    }
                }
                if msg["stop_reason"].as_str() == Some("end_turn") {
                    self.pending = None;
                    if words {
                        // the same words once, as the end
                        if matches!(out.last(), Some(Event::Says(_))) {
                            out.pop();
                        }
                        out.push(Event::Done(first_lines(&self.last_text)));
                    } else {
                        self.ending = Some(Instant::now());
                    }
                }
            }
            Some("user") => {
                self.ending = None;
                if msg["content"].as_array().is_some_and(|a| a.iter().any(|p| p["type"].as_str() == Some("tool_result"))) {
                    self.pending = None;
                }
            }
            _ => {}
        }
    }

    /// Still no result for a tool after a few seconds: most likely its window asks the user.
    pub fn waiting_for_user(&self) -> Option<&str> {
        self.pending.as_ref().filter(|p| p.1.elapsed() > Duration::from_secs(4)).map(|p| p.0.as_str())
    }
}

fn first_lines(t: &str) -> String {
    let plain = crate::md::plain(t);
    let mut s: String = plain.lines().filter(|l| !l.trim().is_empty()).take(3).collect::<Vec<_>>().join("\n");
    if s.chars().count() > 260 {
        s = s.chars().take(257).collect::<String>() + "…";
    }
    s
}

fn file_name(p: &str) -> String {
    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
}

/// A tool call in a few Russian words.
pub fn describe(tool: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or("").trim().to_string();
    let short = |t: String, n: usize| if t.chars().count() > n { t.chars().take(n - 1).collect::<String>() + "…" } else { t };
    match tool {
        "Read" => format!("Читает {}", file_name(&s("file_path"))),
        "Write" => format!("Создаёт {}", file_name(&s("file_path"))),
        "Edit" | "MultiEdit" => format!("Правит {}", file_name(&s("file_path"))),
        "NotebookEdit" => format!("Правит {}", file_name(&s("notebook_path"))),
        "Bash" | "PowerShell" => {
            let what = if s("description").is_empty() { short(s("command"), 60) } else { s("description") };
            format!("Выполняет: {what}")
        }
        "Glob" | "Grep" => format!("Ищет в файлах: {}", short(s("pattern"), 40)),
        "WebSearch" => format!("Ищет в интернете: {}", short(s("query"), 50)),
        "WebFetch" => format!("Открывает страницу {}", short(s("url"), 50)),
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => "Составляет план".into(),
        "Agent" | "Task" => format!("Поручил помощнику: {}", short(s("description"), 50)),
        "AskUserQuestion" => "Задаёт тебе вопрос в своём окне".into(),
        "" => "Работает".into(),
        other => format!("Работает: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_record() {
        let id = new_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        let mut w = Watch::new(id);
        let mut out = Vec::new();
        let line = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        w.read_entry(&line(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Посмотрю проект."},{"type":"tool_use","name":"Read","input":{"file_path":"C:\\a\\main.rs"}}]}}"#), &mut out);
        assert_eq!(out, vec![Event::Says("Посмотрю проект.".into()), Event::Step("Читает main.rs".into())]);
        assert!(w.pending.is_some());
        w.read_entry(&line(r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"…"}]}}"#), &mut out);
        assert!(w.pending.is_none());
        out.clear();
        w.read_entry(&line(r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Готово: файл создан."}]}}"#), &mut out);
        assert_eq!(out.last(), Some(&Event::Done("Готово: файл создан.".into())));
        assert_eq!(describe("Bash", &line(r#"{"command":"cargo build","description":"Собирает проект"}"#)), "Выполняет: Собирает проект");
    }
}
