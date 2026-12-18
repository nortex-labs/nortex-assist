use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_MAX: u64 = 512 * 1024;
const TRACE_MAX: u64 = 1024 * 1024;

/// Test copy and debug only: what was heard, who answered what, how long it took — in words,
/// so voice commands can be studied after a test. Never in a release (log.txt keeps no words).
pub fn trace(msg: &str) {
    if !(cfg!(debug_assertions) || cfg!(feature = "test-copy")) {
        return;
    }
    // tests never write into a real data folder
    let file = if cfg!(test) && std::env::var_os("NORTEX_DATA_DIR").is_none() {
        std::env::temp_dir().join("nortex-test-voice-trace.txt")
    } else {
        crate::config::data_dir().join("voice-trace.txt")
    };
    // phrases and answers in plain words: kept small, the older half goes to voice-trace.old.txt
    if std::fs::metadata(&file).map(|m| m.len() > TRACE_MAX).unwrap_or(false) {
        let _ = std::fs::rename(&file, file.with_file_name("voice-trace.old.txt"));
    }
    let now = chrono::Local::now().format("%H:%M:%S%.3f");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "[{now}] {msg}");
    }
}

pub fn log_err(msg: &str) {
    let dir = if cfg!(test) && std::env::var_os("NORTEX_DATA_DIR").is_none() { std::env::temp_dir().join("nortex-test-data") } else { crate::config::data_dir() };
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("log.txt");
    if std::fs::metadata(&file).map(|m| m.len() > LOG_MAX).unwrap_or(false) {
        let _ = std::fs::rename(&file, dir.join("log.old.txt"));
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}
