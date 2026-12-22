//! Files by their spoken names: "открой калькулятор пай в вс код", "создай новый файл на питоне".
//! Looked for among what was just made, then on the desktop, in Documents and Downloads.

use std::path::{Path, PathBuf};

/// Extensions as they are said ("пай", "питон", "тхт") → the real one.
const EXTS: &[(&[&str], &str)] = &[
    (&["py", "пай", "пи", "питон", "пайтон", "python", "пайтоновский", "питоновский"], "py"),
    (&["txt", "тхт", "тэкстэ", "текстовый", "текстовик", "тикстэ"], "txt"),
    (&["js", "джс", "джаваскрипт", "javascript", "жс"], "js"),
    (&["ts", "тс", "тайпскрипт", "typescript"], "ts"),
    (&["html", "хтмл", "аштиэмэль", "штмл"], "html"),
    (&["css", "цсс", "ксс"], "css"),
    (&["json", "джейсон", "жсон"], "json"),
    (&["cs", "сишарп", "шарп"], "cs"),
    (&["cpp", "сипипи", "цпп", "срр"], "cpp"),
    (&["c", "си"], "c"),
    (&["rs", "раст", "rust"], "rs"),
    (&["md", "мд", "маркдаун", "markdown"], "md"),
    (&["docx", "док", "докс", "doc", "ворд", "вордовский"], "docx"),
    (&["xlsx", "эксель", "excel", "иксель"], "xlsx"),
    (&["pdf", "пдф"], "pdf"),
    (&["bat", "бат", "батник"], "bat"),
    (&["png", "пнг"], "png"),
    (&["jpg", "jpeg", "джипег", "жпг"], "jpg"),
    (&["mp3", "мп3"], "mp3"),
    (&["mp4", "мп4"], "mp4"),
];

/// Opened in an editor rather than run.
const CODE: [&str; 13] = ["py", "txt", "js", "ts", "html", "css", "json", "cs", "cpp", "c", "rs", "md", "bat"];

pub fn ext_of(word: &str) -> Option<&'static str> {
    let w = word.trim_start_matches('.');
    EXTS.iter().find(|(said, _)| said.contains(&w)).map(|(_, e)| *e)
}

/// Programs files are opened in, by their spoken names.
const EDITORS: &[(&[&str], &str)] = &[
    (
        &[
            "вс код", "вс коде", "vs code", "vscode", "visual studio code", "визуал студио код", "вижуал студио код", "висуал студио код",
            "визуал студиа код", "висуал студиа код", "вижл студио код", "вижуал студио коде", "визуал студио коде", "вскод", "код", "коде",
            "visual studio", "визуал студио", "вижуал студио", "висуал студио", "студио код", "студио коде",
        ],
        "code",
    ),
    (&["блокнот", "блокноте", "notepad", "нотпад"], "notepad"),
    (&["нотпад плюс плюс", "notepad++", "ноутпад плюс плюс", "нотпад плюс"], "notepad++"),
    (&["пайчарм", "пайчарме", "pycharm", "пучарм"], "pycharm"),
    (&["ворд", "ворде", "word"], "winword"),
    (&["курсор", "курсоре", "cursor"], "cursor"),
    (&["браузер", "браузере", "хром", "хроме"], "browser"),
];

/// "в вс код", "в блокноте" → the program; `run` for "запусти".
pub fn editor_of(words: &str) -> Option<&'static str> {
    let w = words.trim();
    EDITORS.iter().find(|(said, _)| said.iter().any(|s| crate::command::same_words(s, w))).map(|(_, e)| *e)
}

/// Where the file is said to be.
pub fn place_of(words: &str) -> Option<&'static str> {
    let has = |l: &[&str]| l.iter().any(|x| words.contains(x));
    if has(&["рабоч", "десктоп"]) {
        Some("desktop")
    } else if has(&["загруз", "скачан", "даунлоад"]) {
        Some("downloads")
    } else if has(&["документ"]) {
        Some("documents")
    } else {
        None
    }
}

pub fn place_dir(place: &str) -> Option<PathBuf> {
    match place {
        "here" => folder_in_front(),
        "desktop" => dirs::desktop_dir(),
        "downloads" => dirs::download_dir(),
        "documents" => dirs::document_dir(),
        _ => None,
    }
}

pub fn place_name(place: &str) -> &'static str {
    match place {
        "downloads" => "в Загрузках",
        "documents" => "в Документах",
        "here" if folder_in_front().is_some() => "в этой папке",
        _ => "на рабочем столе",
    }
}

/// The folder open in the Explorer window in front ("сделай тут папку"); None: another program.
pub fn folder_in_front() -> Option<PathBuf> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{IShellWindows, IWebBrowserApp, ShellWindows};
    let fg = crate::screen::foreground();
    let title = crate::wintext::title(fg);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let mut here = Vec::new();
        for i in 0..all.Count().ok()? {
            let Some(w) = all.Item(&VARIANT::from(i)).ok().and_then(|d| d.cast::<IWebBrowserApp>().ok()) else { continue };
            if w.HWND().is_ok_and(|h| h.0 as isize == fg) {
                if let Some(p) = w.LocationURL().ok().and_then(|u| from_url(&u.to_string())).filter(|p| p.is_dir()) {
                    here.push((w.LocationName().map(|n| n.to_string()).unwrap_or_default(), p));
                }
            }
        }
        // tabs of one window: the one its title tells of
        let k = here.iter().position(|(n, _)| !n.is_empty() && title.starts_with(n.as_str())).or((here.len() == 1).then_some(0))?;
        Some(here.swap_remove(k).1)
    }
}

/// "file:///C:/My%20files" → the path.
fn from_url(url: &str) -> Option<PathBuf> {
    let s = url.strip_prefix("file:///")?.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let hex = (s[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(match hex {
            Some(b) => b,
            None if s[i] == b'/' => b'\\',
            None => s[i],
        });
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// Where Claude Code's tasks are worked on.
pub fn tasks_dir() -> PathBuf {
    dirs::document_dir().unwrap_or_else(std::env::temp_dir).join("Nortex задачи")
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    for e in list.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name.starts_with('.') || ["node_modules", "target", "venv", ".venv", "__pycache__", "library", "appdata"].contains(&name.as_str()) {
            continue;
        }
        if p.is_dir() {
            if depth > 0 {
                walk(&p, depth - 1, out);
            }
        } else if out.len() < 20_000 {
            out.push(p);
        }
    }
}

/// The file meant: `name` is as it was said ("калькулятор", "calculator", "мой проект"), `ext` if said.
/// `known`: files just made or opened, looked at first.
pub fn find(name: &str, ext: Option<&str>, place: Option<&str>, known: &[PathBuf]) -> Option<PathBuf> {
    // a full path given by the AI
    let as_path = PathBuf::from(name);
    if as_path.is_absolute() && as_path.is_file() {
        return Some(as_path);
    }
    let (name, ext) = match (ext, Path::new(name).extension().and_then(|e| e.to_str())) {
        (None, Some(e)) if e.len() <= 5 => (Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name), Some(e.to_lowercase())),
        (e, _) => (name, e.map(String::from)),
    };
    let mut all: Vec<PathBuf> = known.iter().filter(|p| p.is_file()).cloned().collect();
    match place.and_then(place_dir) {
        Some(d) => walk(&d, 2, &mut all),
        None => {
            for (d, depth) in [(dirs::desktop_dir(), 2), (Some(tasks_dir()), 3), (dirs::download_dir(), 1), (dirs::document_dir(), 2)] {
                if let Some(d) = d {
                    walk(&d, depth, &mut all);
                }
            }
        }
    }
    best(name, ext.as_deref(), &all, known.len())
}

/// The best fitting file: the same name, then the same sound, then containing it; the newest of equals.
fn best(name: &str, ext: Option<&str>, all: &[PathBuf], known: usize) -> Option<PathBuf> {
    let want = crate::command::normalize(name);
    let sound = crate::command::skeleton(&want);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    all.iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if ext.is_some_and(|x| x != e && !(x == "jpg" && e == "jpeg") && !(x == "docx" && e == "doc")) {
                return None;
            }
            let stem = crate::command::normalize(p.file_stem()?.to_str()?);
            // "это" / "файл": the newest of what was just made
            let rank = if want.is_empty() {
                if i < known { 0 } else { return None }
            } else if stem == want {
                0
            } else if sound.len() >= 4 && crate::command::skeleton(&stem) == sound {
                1
            } else if want.chars().count() >= 3 && (stem.starts_with(&want) || stem.contains(&want)) {
                2
            } else if sound.len() >= 4 && crate::command::skeleton(&stem).contains(&sound) {
                3
            } else {
                return None;
            };
            // what was just made counts first among equals
            Some(((rank, if i < known { 0 } else { 1 }, u64::MAX - modified(p)), p))
        })
        .min_by_key(|(k, _)| *k)
        .map(|(_, p)| p.clone())
}

fn editor_exe(editor: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let pf: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    let mut tries: Vec<PathBuf> = Vec::new();
    match editor {
        "code" => {
            tries.extend(local.iter().map(|l| l.join(r"Programs\Microsoft VS Code\Code.exe")));
            tries.extend(pf.iter().map(|p| p.join(r"Microsoft VS Code\Code.exe")));
        }
        "cursor" => tries.extend(local.iter().map(|l| l.join(r"Programs\cursor\Cursor.exe"))),
        "notepad++" => tries.extend(pf.iter().map(|p| p.join(r"Notepad++\notepad++.exe"))),
        "notepad" => return Some(PathBuf::from("notepad.exe")),
        _ => {}
    }
    tries.into_iter().find(|p| p.is_file())
}

pub fn is_code(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e.to_lowercase().as_str()))
}

/// Opens the file: in the program named, or (for code and text) in VS Code when it is there,
/// or as Windows opens it. `run`: started, not edited.
pub fn open_with(path: &Path, with: &str) -> Result<String, String> {
    let show = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    if with == "run" {
        if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("py")) {
            // a console of its own: input() and errors are seen
            use std::os::windows::process::CommandExt;
            let dir = path.parent().unwrap_or(Path::new("."));
            let py = if crate::llm::in_path("py").is_some() { "py" } else { "python" };
            std::process::Command::new("cmd")
                .args(["/k", py])
                .arg(path)
                .current_dir(dir)
                .creation_flags(0x10)
                .spawn()
                .map_err(|e| e.to_string())?;
            return Ok(format!("Запускаю {show}"));
        }
        return if crate::command::shell_open(&path.to_string_lossy()) { Ok(format!("Запускаю {show}")) } else { Err(format!("Не получилось запустить {show}")) };
    }
    let editor = if with.is_empty() && is_code(path) && editor_exe("code").is_some() { "code" } else { with };
    if editor.is_empty() || editor == "browser" && path.extension().is_some_and(|e| e == "html") {
        return if crate::command::shell_open(&path.to_string_lossy()) { Ok(format!("Открываю {show}")) } else { Err(format!("Не получилось открыть {show}")) };
    }
    if let Some(exe) = editor_exe(editor) {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(exe).arg(path).creation_flags(0x0800_0000).spawn().map_err(|e| e.to_string())?;
        return Ok(format!("Открываю {show} в {}", nice(editor)));
    }
    // a program from the Start menu: its shortcut gets the file
    if let Some(link) = crate::command::installed_path(editor) {
        if crate::command::shell_open_args(&link.to_string_lossy(), &format!("\"{}\"", path.display())) {
            return Ok(format!("Открываю {show} в {}", nice(editor)));
        }
    }
    Err(format!("Не нашёл программу «{}»", nice(editor)))
}

fn nice(editor: &str) -> &str {
    match editor {
        "code" => "VS Code",
        "notepad" => "Блокноте",
        "winword" => "Word",
        "pycharm" => "PyCharm",
        "cursor" => "Cursor",
        e => e,
    }
}

/// A new empty file (or a folder, `ext` "dir"); a free name when it is taken.
pub fn create(name: &str, ext: &str, place: &str) -> Result<PathBuf, String> {
    let dir = place_dir(place).or_else(dirs::desktop_dir).ok_or("Не нашёл рабочий стол")?;
    let base = if name.trim().is_empty() { crate::i18n::tr(if ext == "dir" { "Новая папка" } else { "новый файл" }) } else { name.trim().to_string() };
    let base: String = base.chars().filter(|c| !r#"<>:"/\|?*"#.contains(*c)).collect();
    for k in 1..100 {
        let stem = if k == 1 { base.clone() } else { format!("{base} {k}") };
        let p = if ext == "dir" || ext.is_empty() { dir.join(&stem) } else { dir.join(format!("{stem}.{ext}")) };
        if p.exists() {
            continue;
        }
        return if ext == "dir" { std::fs::create_dir(&p) } else { std::fs::write(&p, b"") }.map(|_| p).map_err(|e| e.to_string());
    }
    Err("Не получилось подобрать имя".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_urls() {
        assert_eq!(from_url("file:///D:/nortex%20lab/%D0%BE%D1%82%D0%BF%D1%83%D1%81%D0%BA"), Some(PathBuf::from("D:\\nortex lab\\отпуск")));
        assert_eq!(from_url("https://ya.ru"), None);
    }

    #[test]
    fn names_and_sounds() {
        assert_eq!(ext_of("пай"), Some("py"));
        assert_eq!(ext_of(".py"), Some("py"));
        assert_eq!(editor_of("висуал студиа код"), Some("code"));
        assert_eq!(editor_of("вс код"), Some("code"));
        assert_eq!(editor_of("блокноте"), Some("notepad"));
        assert_eq!(place_of("с рабочего стола"), Some("desktop"));
        let dir = std::env::temp_dir().join("nortex-files-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["calculator.py", "notes.txt", "calc old.py"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        let all: Vec<PathBuf> = ["calculator.py", "notes.txt", "calc old.py"].iter().map(|f| dir.join(f)).collect();
        // the Russian word sounds like the English name
        assert_eq!(best("калькулятор", Some("py"), &all, 0), Some(dir.join("calculator.py")));
        assert_eq!(best("calculator", None, &all, 0), Some(dir.join("calculator.py")));
        assert_eq!(best("калькулятор", Some("txt"), &all, 0), None);
        assert_eq!(best("", None, &all, 1), Some(dir.join("calculator.py")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
