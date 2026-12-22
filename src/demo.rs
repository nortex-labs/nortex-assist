//! Debug builds only: scenes for screenshots of the window (NORTEX_DEMO_OUT=<dir>).
//! Run with NORTEX_DATA_DIR (own data folder) and NORTEX_NO_HOTKEYS: nothing of the user's is used.

use super::{ink, with_app, Answer, App, Composer, EarDot, Theme, APP};
use slint::{ComponentHandle, Timer};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ANSWER: &str = r#"Корни уравнения: **x = 5** и **x = −1**.

$$D = b^2 - 4ac = 36$$

1. Найдём дискриминант: $D = 36$.
2. Вычислим корни: $x = \frac{4 \pm 6}{2}$.
<<<NEXT>>> Объясни, что такое дискриминант | Дай похожее уравнение | Проверь подстановкой"#;

const ANSWER_EN: &str = r#"The roots are **x = 5** and **x = −1**.

$$D = b^2 - 4ac = 36$$

1. Find the discriminant: $D = 36$.
2. Find the roots: $x = \frac{4 \pm 6}{2}$.
<<<NEXT>>> What is a discriminant? | Give me a similar equation | Check by substitution"#;

/// The sample question and answer in the interface language.
fn sample() -> (&'static str, &'static str) {
    if crate::i18n::is_en() {
        ("Solve x² − 4x − 5 = 0", ANSWER_EN)
    } else {
        ("Реши x² − 4x − 5 = 0", ANSWER)
    }
}

fn answer(q: &str, text: &str, open: bool) -> Answer {
    Answer {
        text: text.into(),
        req: None,
        is_error: false,
        record_q: Some(q.into()),
        question: q.into(),
        shots: 0,
        note: String::new(),
        action: String::new(),
        open,
        waiting: false,
        ..Default::default()
    }
}

fn snap(out: &Path, name: &str) {
    let rc = APP.with(|a| a.borrow().clone());
    let Some(rc) = rc else { return };
    let Ok(app) = rc.try_borrow() else { return };
    let ui = app.ui();
    match ui.window().take_snapshot() {
        Ok(buf) => {
            let img = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec());
            if let Some(img) = img {
                let _ = img.save(out.join(name));
            }
        }
        Err(e) => super::log_err(&format!("snapshot: {e}")),
    }
}

/// Sets the window to a logical size (and keeps it pinned, so it does not hide without focus).
fn size(w: f32, h: f32) {
    with_app(move |a| {
        let scale = a.ui().window().scale_factor();
        let mut r = a.window_rect();
        r.w = (w * scale) as u32;
        r.h = (h * scale) as u32;
        a.apply_rect(r);
    });
}

/// Live run against the real services with the keys of the test copy: every step waits until the
/// answer is in, writes it to live.txt and takes a picture.
fn run_live(out: PathBuf) {
    use std::cell::RefCell;
    use std::rc::Rc;
    type Step = Box<dyn Fn()>;
    let log = {
        let o = out.clone();
        move |s: &str| {
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(o.join("live.txt")).and_then(|mut f| std::io::Write::write_all(&mut f, format!("{s}\n").as_bytes()));
        }
    };
    let last = || {
        APP.with(|a| {
            a.borrow().as_ref().map(|r| {
                let r = r.borrow();
                let t = r.turns.last();
                (r.busy || r.voice.is_some(), t.map(|t| format!("Q: {}\nA: {}\nnote: {} | error: {} | action: {}", t.question, t.text, t.note, t.is_error, t.action)).unwrap_or_default())
            })
        })
        .unwrap_or((true, String::new()))
    };
    let steps: Vec<(&'static str, Step)> = vec![
        ("L1-text", Box::new(|| with_app(move |a| {
            a.new_chat();
            a.send(super::Request { text: "Столица Австралии? A) Сидней B) Канберра C) Мельбурн".into(), ..Default::default() }, Some("Столица Австралии?".into()), "Столица Австралии? A) Сидней B) Канберра C) Мельбурн".into(), false);
        }))),
        ("L2-explain", Box::new(|| with_app(move |a| a.ask_next("Объясни".into())))),
        ("L3-another", Box::new(|| with_app(move |a| a.retry()))),
        ("L4-math", Box::new(|| with_app(move |a| {
            a.new_chat();
            a.send(super::Request { text: "Реши уравнение x^2 - 4x - 5 = 0".into(), ..Default::default() }, Some("Реши уравнение x^2 - 4x - 5 = 0".into()), "Реши уравнение x² − 4x − 5 = 0".into(), false);
        }))),
        ("L5-voice", Box::new(|| with_app(move |a| {
            // a recorded phrase instead of the microphone: Whisper on Groq, then the question
            let Ok(path) = std::env::var("NORTEX_VOICE_FILE") else { return };
            let Ok(bytes) = std::fs::read(path) else { return };
            let samples: Vec<i16> = bytes.get(44..).unwrap_or(&[]).chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
            let cfg = a.cfg.clone();
            a.voice_id += 1;
            let id = a.voice_id;
            a.voice = Some(super::VoiceRun { rec: None, started: std::time::Instant::now(), popup: true, by_key: false, command: false, selection: std::sync::Arc::new(std::sync::Mutex::new(None)), transcribing: true, id });
            std::thread::spawn(move || {
                let res = crate::voice::transcribe(&cfg, &samples);
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.voice_done(id, res)));
            });
        }))),
    ];
    let only = std::env::var("NORTEX_DEMO_SCENES").unwrap_or_default();
    let steps: Vec<(&'static str, Step)> = steps.into_iter().filter(|(n, _)| only.is_empty() || only.split(',').any(|x| n.starts_with(x.trim()))).collect();
    let steps = Rc::new(steps);
    let state = Rc::new(RefCell::new((0usize, false, std::time::Instant::now())));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    with_app(move |a| {
        a.pinned = true;
        a.open_chat();
    });
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(400), move || {
        let mut st = state.borrow_mut();
        let (i, started, at) = *st;
        if i >= steps.len() {
            t2.stop();
            let _ = slint::quit_event_loop();
            return;
        }
        if !started {
            log(&format!("===== {}", steps[i].0));
            (steps[i].1)();
            *st = (i, true, std::time::Instant::now());
            return;
        }
        let (busy, text) = last();
        if (busy && at.elapsed() < Duration::from_secs(90)) || at.elapsed() < Duration::from_millis(1500) {
            return;
        }
        log(&format!("{text}\n(time {:.1}s)", at.elapsed().as_secs_f32()));
        snap(&out, &format!("{}.png", steps[i].0));
        *st = (i + 1, false, std::time::Instant::now());
    });
    std::mem::forget(timer);
}

pub fn run(out: PathBuf) {
    if std::env::var("NORTEX_DEMO_LIVE").is_ok() {
        return run_live(out);
    }
    let only = std::env::var("NORTEX_DEMO_SCENES").unwrap_or_default();
    let mut t = 600u64;
    let mut at = |ms: u64, f: Box<dyn FnOnce()>| {
        t += ms;
        Timer::single_shot(Duration::from_millis(t), f);
    };
    let want = move |s: &str| only.is_empty() || only.split(',').any(|x| s.starts_with(x.trim()));
    let o = out.clone();
    let shot = move |name: &'static str| -> Box<dyn FnOnce()> {
        let o = o.clone();
        Box::new(move || snap(&o, name))
    };

    at(0, Box::new(|| {
        with_app(move |a| {
            a.pinned = true;
            a.ui().set_pinned(false);
            a.open_chat();
        })
    }));
    if want("1") {
        // the empty window, three sizes and the old one for comparison
        for (name, w, h) in [("1-empty-380x220.png", 380.0, 220.0), ("1-empty-420x300.png", 420.0, 300.0)] {
            at(300, Box::new(move || size(w, h)));
            at(500, shot(name));
        }
        at(100, Box::new(|| size(380.0, 220.0)));
    }
    if want("2") {
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                let (q, t) = sample();
                a.turns.push(answer(q, t, true));
                a.composer = Some(Composer::FollowUp);
                a.update_placeholder();
                a.render();
            })
        }));
        for (name, w, h) in [("2-answer-380x220.png", 380.0, 220.0), ("2-answer-300x420.png", 300.0, 420.0), ("2-answer-380x420.png", 380.0, 420.0)] {
            at(300, Box::new(move || size(w, h)));
            at(500, shot(name));
        }
        at(100, Box::new(|| with_app(move |a| { a.ui().set_demo_hover(true); a.toggle_more(0) })));
        at(400, shot("2-answer-more.png"));
        at(100, Box::new(|| with_app(move |a| a.ui().set_copied(0))));
        at(400, shot("2-answer-copied.png"));
        at(100, Box::new(|| { with_app(move |a| a.ui().set_copied(-1)); size(380.0, 220.0) }));
    }
    if want("3") {
        // a dialog: the older turn folded, Gemini answered instead of Groq
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.turns.push(answer("Столица Австралии? A) Сидней B) Канберра C) Мельбурн", "**B) Канберра**", false));
                let mut t = answer("Объясни", "Канберру построили как компромисс между Сиднеем и Мельбурном: оба города хотели быть столицей, поэтому в 1908 году выбрали место между ними.\n\n- Сидней — самый большой город\n- Мельбурн был временной столицей до 1927 года", true);
                t.note = crate::i18n::trf("Ответила {by} — у {from} кончился лимит", &[("by", "Gemini"), ("from", "Groq")]);
                a.turns.push(t);
                a.render();
            })
        }));
        at(600, shot("3-dialog.png"));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                let mut t = answer("Переведи на английский: доброе утро", "Ошибка: Лимит запросов Groq. Подожди немного и повтори.\nДобавь ключ ещё одной нейросети — тогда в такие моменты будет отвечать она.", true);
                t.is_error = true;
                t.action = "other-key".into();
                a.turns.push(t);
                a.render();
            })
        }));
        at(600, shot("3-error-gemini-key.png"));
    }
    if want("4") {
        // voice inside the window and the pill
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.composer = Some(Composer::Free);
                let ui = a.ui();
                ui.set_composer_on(true);
                ui.set_recording(true);
                ui.set_rec_time("0:04".into());
                let lv: Vec<f32> = (0..16).map(|i| (i as f32 * 0.9).sin().abs() * 0.8 + 0.1).collect();
                ui.set_rec_levels(slint::ModelRc::new(slint::VecModel::from(lv)));
            })
        }));
        at(600, shot("4-voice-window.png"));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.ui().set_recording(false);
                a.hide_pill();
            })
        }));
    }
    if want("5") {
        // the settings: every section, a question to the mascot, the light theme
        at(300, Box::new(|| {
            with_app(move |a| {
                a.open_settings();
                let ui = a.ui();
                ui.set_key_state(2);
                ui.set_key_state_text(crate::i18n::tr("Ключ работает").into());
            })
        }));
        for (page, name) in [(0, "5-settings-ai.png"), (1, "5-settings-voice.png"), (2, "5-settings-keys.png"), (3, "5-settings-look.png"), (4, "5-settings-app.png")] {
            at(200, Box::new(move || with_app(move |a| a.ui().set_set_page(page))));
            at(600, shot(name));
        }
        at(100, Box::new(|| with_app(move |a| {
            a.ui().set_set_page(1);
            a.ui().set_helper_on(true);
        })));
        at(600, shot("5-settings-voice-on.png"));
        at(100, Box::new(|| with_app(move |a| a.ui().set_helper_on(false))));
        at(100, Box::new(|| with_app(move |a| {
            a.ui().set_ask_text("как сделать окно прозрачнее".into());
            a.settings_ask("как сделать окно прозрачнее");
        })));
        at(1200, shot("5-settings-ask.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.ui().set_set_page(4);
            a.ui().set_news_open(true);
        })));
        at(700, shot("5-settings-news.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.ui().set_news_open(false);
            a.ui().set_set_page(3);
            a.cfg.theme = "light".into();
            a.apply_theme();
        })));
        at(600, shot("5-settings-light.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.cfg.theme = "dark".into();
            a.apply_theme();
            a.close_settings();
        })));
        at(200, Box::new(|| size(380.0, 220.0)));
    }
    if want("15") {
        // a real pointer inside the window: the panel over an answer, "Подробнее", the settings' hints
        fn mouse(x: f32, y: f32, click: bool) {
            let rc = APP.with(|a| a.borrow().clone());
            let Some(ui) = rc.and_then(|rc| rc.try_borrow().ok().map(|a| a.ui())) else { return };
            let position = slint::LogicalPosition::new(x, y);
            let button = slint::platform::PointerEventButton::Left;
            let w = ui.window();
            w.dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
            if click {
                w.dispatch_event(slint::platform::WindowEvent::PointerPressed { position, button });
                w.dispatch_event(slint::platform::WindowEvent::PointerReleased { position, button });
            }
        }
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.turns.push(answer("Почему небо голубое?", "**Из-за рассеяния света**: синие лучи рассеиваются в воздухе сильнее красных.\n\nСолнечный свет состоит из всех цветов. Молекулы воздуха меньше длины волны, поэтому короткие волны отклоняются во все стороны.\n\n- синий рассеивается примерно в 5 раз сильнее красного\n- фиолетовый ещё сильнее, но его мало в свете Солнца\n\nНа закате свет идёт через толстый слой воздуха, синий уходит в стороны, остаётся красный.", true));
                a.composer = Some(Composer::FollowUp);
                a.ui().set_composer_on(true);
                a.render();
            });
            size(380.0, 420.0);
        }));
        at(600, shot("15-folded.png"));
        at(50, Box::new(|| mouse(120.0, 130.0, false)));
        at(400, shot("15-hover.png"));
        // along the panel's buttons: it must not go away
        at(50, Box::new(|| mouse(190.0, 100.0, false)));
        at(400, shot("15-hover-panel.png"));
        for y in [150.0, 160.0, 170.0, 180.0, 190.0] {
            at(50, Box::new(move || mouse(60.0, y, false)));
        }
        at(300, shot("15-more-pointed.png"));
        at(50, Box::new(|| with_app(move |a| a.toggle_more(0))));
        at(500, shot("15-opened.png"));
        at(50, Box::new(|| with_app(move |a| a.open_settings())));
        at(500, Box::new(|| mouse(400.0, 430.0, false)));
        at(400, shot("15-setting-hint.png"));
        at(50, Box::new(|| mouse(60.0, 145.0, true)));
        at(500, shot("15-nav-clicked.png"));
        at(50, Box::new(|| with_app(move |a| a.close_settings())));
    }
    if want("16") {
        // the whole way of a spoken question (NORTEX_VOICE_FILE instead of the microphone): which
        // little windows are up at each step, into 16-voice.txt
        fn state(out: &Path, what: &str) {
            let out = out.join("16-voice.txt");
            let what = what.to_string();
            with_app(move |a| {
                let dot = a.ear_dot.as_ref().is_some_and(|d| d.window().is_visible());
                let at = a.ear_dot.as_ref().and_then(|d| crate::hwnd_of(d.window())).and_then(crate::native::window_rect);
                let line = format!(
                    "{what}: mascot {dot} {at:?} cursor {:?}, follow timer {}, card {} «{}», drawings {}, esc taken {}, keyboard watched {}\n",
                    crate::native::cursor_pos(), a.mascot_timer.running(), a.card_visible(), a.last_card.0, a.ink.len(), a.esc_hotkey.is_some(), crate::command::watching()
                );
                let old = std::fs::read_to_string(&out).unwrap_or_default();
                let _ = std::fs::write(&out, old + &line);
            });
        }
        let steps: Vec<(u64, &'static str, fn(&mut App))> = vec![
            (400, "at rest", |a| a.hide_window()),
            (300, "helper off", |a| { a.cfg.helper = Some(false); a.apply_voice_modes(); }),
            (300, "helper on", |a| { a.cfg.helper = Some(true); a.apply_voice_modes(); }),
            (300, "helper off again", |a| { a.cfg.helper = Some(false); a.apply_voice_modes(); }),
            (300, "recording", |a| a.voice_press()),
            (900, "let go", |a| a.voice_release()),
            (300, "cancelled", |a| a.esc_step()),
            (900, "problem card", |a| { a.live_heard = Some(("открой ютуб".into(), Instant::now())); a.live(2, "Не нашёл такую кнопку") }),
            (500, "esc on the card", |a| a.esc_step()),
            (500, "done card", |a| { a.live_heard = Some(("громче".into(), Instant::now())); a.live(1, "Громкость 60 %") }),
            (3600, "done card gone by itself", |_| {}),
            (300, "a mark on the screen", |a| { let area = App::screen_at(0, 0); a.ink_add(area, ink::mark(&area, (800.0, 400.0), "Здесь")); a.live(1, "показал") }),
            (900, "esc on the mark", |a| a.esc_step()),
        ];
        for (ms, name, go) in steps {
            at(ms, Box::new(move || with_app(go)));
            let o = out.clone();
            at(if name.ends_with("itself") { 3600 } else { 250 }, Box::new(move || state(&o, name)));
        }
    }
    if want("14") {
        // the history with a few talks (written to the demo's own data folder), the empty window
        // that offers them, the first start
        at(300, Box::new(|| with_app(move |a| {
            a.history.clear();
            for (q, t) in [("[скриншот] - Реши задачу", ANSWER), ("Кто написал «Капитанскую дочку»?", "**А. С. Пушкин**, 1836 год."), ("Переведи: доброе утро", "**Good morning**"), ("Столица Молдовы?", "**Кишинёв**")] {
                a.history.add(true, q, t);
            }
            a.new_chat();
            a.show_composer("", Composer::Free, false);
        })));
        at(300, Box::new(|| size(380.0, 220.0)));
        at(500, shot("14-recent-380x220.png"));
        at(100, Box::new(|| size(400.0, 460.0)));
        at(500, shot("14-recent-400x460.png"));
        at(100, Box::new(|| with_app(move |a| a.toggle_history())));
        at(600, shot("14-history.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.history_show(3);
            a.hide_hist();
            a.setup_start();
        })));
        at(600, shot("14-setup-1.png"));
        at(100, Box::new(|| with_app(move |a| a.setup_next())));
        at(500, shot("14-setup-2.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.setup_next();
            a.news_pending = true;
            a.refresh_notice();
        })));
        at(500, shot("14-notice.png"));
        at(100, Box::new(|| with_app(move |a| {
            a.news_pending = false;
            a.refresh_notice();
        })));
        at(100, Box::new(|| size(380.0, 220.0)));
    }
    if want("6") {
        // light theme
        at(300, Box::new(|| {
            with_app(move |a| {
                a.cfg.theme = "light".into();
                a.apply_theme();
                a.new_chat();
                let (q, t) = sample();
                a.turns.push(answer(q, t, true));
                a.composer = Some(Composer::FollowUp);
                a.update_placeholder();
                a.render();
            })
        }));
        at(600, shot("6-light-answer.png"));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.update_placeholder();
            })
        }));
        at(500, shot("6-light-empty.png"));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.cfg.theme = "dark".into();
                a.apply_theme();
            })
        }));
    }
    if want("7") {
        // "on top"
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.turns.push(answer("[скриншот]", "B) Канберра", true));
                a.render();
                a.show_overlay();
            })
        }));
        at(700, shot("7-overlay.png"));
        at(100, Box::new(|| with_app(move |a| a.show_window())));
    }
    if want("10") {
        // modes: "Для тестов" from the title bar, the list of modes, "Свой" saved on first pick
        let o = out.clone();
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                a.pick_mode(1);
            })
        }));
        at(500, shot("10-test-mode.png"));
        at(100, Box::new(|| with_app(move |a| a.ui().set_demo_mode_menu(true))));
        at(500, shot("10-menu.png"));
        at(100, Box::new(move || {
            with_app(move |a| {
                a.ui().set_demo_mode_menu(false);
                let mut log = format!("test: overlay={} opacity={} index={}
", a.cfg.overlay_mode, a.cfg.opacity(), a.cfg.mode_index());
                a.cfg.text_scale = Some(115);
                a.pick_mode(2); // nothing saved yet: saves the current look
                log += &format!("own saved: {:?} index={}
", a.cfg.own_mode, a.cfg.mode_index());
                a.pick_mode(0);
                log += &format!("everyday: overlay={} opacity={} index={}
", a.cfg.overlay_mode, a.cfg.opacity(), a.cfg.mode_index());
                a.pick_mode(2);
                log += &format!("own again: overlay={} opacity={} scale={} index={}
", a.cfg.overlay_mode, a.cfg.opacity(), a.cfg.text_scale(), a.cfg.mode_index());
                let _ = std::fs::write(o.join("10-modes.txt"), log);
                a.pick_mode(0);
                a.cfg.text_scale = Some(100);
            })
        }));
        at(300, Box::new(|| with_app(move |a| a.ui().set_demo_mode_menu(false))));
    }
    if want("11") {
        // the web: an answer that looked things up (mark, sources folded and open), the button
        // "check on the web" switched on next to the field
        at(300, Box::new(|| {
            with_app(move |a| {
                a.new_chat();
                let (q, t) = if crate::i18n::is_en() {
                    ("Euro to Moldovan leu today?", "Today the National Bank of Moldova rate is **1 EUR = 20.19 MDL**.\n<<<SOURCES>>> [Exchange rates · National Bank of Moldova](https://bnm.md/en/content/exchange-rates) | [EUR/MDL — curs.md](https://www.curs.md/en)\n<<<NEXT>>> And the dollar? | Rate a week ago")
                } else {
                    ("Курс евро к лею сегодня?", "Сегодня по курсу НБМ **1 евро = 20,19 лея**.\n<<<SOURCES>>> [Официальные курсы · Национальный банк Молдовы](https://bnm.md/ru/content/obmennye-stavki) | [Курс EUR/MDL — curs.md](https://www.curs.md/ru)\n<<<NEXT>>> А курс доллара? | Курс неделю назад")
                };
                a.turns.push(answer(q, t, true));
                a.composer = Some(Composer::FollowUp);
                a.web_check = true;
                a.update_placeholder();
                a.render();
            })
        }));
        at(500, shot("11-web.png"));
        at(100, Box::new(|| with_app(move |a| a.toggle_sources(0))));
        at(100, Box::new(|| size(380.0, 320.0)));
        at(500, shot("11-web-sources.png"));
        at(100, Box::new(|| {
            with_app(move |a| {
                // searched, but no page addresses known (Gemini 4 sometimes)
                a.turns[0].text = "Сегодня по курсу НБМ **1 евро = 20,19 лея**.\n<<<SOURCES>>>".into();
                a.web_check = false;
                a.update_placeholder();
                a.render();
            })
        }));
        at(500, shot("11-web-nolinks.png"));
        at(100, Box::new(|| size(380.0, 220.0)));
    }
    if want("8") {
        // the area picker with its panel over a test picture (NORTEX_DEMO_IMAGE), and the
        // Windows text recogniser on the selected part; nothing of the real screen or clipboard
        let o = out.clone();
        at(300, Box::new(move || {
            let Ok(path) = std::env::var("NORTEX_DEMO_IMAGE") else { return };
            let Ok(img) = image::open(&path) else { return };
            let img = img.to_rgba8();
            let (w, h) = img.dimensions();
            let px = img.into_raw();
            // what "Копировать текст" would put in the clipboard: the upper half of the picture
            let (cw, ch, cpx) = crate::clip::crop_rgba(w, h, &px, [0.0, 0.0, 1.0, 0.5]);
            let found = crate::ocr::recognize(cw, ch, &cpx);
            let _ = std::fs::write(o.join("8-ocr.txt"), format!("{found:?}"));
            with_app(move |a| {
                a.shot_auto = true;
                let my = a.snip_token.load(std::sync::atomic::Ordering::SeqCst);
                a.open_picker(Some((0, 0, w, h, px)), my, false);
                if let Some(p) = &a.picker {
                    let s = p.window().scale_factor();
                    let (lw, lh) = (w as f32 / s, h as f32 / s);
                    p.invoke_demo_select(lw * 0.15, lh * 0.2, lw * 0.5, lh * 0.3);
                }
            });
        }));
        // the bottom right corner is grabbed and pulled down to the right
        at(600, Box::new(|| {
            with_app(move |a| {
                use slint::platform::{PointerEventButton, WindowEvent};
                use slint::LogicalPosition;
                let Some(p) = &a.picker else { return };
                let s = p.window().scale_factor();
                let size = p.window().size();
                let (lw, lh) = (size.width as f32 / s, size.height as f32 / s);
                let from = LogicalPosition::new(lw * 0.65, lh * 0.5);
                let to = LogicalPosition::new(lw * 0.8, lh * 0.55);
                // the window's scale settles after it is shown: the selection is set again in today's units
                p.invoke_demo_select(lw * 0.15, lh * 0.2, lw * 0.5, lh * 0.3);
                let w = p.window();
                w.dispatch_event(WindowEvent::PointerMoved { position: from });
                crate::log_err(&format!("demo: corner under the pointer = {}", p.get_demo_corner()));
                w.dispatch_event(WindowEvent::PointerPressed { position: from, button: PointerEventButton::Left });
                w.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0) });
                w.dispatch_event(WindowEvent::PointerMoved { position: to });
                w.dispatch_event(WindowEvent::PointerReleased { position: to, button: PointerEventButton::Left });
            })
        }));
        let o = out.clone();
        at(600, Box::new(move || {
            with_app(move |a| {
                if let Some(p) = &a.picker {
                    if let Ok(buf) = p.window().take_snapshot() {
                        if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                            let _ = img.save(o.join("8-snip-panel.png"));
                        }
                    }
                }
                // "Перевести" on the selection: the question goes out with the picture
                a.picker_act(1, String::new(), [0.15, 0.2, 0.5, 0.3]);
            })
        }));
        at(2500, shot("8-translate-answer.png"));
        // a typed question about a whole-picture selection
        at(100, Box::new(|| {
            with_app(move |a| {
                let Ok(path) = std::env::var("NORTEX_DEMO_IMAGE") else { return };
                let Ok(img) = image::open(&path) else { return };
                let img = img.to_rgba8();
                let (w, h) = img.dimensions();
                a.shot_auto = true;
                let my = a.snip_token.load(std::sync::atomic::Ordering::SeqCst);
                a.open_picker(Some((0, 0, w, h, img.into_raw())), my, false);
                a.picker_act(0, "Какой вариант верный?".into(), [0.0, 0.0, 1.0, 0.5]);
            })
        }));
        at(2500, shot("8-ask-answer.png"));
    }
    if want("9") {
        // "Спросить про всё окно" on a test window (NORTEX_DEMO_HWND): its text to 9-window.txt,
        // then the chat with the field for the question
        let o = out.clone();
        at(300, Box::new(move || {
            let Some(h) = std::env::var("NORTEX_DEMO_HWND").ok().and_then(|v| v.parse::<isize>().ok()) else { return };
            // only a test window is read: its caption must carry the word given in NORTEX_DEMO_TITLE
            let need = std::env::var("NORTEX_DEMO_TITLE").unwrap_or_default();
            if need.is_empty() || !crate::wintext::title(h).contains(&need) {
                let _ = std::fs::write(o.join("9-window.txt"), "not a test window: skipped");
                return;
            }
            let t0 = std::time::Instant::now();
            let text = crate::wintext::read(h);
            let title = crate::wintext::title(h);
            let _ = std::fs::write(o.join("9-window.txt"), format!("title: {title}\nms: {}\nchars: {}\n\n{text}", t0.elapsed().as_millis(), text.chars().count()));
            with_app(move |a| {
                let my = a.snip_token.load(std::sync::atomic::Ordering::SeqCst);
                a.window_text_ready(title, text, my);
            });
        }));
        at(700, shot("9-window-composer.png"));
        // Enter with an empty field: "retell briefly"
        at(100, Box::new(|| with_app(move |a| a.submit(String::new()))));
        at(2500, shot("9-window-answer.png"));
        // the area picker with the "whole window" button in its hint
        let o = out.clone();
        at(100, Box::new(move || {
            let Ok(path) = std::env::var("NORTEX_DEMO_IMAGE") else { return };
            let Ok(img) = image::open(&path) else { return };
            let img = img.to_rgba8();
            let (w, h) = img.dimensions();
            with_app(move |a| {
                a.shot_auto = true;
                a.win_target = Some((0, "Тестовая статья про Канберру — Google Chrome".into()));
                let my = a.snip_token.load(std::sync::atomic::Ordering::SeqCst);
                a.open_picker(Some((0, 0, w, h, img.into_raw())), my, false);
            });
            let o = o.clone();
            Timer::single_shot(Duration::from_millis(700), move || {
                with_app(move |a| {
                    if let Some(p) = &a.picker {
                        if let Ok(buf) = p.window().take_snapshot() {
                            if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                                let _ = img.save(o.join("9-picker-window-button.png"));
                            }
                        }
                    }
                    a.picker_closed(None);
                })
            });
        }));
        at(1200, Box::new(|| {}));
    }
    if want("12") {
        // the voice card working on a phrase, then done in another colour and place; a ring and a
        // drawing over the screen; what Claude Code is doing
        fn grab(w: &slint::Window, o: &Path, name: &str) {
            if let Ok(buf) = w.take_snapshot() {
                if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                    let _ = img.save(o.join(name));
                }
            }
        }
        at(300, Box::new(|| {
            with_app(move |a| {
                let en = crate::i18n::is_en();
                a.live_heard = Some((if en { "play some jazz on youtube" } else { "включи джаз на ютубе" }.into(), Instant::now()));
                a.live(0, "Включаю: джаз");
            })
        }));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-working.png") })));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.memory.look.color = "#ff3b30".into();
                a.memory.look.place = (1, -1);
                a.card_pinned = true;
                a.live(3, "Чтобы сменить язык: Настройки → Время и язык → Язык и регион. Там «Добавить язык».");
            })
        }));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-red-pinned.png") })));
        at(100, Box::new(|| with_app(move |a| { a.card_pinned = false; a.memory.look = Default::default(); a.live(1, if crate::i18n::is_en() { "Playing: jazz" } else { "Включаю: джаз" }); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-done.png") })));
        at(100, Box::new(|| with_app(move |a| { a.live(3, "Фотосинтез — это процесс, при котором растения превращают свет, воду и углекислый газ в сахар и кислород. Он идёт в хлоропластах: хлорофилл ловит свет, вода расщепляется, выделяется кислород, а энергия идёт на сборку глюкозы. Без него не было бы ни кислорода, ни еды для большинства живых существ, и вся пищевая цепочка остановилась бы."); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-long.png") })));
        at(100, Box::new(|| with_app(move |a| { a.card_with_buttons(3, "Закрыть Discord?", "Да", "Нет", super::CardButtons::None); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-ask.png") })));
        at(100, Box::new(|| with_app(move |a| { a.live(2, "Не нашёл такую кнопку — скажи иначе"); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-problem.png") })));
        at(100, Box::new(|| with_app(move |a| { a.cfg.theme = "light".into(); a.apply_theme(); a.live(3, "До конца урока 12 минут"); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-light.png") })));
        at(100, Box::new(|| with_app(move |a| { a.cfg.theme = "dark".into(); a.apply_theme(); a.cfg.overlay_mode = true; a.live(3, "Б) 1812 год"); })));
        let o = out.clone();
        at(700, Box::new(move || with_app(move |a| if let Some(p) = &a.pill { grab(p.window(), &o, "12-card-plain.png") })));
        at(100, Box::new(|| with_app(move |a| a.cfg.overlay_mode = false)));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.card_pinned = false;
                a.memory.look = Default::default();
                a.memory.look.place = (0, 1);
                if let Some(p) = &a.pill {
                    let _ = p.hide();
                }
                let area = App::screen_at(0, 0);
                let (cx, cy) = (area.x + area.w as i32 * 3 / 4, area.y + 120);
                a.ink_add(area, ink::mark(&area, area.to_canvas(cx, cy), "Язык — здесь"));
                let (d, _) = ink::from_ai(r##"{"shapes":[{"d":"M 300 400 a 120 120 0 1 0 240 0 a 120 120 0 1 0 -240 0","color":"#34c759","width":6},{"d":"M 360 360 L 380 380 M 480 360 L 460 380 M 360 460 Q 420 510 480 460","color":"#34c759","width":6}],"texts":[{"x":300,"y":560,"text":"Привет!","color":"#ffcc00","size":36}],"say":"Смайлик"}"##, (area.canvas_width(), 1000.0)).unwrap();
                a.ink_add(area, d);
            })
        }));
        let o = out.clone();
        at(1800, Box::new(move || with_app(move |a| if let Some(w) = &a.ink_win { grab(w.window(), &o, "12-ink.png") })));
        at(100, Box::new(|| {
            with_app(move |a| {
                a.ink.clear();
                a.ink_show();
                a.task_lines = vec!["Задача: сделай сайт-визитку".into(), "Посмотрю, что в папке.".into(), "→ Создаёт index.html".into(), "⚠ Разреши в окне Claude Code: Создаёт index.html".into()];
                let body = a.task_lines.join("\n");
                a.task_show(1, "ждёт твоего разрешения", &body);
            })
        }));
        let o = out.clone();
        at(700, Box::new(move || {
            with_app(move |a| {
                if let Some(w) = &a.task_win {
                    grab(w.window(), &o, "12-task.png");
                    let _ = w.hide();
                }
            })
        }));
    }
    if want("13") {
        // the mascots: every kind in the main states; then the settings, tall enough to show all
        fn grab13(w: &slint::Window, o: &Path, name: &str) {
            if let Ok(buf) = w.take_snapshot() {
                if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                    let _ = img.save(o.join(name));
                }
            }
        }
        for kind in 0..=5 {
            for (state, level, dark) in [(2, 0.2f32, true), (2, 0.9, false), (3, 0.0, true)] {
                let o = out.clone();
                at(250, Box::new(move || {
                    if let Ok(d) = EarDot::new() {
                        d.global::<Theme>().set_dark(dark);
                        d.set_kind(kind);
                        d.set_state(state);
                        d.set_level(level);
                        let _ = d.show();
                        slint::Timer::single_shot(std::time::Duration::from_millis(450), move || {
                            grab13(d.window(), &o, &format!("13-mascot-{kind}-{state}-{}.png", if dark { "dark" } else { "light" }));
                            let _ = d.hide();
                        });
                    }
                }));
                at(300, Box::new(|| {}));
            }
        }
        let o = out.clone();
        at(250, Box::new(move || {
            if let Ok(w) = super::WakeSetup::new() {
                w.global::<Theme>().set_dark(true);
                w.set_name_text("Минти".into());
                w.set_got(2);
                w.set_recording(true);
                w.set_level(0.5);
                w.set_status("Ещё раз: «Минти» — 3 из 5".into());
                let _ = w.show();
                slint::Timer::single_shot(std::time::Duration::from_millis(450), move || {
                    grab13(w.window(), &o, "13-name.png");
                    let _ = w.hide();
                });
            }
        }));
        let o = out.clone();
        at(700, Box::new(move || {
            if let Ok(w) = super::LabelsOverlay::new() {
                w.set_labels(slint::ModelRc::new(slint::VecModel::from((0..12).map(|i| super::LabelPos { x: 20.0 + (i % 4) as f32 * 90.0, y: 20.0 + (i / 4) as f32 * 50.0, n: i + 1 }).collect::<Vec<_>>())));
                w.set_picked(6);
                w.window().set_size(slint::LogicalSize::new(380.0, 180.0));
                let _ = w.show();
                slint::Timer::single_shot(std::time::Duration::from_millis(450), move || {
                    grab13(w.window(), &o, "13-numbers.png");
                    let _ = w.hide();
                });
            }
        }));
        at(500, Box::new(|| {}));
        at(200, Box::new(|| {
            with_app(move |a| {
                a.open_settings();
            })
        }));
        at(400, Box::new(|| size(400.0, 3200.0)));
        let o = out.clone();
        at(900, Box::new(move || snap(&o, "13-settings-tall.png")));
    }
    at(500, Box::new(|| {
        let _ = slint::quit_event_loop();
    }));
}
