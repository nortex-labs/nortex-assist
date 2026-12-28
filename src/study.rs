//! "Реши это", "реши и дальше", "реши весь тест": a picture of the screen and the clickable things
//! of the window in front go to the AI, which solves the task and says what to tick or type; the app
//! does it, checks that it took (by the state Windows reports, else by a new picture) and, for a
//! whole test, goes on with «Далее» until the end. Buttons that hand the test in are left to the user.

use crate::command::normalize;
use crate::config::Config;
use crate::screen::{self, Elem};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// only the answer, on the card
    Look,
    /// solve and tick the answer
    Answer,
    /// and press «Далее» once
    Next,
    /// question after question, to the end of the test
    All,
}

/// What the phrase asks for; `Look` when it only asks what the answer is.
pub fn mode_of(text: &str) -> Mode {
    let t = normalize(text);
    let w: Vec<&str> = t.split(' ').filter(|w| !w.is_empty()).collect();
    let first = w.first().copied().unwrap_or("");
    let has = |s: &str| t.contains(s);
    // "реши тест полностью", "реши всё", "реши вестест" (heard so), "продолжай решать"
    let whole = ["весь", "все", "всё", "вест", "вестест", "всю", "полностью", "целиком", "конца", "подряд", "тест", "тесты", "опрос", "викторину", "контрольную"];
    if w.iter().any(|x| whole.contains(x)) && (first.starts_with("реш") || first == "пройди" || first == "сделай" || first == "ответь")
        || first == "пройди"
        || has("весь тест")
        || has("все вопросы")
        || has("все задания")
        || has("до конца")
        || (has("продолж") && has("реш"))
        || (first.starts_with("реш") && w.get(1).is_some_and(|x| *x == "дальше" || *x == "все" || *x == "всё"))
    {
        return Mode::All;
    }
    let acts = first.starts_with("реш")
        || ["выбери", "отметь", "ответь", "заполни", "впиши", "вставь", "сделай", "нажми", "кликни", "ткни", "тыкни"].contains(&first);
    if !acts {
        return Mode::Look;
    }
    if has("дальше") || has("далее") || has("следующ") {
        return Mode::Next;
    }
    Mode::Answer
}

/// Where to click: an element of the list, or a point of the picture (0–1000 of its width and height).
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Elem(usize),
    Point(f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub at: Target,
    /// the option's text as on the screen: a point is put right by it
    pub label: Option<String>,
    /// type this after clicking (a field)
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub answer: String,
    pub why: String,
    pub picks: Vec<Pick>,
    pub next: Option<Target>,
    /// the caption of that button, when it is a point
    pub next_label: Option<String>,
    pub below: bool,
    pub end: bool,
    /// `next` hands the whole test in, in whatever language it is written
    pub hands_in: bool,
    /// what only the user can do here (their name, a field it cannot know): the run waits for it
    pub ask: String,
}

pub fn prompt(said: &str, listing: &str, mode: Mode, size: (u32, u32)) -> String {
    let (iw, ih) = size;
    let next = if mode == Mode::Answer {
        String::new()
    } else {
        " \"next\": {\"n\": номер} или {\"x\": .., \"y\": .., \"label\": \"надпись на кнопке\"} — кнопка перехода к следующему вопросу («Далее», «Следующий», «Ответить», \
         «Проверить», «Next», «Continue»), если она есть, иначе null (кнопки браузера и чата рядом с тестом — не она);\n \"below\": true, если задания продолжаются ниже или варианты ответа видны не все и надо прокрутить, иначе false;\n \
         \"end\": true, если тест уже закончен (на экране результат, «тест завершён»), иначе false;\n \
         \"finish\": true, если кнопка в next сдаёт или заканчивает весь тест (на любом языке: «Finalizează testul», «Trimite», «Turn in»), иначе false;\n"
            .to_string()
    };
    let listing = if listing.is_empty() { "(Windows не сообщила ни одного — пользуйся координатами)" } else { listing };
    format!(
        "На снимке ({iw}×{ih} пикселей) — экран пользователя. Голосом (с ошибками распознавания) попросили: «{said}».\n\
         Элементы окна впереди, которые можно нажать (номер, тип, название; ✓ — уже отмечен):\n{listing}\n\n\
         Если на экране задание, тест или вопрос — реши его сам, внимательно, проверь себя. Ответь только JSON:\n\
         {{\"answer\": \"итог коротко, без вычислений: номер или буква варианта и сам ответ, или число, слово\",\n \
         \"why\": \"1–2 коротких предложения, почему\",\n \
         \"pick\": [что нажать, чтобы отметить правильный ответ: {{\"n\": номер элемента}} или {{\"x\": .., \"y\": .., \"label\": \"текст этого варианта точно как на экране, обязательно\"}}; \
         если ответ надо вписать в поле — {{\"n\": номер поля, \"text\": \"что вписать\"}} или {{\"x\": .., \"y\": .., \"text\": \"...\"}}],\n{next}}}\n\
         Правила: сначала ищи нужное в списке по названию; координаты — пиксели снимка (0,0 — левый верхний угол), \
         только если в списке этого нет; целься в середину кружка, квадратика или кнопки. Несколько верных вариантов (галочки) — нажми все. Уже отмеченный верный вариант не нажимай. \
         Отмеченную галочку у неверного варианта нажми, чтобы снять. Если вопросов на экране несколько — отметь ответы на все. \
         Но если текст самого вопроса не виден (сверху обрезан, видны только варианты) — ничего в нём не нажимай и не угадывай: на него уже ответили, пока он был виден. \
         Если это не задание или отметить негде — \"pick\": []. Кнопки, которые сдают тест («Завершить», «Отправить», «Сдать», \
         «Submit», «Finish»), всё равно указывай в next — программа сама спросит пользователя. \
         Чего знать не можешь (имя, фамилия, класс, школа, почта, телефон, личное мнение) — не выдумывай и не заполняй: \
         добавь \"ask\": \"что сделать пользователю, коротко\" (например «Впиши имя и фамилию»); остальное на экране реши как обычно. \
         Пользователь мог сам что-то отметить или нажать «Далее» — смотри на экран как он есть сейчас. \
         Уже заполненное поле (имя, класс и подобное) заполнил он сам: не проверяй его и не переспрашивай, \"ask\" не добавляй, иди дальше."
    )
}

fn target_of(v: &serde_json::Value, n_elems: usize) -> Option<Target> {
    if let Some(n) = v["n"].as_u64() {
        let i = (n as usize).checked_sub(1)?;
        return (i < n_elems).then_some(Target::Elem(i));
    }
    let (x, y) = (v["x"].as_f64()?, v["y"].as_f64()?);
    ((0.0..=4000.0).contains(&x) && (0.0..=4000.0).contains(&y)).then_some(Target::Point(x, y))
}

/// The first JSON object in the reply that has one of `keys`: the AI may think aloud before it, and
/// its thoughts hold braces of their own ("d = {1:1, 3:9}").
fn json_with(reply: &str, keys: &[&str]) -> Option<serde_json::Value> {
    reply.char_indices().filter(|(_, c)| *c == '{').find_map(|(i, _)| {
        let v: serde_json::Value = serde_json::Deserializer::from_str(&reply[i..]).into_iter().next()?.ok()?;
        (v.is_object() && keys.iter().any(|k| v.get(*k).is_some())).then_some(v)
    })
}

/// The AI's JSON; picks that point nowhere are dropped.
pub fn parse(reply: &str, n_elems: usize) -> Option<Plan> {
    let v = json_with(reply, &["answer", "pick", "next", "end"])?;
    let text = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let picks = v["pick"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let text = p["text"].as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
                    let label = p["label"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                    Some(Pick { at: target_of(p, n_elems)?, label, text })
                })
                .take(20)
                .collect()
        })
        .unwrap_or_default();
    Some(Plan {
        answer: text("answer"),
        why: text("why"),
        picks,
        next: target_of(&v["next"], n_elems),
        next_label: v["next"]["label"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        below: v["below"].as_bool().unwrap_or(false),
        end: v["end"].as_bool().unwrap_or(false),
        hands_in: v["finish"].as_bool().unwrap_or(false),
        ask: text("ask"),
    })
}

/// A button that hands the test in: the user presses it, or says «да».
const HAND_IN: [&str; 24] = [
    "заверш", "отправ", "сдать", "сдаю", "закончить", "submit", "finish", "send", "end test", "hand in", "turn in", // Romanian, Ukrainian, German
    "finaliz", "încheie", "incheie", "termină", "termina ", "trimite", "predă", "preda ", "надісла", "здати", "abgeben", "absenden", "beenden",
];
/// These only when they are the whole caption: "Готово" in a longer one says that something is done.
const HAND_IN_WHOLE: [&str; 5] = ["готово", "gata", "done", "termina", "preda"];

pub fn hands_in(name: &str) -> bool {
    let n = name.to_lowercase();
    // «Отправить ответ» checks one question, «Отправить сообщение» is the chat beside the test
    let other = n.split(|c: char| !c.is_alphanumeric()).any(|w| ["ответ", "answer", "răspunsul", "raspunsul", "відповідь", "сообщение", "message", "mesaj", "mesajul", "вкладку", "ссылку", "отзыв", "feedback"].contains(&w));
    !other && (HAND_IN.iter().any(|w| n.contains(w)) || HAND_IN_WHOLE.contains(&n.trim_matches(|c: char| !c.is_alphanumeric())))
}

pub fn check_prompt(answer: &str, size: (u32, u32)) -> String {
    let (iw, ih) = size;
    format!(
        "На снимке ({iw}×{ih} пикселей) экран с тестом. Только что должен был быть отмечен (или вписан) ответ: «{answer}». \
         Он отмечен? Ответь только JSON: {{\"ok\": true}} — да; {{\"ok\": false, \"x\": .., \"y\": ..}} — нет, и куда нажать, \
         чтобы его отметить (пиксели снимка); {{\"ok\": false}} — нет, и непонятно куда."
    )
}

/// Some(None): it took. Some(Some(point)): click there. None: it did not, nothing to do about it.
pub fn check_reply(reply: &str) -> Option<Option<(f64, f64)>> {
    let v = json_with(reply, &["ok"])?;
    if v["ok"].as_bool()? {
        return Some(None);
    }
    match target_of(&v, 0)? {
        Target::Point(x, y) => Some(Some((x, y))),
        Target::Elem(_) => None,
    }
}

/// What a run comes to.
#[derive(Debug)]
pub enum Outcome {
    /// the card's text, and a line for the "what was done" memory
    Done(String, String),
    /// it stopped: why
    Stopped(String),
    /// all is answered; this button hands the test in, the user is to say «да»
    HandIn { x: i32, y: i32, name: String, text: String },
}

/// What the run asks of the window: a card with a state (0 working, 1 done, 2 problem, 3 answer),
/// or the card out of the way (it must not be clicked or pictured instead of the page).
pub enum Ui {
    Show(i32, String),
    Hide,
    /// waiting for the user: the card with «Продолжить» and «Стоп»
    Paused(String),
}

static RUN: AtomicU64 = AtomicU64::new(0);
static STATE: AtomicU8 = AtomicU8::new(IDLE);
const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const PAUSED: u8 = 2;

/// «Стоп», Esc: the running test stops before its next click.
pub fn stop() {
    RUN.fetch_add(1, Ordering::SeqCst);
    STATE.store(IDLE, Ordering::SeqCst);
}

static PAUSE_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// F9 while solving: a pause before the next click, as if the user took the mouse.
pub fn pause() {
    if running() {
        PAUSE_ASKED.store(true, Ordering::SeqCst);
    }
}

/// «Продолжить»: a paused run goes on. false: nothing was paused.
pub fn resume() -> bool {
    STATE.compare_exchange(PAUSED, RUNNING, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

pub fn running() -> bool {
    STATE.load(Ordering::SeqCst) == RUNNING
}

pub fn paused() -> bool {
    STATE.load(Ordering::SeqCst) == PAUSED
}

/// What comes before the word that matters: "всё, хватит", "ну ладно, стоп".
fn said_words(text: &str) -> Vec<String> {
    normalize(text).split(' ').skip_while(|w| ["все", "так", "ладно", "да", "а", "ой", "окей", "больше", "можешь", "и"].contains(w)).map(String::from).collect()
}

/// "Стоп", "хватит", "перестань решать этот тест" said while a test is being solved.
pub fn is_stop_word(text: &str) -> bool {
    const STOP: [&str; 16] = ["стоп", "stop", "хватит", "достаточно", "остановись", "останови", "остановить", "прекрати", "прекращай", "перестань", "закончи", "заканчивай", "отмена", "отмени", "стой", "отбой"];
    let w = said_words(text);
    let first = w.first().map_or("", String::as_str);
    STOP.contains(&first) && w.len() <= if solving(&w) { 8 } else { 4 } || is_stop_solving(text)
}

fn solving(w: &[String]) -> bool {
    w.iter().any(|w| ["реши", "решай", "решать", "решение"].contains(&w.as_str()))
}

/// "Перестань решать", "не решай больше": about the test and nothing else, even when none is solved.
pub fn is_stop_solving(text: &str) -> bool {
    let w = said_words(text);
    let first = w.first().map_or("", String::as_str);
    w.len() <= 8 && solving(&w) && ["стоп", "хватит", "остановись", "останови", "прекрати", "перестань", "закончи", "заканчивай", "не"].contains(&first)
}

/// "Пауза", "подожди": the test waits for «Продолжить».
pub fn is_pause_word(text: &str) -> bool {
    let w = said_words(text);
    w.len() <= 3 && w.first().is_some_and(|f| ["пауза", "паузу", "подожди", "погоди", "подождите", "приостановись", "приостанови"].contains(&f.as_str()))
}

/// "Продолжай", "дальше", "давай": a paused test goes on.
pub fn is_go_on(text: &str) -> bool {
    let t = normalize(text);
    let first = t.split(' ').next().unwrap_or("");
    (first.starts_with("продолж") || ["дальше", "давай", "поехали", "го", "погнали", "готово", "всё", "все"].contains(&first)) && t.split(' ').count() <= 4
}

/// A picture of the monitor under the mouse: encoded for the AI, its place on the desktop, the
/// pixels themselves (for the recogniser of text) and a sample of them (to see what changed).
struct Shot {
    b64: String,
    area: (i32, i32, u32, u32),
    /// the picture's own size, in which the AI gives its points
    size: (u32, u32),
    rgba: Vec<u8>,
}

/// The AI places points best in the pixels of the picture it sees, at the size it sees it.
const SHOT_SIDE: u32 = 1366;

fn grab() -> Option<((i32, i32, u32, u32), Vec<u8>)> {
    let (x, y, w, h, rgba) = crate::native::capture_cursor_monitor_rect()?;
    Some(((x, y, w, h), rgba))
}

fn shot() -> Option<Shot> {
    let (area, rgba) = grab()?;
    let (b64, iw, ih) = crate::clip::encode_rgba_fit(area.2, area.3, rgba.clone(), SHOT_SIDE)?;
    Some(Shot { b64, area, size: (iw, ih), rgba })
}

/// Every 7th pixel: a new question of a few words still shows.
const STEP: usize = 7;

fn sample(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4).step_by(STEP).flat_map(|p| [p[0], p[1], p[2]]).collect()
}

/// How many samples differ, leaving out a box around `skip` (the mouse: a button lit up under it
/// is no new page). `w`: the width of the pictures.
fn differ(a: &[u8], b: &[u8], w: u32, skip: Option<(i32, i32)>) -> usize {
    if a.len() != b.len() {
        return usize::MAX;
    }
    a.chunks_exact(3)
        .zip(b.chunks_exact(3))
        .enumerate()
        .filter(|(i, (p, q))| {
            if !p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 24) {
                return false;
            }
            match skip {
                Some((sx, sy)) => {
                    let px = (i * STEP) as i64;
                    let (x, y) = ((px % w as i64) as i32, (px / w as i64) as i32);
                    (x - sx).abs() > 160 || (y - sy).abs() > 70
                }
                None => true,
            }
        })
        .count()
}

/// The page did not change: a handful of samples differ at most (a blinking text cursor).
pub fn same_page(a: &[u8], b: &[u8]) -> bool {
    !a.is_empty() && differ(a, b, 1, None) < 40
}

/// Something changed near a point (a circle filled, a tick appeared): the pixels in a box around
/// it, wider to the left, where the circle or the square of an option is.
fn changed_near(before: &[u8], after: &[u8], w: u32, h: u32, at: (i32, i32)) -> bool {
    if before.len() != after.len() {
        return true;
    }
    let mut n = 0;
    for y in (at.1 - 22).max(0)..(at.1 + 22).min(h as i32) {
        for x in (at.0 - 140).max(0)..(at.0 + 60).min(w as i32) {
            let i = (y as usize * w as usize + x as usize) * 4;
            if before[i..i + 3].iter().zip(&after[i..i + 3]).any(|(a, b)| a.abs_diff(*b) > 40) {
                n += 1;
            }
        }
    }
    n > 12
}

/// The window the mouse is over (the test may be on another monitor than the window in front);
/// the window in front when the mouse is over nothing or over this app.
fn window_at_cursor() -> isize {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT};
    let (x, y) = screen::cursor();
    unsafe {
        let h = GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if h.0.is_null() || pid == std::process::id() {
            return screen::foreground();
        }
        h.0 as isize
    }
}

/// A point of the picture → a point of the desktop.
fn point(s: &Shot, x: f64, y: f64) -> (i32, i32) {
    let (a, (iw, ih)) = (s.area, s.size);
    (a.0 + (x / iw as f64 * a.2 as f64) as i32, a.1 + (y / ih as f64 * a.3 as f64) as i32)
}

/// "B) 56", "○ 56", "56." → "56": how an option's text is compared.
fn bare(t: &str) -> String {
    let t = normalize(t);
    let w: Vec<&str> = t.split(' ').filter(|w| !w.is_empty()).collect();
    // a leading letter or number of the option ("a", "b", "1", "о" for the circle)
    let skip = usize::from(w.len() > 1 && w[0].chars().count() == 1);
    w[skip..].join(" ")
}

/// Where the option's text is on the screen, read by the recogniser of Windows: the line that says
/// it, nearest to where the AI pointed (its points can be a hundred pixels off; the only line that
/// says it exactly is taken wherever it is). `button`: the middle of the line (a button's caption,
/// a field's), otherwise its first word (an option: a circle read as "о" too; clicking it ticks).
fn snap(lines: &[crate::ocr::Line], label: &str, near: (i32, i32), area: (i32, i32, u32, u32), button: bool) -> Option<(i32, i32)> {
    snap_rect(lines, label, near, area, button).map(|r| ((r.0 + r.2) / 2, (r.1 + r.3) / 2))
}

/// The same, the whole box (on the desktop) of what is to be clicked.
fn snap_rect(lines: &[crate::ocr::Line], label: &str, near: (i32, i32), area: (i32, i32, u32, u32), button: bool) -> Option<(i32, i32, i32, i32)> {
    let want = bare(label);
    if want.is_empty() {
        return None;
    }
    let local = (near.0 - area.0, near.1 - area.1);
    let found: Vec<((u8, i32), (i32, i32, i32, i32))> = lines
        .iter()
        .filter_map(|l| {
            let got = bare(&l.text);
            let rank = if got == want || normalize(&l.text) == normalize(label) {
                0
            } else if want.chars().count() >= 4 && (got.starts_with(&want) || got.contains(&want)) {
                1
            } else if got.chars().count() >= 4 && want.contains(&got) {
                2
            } else {
                return None;
            };
            let r = if button { l.rect } else { l.first };
            let (cx, cy) = ((r.0 + r.2) / 2, (r.1 + r.3) / 2);
            Some(((rank, (cx - local.0).abs() + (cy - local.1).abs()), r))
        })
        .collect();
    let exact: Vec<_> = found.iter().filter(|f| f.0 .0 == 0).collect();
    let best = if exact.len() == 1 {
        Some(exact[0])
    } else {
        // a twin far from where the AI looked is another question's option
        found.iter().filter(|f| f.0 .1 < 400).min_by_key(|f| f.0)
    };
    best.map(|(_, r)| (area.0 + r.0, area.1 + r.1, area.0 + r.2, area.1 + r.3))
}

const MAX_ROUNDS: usize = 120;

/// The options of the question on the screen (round buttons, check boxes, list items): the same
/// ones after «Ответить» mean the same question, now with its check shown.
fn options(elems: &[Elem]) -> Vec<String> {
    let v: Vec<String> = elems.iter().filter(|e| e.role == "check" || e.role == "item").map(|e| e.name.clone()).collect();
    if v.len() >= 2 {
        v
    } else {
        Vec::new()
    }
}

/// Clicks unless the user has the mouse; the app's own card is first taken out of the way, should
/// it be at that point (it would take the click instead of the page).
fn tap(ui: &dyn Fn(Ui), x: i32, y: i32) -> bool {
    for _ in 0..6 {
        if !ours_at(x, y) {
            break;
        }
        ui(Ui::Hide);
        std::thread::sleep(Duration::from_millis(60));
    }
    screen::click(x, y, 0)
}

fn ours_at(x: i32, y: i32) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, WindowFromPoint};
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        !h.0.is_null() && pid == std::process::id()
    }
}

/// Waits while paused. false: stopped meanwhile.
fn wait_resume(me: u64, why: &str, ui: &dyn Fn(Ui)) -> bool {
    STATE.store(PAUSED, Ordering::SeqCst);
    crate::logging::trace(&format!("  пауза: {why}"));
    ui(Ui::Paused(why.to_string()));
    loop {
        if RUN.load(Ordering::SeqCst) != me {
            return false;
        }
        if STATE.load(Ordering::SeqCst) == RUNNING {
            ui(Ui::Show(0, "Продолжаю…".into()));
            return true;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

const PAUSE_HAND: &str = "Пауза. Сделай своё (отметь, впиши, нажми «Далее») и нажми «Продолжить» — F9 или «продолжай» тоже";

/// Solves what is on the screen and does it. Call off the UI thread. The user taking the mouse,
/// or something only they can fill in, pauses it; «Продолжить» goes on from a new picture.
pub fn run(cfg: &Config, said: &str, mode: Mode, ui: &dyn Fn(Ui)) -> Outcome {
    let me = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    STATE.store(RUNNING, Ordering::SeqCst);
    PAUSE_ASKED.store(false, Ordering::SeqCst);
    let out = run_inner(cfg, said, mode, ui, me);
    // a newer run owns the state now
    if RUN.load(Ordering::SeqCst) == me {
        STATE.store(IDLE, Ordering::SeqCst);
    }
    out
}

fn run_inner(cfg: &Config, said: &str, mode: Mode, ui: &dyn Fn(Ui), me: u64) -> Outcome {
    let cancelled = || RUN.load(Ordering::SeqCst) != me;
    let model = crate::llm::study_model(cfg);
    crate::llm::warm_study(cfg);
    let win = window_at_cursor();
    // where the mouse should be now: anywhere else, the user has taken it
    let mut hand = screen::cursor();
    let moved = |hand: (i32, i32)| {
        let now = screen::cursor();
        PAUSE_ASKED.swap(false, Ordering::SeqCst) || (now.0 - hand.0).abs() > 40 || (now.1 - hand.1).abs() > 40
    };
    // pauses for the user's hand; true: go on from a new picture, false: stopped
    let pause = |hand: &mut (i32, i32), why: &str| {
        let ok = wait_resume(me, why, ui);
        *hand = screen::cursor();
        ok
    };
    let mut answers: Vec<String> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    // the same question asked again and again (the page does not go on): no endless loop
    let mut same_rounds = 0;
    let mut last_answer = String::new();
    let mut bad_json = 0;
    let mut idle = 0;
    let mut no_answer = 0;
    // «Далее» pressed for nothing, an answer that did not take: a new look first, then the user
    let mut stuck = 0;
    let mut missed = false;
    'rounds: for round in 0..MAX_ROUNDS {
        if cancelled() {
            return Outcome::Stopped("Остановился".into());
        }
        if moved(hand) {
            if !pause(&mut hand, PAUSE_HAND) {
                return Outcome::Stopped("Остановился".into());
            }
            continue;
        }
        let t = std::time::Instant::now();
        ui(Ui::Hide);
        // the buttons are read while the picture is taken and packed
        let reading = std::thread::spawn(move || {
            let page = page_of(win);
            let first = on_page(screen::elements(win), page);
            // a browser builds the tree of its page only once asked: the first reading may hold only its own buttons
            if round == 0 || first.len() < 8 {
                std::thread::sleep(Duration::from_millis(250));
                let page = page_of(win);
                let again = on_page(screen::elements(win), page);
                if again.len() > first.len() {
                    return (again, page);
                }
            }
            (first, page)
        });
        std::thread::sleep(Duration::from_millis(40));
        let Some(before) = shot() else { return Outcome::Stopped("Не получилось снять экран".into()) };
        #[cfg(test)]
        println!("  picture: {} ms", t.elapsed().as_millis());
        let (elems, page) = reading.join().unwrap_or_default();
        let n = answers.len() + 1;
        ui(Ui::Show(0, if mode == Mode::All { format!("Вопрос {n}: решаю…") } else { "Решаю…".into() }));
        let read_ms = t.elapsed().as_millis();
        let reply = match crate::llm::ask_agent_model(cfg, prompt(said, &listing(&elems), mode, before.size), vec![before.b64.clone()], &model) {
            Ok(r) => r,
            // half of a test is not thrown away for one failed request
            Err(_) if mode == Mode::All && no_answer == 0 => {
                no_answer += 1;
                std::thread::sleep(Duration::from_millis(1500));
                continue;
            }
            Err(e) if mode == Mode::All => {
                no_answer = 0;
                if !pause(&mut hand, &format!("Пауза: {}. Попробовать ещё раз — «Продолжить»", e.trim_end_matches('.'))) {
                    return Outcome::Stopped("Остановился".into());
                }
                continue;
            }
            Err(e) => return Outcome::Stopped(e),
        };
        no_answer = 0;
        #[cfg(test)]
        println!("--- elements:\n{}\n--- reply: {reply}", screen::listing(&elems));
        let Some(plan) = parse(&reply, elems.len().min(150)) else {
            crate::logging::trace("  ответ без JSON — спрашиваю ещё раз");
            bad_json += 1;
            if bad_json < 3 {
                continue;
            }
            return Outcome::Stopped("Не понял ответ нейросети".into());
        };
        bad_json = 0;
        crate::logging::trace(&format!(
            "  снимок и кнопки {read_ms} мс, решение {} мс ({model}): «{}», нажать {}, дальше {:?}{}{}",
            t.elapsed().as_millis() - read_ms,
            plan.answer,
            plan.picks.len(),
            plan.next,
            if plan.below { ", ниже ещё есть" } else { "" },
            if plan.ask.is_empty() { String::new() } else { format!(", просит: {}", plan.ask) }
        ));
        if cancelled() {
            return Outcome::Stopped("Остановился".into());
        }
        if plan.end && plan.picks.is_empty() && plan.ask.is_empty() {
            break;
        }
        if plan.picks.is_empty() && round == 0 && plan.next.is_none() && plan.ask.is_empty() && !(plan.below && mode == Mode::All) {
            let text = card(&plan.answer, &plan.why);
            return Outcome::Done(text, format!("ответил по экрану: {}", plan.answer));
        }
        // nothing to tick and the same answer again: the page did not go on
        if plan.picks.is_empty() && !plan.below && !plan.answer.is_empty() && plan.answer == last_answer {
            same_rounds += 1;
        } else {
            same_rounds = 0;
        }
        last_answer = plan.answer.clone();
        // rounds with nothing ticked and no way on (scrolled for nothing, the same question again)
        if plan.picks.is_empty() && plan.ask.is_empty() && plan.next.is_none() {
            idle += 1;
        } else if !plan.picks.is_empty() {
            idle = 0;
        }
        // a long page is scrolled through, but not for ever
        if idle >= if plan.below { 8 } else { 3 } {
            if !pause(&mut hand, "Не нахожу, куда идти дальше. Нажми сам «Далее» (или что нужно) и «Продолжить»") {
                return Outcome::Stopped("Остановился".into());
            }
            idle = 0;
            continue;
        }
        if same_rounds >= 3 {
            if !pause(&mut hand, "Страница не переходит дальше. Нажми сам, что нужно, и «Продолжить»") {
                return Outcome::Stopped("Остановился".into());
            }
            same_rounds = 0;
            continue;
        }
        if !plan.answer.is_empty() && !plan.picks.is_empty() {
            ui(Ui::Show(0, format!("Ответ: {}. Отмечаю…", plan.answer)));
            ui(Ui::Hide);
        }
        if moved(hand) {
            if !pause(&mut hand, PAUSE_HAND) {
                return Outcome::Stopped("Остановился".into());
            }
            continue;
        }
        // text read off the picture, once, if some option has no button Windows knows of
        let mut lines: Option<Vec<crate::ocr::Line>> = None;
        let mut failed: Option<String> = None;
        for pick in &plan.picks {
            if cancelled() {
                return Outcome::Stopped("Остановился".into());
            }
            if moved(hand) || act(cfg, &model, win, pick, &elems, &before, &mut lines, &plan.answer, &mut hand, ui).is_err_and(|p| {
                let hand_taken = p == HAND;
                if !hand_taken {
                    failed = Some(p);
                }
                hand_taken
            }) {
                if !pause(&mut hand, PAUSE_HAND) {
                    return Outcome::Stopped("Остановился".into());
                }
                continue 'rounds;
            }
        }
        // a page with no task (the start, "all answered") is no answer
        if !plan.answer.is_empty() && !plan.picks.is_empty() && !(missed && answers.last() == Some(&plan.answer)) {
            answers.push(plan.answer.clone());
        }
        // not to go on past a question left without its answer
        if let Some(p) = failed {
            if mode == Mode::All && !missed {
                crate::logging::trace(&format!("  {p} — смотрю ещё раз"));
                missed = true;
                continue;
            }
            if mode == Mode::All && (p.starts_with("не добрался") || p.starts_with("не отметился")) {
                missed = false;
                if !pause(&mut hand, &format!("Не вышло: {p}. Отметь сам и нажми «Продолжить»")) {
                    return Outcome::Stopped("Остановился".into());
                }
                continue;
            }
            problems.push(p);
        }
        missed = false;
        // something only the user knows: they fill it in and press «Продолжить»
        if !plan.ask.is_empty() {
            if !pause(&mut hand, &format!("Пауза: {}. Потом нажми «Продолжить» (или F9)", plan.ask.trim_end_matches('.'))) {
                return Outcome::Stopped("Остановился".into());
            }
            continue;
        }
        if mode == Mode::Answer {
            break;
        }
        // on to the next question: the button the AI named, or one named «Далее»
        // the page as the answers left it: «Далее» may have moved, or come to life only now
        let fresh = if plan.picks.is_empty() { Vec::new() } else { on_page(screen::elements(win), page) };
        let fresh = if fresh.is_empty() { &elems } else { &fresh };
        let mut next = match &plan.next {
            Some(Target::Elem(i)) => elems.get(*i).map(|e| {
                let now = fresh.iter().filter(|o| o.name == e.name && o.role == e.role).min_by_key(|o| (o.x - e.x).abs() + (o.y - e.y).abs()).unwrap_or(e);
                (now.x, now.y, now.name.clone())
            }),
            Some(Target::Point(x, y)) => {
                let guess = point(&before, *x, *y);
                let lines = lines.get_or_insert_with(|| crate::ocr::lines(before.area.2, before.area.3, &before.rgba));
                // the caption the AI named, or a usual one, read off the screen
                let by_text = plan.next_label.as_deref().and_then(|l| snap(lines, l, guess, before.area, true)).or_else(|| {
                    NEXT.iter().chain(HAND_IN.iter()).find_map(|w| {
                        lines
                            .iter()
                            .find(|l| l.text.to_lowercase().starts_with(w) && l.text.split(' ').count() <= 3)
                            .map(|l| (before.area.0 + (l.rect.0 + l.rect.2) / 2, before.area.1 + (l.rect.1 + l.rect.3) / 2))
                    })
                });
                let (x, y) = by_text.unwrap_or(guess);
                let name = lines
                    .iter()
                    .find(|l| {
                        let (lx, ly) = (before.area.0 + l.rect.0, before.area.1 + l.rect.1);
                        x >= lx - 10 && x <= before.area.0 + l.rect.2 + 10 && y >= ly - 10 && y <= before.area.1 + l.rect.3 + 10
                    })
                    .map(|l| l.text.clone())
                    .unwrap_or_default();
                Some((x, y, name))
            }
            None if plan.below => None,
            None => next_button(fresh).map(|e| (e.x, e.y, e.name.clone())),
        };
        if next.is_none() && mode == Mode::All {
            if scroll_on(win, &mut hand, fresh, page) {
                continue;
            }
            next = next_button(fresh).map(|e| (e.x, e.y, e.name.clone()));
        }
        let Some((mut x, mut y, mut name)) = next else {
            if mode != Mode::All {
                problems.push("не нашёл, где «Далее»".into());
                break;
            }
            // never a silent end in the middle of a test
            if !pause(&mut hand, &format!("Решил {}. Не вижу, куда идти дальше. Если тест не кончился, нажми «Далее» сам и «Продолжить»", plural(answers.len()))) {
                return Outcome::Stopped("Остановился".into());
            }
            idle = 0;
            continue;
        };
        // «Ответить», then the same question with its check and «Далее»: pressed straight on, no AI
        let mut steps = 0;
        loop {
            #[cfg(test)]
            println!("  next: ({x},{y}) «{name}», problems so far {problems:?}");
            if hands_in(&name) || (steps == 0 && plan.hands_in && plan.next.is_some() && !NEXT.iter().any(|w| name.to_lowercase().starts_with(w))) {
                // the user says «да» later and it is clicked then: it has to be where the mouse can reach
                let at = if reachable(win, x, y) { Some((x, y)) } else { into_view(win, &name, "button", x, y, &mut hand) };
                return match at {
                    Some((x, y)) => Outcome::HandIn { x, y, name, text: summary(&answers, &problems) },
                    None => Outcome::Done(format!("{}\nОсталось нажать «{name}» — сделай это сам", summary(&answers, &problems)), format!("решил на экране: {}", answers.join("; "))),
                };
            }
            if moved(hand) {
                if !pause(&mut hand, PAUSE_HAND) {
                    return Outcome::Stopped("Остановился".into());
                }
                continue 'rounds;
            }
            let mut pressed_by_uia = false;
            let was = grab();
            let was_opts = options(&on_page(screen::elements(win), page));
            if !reachable(win, x, y) {
                let role = elems.iter().chain(screen::elements(win).iter()).find(|e| e.name == name).map(|e| e.role).unwrap_or("button");
                match into_view(win, &name, role, x, y, &mut hand) {
                    Some(p) => (x, y) = p,
                    // no scrolling shows it (the window itself reaches below the screen): pressed
                    // through Windows, without the mouse
                    None if !name.is_empty() && screen::uia_do(win, &name, role, (x, y), screen::Uia::Press) => {
                        crate::logging::trace(&format!("  «{name}» нажата без мыши (UI Automation)"));
                        pressed_by_uia = true;
                    }
                    None => {
                        if !pause(&mut hand, &format!("Не могу добраться до «{name}» (закрыто или за краем). Нажми сам и «Продолжить»")) {
                            return Outcome::Stopped("Остановился".into());
                        }
                        continue 'rounds;
                    }
                }
            }
            if !pressed_by_uia && !tap(ui, x, y) {
                if !pause(&mut hand, PAUSE_HAND) {
                    return Outcome::Stopped("Остановился".into());
                }
                continue 'rounds;
            }
            if !pressed_by_uia {
                hand = (x, y);
            }
            if mode == Mode::Next {
                break 'rounds;
            }
            // the next question: as soon as the page changes (away from the button under the mouse),
            // and a moment more for it to settle
            let mut changed = false;
            if let Some((area, a)) = &was {
                let (sa, at) = (sample(a), (x - area.0, y - area.1));
                let t = std::time::Instant::now();
                while t.elapsed() < Duration::from_millis(3500) && !cancelled() && !moved(hand) {
                    std::thread::sleep(Duration::from_millis(100));
                    if let Some((_, b)) = grab() {
                        if differ(&sa, &sample(&b), area.2, Some(at)) >= 40 {
                            changed = true;
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(if changed { 300 } else { 0 }));
            }
            let now = on_page(screen::elements(win), page);
            // «Далее» did nothing: an answer is missing, or the page is slow. A new look, then the user
            if !changed && options(&now) == was_opts {
                stuck += 1;
                if stuck >= 2 {
                    stuck = 0;
                    if !pause(&mut hand, &format!("«{name}» не срабатывает. Нажми сам, что нужно, и «Продолжить»")) {
                        return Outcome::Stopped("Остановился".into());
                    }
                }
                continue 'rounds;
            }
            stuck = 0;
            let then = now.iter().filter(|e| e.role == "button" || e.role == "link").find(|e| next_button(std::slice::from_ref(e)).is_some() && !hands_in(&e.name));
            match then {
                Some(b) if steps == 0 && !was_opts.is_empty() && options(&now) == was_opts && b.name != name => {
                    crate::logging::trace(&format!("  тот же вопрос после «{name}», сразу «{}»", b.name));
                    (x, y, name) = (b.x, b.y, b.name.clone());
                    steps += 1;
                }
                _ => break,
            }
        }
    }
    let text = if answers.len() == 1 && mode != Mode::All { card(&answers[0], "") + &note(&problems) } else { summary(&answers, &problems) };
    Outcome::Done(text, format!("решил на экране: {}", answers.join("; ")))
}

const HAND: &str = "взял мышь";

/// Ticks or types one answer, then makes sure it took.
#[allow(clippy::too_many_arguments)]
fn act(
    cfg: &Config,
    model: &str,
    win: isize,
    pick: &Pick,
    elems: &[Elem],
    shot_: &Shot,
    lines: &mut Option<Vec<crate::ocr::Line>>,
    answer: &str,
    hand: &mut (i32, i32),
    ui: &dyn Fn(Ui),
) -> Result<(), String> {
    // where the option's text begins, when it was found on the picture
    let mut text_left: Option<(i32, i32)> = None;
    let (x, y, elem) = match &pick.at {
        Target::Elem(i) => {
            let e = elems.get(*i).ok_or("нет такого элемента")?;
            match into_view(win, &e.name, e.role, e.x, e.y, hand) {
                Some((x, y)) => (x, y, Some(Elem { x, y, ..e.clone() })),
                // out of reach of the mouse: ticked through Windows
                None if pick.text.is_none() && screen::uia_do(win, &e.name, e.role, (e.x, e.y), screen::Uia::Press) => {
                    crate::logging::trace(&format!("  «{}» отмечен без мыши (UI Automation)", e.name));
                    return Ok(());
                }
                None => return Err(format!("не добрался до «{}»", e.name)),
            }
        }
        Target::Point(px, py) => {
            let guess = point(shot_, *px, *py);
            // the AI's point is a guess within a few pixels: the text of the option is exact
            // no label given: the answer itself ("54", "B) 54") is the option's text, mostly
            let label = pick.label.as_deref().unwrap_or(answer);
            // a field to type into is empty: there is no text of it to find
            let rect = if pick.text.is_some() {
                None
            } else {
                let lines = lines.get_or_insert_with(|| crate::ocr::lines(shot_.area.2, shot_.area.3, &shot_.rgba));
                snap_rect(lines, label, guess, shot_.area, false)
            };
            let exact = rect.map(|r| {
                let mid = ((r.0 + r.2) / 2, (r.1 + r.3) / 2);
                // the AI aimed just left of the text, on its row: at the circle or the square itself
                let on_row = (guess.1 - mid.1).abs() <= (r.3 - r.1).max(12);
                if on_row && guess.0 < r.0 && guess.0 > r.0 - 120 {
                    (guess.0, mid.1)
                } else {
                    mid
                }
            });
            text_left = rect.map(|r| (r.0, (r.1 + r.3) / 2));
            crate::logging::trace(&format!("  «{label}»: точка нейросети {guess:?} → по тексту на экране {exact:?}"));
            #[cfg(test)]
            println!("  «{label}»: guess {guess:?} → by text {exact:?}; lines: {:?}", lines.as_ref().map(|l| l.iter().map(|l| (l.text.clone(), l.first)).collect::<Vec<_>>()));
            let (x, y) = exact.unwrap_or(guess);
            (x, y, None)
        }
    };
    let before = grab();
    if !tap(ui, x, y) {
        return Err(HAND.into());
    }
    *hand = (x, y);
    if let Some(text) = &pick.text {
        std::thread::sleep(Duration::from_millis(120));
        crate::command::press(&[0x11, 0x41], 1);
        std::thread::sleep(Duration::from_millis(40));
        crate::command::type_text(text);
        return Ok(());
    }
    std::thread::sleep(Duration::from_millis(220));
    // Windows tells whether a radio button or a check box is chosen
    if let Some(e) = &elem {
        if e.on.is_some() {
            let same = |list: &[Elem]| list.iter().filter(|o| o.name == e.name && o.role == e.role).min_by_key(|o| (o.x - e.x).abs() + (o.y - e.y).abs()).cloned();
            let now = same(&screen::elements(win));
            match now.as_ref().and_then(|o| o.on) {
                Some(true) | None => return Ok(()),
                Some(false) => {
                    crate::logging::trace(&format!("  «{}» не отметился — нажимаю ещё раз", e.name));
                    let o = now.unwrap();
                    if !tap(ui, o.x, o.y) {
                        return Err(HAND.into());
                    }
                    *hand = (o.x, o.y);
                    std::thread::sleep(Duration::from_millis(250));
                    let ok = same(&screen::elements(win)).and_then(|a| a.on);
                    return if ok == Some(false) { Err(format!("не отметился «{}»", e.name)) } else { Ok(()) };
                }
            }
        }
    }
    // a place on the picture, or a thing that does not tell: the pixels around it changed — it took
    if let (Some((area, a)), Some((_, b))) = (&before, grab()) {
        if changed_near(a, &b, area.2, area.3, (x - area.0, y - area.1)) {
            return Ok(());
        }
    }
    // nothing changed on clicking the text: the circle or the square is just left of it
    if let (Some((lx, ly)), Some((area, a))) = (text_left, grab()) {
        let at = (lx - 26, ly);
        if (x - at.0).abs() > 10 {
            if !tap(ui, at.0, at.1) {
                return Err(HAND.into());
            }
            *hand = at;
            std::thread::sleep(Duration::from_millis(220));
            if grab().is_some_and(|(_, b)| changed_near(&a, &b, area.2, area.3, (at.0 - area.0, at.1 - area.1))) {
                return Ok(());
            }
        }
    }
    // still nothing: a new picture and the AI's look
    let Some(s) = shot() else { return Ok(()) };
    let reply = crate::llm::ask_agent_model(cfg, check_prompt(answer, s.size), vec![s.b64.clone()], model).map_err(|_| "не проверил".to_string())?;
    match check_reply(&reply) {
        Some(None) => Ok(()),
        Some(Some((px, py))) => {
            let (x, y) = point(&s, px, py);
            crate::logging::trace(&format!("  по снимку не отмечено — нажимаю в ({x},{y})"));
            if !tap(ui, x, y) {
                return Err(HAND.into());
            }
            *hand = (x, y);
            Ok(())
        }
        None => Err("не уверен, что отметилось".into()),
    }
}

/// «Далее», «Следующий вопрос», «Next» among the buttons.
const NEXT: [&str; 31] = [
    "далее", "дальше", "следующ", "продолжить", "ответить", "проверить", "вперед", "вперёд", "next", "continue", "check", "submit answer", "отправить ответ",
    "înainte", "inainte", "următo", "urmato", "pagina următ", "pagina urmat", "întrebarea următ", "intrebarea urmat", "continuă", "continua", "mai departe", "răspunde", "raspunde", "verifică", "verifica", "trimite răspunsul", // Ukrainian, German
    "далі", "weiter",
];

pub fn next_button(elems: &[Elem]) -> Option<&Elem> {
    elems
        .iter()
        .filter(|e| e.role == "button" || e.role == "link")
        .filter(|e| {
            let n = e.name.to_lowercase();
            NEXT.iter().any(|w| n.starts_with(w) || n == *w) || hands_in(&n) && n.split(' ').count() <= 3
        })
        // a hand-in button only when nothing else
        .min_by_key(|e| hands_in(&e.name))
}

/// Left, top, right, bottom of the page in a browser; None: not a browser, or it does not tell.
type Page = Option<(i32, i32, i32, i32)>;

fn page_of(win: isize) -> Page {
    if crate::proof::in_browser(win) { crate::tabs::page_area(win) } else { None }
}

/// Without the browser's own buttons: «Отправить вкладку» was once taken for the end of the test.
/// What lies below the window stays, it can be scrolled to.
fn on_page(mut elems: Vec<Elem>, page: Page) -> Vec<Elem> {
    if let Some((l, t, r, _)) = page {
        elems.retain(|e| e.x >= l && e.x <= r && e.y >= t);
    }
    elems
}

/// Where to turn the wheel: by the last answer (a page may have parts that scroll apart, a chat
/// beside the test), but not over a field, where it changes the number.
fn wheel_at(win: isize, hand: (i32, i32), elems: &[Elem], page: Page) -> (i32, i32) {
    let mut mid = middle_of(win);
    if let Some((l, _, r, _)) = page {
        mid.0 = (l + r) / 2;
    }
    let field = |p: (i32, i32)| elems.iter().any(|e| e.is_field() && (p.0 - e.x).abs() <= e.w / 2 && (p.1 - e.y).abs() <= e.h / 2);
    let inside = |p: (i32, i32)| page.is_none_or(|r| p.0 > r.0 && p.0 < r.2 && p.1 > r.1 && p.1 < r.3);
    [hand, (hand.0, mid.1), mid].into_iter().find(|p| reachable(win, p.0, p.1) && !ours_at(p.0, p.1) && inside(*p) && !field(*p)).unwrap_or(mid)
}

/// The test scrolled down. false: nothing moved, neither by the last answer nor in the middle.
fn scroll_on(win: isize, hand: &mut (i32, i32), elems: &[Elem], page: Page) -> bool {
    let first = wheel_at(win, *hand, elems, page);
    let mid = wheel_at(win, middle_of(win), elems, page);
    for at in if first == mid { vec![first] } else { vec![first, mid] } {
        // what lights up under the mouse is not the page moving
        if !screen::glide(at.0, at.1) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(120));
        let was = grab();
        *hand = scroll_at(at, -5);
        std::thread::sleep(Duration::from_millis(500));
        if !was.zip(grab()).is_some_and(|(a, b)| same_page(&sample(&a.1), &sample(&b.1))) {
            return true;
        }
    }
    false
}

/// The wheel at a point of the window (over the taskbar or another window it would turn nothing):
/// `notches` < 0 down. Gives where the mouse is now.
fn scroll_at(at: (i32, i32), notches: i32) -> (i32, i32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{mouse_event, MOUSEEVENTF_WHEEL};
    if crate::native::not_ours_at(at.0, at.1) {
        return at;
    }
    screen::glide(at.0, at.1);
    unsafe {
        mouse_event(MOUSEEVENTF_WHEEL, 0, 0, notches * 120, 0);
    }
    at
}

/// The list for the AI, with what lies beyond the screen's edge (under the taskbar) said so: it is
/// not on the picture, and pressing it needs a scroll first (the app does that itself).
fn listing(elems: &[Elem]) -> String {
    let marked: Vec<Elem> = elems
        .iter()
        .map(|e| {
            let wa = crate::native::work_area_at(e.x, e.y);
            let inside = e.x >= wa.0 && e.y >= wa.1 && e.x < wa.0 + wa.2 && e.y < wa.1 + wa.3;
            if inside {
                e.clone()
            } else {
                Elem { name: format!("{} (за краем экрана, не видно на снимке)", e.name), ..e.clone() }
            }
        })
        .collect();
    screen::listing(&marked)
}

/// The middle of the window's part on the screen above the taskbar.
fn middle_of(win: isize) -> (i32, i32) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(HWND(win as _), &mut r);
    }
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let wa = crate::native::work_area_at(cx, cy);
    let (top, bottom) = (r.top.max(wa.1), r.bottom.min(wa.1 + wa.3));
    (cx, (top + bottom) / 2)
}

/// The point is the window's own: not the taskbar, not another window over it, not off the screen.
fn reachable(win: isize, x: i32, y: i32) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    let wa = crate::native::work_area_at(x, y);
    if x < wa.0 || y < wa.1 || x >= wa.0 + wa.2 || y >= wa.1 + wa.3 {
        return false;
    }
    let root = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    root.0 as isize == win || ours_at(x, y)
}

/// A button half under the taskbar or below the window's edge: the page scrolled until it can be
/// pressed, and its place read anew by its name. None: it could not be brought into view.
fn into_view(win: isize, name: &str, role: &str, x: i32, y: i32, hand: &mut (i32, i32)) -> Option<(i32, i32)> {
    let (mut x, mut y) = (x, y);
    for i in 0..4 {
        if reachable(win, x, y) {
            return Some((x, y));
        }
        crate::logging::trace(&format!("  «{name}» не видно ({x},{y}) — прокручиваю к нему"));
        let mid = middle_of(win);
        // the page itself is asked first; then the wheel
        if i > 0 || !screen::uia_do(win, name, role, (x, y), screen::Uia::ScrollIntoView) {
            let at = wheel_at(win, *hand, &screen::elements(win), None);
            *hand = scroll_at(at, if y > mid.1 { -3 } else { 3 });
        }
        std::thread::sleep(Duration::from_millis(450));
        // the same thing, nearest to where it was (it moved up or down by the scroll)
        let now = screen::elements(win);
        let found = now.iter().filter(|e| e.name == name && e.role == role).min_by_key(|e| (e.x - x).abs() + (e.y - mid.1).abs() / 4)?;
        (x, y) = (found.x, found.y);
    }
    reachable(win, x, y).then_some((x, y))
}

fn card(answer: &str, why: &str) -> String {
    match (answer.is_empty(), why.is_empty()) {
        (true, _) => "Не нашёл задания на экране".into(),
        (false, true) => answer.to_string(),
        (false, false) => format!("{answer}\n{why}"),
    }
}

fn note(problems: &[String]) -> String {
    if problems.is_empty() {
        String::new()
    } else {
        format!("\nПроверь: {}", problems.join(", "))
    }
}

fn summary(answers: &[String], problems: &[String]) -> String {
    if answers.is_empty() {
        return format!("Ничего не отметил{}", note(problems));
    }
    let list: Vec<String> = answers.iter().enumerate().map(|(i, a)| format!("{}. {a}", i + 1)).collect();
    format!("Решил {}: {}{}", plural(answers.len()), list.join("; "), note(problems))
}

fn plural(n: usize) -> String {
    let w = match (n % 10, n % 100) {
        (1, x) if x != 11 => "вопрос",
        (2..=4, x) if !(12..=14).contains(&x) => "вопроса",
        _ => "вопросов",
    };
    format!("{n} {w}")
}

/// The test's own Edge (its separate profile folder) closed with all its processes: killing the
/// launcher alone leaves the window open.
#[cfg(test)]
pub fn close_test_edge() {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"Name='msedge.exe' or Name='chrome.exe' or Name='firefox.exe'\" | Where-Object { $_.CommandLine -like '*nortex-quiz-edge*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }"])
        .creation_flags(0x0800_0000)
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(mode_of("Реши это"), Mode::Answer);
        assert_eq!(mode_of("Реши и нажми далее"), Mode::Next);
        assert_eq!(mode_of("Реши весь тест."), Mode::All);
        assert_eq!(mode_of("пройди тест"), Mode::All);
        for s in ["Реши тест полностью.", "Реши вестест.", "Реши всё", "Продолжай решать.", "реши тест", "Ответь на все вопросы", "Реши дальше", "реши до конца"] {
            assert_eq!(mode_of(s), Mode::All, "{s}");
        }
        assert_eq!(mode_of("Реши задание."), Mode::Answer);
        assert_eq!(mode_of("Какой тут правильный ответ?"), Mode::Look);
        assert_eq!(mode_of("Объясни это задание"), Mode::Look);
        assert_eq!(mode_of("Выбери правильный вариант"), Mode::Answer);
        assert_eq!(mode_of("Нажми на правильный ответ"), Mode::Answer);
    }

    #[test]
    fn plan_from_reply() {
        let r = "```json\n{\"answer\":\"B) 42\",\"why\":\"6·7\",\"pick\":[{\"n\":3},{\"x\":500,\"y\":400,\"text\":\"42\"},{\"n\":99}],\"next\":{\"n\":5},\"below\":false,\"end\":false}\n```";
        let p = parse(r, 10).unwrap();
        assert_eq!(p.answer, "B) 42");
        assert_eq!(p.picks, vec![Pick { at: Target::Elem(2), label: None, text: None }, Pick { at: Target::Point(500.0, 400.0), label: None, text: Some("42".into()) }]);
        assert_eq!(p.next, Some(Target::Elem(4)));
        let p = parse("{\"answer\":\"x\",\"pick\":[],\"next\":null}", 3).unwrap();
        assert!(p.picks.is_empty() && p.next.is_none() && !p.end);
        assert_eq!(check_reply("{\"ok\": true}"), Some(None));
        assert_eq!(check_reply("{\"ok\": false, \"x\": 10, \"y\": 20}"), Some(Some((10.0, 20.0))));
        assert_eq!(check_reply("{\"ok\": false}"), None);
    }

    #[test]
    fn buttons() {
        let el = |name: &str| Elem { name: name.into(), role: "button", x: 0, y: 0, w: 0, h: 0, on: None, more: String::new() };
        let list = vec![el("Назад"), el("Завершить тест"), el("Далее")];
        assert_eq!(next_button(&list).map(|e| e.name.as_str()), Some("Далее"));
        let list = vec![el("Назад"), el("Завершить тест")];
        assert_eq!(next_button(&list).map(|e| e.name.as_str()), Some("Завершить тест"));
        assert!(hands_in("Отправить ответы"));
        assert!(!hands_in("Далее"));
        // the browser's button and the chat's are not the end of the test; one question's answer is a step on
        let at = |name: &str, x: i32, y: i32| Elem { x, y, ..el(name) };
        let window = vec![at("Отправить вкладку", 1577, 81), at("Отправить", 900, 60), at("A", 500, 400), at("Далее", 500, 1400)];
        let page = on_page(window, Some((0, 100, 1900, 1100)));
        assert_eq!(page.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["A", "Далее"]);
        assert!(next_button(&[el("Отправить вкладку"), el("Отправить сообщение")]).is_none());
        assert_eq!(next_button(&[el("Отправить ответ")]).map(|e| hands_in(&e.name)), Some(false));
        assert_eq!(summary(&["B".into(), "42".into()], &[]), "Решил 2 вопроса: 1. B; 2. 42");
        assert_eq!(plural(11), "11 вопросов");
        assert_eq!(plural(21), "21 вопрос");
    }

    /// The whole test of `dev-tools/quiz.html` in Edge (InPrivate, a folder of its own), solved by
    /// Claude Code: `cargo test study_live -- --ignored --nocapture --test-threads=1`. Moves the mouse; hands off.
    #[test]
    #[ignore]
    fn study_live() {
        live_quiz("quiz.html", "результат 4 из 4 {Иван Петров}");
    }

    /// The same with a test drawn on a canvas: Windows sees no buttons, only the picture.
    #[test]
    #[ignore]
    fn study_canvas_live() {
        live_quiz("quiz-canvas.html", "результат 3 из 3");
    }

    /// Twelve traps (undefined behaviour in C, round() in Python, letters in a word, chances…):
    /// how many each model gets right. `NORTEX_STUDY_MODEL=haiku|sonnet`.
    #[test]
    #[ignore]
    fn study_hard_live() {
        live_quiz("quiz-hard.html", "результат");
    }

    /// The window reaching below the screen: «Далее» under the taskbar has to be scrolled to.
    #[test]
    #[ignore]
    fn study_low_window_live() {
        std::env::set_var("NORTEX_QUIZ_POS", "80,560");
        live_quiz("quiz.html", "результат 4 из 4 {Иван Петров}");
    }

    /// The check after a step: a page left alone is "nothing changed", a click on an option is a
    /// change; the user's hand on the mouse is told from the assistant's.
    /// `cargo test seen_live -- --ignored --nocapture` (Edge InPrivate, quiz.html)
    #[test]
    #[ignore]
    fn seen_live() {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, SetCursorPos};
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
        crate::native::focus_window(h);
        let (wx, wy, ww, _) = crate::native::window_rect(h).unwrap();
        unsafe {
            let _ = SetCursorPos(wx + ww as i32 / 2, wy + 300);
        }
        std::thread::sleep(Duration::from_millis(800));
        let a = screen::seen();
        std::thread::sleep(Duration::from_millis(1500));
        let b = screen::seen();
        println!("left alone: changed = {}", a.changed(&b, screen::cursor(), &[]).unwrap_or(true));
        // a click on an empty part of the page: nothing to see (a missed click)
        screen::mark_mouse();
        assert!(screen::click(wx + ww as i32 - 120, wy + 420, 0));
        std::thread::sleep(Duration::from_millis(900));
        let miss = screen::seen();
        let missed = b.changed(&miss, screen::cursor(), &[]).unwrap_or(true);
        println!("empty click: changed = {missed}");
        // the name typed into its field: something to see
        let field = screen::elements(h).into_iter().find(|e| e.is_field()).expect("no field");
        screen::mark_mouse();
        assert!(screen::click(field.x, field.y, 0));
        crate::command::type_text("Иван");
        std::thread::sleep(Duration::from_millis(600));
        let c = screen::seen();
        println!("typed: changed = {}, user moved = {}", b.changed(&c, screen::cursor(), &[]).unwrap_or(true), screen::user_moved());
        let next = screen::elements(h).into_iter().find(|e| e.name == "Далее").expect("no Далее");
        assert!(screen::click(next.x, next.y, 0));
        std::thread::sleep(Duration::from_millis(900));
        let d = screen::seen();
        println!("Далее: changed = {}", c.changed(&d, screen::cursor(), &[]).unwrap_or(true));
        // the user's hand
        let (x, y) = screen::cursor();
        unsafe {
            let _ = SetCursorPos(x + 150, y + 90);
        }
        println!("hand: user moved = {}", screen::user_moved());
        let _ = child.kill();
        crate::study::close_test_edge();
        assert!(!missed && !a.changed(&b, screen::cursor(), &[]).unwrap_or(true) && b.changed(&c, screen::cursor(), &[]).unwrap_or(true) && c.changed(&d, screen::cursor(), &[]).unwrap_or(true) && screen::user_moved());
    }

    /// Other kinds of tests (`dev-tools/quiz-plus.html?set=…`): one long page, lists and matching,
    /// «Проверить» and traps, Romanian, a frame, cards that go on by themselves, dragging.
    /// `NORTEX_QUIZ_SET=form cargo test study_plus_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn study_plus_live() {
        let set = std::env::var("NORTEX_QUIZ_SET").unwrap_or("form".into());
        let all = match set.as_str() {
            "form" => 8,
            "types" => 5,
            "ro" => 4,
            "drag" => 1,
            _ => 3,
        };
        live_quiz(&format!("quiz-plus.html?set={set}"), &format!("результат {all} из {all}"));
    }

    fn live_quiz(file: &str, want: &str) {
        use windows::Win32::Foundation::{HWND, LPARAM, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowRect, SetCursorPos};
        // as the app itself (winit makes it so): pictures, the mouse and UI Automation in real pixels
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let (file, query) = file.split_once('?').map_or((file, String::new()), |(f, q)| (f, format!("?{q}")));
        let page = std::fs::canonicalize(format!("../dev-tools/{file}")).unwrap();
        let url = format!("file:///{}{query}", page.display().to_string().trim_start_matches(r"\\?\").replace('\\', "/"));
        let dir = std::env::temp_dir().join("nortex-quiz-edge");
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        crate::study::close_test_edge();
        let mut child = std::process::Command::new(edge)
            .args(["--inprivate", "--disable-sync", "--no-first-run", "--new-window", "--window-size=1100,800"])
            .arg(format!("--window-position={}", std::env::var("NORTEX_QUIZ_POS").unwrap_or("80,60".into())))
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
        crate::native::focus_window(h);
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(HWND(h as _), &mut r);
            let _ = SetCursorPos((r.left + r.right) / 2, r.top + 140);
        }
        std::thread::sleep(Duration::from_millis(600));
        let mut cfg = crate::config::Config::default();
        // NORTEX_STUDY_MODEL=haiku: Claude's model as if chosen on its card
        if let Ok(m) = std::env::var("NORTEX_STUDY_MODEL") {
            cfg.provider = crate::config::Provider::Claude.id().to_string();
            cfg.claude_model = m;
        }
        let t = std::time::Instant::now();
        // the user: fills in their name when asked, and once takes the mouse in the middle of the test
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let user = {
            let done = done.clone();
            std::thread::spawn(move || {
                let (mut took, mut named, mut pauses) = (false, false, 0);
                while !done.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(200));
                    let title = crate::wintext::title(h);
                    // a run that cannot go on is not nursed for ever
                    if pauses >= 6 || t.elapsed() > Duration::from_secs(170) {
                        println!("  [user] gave up at «{title}»");
                        stop();
                        return;
                    }
                    if !took && title.contains("вопрос 3") && running() {
                        took = true;
                        let (x, y) = screen::cursor();
                        unsafe {
                            let _ = SetCursorPos(x + 200, y + 50);
                        }
                        println!("  [user] took the mouse");
                    }
                    if paused() {
                        pauses += 1;
                        std::thread::sleep(Duration::from_millis(500));
                        if let Some(f) = screen::elements(h).into_iter().find(|e| e.is_field() && e.name.contains("Имя")) {
                            if title.contains("начало") && !named {
                                named = true;
                                screen::click(f.x, f.y, 0);
                                std::thread::sleep(Duration::from_millis(150));
                                crate::command::type_text("Иван Петров");
                                println!("  [user] typed the name");
                            }
                        }
                        std::thread::sleep(Duration::from_millis(300));
                        println!("  [user] Продолжить");
                        resume();
                    }
                }
            })
        };
        let out = run(&cfg, "реши весь тест", Mode::All, &|u| match u {
            Ui::Show(_, s) => println!("  {:.1} s card: {s}", t.elapsed().as_secs_f32()),
            Ui::Paused(s) => println!("  {:.1} s PAUSE: {s}", t.elapsed().as_secs_f32()),
            Ui::Hide => {}
        });
        done.store(true, Ordering::SeqCst);
        let _ = user.join();
        println!("{:.1} s: {out:?}", t.elapsed().as_secs_f32());
        // handing a test in is the user's word: a result before it means the run pressed it by itself
        let early = crate::wintext::title(h).contains("результат");
        if let Outcome::HandIn { x, y, .. } = &out {
            screen::click(*x, *y, 0);
            std::thread::sleep(Duration::from_millis(500));
            // «Завершить попытку?» of the page itself
            if let Some(e) = screen::elements(h).into_iter().find(|e| e.name == "Да, завершить") {
                screen::click(e.x, e.y, 0);
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        let title = crate::wintext::title(h);
        println!("{title}");
        println!("ИТОГ {file}{query}: {:.0} с, {}{}", t.elapsed().as_secs_f32(), title.split(" — ").next().unwrap_or(""), if early { ", СДАЛ БЕЗ СПРОСА" } else { "" });
        let _ = child.kill();
        crate::study::close_test_edge();
        let _ = std::process::Command::new("taskkill").args(["/F", "/T", "/PID", &child.id().to_string()]).output();
        assert!(!early, "handed in without asking");
        assert!(title.contains(want), "{title}");
    }

    /// How long each step takes on this screen (nothing is clicked):
    /// `cargo test study_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn study_speed() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        for _ in 0..2 {
            let t = std::time::Instant::now();
            let g = grab().unwrap();
            let t1 = t.elapsed().as_millis();
            let s = shot().unwrap();
            let t2 = t.elapsed().as_millis() - t1;
            let t = std::time::Instant::now();
            let e = screen::elements(window_at_cursor());
            let t3 = t.elapsed().as_millis();
            let t = std::time::Instant::now();
            let l = crate::ocr::lines(s.area.2, s.area.3, &s.rgba);
            let t4 = t.elapsed().as_millis();
            let t = std::time::Instant::now();
            let n = differ(&sample(&g.1), &sample(&s.rgba), s.area.2, None);
            println!("capture {t1} ms, capture+pack {t2} ms ({} KB), buttons {t3} ms ({}), text {t4} ms ({} lines), compare {} ms ({n})", s.b64.len() / 1024, e.len(), l.len(), t.elapsed().as_millis());
        }
    }

    #[test]
    fn option_text_on_screen() {
        let line = |t: &str, x: i32, y: i32| crate::ocr::Line { text: t.into(), rect: (x, y, x + 200, y + 20), first: (x, y, x + 20, y + 20) };
        let lines = vec![line("1. Сколько будет 7 × 8?", 100, 100), line("О 54", 100, 140), line("О 56", 100, 180), line("2. Столица Франции?", 100, 400), line("Париж", 100, 440)];
        // a circle read as "О" goes; the point is the option's own, not the near "54"
        let area = (1000, 2000, 1920, 1080);
        assert_eq!(snap(&lines, "56", (1000 + 160, 2000 + 150), area, false), Some((1110, 2190)));
        assert_eq!(snap(&lines, "B) Париж", (1100, 2450), area, false), Some((1110, 2450)));
        // the AI's point far off: the only line that says it is still found
        assert_eq!(snap(&lines, "56", (1900, 2900), area, false), Some((1110, 2190)));
        assert_eq!(snap(&lines, "Париж", (1100, 2450), area, true), Some((1200, 2450)));
        assert_eq!(snap(&lines, "Лондон", (1100, 2450), area, false), None);
        assert_eq!(bare("b) 56."), "56");
    }

    /// The words found missing on 28.12: how a test is stopped, handed in and gone on with.
    #[test]
    fn words_of_a_test() {
        let mut bad = Vec::new();
        for s in ["Перестань решать тест.", "Прекрати решать", "Не решай больше", "Стоп, хватит решать этот тест", "Остановись пожалуйста", "Всё, хватит", "Перестань", "Закончи решать", "Больше не решай", "Стоп"] {
            if !is_stop_word(s) {
                bad.push(format!("не останавливает: {s}"));
            }
        }
        for s in ["Finalizează testul", "Trimite", "Trimite răspunsurile", "Încheie încercarea", "Turn in", "Завершить попытку", "Сдать работу", "Закончить попытку...", "Готово", "Отправить всё и завершить тест"] {
            if !hands_in(s) {
                bad.push(format!("не считает сдачей: {s}"));
            }
        }
        for s in ["Înainte", "Următoarea", "Pagina următoare", "Continuă", "Следующая страница", "Вперёд", "Next page", "Weiter"] {
            let e = Elem { name: s.into(), role: "button", x: 0, y: 0, w: 0, h: 0, on: None, more: String::new() };
            if next_button(&[e]).is_none() {
                bad.push(format!("не узнаёт «дальше»: {s}"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        for s in ["Пауза", "Подожди", "Так, погоди"] {
            assert!(is_pause_word(s) && !is_stop_word(s), "{s}");
        }
        for s in ["Отправить ответ", "Trimite răspunsul", "Trimite mesaj", "Готово 3 из 10", "Следующая страница", "Răspunde", "Verifică"] {
            assert!(!hands_in(s), "{s}");
        }
        for s in ["Почему ты не решаешь", "Реши этот тест", "Не то", "Закрой вкладку", "Не надо закрывать окно"] {
            assert!(!is_stop_word(s) && !is_stop_solving(s), "{s}");
        }
        assert!(is_stop_solving("Перестань решать тест") && !is_stop_solving("Хватит"));
        assert!(parse(r#"{"answer":"1","pick":[],"next":{"n":1},"finish":true}"#, 3).unwrap().hands_in);
    }

    #[test]
    fn page_change_words() {
        assert!(is_stop_word("Стоп."));
        assert!(is_go_on("Продолжай."));
        assert!(is_go_on("Дальше"));
        assert!(!is_go_on("Продолжай рассказывать мне сказку про трёх медведей очень долго"));
        let r = "d = {1:1, 3:9}. Итого 125.\n\n{\"answer\": \"125\", \"pick\": [{\"n\": 2, \"text\": \"125\"}]}";
        let p = parse(r, 5).unwrap();
        assert_eq!(p.answer, "125");
        assert_eq!(p.picks.len(), 1);
    }

    #[test]
    fn page_change() {
        let a = vec![10u8; 3000];
        let mut b = a.clone();
        assert!(same_page(&a, &b));
        for x in b.iter_mut().take(150) {
            *x = 200;
        }
        assert!(!same_page(&a, &b));
    }
}
