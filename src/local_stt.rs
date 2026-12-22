//! Speech recognised on the computer (no internet, no limits) with sherpa-onnx.
//! The model is a folder in `<data>\models\`: GigaAM (encoder/decoder/joiner + tokens.txt).
//! It is loaded on the first phrase and let go after some minutes without one, so it takes
//! memory (RAM, not video memory) only while voice commands are in use.

#[cfg(feature = "local-stt")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig, OnlineRecognizer, OnlineRecognizerConfig};

    /// After this long without a phrase the model leaves memory.
    const IDLE: Duration = Duration::from_secs(10 * 60);

    enum Engine {
        /// GigaAM: the whole phrase at once
        Offline(OfflineRecognizer),
        /// T-one: a streaming model, fed the phrase and told it is over
        Online(OnlineRecognizer),
    }

    struct Loaded {
        rec: Engine,
        dir: PathBuf,
        used: Instant,
    }

    static MODEL: Mutex<Option<Loaded>> = Mutex::new(None);

    fn is_transducer(d: &Path) -> bool {
        find(d, "encoder").is_some() && find(d, "decoder").is_some() && find(d, "joiner").is_some() && d.join("tokens.txt").is_file()
    }

    fn is_t_one(d: &Path) -> bool {
        d.join("model.onnx").is_file() && d.join("tokens.txt").is_file()
    }

    /// The recognition's DLLs lie next to the program (the installer puts them there; the portable exe
    /// alone works without them, and calling into a missing DLL would end the program).
    pub fn library() -> bool {
        static HERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *HERE.get_or_init(|| {
            let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
            cfg!(test) || dir.is_some_and(|d| ["sherpa-onnx-c-api.dll", "onnxruntime.dll"].iter().all(|f| d.join(f).is_file()))
        })
    }

    /// The model folder to use: the first one in `<data>\models` with a model in it
    /// (a folder whose name starts with "_" is put aside).
    pub fn model_dir() -> Option<PathBuf> {
        if !library() {
            return None;
        }
        let root = crate::config::data_dir().join("models");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('_') || n.to_string_lossy().ends_with(".part")))
            .collect();
        dirs.sort();
        dirs.into_iter().find(|d| is_transducer(d) || is_t_one(d))
    }

    /// `encoder.int8.onnx` before `encoder.onnx`: four times smaller, as good.
    fn find(dir: &Path, part: &str) -> Option<PathBuf> {
        let int8 = dir.join(format!("{part}.int8.onnx"));
        let plain = dir.join(format!("{part}.onnx"));
        [int8, plain].into_iter().find(|p| p.is_file())
    }

    fn threads() -> i32 {
        // half the cores, at most 4: the rest stays for whatever runs (a game)
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        (cores / 2).clamp(1, 4) as i32
    }

    fn load(dir: &Path) -> Result<Engine, String> {
        if !is_transducer(dir) && is_t_one(dir) {
            let mut c = OnlineRecognizerConfig::default();
            c.model_config.t_one_ctc.model = Some(dir.join("model.onnx").to_string_lossy().into_owned());
            c.model_config.tokens = Some(dir.join("tokens.txt").to_string_lossy().into_owned());
            c.model_config.num_threads = threads();
            // telephone sound: 8 kHz (our 16 kHz is resampled by the library)
            c.feat_config.sample_rate = 8000;
            c.decoding_method = Some("greedy_search".into());
            return OnlineRecognizer::create(&c).map(Engine::Online).ok_or_else(|| format!("the model in {} did not load", dir.display()));
        }
        load_offline(dir).map(Engine::Offline)
    }

    fn run(e: &Engine, f: &[f32]) -> String {
        match e {
            Engine::Offline(rec) => {
                let stream = rec.create_stream();
                stream.accept_waveform(16000, f);
                rec.decode(&stream);
                stream.get_result().map(|r| r.text).unwrap_or_default()
            }
            Engine::Online(rec) => {
                let stream = rec.create_stream();
                // silence around: a streaming model cuts the first and the last word without it
                stream.accept_waveform(16000, &[0.0; 8000]);
                stream.accept_waveform(16000, f);
                stream.accept_waveform(16000, &[0.0; 16000]);
                stream.input_finished();
                while rec.is_ready(&stream) {
                    rec.decode(&stream);
                }
                rec.get_result(&stream).map(|r| r.text).unwrap_or_default()
            }
        }
    }

    fn load_offline(dir: &Path) -> Result<OfflineRecognizer, String> {
        let s = |p: PathBuf| Some(p.to_string_lossy().into_owned());
        let mut c = OfflineRecognizerConfig::default();
        c.model_config.transducer = OfflineTransducerModelConfig {
            encoder: s(find(dir, "encoder").ok_or("no encoder")?),
            decoder: s(find(dir, "decoder").ok_or("no decoder")?),
            joiner: s(find(dir, "joiner").ok_or("no joiner")?),
        };
        c.model_config.tokens = s(dir.join("tokens.txt"));
        c.model_config.model_type = Some("nemo_transducer".into());
        c.model_config.num_threads = threads();
        c.model_config.provider = Some("cpu".into());
        c.decoding_method = Some("greedy_search".into());
        OfflineRecognizer::create(&c).ok_or_else(|| format!("the model in {} did not load", dir.display()))
    }

    /// Speech to text on the computer. `None`: no model installed.
    pub fn transcribe(samples: &[i16]) -> Option<Result<String, String>> {
        let dir = model_dir()?;
        let mut guard = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_none_or(|m| m.dir != dir) {
            let t = Instant::now();
            match load(&dir) {
                Ok(rec) => {
                    crate::logging::trace(&format!("локальная модель загружена за {} мс: {}", t.elapsed().as_millis(), dir.file_name().unwrap_or_default().to_string_lossy()));
                    *guard = Some(Loaded { rec, dir, used: Instant::now() });
                    unload_later();
                }
                Err(e) => return Some(Err(e)),
            }
        }
        let m = guard.as_mut()?;
        m.used = Instant::now();
        let f: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
        let text = run(&m.rec, &f);
        Some(Ok(text.split_whitespace().collect::<Vec<_>>().join(" ")))
    }

    /// Loads the model in the background (the listening was switched on), so the first phrase
    /// does not wait the two seconds of loading.
    pub fn preload() {
        std::thread::spawn(|| {
            let _ = transcribe(&[0i16; 1600]);
        });
    }

    /// A model is installed (checked at most every 10 s: the folder is read).
    pub fn available() -> bool {
        static AT: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
        let mut g = AT.lock().unwrap_or_else(|e| e.into_inner());
        match *g {
            Some((t, v)) if t.elapsed() < Duration::from_secs(10) => v,
            _ => {
                let v = model_dir().is_some();
                *g = Some((Instant::now(), v));
                v
            }
        }
    }

    /// Model name for the journal.
    pub fn name() -> String {
        model_dir().and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
    }

    /// One watcher: lets the model go after IDLE without a phrase.
    fn unload_later() {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            std::thread::spawn(|| loop {
                std::thread::sleep(Duration::from_secs(30));
                let mut guard = MODEL.lock().unwrap_or_else(|e| e.into_inner());
                if guard.as_ref().is_some_and(|m| m.used.elapsed() > IDLE) {
                    *guard = None;
                    crate::logging::trace("локальная модель выгружена: давно не было фраз");
                }
            });
        });
    }

    #[cfg(test)]
    pub fn load_for_test(dir: &Path) -> impl Fn(&[i16]) -> String {
        let rec = load(dir).unwrap();
        move |samples: &[i16]| {
            let f: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
            run(&rec, &f)
        }
    }

    /// Frees the memory now (a game started). On a thread of its own: a phrase may still be being
    /// recognized, and the window must not wait for it.
    #[allow(dead_code)]
    pub fn unload() {
        std::thread::spawn(|| *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = None);
    }
}

#[cfg(not(feature = "local-stt"))]
mod imp {
    pub fn transcribe(_samples: &[i16]) -> Option<Result<String, String>> {
        None
    }
    pub fn name() -> String {
        String::new()
    }
    pub fn preload() {}
    pub fn available() -> bool {
        false
    }
    #[allow(dead_code)]
    pub fn unload() {}
    pub fn library() -> bool {
        false
    }
}

pub use imp::*;

#[cfg(all(test, feature = "local-stt"))]
mod tests {
    /// A real model on a recording: `NORTEX_STT_MODEL=<folder> NORTEX_STT_WAV=<16 kHz mono wav>
    /// cargo test --features local-stt local_model_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn local_model_live() {
        let dir = std::path::PathBuf::from(std::env::var("NORTEX_STT_MODEL").expect("NORTEX_STT_MODEL"));
        let wav = std::fs::read(std::env::var("NORTEX_STT_WAV").expect("NORTEX_STT_WAV")).unwrap();
        // 44-byte header, 16-bit mono
        let samples: Vec<i16> = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let t = std::time::Instant::now();
        let rec = super::imp::load_for_test(&dir);
        println!("load {} ms", t.elapsed().as_millis());
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let text = rec(&samples);
            println!("{:.1} s of sound in {} ms: {text}", samples.len() as f32 / 16000.0, t.elapsed().as_millis());
        }
    }
}

/// The speech model from the internet, for those who have none yet (friends): GigaAM v4 ru-en,
/// four files, ~247 MB, each checked by its SHA-256. Goes into `<data>\models\gigaam-v4`
/// through a folder ending in ".part", so a broken download is never taken for a model.
pub mod get {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;

    const REPO: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-transducer-punct-giga-am-v4-ru-en-2026-11-28/resolve/963201ca6ea635f0c37efa8b1d1ab62f9b47cdb1";
    pub const FOLDER: &str = "gigaam-v4";
    /// name, size, SHA-256
    const FILES: [(&str, u64, &str); 5] = [
        ("tokens.txt", 9_982, "4af4f59269ff664ea6a55838b12fa0cb5e07bd5e019202b4d38b3fbc9275e923"),
        ("LICENSE", 1_061, "d02ed0afc408cb4ed5eb34b233096ad8c3db8b6751cd9385276a6725dbf92925"),
        ("decoder.onnx", 4_600_143, "af4b2b18119edd8886f7f1707e425fdf6d33b04fecee10694946c097b75073d2"),
        ("joiner.onnx", 2_712_927, "5dd00da87105cefba92ee239a04d6e1fdb8b22c3e8240223aa435da732828aee"),
        ("encoder.int8.onnx", 240_077_125, "fb46dc31e87e4984dae9a2505dceb2cb9bf7b45dc12992dd09425dc0a773ce9d"),
    ];

    pub fn total() -> u64 {
        FILES.iter().map(|f| f.1).sum()
    }

    static RUNNING: AtomicBool = AtomicBool::new(false);
    static STOP: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicU64 = AtomicU64::new(0);
    static ERROR: Mutex<String> = Mutex::new(String::new());

    pub enum State {
        /// a model is there
        Ready,
        /// none, never tried or stopped
        Missing,
        Loading { done: u64, total: u64 },
        Failed(String),
    }

    pub fn state() -> State {
        if RUNNING.load(Ordering::SeqCst) {
            return State::Loading { done: DONE.load(Ordering::SeqCst), total: total() };
        }
        if super::available_now() {
            return State::Ready;
        }
        let e = ERROR.lock().map(|e| e.clone()).unwrap_or_default();
        if e.is_empty() { State::Missing } else { State::Failed(e) }
    }

    pub fn stop() {
        STOP.store(true, Ordering::SeqCst);
    }

    /// In the background; `state()` tells how it goes. A second call while loading does nothing.
    pub fn start() {
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        STOP.store(false, Ordering::SeqCst);
        DONE.store(0, Ordering::SeqCst);
        if let Ok(mut e) = ERROR.lock() {
            e.clear();
        }
        std::thread::spawn(|| {
            let root = crate::config::data_dir().join("models");
            let r = fetch_into(&root, REPO);
            match &r {
                Ok(()) => crate::logging::log_err("speech model downloaded"),
                Err(e) => {
                    crate::logging::log_err(&format!("speech model download: {e}"));
                    if let Ok(mut m) = ERROR.lock() {
                        *m = e.clone();
                    }
                }
            }
            RUNNING.store(false, Ordering::SeqCst);
        });
    }

    fn sha256(path: &std::path::Path) -> Option<String> {
        use sha2::Digest;
        let mut f = std::fs::File::open(path).ok()?;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Downloads into `<root>\gigaam-v4.part`, checks, renames. Files already fetched whole are kept
    /// (a stopped download goes on where it was).
    pub(crate) fn fetch_into(root: &std::path::Path, base: &str) -> Result<(), String> {
        let part = root.join(format!("{FOLDER}.part"));
        std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
        let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(15)).timeout_read(std::time::Duration::from_secs(60)).build();
        for (name, size, hash) in FILES {
            let path = part.join(name);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() == size) && sha256(&path).as_deref() == Some(hash) {
                DONE.fetch_add(size, Ordering::SeqCst);
                continue;
            }
            let tmp = part.join(format!("{name}.tmp"));
            let resp = agent.get(&format!("{base}/{name}")).call().map_err(|e| format!("{name}: {e}"))?;
            let mut body = resp.into_reader();
            let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut got = 0u64;
            loop {
                if STOP.load(Ordering::SeqCst) {
                    drop(out);
                    let _ = std::fs::remove_file(&tmp);
                    return Err("stopped".into());
                }
                let n = body.read(&mut buf).map_err(|e| format!("{name}: {e}"))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                got += n as u64;
                DONE.fetch_add(n as u64, Ordering::SeqCst);
            }
            drop(out);
            if got != size || sha256(&tmp).as_deref() != Some(hash) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("{name}: damaged on the way"));
            }
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        }
        let dest = root.join(FOLDER);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&part, &dest).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        /// The real download into a temp folder: `cargo test model_download_live -- --ignored --nocapture`.
        #[test]
        #[ignore]
        fn model_download_live() {
            let root = std::env::temp_dir().join("nortex-model-get");
            let _ = std::fs::remove_dir_all(&root);
            let t = std::time::Instant::now();
            super::fetch_into(&root, super::REPO).unwrap();
            println!("downloaded in {} s", t.elapsed().as_secs());
            assert!(root.join(super::FOLDER).join("encoder.int8.onnx").is_file());
            assert!(!root.join(format!("{}.part", super::FOLDER)).exists());
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

/// A model folder is there now (not the 10 s cache).
pub fn available_now() -> bool {
    #[cfg(feature = "local-stt")]
    {
        imp::model_dir().is_some()
    }
    #[cfg(not(feature = "local-stt"))]
    {
        false
    }
}
