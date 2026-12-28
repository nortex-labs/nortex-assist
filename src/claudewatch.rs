//! The sessions of Claude Code started from here: each has a known id, and its record
//! (`~/.claude/projects/*/<id>.jsonl`) tells which files it wrote.

use serde_json::Value;
use std::path::PathBuf;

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

/// The files the finished session wrote or changed.
pub fn files_of(id: &str) -> Vec<PathBuf> {
    let name = format!("{id}.jsonl");
    let Some(root) = dirs::home_dir().map(|h| h.join(".claude").join("projects")) else { return Vec::new() };
    let found = std::fs::read_dir(root).ok().and_then(|d| d.flatten().map(|d| d.path().join(&name)).find(|p| p.exists()));
    found.and_then(|p| std::fs::read_to_string(p).ok()).map(|t| written(&t)).unwrap_or_default()
}

fn written(record: &str) -> Vec<PathBuf> {
    let lines = record.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    lines
        .filter(|v| v["type"] == "assistant" && v["isSidechain"] != true)
        .flat_map(|v| v["message"]["content"].as_array().cloned().unwrap_or_default())
        .filter(|p| p["type"] == "tool_use" && ["Write", "Edit", "MultiEdit", "NotebookEdit"].contains(&p["name"].as_str().unwrap_or("")))
        .filter_map(|p| p["input"]["file_path"].as_str().filter(|f| !f.is_empty()).map(PathBuf::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_record() {
        let id = new_id();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        let record = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Делаю."},{"type":"tool_use","name":"Read","input":{"file_path":"C:\\a\\x.rs"}}]}}
broken line
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"C:\\a\\b.py"}}]}}"#;
        assert_eq!(written(record), vec![PathBuf::from("C:\\a\\b.py")]);
    }
}
