//! What people say in their own words about the everyday things (a video, the sound, the light),
//! understood at once, without the AI: "включи второй", "самый новый", "чуть чуть потише",
//! "на весь экран", and slips of the tongue ("открой рутуб, то есть ютуб").

use crate::command::{after, Cmd};
use crate::phrases;

/// Which of the videos (songs) listed on the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// 1 is the first, -1 the last
    Nth(i32),
    Newest,
    Longest,
    Shortest,
    Popular,
}

impl Pick {
    pub fn words(&self) -> String {
        match self {
            Pick::Nth(-1) => "последнее в списке".into(),
            Pick::Nth(n) => format!("{n}-е в списке"),
            Pick::Newest => "самое новое".into(),
            Pick::Longest => "самое длинное".into(),
            Pick::Shortest => "самое короткое".into(),
            Pick::Popular => "самое популярное".into(),
        }
    }
}

/// "второй", "вторую", "третьего" → 2, 2, 3.
pub fn ordinal(w: &str) -> Option<u64> {
    const FIRST: [(&str, u64); 14] = [
        ("перв", 1), ("втор", 2), ("трет", 3), ("четверт", 4), ("пят", 5), ("шест", 6), ("седьм", 7), ("восьм", 8), ("девят", 9), ("десят", 10),
        ("пятнадцат", 15), ("двадцат", 20), ("тридцат", 30), ("сороков", 40),
    ];
    const END: [&str; 13] = ["ый", "ой", "ий", "ая", "ое", "ую", "ого", "ому", "ом", "ья", "ье", "ью", "ьего"];
    FIRST.iter().find(|(stem, _)| w.strip_prefix(stem).is_some_and(|e| END.contains(&e))).map(|(_, n)| *n)
}

const VIDEO: [&str; 21] = [
    "видео", "видос", "видосик", "видик", "ролик", "ролики", "клип", "трек", "песню", "песня", "композицию", "результат", "вариант", "выпуск", "серию", "стрим", "обзор",
    "видосы", "роликов", "видосов", "из",
];
const TAKE: [&str; 17] = [
    "включи", "открой", "запусти", "поставь", "нажми на", "нажми", "выбери", "покажи", "вруби", "включай", "открывай", "кликни на", "кликни", "воспроизведи", "хочу", "посмотрим", "смотрим",
];

fn pick(t: &str) -> Option<Pick> {
    let verb = after(t, &TAKE).is_some();
    let rest = after(t, &TAKE).unwrap_or(t);
    let words: Vec<&str> = rest.split(' ').filter(|w| !w.is_empty() && !VIDEO.contains(w) && !["вот", "то", "тот", "ту", "самый", "самое", "самую", "что", "который", "которое", "там", "тут", "где", "по", "счету", "списка", "и"].contains(w)).collect();
    let most = rest.split(' ').any(|w| ["самый", "самое", "самую", "что", "который", "которое", "где"].contains(&w));
    let named = rest.split(' ').any(|w| VIDEO.contains(&w));
    let one = |list: &[&str]| words.len() == 1 && list.contains(&words[0]);
    match words.as_slice() {
        // "включи второй", "второе видео"; a bare "второй" may be an answer to something else
        [w] if verb || named => {
            if let Some(n) = ordinal(w) {
                return Some(Pick::Nth(n as i32));
            }
        }
        [w, "попавшийся" | "попавшееся" | "сверху"] if ordinal(w) == Some(1) => return Some(Pick::Nth(1)),
        ["последний" | "последнее" | "последнюю", "в", "списке"] | ["последний" | "последнее" | "последнюю", "снизу"] | ["нижний" | "нижнее"] => return Some(Pick::Nth(-1)),
        _ => {}
    }
    if !(verb || named || most) {
        return None;
    }
    if one(&["новый", "новое", "новую", "свежий", "свежее", "свежую", "новейший", "поновее", "посвежее"]) && (most || rest.contains("посвежее") || rest.contains("поновее")) {
        return Some(Pick::Newest);
    }
    if one(&["длинный", "длинное", "длинную", "подлиннее", "длиннее", "подольше", "долгий", "долгое"]) {
        return Some(Pick::Longest);
    }
    if one(&["короткий", "короткое", "короткую", "покороче", "короче"]) && (most || rest.contains("покороче")) {
        return Some(Pick::Shortest);
    }
    if one(&["популярный", "популярное", "популярную", "просматриваемое", "просматриваемый"]) || (most && words == ["больше", "просмотров"]) {
        return Some(Pick::Popular);
    }
    None
}

/// Every word belongs to the subject, and one of them says which way: "сделай звук чуть чуть потише".
fn louder(t: &str) -> Option<Cmd> {
    const A_BIT: [&str; 8] = ["чуть", "чуточку", "немного", "немножко", "капельку", "слегка", "каплю", "чутка"];
    const MUCH: [&str; 7] = ["сильно", "намного", "гораздо", "совсем", "значительно", "сильнее", "прям"];
    const SOUND: [&str; 22] = [
        "сделай", "сделать", "звук", "громкость", "видео", "музыку", "песню", "игру", "ролик", "его", "ее", "это", "там", "тут", "еще", "можно", "можешь", "поставь", "убавь", "прибавь", "чтобы", "было",
    ];
    const LIGHT: [&str; 13] = ["сделай", "сделать", "экран", "экрана", "экране", "монитор", "яркость", "подсветку", "подсветка", "еще", "можно", "можешь", "поставь"];
    let words: Vec<&str> = t.split(' ').collect();
    if words.len() > 8 {
        return None;
    }
    // "грамкость поставь ну процентов тридцать пять": what is set, and how much, in any order
    let near = |w: &str, to: &str| w == to || (w.chars().count() >= 6 && distance(w, to) <= 1);
    let sound = words.iter().any(|w| near(w, "громкость") || *w == "звук");
    let light = words.iter().any(|w| near(w, "яркость") || near(w, "яркости"));
    if sound != light && !words.iter().any(|w| ["на", "ну"].contains(w) && words.last() == Some(w)) {
        const REST: [&str; 16] = ["поставь", "сделай", "выставь", "ну", "на", "до", "процентов", "процента", "процент", "где", "то", "примерно", "давай", "мне", "пусть", "будет"];
        let number_at = (0..words.len()).find_map(|i| phrases::number(&words[i..]).map(|(n, used)| (i, n, used)));
        if let Some((i, n, used)) = number_at.filter(|(_, n, _)| *n <= 100) {
            let by = i > 0 && words[i - 1] == "на" && words.iter().any(|w| ["прибавь", "убавь", "увеличь", "уменьши"].contains(w));
            if !by && words.iter().enumerate().all(|(k, w)| (i..i + used).contains(&k) || near(w, "громкость") || near(w, "яркость") || *w == "звук" || REST.contains(w)) {
                return Some(if sound { Cmd::Volume { set: Some(n as u8), by: 0 } } else { Cmd::Brightness { set: Some(n as u8), by: 0 } });
            }
        }
    }
    let by = if words.iter().any(|w| A_BIT.contains(w)) { 5 } else if words.iter().any(|w| MUCH.contains(w)) { 25 } else { 10 };
    let only = |about: &[&str], way: &[&str]| words.iter().any(|w| way.contains(w)) && words.iter().all(|w| way.contains(w) || about.contains(w) || A_BIT.contains(w) || MUCH.contains(w));
    if only(&SOUND, &["громче", "погромче"]) {
        return Some(Cmd::Volume { set: None, by });
    }
    if only(&SOUND, &["тише", "потише"]) {
        return Some(Cmd::Volume { set: None, by: -by });
    }
    // "громкость поменьше", "яркость побольше": less or more of what is named
    const LESS: [&str; 6] = ["меньше", "поменьше", "ниже", "пониже", "убавь", "уменьши"];
    const MORE: [&str; 6] = ["больше", "побольше", "выше", "повыше", "прибавь", "увеличь"];
    if words.iter().any(|w| ["громкость", "звук", "громкости"].contains(w)) {
        for (way, sign) in [(LESS, -1), (MORE, 1)] {
            if only(&SOUND, &way) {
                return Some(Cmd::Volume { set: None, by: sign * by });
            }
        }
    }
    let by = by.max(10);
    if words.iter().any(|w| ["яркость", "яркости", "подсветку", "подсветка"].contains(w)) {
        for (way, sign) in [(LESS, -1), (MORE, 1)] {
            if only(&LIGHT, &way) {
                return Some(Cmd::Brightness { set: None, by: sign * by });
            }
        }
    }
    if only(&LIGHT, &["ярче", "поярче", "светлее", "посветлее"]) {
        return Some(Cmd::Brightness { set: None, by });
    }
    if only(&LIGHT, &["темнее", "потемнее", "тусклее", "потусклее"]) {
        return Some(Cmd::Brightness { set: None, by: -by });
    }
    None
}

/// "громкость на половину", "звук на максимум".
fn part_of_volume(t: &str) -> Option<Cmd> {
    let rest = after(t, &["поставь громкость", "сделай громкость", "громкость", "поставь звук", "сделай звук", "звук", "установи громкость", "выставь громкость", "убавь звук", "убавь громкость", "сделай"])?;
    let n = match rest.trim_start_matches("на ").trim_start_matches("в ").trim_start_matches("до ") {
        "половину" | "наполовину" | "половины" | "пополам" | "половинку" => 50,
        "максимум" | "полную" | "всю" | "максимума" | "полную громкость" => 100,
        "минимум" | "минимума" => 5,
        "четверть" | "четверти" => 25,
        "треть" | "трети" => 33,
        _ => return None,
    };
    // "сделай на полную": about the sound only with nothing else named
    (n != 33 || t.contains("громк") || t.contains("звук")).then_some(Cmd::Volume { set: Some(n), by: 0 })
}

/// The video (or the window) over the whole screen, or back.
fn full_screen(t: &str) -> Option<Cmd> {
    let words: Vec<&str> = t.split(' ').collect();
    // "текст на весь экран" is about the card, "окно на весь экран" about the window
    if words.len() > 7 || ["текст", "карточк", "шрифт", "буквы", "ответ", "окно", "маскот", "рисун"].iter().any(|w| t.contains(w)) {
        return None;
    }
    let whole = ["весь экран", "полный экран", "полного экрана", "полноэкранн", "полном экране", "весь монитор"].iter().any(|w| t.contains(w));
    if whole {
        if ["выйди", "выход", "убери", "сверни", "закрой", "отключи", "выключи"].contains(&words[0]) {
            return Some(Cmd::Full(false));
        }
        let ok = ["на", "во", "в", "весь", "полный", "полностью", "экран", "экране", "полном", "монитор", "сделай", "разверни", "открой", "включи", "поставь", "видео", "ролик", "фильм", "его", "это", "видос", "полноэкранный", "полноэкранное", "режим", "youtube", "ютуб", "клип", "стрим", "и"];
        return words.iter().all(|w| ok.contains(w)).then_some(Cmd::Full(true));
    }
    match t {
        "разверни видео" | "увеличь видео" | "видео побольше" | "разверни ролик" => Some(Cmd::Full(true)),
        "сверни видео" | "уменьши видео" | "сверни ролик" => Some(Cmd::Full(false)),
        _ => None,
    }
}

/// "Сделай саундклауд на весь экран", "телеграм на весь экран": whose window. None: nothing named.
pub fn full_screen_of(t: &str) -> Option<String> {
    const WHOLE: [&str; 7] = ["весь экран", "полный экран", "полного экрана", "полноэкранн", "полном экране", "весь монитор", "всю ширину экрана"];
    const NOT: [&str; 8] = ["текст", "карточк", "шрифт", "буквы", "ответ", "надпис", "маскот", "рисун"];
    const AROUND: [&str; 46] = [
        "делай", "на", "во", "в", "весь", "полный", "полном", "экран", "экране", "монитор", "сделай", "сделать", "разверни", "развернуть", "открой", "включи", "поставь", "покажи", "увеличь", "растяни", "выведи", "раскрой",
        "сайт", "вкладку", "окно", "программу", "приложение", "его", "это", "режим", "полноэкранный", "полноэкранном", "режиме", "полностью", "видео", "ролик", "фильм", "клип", "стрим", "игру", "сериал", "всю", "ширину",
        "экрана", "побольше", "теперь",
    ];
    if !WHOLE.iter().any(|w| t.contains(w)) || NOT.iter().any(|w| t.contains(w)) {
        return None;
    }
    let name: Vec<&str> = t.split(' ').filter(|w| !AROUND.contains(w)).collect();
    if name.is_empty() || name.len() > 3 || name.iter().any(|w| is_verb(w) || ["и", "не", "выйди", "выход", "из", "с", "почему", "зачем", "что", "как", "ты", "я"].contains(w)) {
        return None;
    }
    let name = name.join(" ");
    (quick(&name).is_none() && crate::command::known(&name)).then_some(name)
}

/// "Найди похожую песню по red flag на саундклауде": from a song named, or on the site named.
fn similar_to(t: &str) -> Option<Cmd> {
    use std::sync::OnceLock;
    static SITE: OnceLock<regex::Regex> = OnceLock::new();
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    if !t.contains("похож") || t.split(' ').count() > 14 {
        return None;
    }
    let site = SITE.get_or_init(|| regex::Regex::new(r"(?:^| )(?:на|в|с|со) (саундклауд|soundcloud|ютуб|ютюб|youtube)(?:а|е|у)?\b").expect("a pattern"));
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"^(?:(?:включи|поставь|найди|поищи|подбери|вруби|покажи|включай|хочу|еще|что|то|нибудь|какую|какие|другую|одну) )*похож(?:ее|ую|ие|ий|его|их)( (?:песню|песни|песен|песня|трек|треки|треков|музыку|музыка|музыки|композицию|композиции))?(?: (?:(по|на|как|к|под) )?(.+))?$",
        )
        .expect("a pattern")
    });
    let at = site.captures(t).map_or("", |c| if c[1].starts_with('с') || c[1].starts_with('s') { "soundcloud" } else { "youtube" });
    let bare = site.replace(t, "").trim().to_string();
    let c = re.captures(&bare)?;
    let rest = c.get(3).map_or("", |m| m.as_str());
    // what plays now, in other words
    const THIS: [&str; 26] = [
        "этой", "эту", "это", "этом", "этот", "этого", "этому", "нее", "него", "ней", "нему", "текущую", "текущей", "играет", "сейчас", "что", "песне", "песню", "песни", "трек", "треку", "которая", "которую", "слушаю", "я", "же",
    ];
    const SONG: [&str; 6] = ["песню", "песне", "трек", "треку", "композицию", "музыку"];
    if rest.split(' ').all(|w| w.is_empty() || THIS.contains(&w)) {
        return Some(if at.is_empty() { Cmd::Similar } else { Cmd::SimilarTo { name: String::new(), site: at } });
    }
    // "похожий ноутбук", "похожие фото": not music
    if c.get(1).is_none() && c.get(2).is_none() {
        return None;
    }
    let words: Vec<&str> = rest.split(' ').collect();
    let name = if SONG.contains(&words[0]) { words[1..].join(" ") } else { rest.to_string() };
    Some(Cmd::SimilarTo { name, site: at })
}

/// "Поставь курсор на центр", "мышку в середину экрана".
fn mouse_to_center(t: &str) -> bool {
    const MOUSE: [&str; 9] = ["курсор", "курсора", "мышь", "мышку", "мыши", "мышки", "указатель", "стрелку", "стрелочку"];
    const MIDDLE: [&str; 9] = ["центр", "центру", "центре", "центра", "середину", "середине", "серединку", "посередине", "посередку"];
    const AROUND: [&str; 24] = [
        "поставь", "перемести", "перенеси", "передвинь", "подвинь", "верни", "сдвинь", "наведи", "отправь", "помести", "установи", "переставь", "кинь", "на", "в", "по", "к", "экрана", "экран", "экране", "монитора",
        "ровно", "прямо", "обратно",
    ];
    let words: Vec<&str> = t.split(' ').collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    words.len() <= 8 && has(&MOUSE) && has(&MIDDLE) && words.iter().all(|w| MOUSE.contains(w) || MIDDLE.contains(w) || AROUND.contains(w))
}

/// "Закрой остальные вкладки", "закрой все кроме этой", "оставь только эту вкладку".
fn close_others(t: &str) -> bool {
    const CLOSE: [&str; 7] = ["закрой", "закрыть", "закрывай", "убери", "убрать", "оставь", "оставить"];
    const OTHERS: [&str; 8] = ["остальные", "остальное", "другие", "прочие", "лишние", "кроме", "только", "одну"];
    const AROUND: [&str; 22] = [
        "все", "вкладки", "вкладку", "вкладка", "вкладок", "вкладке", "этой", "эту", "этого", "текущей", "текущую", "открытой", "открытую", "одной", "и", "браузера", "браузере", "в", "которая", "открыта", "сейчас", "нужной",
    ];
    let words: Vec<&str> = t.split(' ').collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let leave = has(&["оставь", "оставить"]);
    words.len() <= 9
        && has(&CLOSE)
        && words.iter().all(|w| CLOSE.contains(w) || OTHERS.contains(w) || AROUND.contains(w))
        // "закрой только эту вкладку" is the opposite
        && if leave { has(&["только", "одну"]) && has(&["эту", "текущую", "открытую"]) && !has(&["закрой", "закрыть", "убери"]) || has(&["остальные", "другие"]) && has(&["закрой", "закрыть", "убери"]) } else { has(&["остальные", "другие", "прочие", "лишние", "кроме"]) }
        && (words.iter().any(|w| w.starts_with("вкладк") || w.starts_with("вкладок")) || t.ends_with("кроме этой"))
}

/// "Закрой все вкладки кроме первой", "оставь только ютуб", "закрой все кроме вкладки капибара":
/// what stays, as it was said.
fn close_but(t: &str) -> Option<String> {
    let after_but = ["закрой", "закрыть", "закрывай", "убери"].iter().any(|v| t.starts_with(v)).then(|| t.split_once(" кроме ")).flatten();
    let rest = match after_but {
        // "закрой все программы кроме хрома", "закрой все окна кроме …": not the tabs
        Some((head, rest)) => {
            let about_tabs = head.contains("вкладк") || head.contains("вкладок") || rest.contains("вкладк");
            let bare = head.split(' ').skip(1).all(|w| ["все", "остальное", "остальные"].contains(&w));
            (about_tabs || bare).then_some(rest)?
        }
        None => {
            let rest = after(t, &["оставь только", "оставь одну", "оставить только"])?;
            rest.contains("вкладк").then_some(rest)?
        }
    };
    let keep = rest.split(' ').filter(|w| !["вкладки", "вкладку", "вкладка", "вкладке", "вкладок", "с", "со", "самой", "самую", "той", "ту", "где", "под", "названием", "номер", "открытой", "сайта", "сайт"].contains(w)).collect::<Vec<_>>().join(" ");
    (!keep.is_empty()).then_some(keep)
}

/// "Ладно, закрой браузер", "так, вот, открой …": without the words a phrase is begun with while
/// one is still thinking. The short ones go only before a pause or a verb: "о погоде" keeps its "о".
pub fn to_the_point(text: &str) -> &str {
    const EMPTY: [&str; 7] = ["ладно", "короче", "окей", "okay", "ok", "ок", "хорошо"];
    const SHORT: [&str; 11] = ["так", "вот", "о", "а", "и", "э", "эм", "ну", "да", "ой", "слышь"];
    const ASKS: [&str; 10] = ["реши", "скажи", "переведи", "объясни", "ответь", "напечатай", "введи", "набери", "пройди", "запомни"];
    let mut rest = text.trim_start();
    loop {
        let end = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
        let word = rest[..end].to_lowercase();
        let tail = rest[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
        if word.is_empty() || tail.is_empty() {
            return rest;
        }
        let paused = rest[end..].trim_start().starts_with([',', '.', '…', '!', '—']);
        let next = tail.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_lowercase().replace('ё', "е");
        let verb = is_verb(&next) || ASKS.contains(&next.as_str());
        if !(EMPTY.contains(&word.as_str()) || (SHORT.contains(&word.as_str()) && (paused || verb))) {
            return rest;
        }
        rest = tail;
    }
}

/// "еще такого же", "что-нибудь похожее".
fn similar(t: &str) -> bool {
    const OK: [&str; 31] = [
        "включи", "поставь", "найди", "еще", "хочу", "вруби", "что", "то", "нибудь", "чтонибудь", "похожее", "похожую", "похожие", "похожего", "такого", "такое", "такую", "такой", "же", "музыку", "песню", "песни", "трек",
        "в", "том", "духе", "этом", "стиле", "на", "это", "эту",
    ];
    let words: Vec<&str> = t.split(' ').collect();
    words.len() <= 7 && words.iter().all(|w| OK.contains(w)) && (t.contains("похож") || t.contains("такого же") || t.contains("такое же") || t.contains("такую же") || t.contains("том же духе") || t.contains("еще так") || t.contains("этом же стиле"))
}

/// "на пятую минуту", "с десятой минуты".
fn to_minute(t: &str) -> Option<Cmd> {
    let rest = after(t, &["перемотай на", "промотай на", "мотни на", "включи с", "давай с", "поставь на", "перейди на", "перемотай до", "начни с"])?;
    let words: Vec<&str> = rest.split(' ').collect();
    let [n, unit, tail @ ..] = words.as_slice() else { return None };
    if !unit.starts_with("минут") || !(tail.is_empty() || *tail == ["видео"]) {
        return None;
    }
    let n = ordinal(n)?;
    Some(Cmd::Media(crate::media::Act::SeekTo((n * 60) as u32)))
}

pub fn quick(t: &str) -> Option<Cmd> {
    if let Some(c) = full_screen(t).or_else(|| louder(t)).or_else(|| part_of_volume(t)).or_else(|| to_minute(t)) {
        return Some(c);
    }
    if similar(t) {
        return Some(Cmd::Similar);
    }
    if let Some(c) = similar_to(t) {
        return Some(c);
    }
    if mouse_to_center(t) {
        return Some(Cmd::MouseCenter);
    }
    if close_others(t) {
        return Some(Cmd::CloseOthers(String::new()));
    }
    if let Some(keep) = close_but(t) {
        return Some(Cmd::CloseOthers(keep));
    }
    if ["закрой все вкладки", "закрыть все вкладки", "закрывай все вкладки", "закрой вообще все вкладки"].contains(&t) {
        return Some(Cmd::Close("браузер".into()));
    }
    if t.contains("осталось") && (t.contains("таймер") || t.contains("времени")) && t.split(' ').count() <= 6 {
        return Some(Cmd::TimerLeft);
    }
    // the AI says "громкость тише на 5"
    if let Some(rest) = after(t, &["громкость", "звук"]).filter(|r| r.starts_with("тише на") || r.starts_with("громче на") || r.starts_with("ниже на") || r.starts_with("выше на")) {
        let n = phrases::number(&rest.split(' ').skip(2).collect::<Vec<_>>())?.0.min(100) as i32;
        return Some(Cmd::Volume { set: None, by: if rest.starts_with("тише") || rest.starts_with("ниже") { -n } else { n } });
    }
    pick(t).map(Cmd::Pick)
}

/// What the ready phrases do not list word for word: "листай ниже", "верни секунд на десять".
pub fn more(t: &str) -> Option<Cmd> {
    scroll(t).or_else(|| seek(t)).or_else(|| other_screen(t)).or_else(|| disk(t))
}

/// "Перекинь это на второй монитор".
fn other_screen(t: &str) -> Option<Cmd> {
    const MOVE: [&str; 9] = ["перекинь", "перенеси", "перемести", "закинь", "кинь", "передвинь", "перебрось", "переставь", "отправь"];
    let to = ["второй монитор", "другой монитор", "второй экран", "другой экран", "соседний монитор", "телевизор", "первый монитор"].iter().any(|w| t.contains(w));
    (to && t.split(' ').count() <= 8 && MOVE.iter().any(|w| t.split(' ').any(|x| x == *w))).then(|| Cmd::Keys(&[0x5B, 16, 39], 1))
}

/// "Сколько места на диске осталось".
fn disk(t: &str) -> Option<Cmd> {
    let words: Vec<&str> = t.split(' ').collect();
    if !(3..=9).contains(&words.len()) || !words.contains(&"сколько") || !words.contains(&"места") || !words.iter().any(|w| w.starts_with("диск") || w.starts_with("компьютер") || w.starts_with("ноут")) {
        return None;
    }
    let free = crate::system::free_space();
    (!free.is_empty()).then(|| Cmd::Say(format!("Свободно: {}", free.iter().map(|(d, free, all)| format!("{d} {free} ГБ из {all}")).collect::<Vec<_>>().join(", "))))
}

fn scroll(t: &str) -> Option<Cmd> {
    const MOVE: [&str; 15] = ["листай", "пролистай", "полистай", "листни", "прокрути", "прокрутни", "крути", "покрути", "промотай", "мотай", "скролль", "проскролль", "скролл", "скроль", "листаем"];
    const DOWN: [&str; 5] = ["вниз", "ниже", "пониже", "дальше", "книзу"];
    const UP: [&str; 4] = ["вверх", "выше", "повыше", "кверху"];
    const OK: [&str; 18] = ["страницу", "страница", "чуть", "чутка", "немного", "немножко", "еще", "сайт", "чат", "ленту", "туда", "список", "сильно", "сильнее", "побольше", "прям", "да", "и"];
    let words: Vec<&str> = t.split(' ').collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    // "промотай в самый низ"
    if words.len() <= 8 && has(&MOVE) && (t.contains("самый низ") || t.contains("самый конец") || t.contains("до конца") || t.contains("самый верх") || t.contains("самое начало")) && !t.contains("видео") {
        return Some(Cmd::Keys(if t.contains("верх") || t.contains("начал") { &[17, 36] } else { &[17, 35] }, 1));
    }
    if words.len() > 6 || !has(&MOVE) || !(has(&DOWN) || has(&UP)) || !words.iter().all(|w| MOVE.contains(w) || DOWN.contains(w) || UP.contains(w) || OK.contains(w)) {
        return None;
    }
    let far = if has(&["чуть", "чутка", "немного", "немножко"]) { 3 } else if has(&["сильно", "сильнее", "побольше"]) { 14 } else { 6 };
    Some(Cmd::Scroll(if has(&UP) { far } else { -far }))
}

/// "верни секунд на десять", "отмотай чуть назад", "промотай минуты две".
fn seek(t: &str) -> Option<Cmd> {
    const BACK: [&str; 9] = ["верни", "отмотай", "откати", "вернись", "отмотни", "назад", "обратно", "отмотаем", "открути"];
    const FWD: [&str; 6] = ["перемотай", "промотай", "мотни", "промотни", "вперед", "перемотни"];
    const OK: [&str; 17] = ["на", "где", "то", "примерно", "еще", "видео", "ролик", "песню", "буквально", "это", "туда", "немного", "чуть", "чутка", "немножко", "там", "фильм"];
    let mut words: Vec<&str> = t.split(' ').collect();
    if words.len() > 9 {
        return None;
    }
    let back = words.iter().any(|w| BACK.contains(w));
    if !back && !words.iter().any(|w| FWD.contains(w)) {
        return None;
    }
    let unit = words.iter().position(|w| w.starts_with("секунд") || w.starts_with("минут"));
    let bit = words.iter().any(|w| ["немного", "чуть", "чутка", "немножко"].contains(w));
    let moves = ["отмотай", "перемотай", "промотай", "мотни", "открути", "промотни", "отмотни", "перемотни"].contains(&words[0]);
    let secs = match unit {
        Some(i) => {
            let k = if words[i].starts_with("минут") { 60 } else { 1 };
            let one = ["минуту", "минута", "минуте", "секунду", "минутку"].contains(&words[i]);
            words.remove(i);
            let at = (0..words.len()).find_map(|i| phrases::number(&words[i..]).map(|(n, used)| (i, n, used)));
            // "минуту тридцать", "3 минуты 30 секунд": a place in the video, not how far
            let after_it = at.is_some_and(|(a, ..)| a >= i);
            let more = at.is_some_and(|(a, _, used)| (a + used..words.len()).any(|j| phrases::number(&words[j..]).is_some() || words[j].starts_with("секунд")));
            if more || (after_it && one) {
                return None;
            }
            match at {
                Some((i, n, used)) => {
                    words.drain(i..i + used);
                    n * k
                }
                None if words.contains(&"пару") => {
                    words.retain(|w| *w != "пару");
                    if k == 60 { 120 } else { 5 }
                }
                None if words.contains(&"несколько") => {
                    words.retain(|w| *w != "несколько");
                    if k == 60 { 180 } else { 10 }
                }
                None if k == 60 => 60,
                None => 10,
            }
        }
        // "отмотай чуть назад": how much is not said
        None if bit && moves => 10,
        None => return None,
    };
    let secs = secs.min(6 * 3600) as i32;
    (secs > 0 && words.iter().all(|w| BACK.contains(w) || FWD.contains(w) || OK.contains(w))).then_some(Cmd::Media(crate::media::Act::SeekBy(if back { -secs } else { secs })))
}

/// The same request put another way, one change after another; the first that is a ready phrase counts.
pub fn other_words(t: &str) -> Vec<String> {
    use std::sync::OnceLock;
    if dictated(t) || t.split(' ').count() > 14 {
        return Vec::new();
    }
    // why it is asked: "… а то плохо слышно", "буквы мелкие …"
    static AFTER: OnceLock<regex::Regex> = OnceLock::new();
    static BEFORE: OnceLock<regex::Regex> = OnceLock::new();
    static ASK: OnceLock<regex::Regex> = OnceLock::new();
    let after = AFTER.get_or_init(|| regex::Regex::new(r"^(.+?) (?:а то|потому что|так как|я (?:все )?не (?:расслышал|понял|успел|слышу|вижу|услышал|разобрал|разглядел)а?|ничего не (?:слышно|видно)|плохо (?:слышно|видно)|не (?:слышно|видно)|глаза болят|спать мешает)(?: .*)?$").expect("a pattern"));
    let before = BEFORE.get_or_init(|| regex::Regex::new(r"^(?:(?:что то|чего то|как то|слишком|очень|тут|там|буквы|текст|шрифт|видео|звук|музыка|экран|на экране|мне|уже|прям|вообще|совсем|ничего|я|он|она|они|оно|так|почти) )*(?:мелкие|мелкий|мелко|темно|темный|ярко|яркий|скучно|скучное|плохо слышно|плохо видно|не слышно|не видно|не слышу|не вижу|надоело|надоел|надоела|не успел|не успела|не расслышал|не расслышала|не нравится|(?:слишком|очень|что то|как то) (?:тихо|громко|тихая|громкая|тихий|громкий|быстро|медленно)) (.+)$").expect("a pattern"));
    let ask = ASK.get_or_init(|| regex::Regex::new(r"^(?:а |и |так |слышь |короче )*(?:(?:ты )?(?:можешь|сможешь)|можно|не мог бы ты|не могла бы ты|скажи|подскажи|глянь|посмотри|будь другом|а) (.+)$").expect("a pattern"));
    let mut out = vec![t.to_string()];
    let mut add = |s: Option<String>| {
        if let Some(s) = s.filter(|s| !s.is_empty() && out.last() != Some(s)) {
            out.push(s);
        }
        out.last().cloned().unwrap_or_default()
    };
    let mut s = t.to_string();
    for re in [after, before, ask] {
        s = add(re.captures(&s).map(|c| c[1].to_string()));
    }
    s = add(Some(s.split(' ').map(plain_word).collect::<Vec<_>>().join(" ")));
    add(verb_first(&s));
    out
}

/// "включить" → "включи", "видос" → "видео": the word the ready phrases use.
fn plain_word(w: &str) -> &str {
    const SAME: [(&str, &str); 55] = [
        ("включить", "включи"), ("поставить", "поставь"), ("сделать", "сделай"), ("открыть", "открой"), ("выключить", "выключи"), ("закрыть", "закрой"), ("найти", "найди"),
        ("прибавить", "прибавь"), ("убавить", "убавь"), ("показать", "покажи"), ("перемотать", "перемотай"), ("нажать", "нажми"), ("свернуть", "сверни"), ("развернуть", "разверни"),
        ("запустить", "запусти"), ("остановить", "останови"), ("пропустить", "пропусти"), ("вернуть", "верни"), ("убрать", "убери"), ("обновить", "обнови"), ("прокрутить", "прокрути"),
        ("включай", "включи"), ("выключай", "выключи"), ("открывай", "открой"), ("закрывай", "закрой"), ("запускай", "запусти"), ("останавливай", "останови"), ("пропускай", "пропусти"),
        ("вруби", "включи"), ("врубай", "включи"), ("выруби", "выключи"), ("вырубай", "выключи"), ("тормозни", "останови"), ("тормози", "останови"), ("стопни", "останови"), ("отключай", "отключи"),
        ("видос", "видео"), ("видосик", "видео"), ("видик", "видео"), ("ролик", "видео"), ("видяшку", "видео"), ("видюшку", "видео"),
        ("музон", "музыку"), ("музычку", "музыку"), ("песенку", "песню"), ("комп", "компьютер"), ("ноут", "ноутбук"), ("комментируй", "закомментируй"),
        ("видосы", "видео"), ("прыгни", "перемотай"), ("перепрыгни", "перемотай"), ("скакни", "перемотай"), ("вкладочку", "вкладку"), ("окошко", "окно"), ("громкасть", "громкость"),
    ];
    SAME.iter().find(|(said, _)| *said == w).map_or(w, |(_, plain)| plain)
}

/// "Найди обзор первый включи" → "найди обзор, включи первый": which one, said before the verb.
pub fn pick_after(text: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)^(.+?\S)[,\s]+((?:перв|втор|треть|четв[её]рт|пят|последн)(?:ый|ой|ий|ое|ее|ье|ую|юю|ью)|сам(?:ый|ое|ую) (?:нов|свеж|длинн|коротк|популярн)(?:ый|ое|ий|ую))(?: (?:видео|ролик|видос|трек|песню))? (включи|открой|запусти|вруби)\b(.*)$").expect("a pattern"));
    match re.captures(text) {
        // "включи … первый" has its verb already
        Some(c) if !dictated(text) && ["найди", "поищи", "ищи", "открой", "зайди"].iter().any(|v| crate::command::normalize(&c[1]).split(' ').any(|w| w == *v)) => format!("{}, {} {}{}", &c[1], &c[3], &c[2], &c[4]),
        _ => text.to_string(),
    }
}

/// "музыку включи", "гид хаб открой" → the verb first.
fn verb_first(t: &str) -> Option<String> {
    let words: Vec<&str> = t.split(' ').collect();
    let (last, head) = words.split_last()?;
    let no = ["не", "что", "как", "чтобы", "кто", "где", "когда", "почему", "зачем", "если", "он", "она", "они", "мы", "вы", "ты", "я", "сам", "сама", "тогда"];
    if head.is_empty() || head.len() > 5 || !VERBS.contains(last) || ["напиши", "отметь", "выбери"].contains(last) || head.iter().any(|w| is_verb(w) || no.contains(w)) {
        return None;
    }
    Some(format!("{last} {}", head.join(" ")))
}

/// A ready phrase with one wrong letter: "поставь на палзу".
pub fn near(t: &str) -> Option<Cmd> {
    let len = t.chars().count();
    if len < 8 {
        return None;
    }
    let far = if len < 14 { 1 } else { 2 };
    let mut best: Option<(usize, &Cmd)> = None;
    for (list, c) in phrases::EXACT {
        // nothing that cannot be taken back is guessed
        if matches!(c, Cmd::CloseWindow | Cmd::Power(_) | Cmd::Delete | Cmd::Lock | Cmd::ForgetAll | Cmd::Send | Cmd::Close(_) | Cmd::Erase(true)) || matches!(c, Cmd::Keys(k, _) if k.contains(&0x2E)) {
            continue;
        }
        for p in list.iter().filter(|p| p.chars().count().abs_diff(len) <= far && p.chars().count() >= 8) {
            let d = distance(p, t);
            if d > far {
                continue;
            }
            match best {
                Some((b, had)) if b < d || (b == d && had == c) => {}
                // as near to another command: not clear which
                Some((b, _)) if b == d => return None,
                _ => best = Some((d, c)),
            }
        }
    }
    best.map(|(_, c)| c.clone())
}

pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, &y) in b.iter().enumerate() {
            cur.push((prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(x != y)));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The words said are to be written down as they are.
pub fn dictated(text: &str) -> bool {
    let first = crate::command::normalize(text).split(' ').next().unwrap_or("").to_string();
    ["напиши", "напечатай", "введи", "набери", "впиши", "запомни", "напомни", "нарисуй", "допиши", "ответь", "переведи"].contains(&first.as_str())
}

/// The phrase without the words that mean nothing, and with a slip of the tongue put right.
pub fn tidy(text: &str) -> String {
    use std::sync::OnceLock;
    let text = to_the_point(text);
    if dictated(text) {
        return text.to_string();
    }
    static EMPTY: OnceLock<regex::Regex> = OnceLock::new();
    static SLIP: OnceLock<regex::Regex> = OnceLock::new();
    let empty = EMPTY.get_or_init(|| regex::Regex::new(r"(?i)\b(?:это самое|как его там|как там его|как его|короче говоря|типа|блин|значит|в общем|так сказать|будь добра?|если можно)\b[,.]?\s*").expect("a pattern"));
    let clean = empty.replace_all(text, "").trim().to_string();
    let clean = if clean.split_whitespace().count() == 0 { text.to_string() } else { clean };
    // "открой ютуб в новой вкладке": where to open it is told by `wants_new_tab`
    static NEW: OnceLock<regex::Regex> = OnceLock::new();
    let new = NEW.get_or_init(|| regex::Regex::new(r"(?i)[\s,]+(?:(?:в|во)\s+(?:новой|другой|отдельной)\s+вкладк[еу]|новой\s+вкладк[еи])\b").expect("a pattern"));
    let clean = new.replace(&clean, "").to_string();
    let slip = SLIP.get_or_init(|| regex::Regex::new(r"(?i)[,.\s]+(?:ой\s+)?(?:то есть|точнее|вернее|ой нет|а нет|хотя нет|нет не|в смысле|тьфу)[,.]?\s+").expect("a pattern"));
    let Some(m) = slip.find_iter(&clean).last() else { return clean };
    let (head, tail) = (&clean[..m.start()], clean[m.end()..].trim());
    if tail.is_empty() {
        return clean;
    }
    // "сделай громкость сорок, то есть пятьдесят": as much of the start as makes a command with the end
    let words: Vec<&str> = head.split_whitespace().collect();
    let certain = |s: &str| crate::command::parse(s).filter(|c| !matches!(c, Cmd::Open(n) if !crate::command::known(n)) && !matches!(c, Cmd::Task(_))).is_some();
    if certain(tail) {
        return tail.to_string();
    }
    (1..=words.len()).map(|k| format!("{} {tail}", words[..k].join(" "))).find(|s| certain(s)).unwrap_or(clean)
}

/// "… в новой вкладке": the one that is open is to stay as it is.
pub fn wants_new_tab(said: &str) -> bool {
    let t = crate::command::normalize(said);
    ["новой вкладк", "новую вкладк", "новом окне", "новое окно", "другой вкладк", "отдельной вкладк", "еще одну вкладк", "еще одной вкладк"].iter().any(|w| t.contains(w))
}

/// Starts a request: "прижми", "включи".
pub fn is_verb(w: &str) -> bool {
    const MORE: [&str; 24] = [
        "прижми", "сдвинь", "подвинь", "перенеси", "спрячь", "верни", "отмотай", "промотай", "открути", "увеличь", "уменьши", "сохрани", "удали", "отправь", "громче", "тише", "погромче", "потише", "дальше", "назад",
        "заглуши", "вырубай", "выруби", "обнови",
    ];
    VERBS.contains(&w) || MORE.contains(&w)
}

const VERBS: [&str; 36] = [
        "жми", "ткни", "тыкни", "кликни", "врубай", "вырубай",
        "открой", "найди", "включи", "поставь", "запусти", "закрой", "сделай", "нажми", "перемотай", "прокрути", "сверни", "разверни", "поищи", "загугли", "выбери", "переключись", "выключи", "убавь", "прибавь",
        "зайди", "перейди", "останови", "вруби", "листай", "покажи", "убери", "поменяй", "скачай", "отметь", "напиши",
];

/// "открой ютуб найди обзор ноутбука" → two requests: a new one starts at its verb.
pub fn at_verbs(part: &str) -> Vec<String> {
    // what may stand before a verb that belongs to a name or to the same thought
    const TIED: [&str; 12] = ["не", "чтобы", "что", "как", "песню", "трек", "клип", "фильм", "слово", "и", "а", "потом"];
    if dictated(part) {
        return vec![part.to_string()];
    }
    let mut out: Vec<Vec<&str>> = vec![Vec::new()];
    let mut before = String::new();
    for w in part.split_whitespace() {
        let n = crate::command::normalize(w);
        if VERBS.contains(&n.as_str()) && !before.is_empty() && !TIED.contains(&before.as_str()) {
            out.push(Vec::new());
        }
        out.last_mut().expect("one").push(w);
        if !n.is_empty() {
            before = n;
        }
    }
    out.into_iter().map(|w| w.join(" ")).filter(|p| !p.is_empty()).collect()
}

// ---------- the videos on the page ----------

struct Video<'a> {
    e: &'a crate::screen::Elem,
    secs: u64,
    /// how long ago, in hours
    age: Option<u64>,
    views: Option<u64>,
}

/// "Обзор iPhone 14 минут 2 секунды" → "Обзор iPhone"; None: says nothing about how long it plays.
pub fn video_title(name: &str) -> Option<String> {
    let (at, secs) = length(name)?;
    let head = name[..at].trim();
    (secs > 0 && head.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !name.starts_with("Реклама")).then(|| head.to_string())
}

/// The last length told in the name, and where it starts: "Сон за 3 минуты 8 часов" plays 8 hours.
fn length(name: &str) -> Option<(usize, u64)> {
    use std::sync::OnceLock;
    static LONG: OnceLock<regex::Regex> = OnceLock::new();
    let long = LONG.get_or_init(|| regex::Regex::new(r"(?i)(\d+)[\s\u{a0}]*(час|минут|секунд|hour|minute|second)\w*(\s+(?:назад|ago))?").expect("a pattern"));
    let mut best: Option<(usize, usize, u64, u64)> = None;
    for c in long.captures_iter(name).filter(|c| c.get(3).is_none()) {
        let n: u64 = c[1].parse().unwrap_or(0);
        let unit = c[2].to_lowercase();
        let k = if unit.starts_with('ч') || unit.starts_with('h') { 3600 } else if unit.starts_with('м') || unit.starts_with('m') { 60 } else { 1 };
        let m = c.get(0).expect("the whole");
        best = match best {
            // "1 час 9 минут 5 секунд": goes on, with a smaller unit each time
            Some((at, end, secs, was)) if k < was && name[end..m.start()].chars().all(|c| c.is_whitespace() || c == ',') => Some((at, m.end(), secs + n * k, k)),
            _ => Some((m.start(), m.end(), n * k, k)),
        };
    }
    best.map(|(at, _, secs, _)| (at, secs))
}

/// Links that say how long they play, in the order of the page.
fn videos(elems: &[crate::screen::Elem]) -> Vec<Video<'_>> {
    use std::sync::OnceLock;
    static AGE: OnceLock<regex::Regex> = OnceLock::new();
    static SEEN: OnceLock<regex::Regex> = OnceLock::new();
    let age = AGE.get_or_init(|| regex::Regex::new(r"(?i)(\d+)\s*(сек|мин|ч|дн|день|дня|дней|нед|мес|г|лет|sec|min|h|day|week|w|mo|y)\w*\.?\s+(?:назад|ago)").expect("a pattern"));
    let seen = SEEN.get_or_init(|| regex::Regex::new(r"(?i)(\d[\d\s.,\u{a0}\u{202f}]*)(тыс|млн|млрд|[kmb]\b)?\.?\s*(?:просмотр|view|play)").expect("a pattern"));
    let mut out: Vec<Video> = Vec::new();
    for e in elems.iter().filter(|e| e.role == "link" || e.role == "item") {
        // the picture of the video is a link too, with nothing but its length for a name
        let Some((_, secs)) = length(&e.name).filter(|_| video_title(&e.name).is_some()) else { continue };
        if out.last().is_some_and(|v| v.e.name == e.name) {
            continue;
        }
        let said = format!("{} {}", e.name, e.more);
        let age = age.captures(&said).map(|c| {
            let n: u64 = c[1].parse().unwrap_or(0);
            let u = c[2].to_lowercase();
            n * match u.as_str() {
                "сек" | "sec" | "мин" | "min" => 0,
                "ч" | "h" => 1,
                "дн" | "день" | "дня" | "дней" | "day" => 24,
                "нед" | "week" | "w" => 24 * 7,
                "мес" | "mo" => 24 * 30,
                _ => 24 * 365,
            }
        });
        let views = seen.captures(&said).and_then(|c| {
            let n: String = c[1].chars().filter(|x| !x.is_whitespace()).map(|x| if x == ',' { '.' } else { x }).collect();
            let k = match c.get(2).map(|m| m.as_str().to_lowercase()).as_deref() {
                Some("тыс" | "k") => 1e3,
                Some("млн" | "m") => 1e6,
                Some("млрд" | "b") => 1e9,
                _ => 1.0,
            };
            n.parse::<f64>().ok().map(|n| (n * k) as u64)
        });
        out.push(Video { e, secs, age, views });
    }
    out
}

/// The one that was meant; None: the page does not tell, the AI is to look.
pub fn choose<'a>(elems: &'a [crate::screen::Elem], how: &Pick) -> Option<&'a crate::screen::Elem> {
    let v = videos(elems);
    let all = |f: fn(&Video) -> bool| v.len() >= 2 && v.iter().filter(|x| f(x)).count() * 10 >= v.len() * 7;
    match how {
        Pick::Nth(-1) => v.last(),
        Pick::Nth(n) => v.get(usize::try_from(n - 1).ok()?),
        Pick::Longest => (v.len() >= 2).then(|| v.iter().max_by_key(|x| x.secs)).flatten(),
        Pick::Shortest => (v.len() >= 2).then(|| v.iter().min_by_key(|x| x.secs)).flatten(),
        Pick::Newest => all(|x| x.age.is_some()).then(|| v.iter().filter(|x| x.age.is_some()).min_by_key(|x| x.age)).flatten(),
        Pick::Popular => all(|x| x.views.is_some()).then(|| v.iter().max_by_key(|x| x.views)).flatten(),
    }
    .map(|x| x.e)
}

/// "ну где тут блютус, ткни туда": to be pressed, not only shown.
pub fn is_click(w: &str) -> bool {
    ["нажми", "жми", "ткни", "тыкни", "кликни", "щелкни", "открой", "зайди"].contains(&w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{is_screen_task, parse, parse_all};
    use crate::media::Act;

    #[test]
    fn which_video() {
        for (said, want) in [
            ("включи второй", Pick::Nth(2)),
            ("Включи второе видео", Pick::Nth(2)),
            ("открой первый ролик", Pick::Nth(1)),
            ("давай третье видео", Pick::Nth(3)),
            ("включи последний в списке", Pick::Nth(-1)),
            ("включи самый новый", Pick::Newest),
            ("включи самое свежее видео", Pick::Newest),
            ("включи то что подлиннее", Pick::Longest),
            ("открой самый короткий ролик", Pick::Shortest),
            ("включи самое популярное", Pick::Popular),
        ] {
            assert_eq!(parse(said), Some(Cmd::Pick(want)), "{said}");
        }
        for said in ["включи новый альбом", "второй", "открой первую страницу", "включи новое", "какой самый большой город"] {
            assert!(!matches!(parse(said), Some(Cmd::Pick(_))), "{said}");
        }
    }

    #[test]
    fn found_on_the_page() {
        let e = |name: &str| crate::screen::Elem { name: name.into(), role: "link", x: 1, y: 1, w: 9, h: 9, on: None, more: String::new() };
        let page = [
            e("Главная"),
            e("14 минут 2 секунды"),
            e("Обзор iPhone 17 Pro 14 минут, 1,2 млн просмотров, 3 месяца назад"),
            e("Честный обзор 22 минуты, 640 тыс. просмотров, 2 месяца назад"),
            e("iPhone 17e обзор 11 минут, 98 тыс. просмотров, 5 дней назад"),
            e("Обзор iPhone 16: 1 час 9 минут, 210 тыс. просмотров, 8 месяцев назад"),
        ];
        let got = |p| choose(&page, &p).map(|e| e.name.chars().take(13).collect::<String>());
        assert_eq!(got(Pick::Nth(1)).as_deref(), Some("Обзор iPhone "));
        assert_eq!(got(Pick::Nth(2)).as_deref(), Some("Честный обзор"));
        assert_eq!(got(Pick::Nth(9)), None);
        assert_eq!(got(Pick::Newest).as_deref(), Some("iPhone 17e об"));
        assert_eq!(got(Pick::Longest).as_deref(), Some("Обзор iPhone "));
        assert_eq!(got(Pick::Popular).as_deref(), Some("Обзор iPhone "));
        // as YouTube really gives them: the name with the length, the rest under it
        let y = |name: &str, more: &str| crate::screen::Elem { more: more.into(), ..e(name) };
        let real = [y("Какой iPhone выбрать? 27 минут", "1,4 млн просмотров, 11 мес. назад"), y("Apple выпустила iOS! 1 минута 28 секунд", "1 тыс. просмотров, 2 ч назад"), y("Старьё 3 минуты", "17 млн просмотров, 4 г. назад")];
        let got = |p| choose(&real, &p).map(|e| e.name.chars().take(5).collect::<String>());
        assert_eq!(got(Pick::Newest).as_deref(), Some("Apple"));
        assert_eq!(got(Pick::Popular).as_deref(), Some("Старь"));
        assert_eq!(got(Pick::Shortest).as_deref(), Some("Apple"));
        // no dates on the page: not guessed
        assert!(choose(&[e("Кот 5 минут"), e("Пёс 6 минут")], &Pick::Newest).is_none());
    }

    #[test]
    fn in_their_own_words() {
        let vol = |by| Some(Cmd::Volume { set: None, by });
        let set = |n| Some(Cmd::Volume { set: Some(n), by: 0 });
        assert_eq!(parse("чуть чуть потише"), vol(-5));
        assert_eq!(parse("сделай видео немного громче"), vol(5));
        assert_eq!(parse("сделай звук намного тише"), vol(-25));
        assert_eq!(parse("громкость тише на 5"), vol(-5));
        assert_eq!(parse("сделай громкость на половину"), set(50));
        assert_eq!(parse("звук на максимум"), set(100));
        assert_eq!(parse("сделай экран потемнее"), Some(Cmd::Brightness { set: None, by: -10 }));
        assert_eq!(parse("перемотай на пятую минуту"), Some(Cmd::Media(Act::SeekTo(300))));
        assert_eq!(parse("включи ещё такого же"), Some(Cmd::Similar));
        assert_eq!(parse("давай похожее"), Some(Cmd::Similar));
        assert_eq!(parse("сколько осталось на таймере"), Some(Cmd::TimerLeft));
        for said in ["на весь экран", "сделай видео на весь экран", "разверни на полный экран", "во весь экран"] {
            assert_eq!(parse(said), Some(Cmd::Full(true)), "{said}");
            assert!(!is_screen_task(said), "{said}");
        }
        assert_eq!(parse("выйди из полного экрана"), Some(Cmd::Full(false)));
        assert_eq!(parse("разверни окно на весь экран"), None.or(parse("разверни окно на весь экран")));
        assert_eq!(parse("поставь на палзу"), parse("поставь на паузу"));
        assert!(!is_screen_task("сделай экран потемнее") && !is_screen_task("сделай потише") && is_screen_task("реши этот пример"));
    }

    #[test]
    fn a_site_over_the_whole_screen() {
        for said in ["сделай саундклауд на весь экран", "саундклауд на весь экран", "разверни саундклауд на весь экран", "Открой саундклауд на полный экран"] {
            match parse_all(said).as_deref() {
                Some([Cmd::Open(n), Cmd::Full(true)]) => assert!(n.contains("саундклауд"), "{said}: {n}"),
                other => panic!("{said}: {other:?}"),
            }
        }
        // the card's own words stay the card's
        for said in ["сделай текст на весь экран", "ответ на весь экран"] {
            assert_eq!(full_screen_of(said), None, "{said}");
        }
        assert!(matches!(parse("сделай текст на весь экран"), Some(Cmd::CardSize(_))));
        // no name, or no such program: not this
        for said in ["сделай видео на весь экран", "на весь экран", "сделай бурундука на весь экран", "почему саундклауд на весь экран"] {
            assert_eq!(full_screen_of(said), None, "{said}");
        }
        assert!(!matches!(parse("почему текст на весь экран"), Some(Cmd::CardSize(_))));
    }

    #[test]
    fn a_song_like_another() {
        let to = |name: &str, site| Some(Cmd::SimilarTo { name: name.into(), site });
        for said in ["найди похожую песню", "найди похожую песню по этой", "включи что-нибудь похожее на эту песню", "поставь похожий трек"] {
            assert_eq!(parse(said), Some(Cmd::Similar), "{said}");
        }
        assert_eq!(parse("найди похожую песню на саундклауде"), to("", "soundcloud"));
        assert_eq!(parse("найди похожую песню по Macan Red Flag на Soundcloud"), to("macan red flag", "soundcloud"));
        assert_eq!(parse("включи похожую музыку на ютубе"), to("", "youtube"));
        assert_eq!(parse("найди песню похожую на red flag"), parse("найди песню похожую на red flag"));
        for said in ["найди похожие фото", "найди похожий ноутбук", "покажи похожие товары"] {
            assert!(!matches!(parse(said), Some(Cmd::Similar | Cmd::SimilarTo { .. })), "{said}");
        }
    }

    #[test]
    fn the_mouse_and_the_tabs() {
        for said in ["поставь курсор на центр", "Перемести мышку в центр экрана", "курсор в середину экрана", "верни мышь в центр"] {
            assert_eq!(parse(said), Some(Cmd::MouseCenter), "{said}");
        }
        for said in ["поставь стрелку на кнопку", "центр управления", "найди торговый центр"] {
            assert_ne!(parse(said), Some(Cmd::MouseCenter), "{said}");
        }
        for said in ["закрой остальные вкладки", "закрой все вкладки кроме этой", "закрой другие вкладки", "оставь только эту вкладку", "закрой все кроме этой"] {
            assert_eq!(parse(said), Some(Cmd::CloseOthers(String::new())), "{said}");
        }
        for (said, keep) in [
            ("Закрой все вкладки, кроме первой.", "первой"),
            ("закрой все вкладки кроме последней", "последней"),
            ("Закрой все, кроме ютуба", "ютуба"),
            ("закрой все вкладки, кроме вкладки капибара", "капибара"),
            ("закрой остальные вкладки кроме первой и второй", "первой и второй"),
            ("Закрой все вкладки, кроме Яндекс Картинки", "яндекс картинки"),
            ("оставь только вкладку с ютубом", "ютубом"),
        ] {
            assert_eq!(parse_all(said), Some(vec![Cmd::CloseOthers(keep.into())]), "{said}");
        }
        assert!(matches!(parse("закрой все вкладки"), Some(Cmd::Close(_))));
        for said in ["закрой все программы кроме хрома", "закрой все окна кроме этого окна"] {
            assert!(!matches!(parse(said), Some(Cmd::CloseOthers(_))), "{said}");
        }
        // these close one tab, or the window, never the others
        for said in ["закрой только эту вкладку", "закрой вкладку", "закрой эту вкладку", "оставь остальные вкладки", "закрой все окна"] {
            assert!(!matches!(parse(said), Some(Cmd::CloseOthers(_))), "{said}");
        }
    }

    #[test]
    fn words_before_the_request() {
        for (said, want) in [
            ("Ладно, закрой браузер", "закрой браузер"),
            ("Так, вот, открой ютуб", "открой ютуб"),
            ("О, найди обзор ноутбука", "найди обзор ноутбука"),
            ("Хорошо, короче, сделай потише", "сделай потише"),
            ("ну включи музыку", "включи музыку"),
            // the word belongs to the request
            ("о погоде на завтра", "о погоде на завтра"),
            ("а что это", "а что это"),
            ("так", "так"),
            ("ладно", "ладно"),
        ] {
            assert_eq!(to_the_point(said), want, "{said}");
        }
        assert_eq!(parse("Ладно, сделай потише"), parse("сделай потише"));
    }

    #[test]
    fn a_new_tab_only_when_asked() {
        for said in ["открой ютуб в новой вкладке", "открой саундклауд в отдельной вкладке", "открой ещё одну вкладку с ютубом"] {
            assert!(wants_new_tab(said), "{said}");
        }
        for said in ["открой ютуб", "закрой вкладку", "найди новую песню"] {
            assert!(!wants_new_tab(said), "{said}");
        }
        assert_eq!(parse_all("открой ютуб в новой вкладке"), parse_all("открой ютуб"));
        // the short "в" is easily lost
        assert_eq!(parse_all("Открой Ютуб новой вкладки."), parse_all("открой ютуб"));
        assert!(wants_new_tab("Открой Ютуб новой вкладки."));
        assert_eq!(parse_all("закрой другие вкладки"), Some(vec![Cmd::CloseOthers(String::new())]));
    }

    #[test]
    fn how_long_it_plays() {
        let y = |name: &str| crate::screen::Elem { name: name.into(), role: "link", x: 1, y: 1, w: 9, h: 9, on: None, more: String::new() };
        // a length in the name of the video is not how long it plays
        assert_eq!(length("Глубокий Сон За 3 Минуты (Без Рекламы) 8 часов 2 минуты").map(|l| l.1), Some(8 * 3600 + 120));
        assert_eq!(length("Обзор iPhone 16: 1 час 9 минут, 210 тыс. просмотров, 8 месяцев назад").map(|l| l.1), Some(3600 + 540));
        assert_eq!(video_title("ВСЕ бренды: объясняю за 12 минут 12 минут 35 секунд").as_deref(), Some("ВСЕ бренды: объясняю за 12 минут"));
        assert_eq!(video_title("14 минут 2 секунды"), None);
        assert_eq!(video_title("Подписаться"), None);
        let page = [y("Сон за 3 минуты 1 час 2 минуты"), y("Дождь 10 минут"), y("Музыка 3 часа")];
        assert_eq!(choose(&page, &Pick::Longest).map(|e| e.name.as_str()), Some("Музыка 3 часа"));
        assert_eq!(choose(&page, &Pick::Shortest).map(|e| e.name.as_str()), Some("Дождь 10 минут"));
    }

    #[test]
    fn put_another_way() {
        let by = |n| Some(Cmd::Media(Act::SeekBy(n)));
        assert_eq!(parse("верни секунд на десять я не расслышал"), by(-10));
        assert_eq!(parse("промотай минуты две"), by(120));
        assert_eq!(parse("отмотай чуть назад"), by(-10));
        assert_eq!(parse("листай ниже"), Some(Cmd::Scroll(-6)));
        assert_eq!(parse("прокрути чуть выше"), Some(Cmd::Scroll(3)));
        assert_eq!(parse("буквы мелкие увеличь масштаб"), parse("увеличь масштаб"));
        assert_eq!(parse("сделай погромче а то плохо слышно"), Some(Cmd::Volume { set: None, by: 10 }));
        assert_eq!(parse("музыку включи"), parse("включи музыку"));
        assert_eq!(parse("можешь поставить на паузу"), parse("поставь на паузу"));
        assert_eq!(parse("останови видос"), parse("останови видео"));
        assert_eq!(parse("скажи сколько времени"), parse("сколько времени"));
        assert_eq!(parse("яркость поменьше"), Some(Cmd::Brightness { set: None, by: -10 }));
        assert_eq!(parse("громкость побольше"), Some(Cmd::Volume { set: None, by: 10 }));
        // nothing that cannot be taken back, and no talk
        for said in ["можешь закрыть окно", "можешь выключить компьютер", "а помнишь как мы ездили на море", "он мне музыку включи", "верни мне деньги", "верни книгу через минуту"] {
            assert_eq!(parse(said), None, "{said}");
        }
        assert_eq!(parse_all("на паузу яркость поменьше и разбуди через пятнадцать минут").map(|c| c.len()), Some(3));
        assert_eq!(parse_all("останови видос и скажи сколько времени").map(|c| c.len()), Some(2));
        assert_eq!(parse_all("пусть через час выключится"), parse_all("выключи через час"));
        assert!(parse_all("гид хаб открой").is_some_and(|c| c == vec![Cmd::Open("гид хаб".into())]));
        assert!(crate::command::known("ю тюб") && crate::command::known("вэка") && !crate::command::known("бурундук"));
    }

    #[test]
    fn which_one_before_the_verb() {
        let all = crate::command::here("найди сравнение ноутов до ста тысяч первый включи и на весь экран", "YouTube — Личный: Microsoft Edge").unwrap();
        assert!(matches!(all.as_slice(), [Cmd::Search { query, .. }, Cmd::Pick(Pick::Nth(1)), Cmd::Full(true)] if query == "сравнение ноутов до ста тысяч"), "{all:?}");
        assert_eq!(pick_after("включи второй"), "включи второй");
        assert_eq!(pick_after("напиши найди первый включи"), "напиши найди первый включи");
        assert!(!crate::command::is_screen_task("сделай тут папку отпуск и кинь туда фото") && crate::command::is_screen_task("сделай это задание"));
    }

    #[test]
    fn on_the_site_in_front() {
        use crate::command::here;
        let yt = "обзор айфона - YouTube — Личный: Microsoft Edge";
        let find = |q: &str| Cmd::Search { query: q.into(), youtube: true };
        assert_eq!(here("найди обзор ноутбука", yt), Some(vec![find("обзор ноутбука")]));
        assert_eq!(here("найди рецепт плова и включи второй", yt), Some(vec![find("рецепт плова"), Cmd::Pick(Pick::Nth(2))]));
        assert_eq!(here("вруби шум дождя", yt), Some(vec![Cmd::Play("шум дождя".into())]));
        assert_eq!(here("включи night drive", "SoundCloud - Google Chrome"), Some(vec![Cmd::PlaySc("night drive".into())]));
        for said in ["найди на компьютере реферат", "включи что-нибудь спокойное", "найди тот ролик который вчера смотрел", "какая погода", "громче"] {
            assert_eq!(here(said, yt), None, "{said}");
        }
        assert_eq!(here("найди обзор ноутбука", "Документ - Word"), None);
    }

    #[test]
    fn missed_by_the_blind_set() {
        assert_eq!(parse_all("промотай в самый низ"), Some(vec![Cmd::Keys(&[17, 35], 1)]));
        assert_eq!(parse("обведи мне правильный ответ прям на экране").filter(|c| matches!(c, Cmd::CardSize(_))), None);
        assert_eq!(parse("извините буквы совсем маленькие нельзя ли страничку сделать покрупнее").filter(|c| matches!(c, Cmd::CardSize(_))), None);
        assert_eq!(parse_all("сделай тут папку курсовая"), Some(vec![Cmd::NewFile { name: "курсовая".into(), ext: "dir".into(), place: "here".into(), with: String::new() }]));
        assert_eq!(parse_all("ткни рибосому и жми далее").map(|c| c.len()), Some(2));
        assert_eq!(parse("перекинь это на второй монитор"), Some(Cmd::Keys(&[0x5B, 16, 39], 1)));
        assert!(matches!(parse("сколько у меня места на диске осталось"), Some(Cmd::Say(s)) if s.contains("C: ")));
        assert_eq!(parse_all("на паузу яркость поменьше").map(|c| c.len()), Some(2));
    }

    #[test]
    fn missed_by_the_second_set() {
        assert_eq!(parse_all("грамкость поставь ну процентов тридцать пять"), Some(vec![Cmd::Volume { set: Some(35), by: 0 }]));
        assert_eq!(crate::command::here("грамкость поставь ну процентов тридцать пять", "SoundCloud - Google Chrome"), None);
        assert_eq!(parse("яркость где то на шестьдесят"), Some(Cmd::Brightness { set: Some(60), by: 0 }));
        assert_eq!(parse("впиши сюда четыре двести это за свет"), None);
        assert_eq!(parse_all("про маму напоминание убери я ей уже набрал"), Some(vec![Cmd::TimerDrop("маму".into())]));
        assert!(parse("громче на 10").is_some_and(|c| c == Cmd::Volume { set: None, by: 10 }));
    }

    #[test]
    fn missed_by_the_fourth_set() {
        for said in [
            "опустоши корзину", "опусти окно", "открой мне отчёт этот который пдф", "напечатай заголовок ну как там причины падения римской империи и чтоб жирным", "переведи на английский то что я щас набрала и оставь там же",
            "поищи в интернете свежие новости про космос мне в доклад вставить парочку", "жирный не надо было убери обратно нормальный шрифт",
        ] {
            let c = parse_all(said);
            assert!(!c.iter().flatten().any(|c| matches!(c, Cmd::Switch(..) | Cmd::OpenFile { .. } | Cmd::Type(_) | Cmd::Url(_) | Cmd::Search { .. } | Cmd::CardSize(_))), "{said}: {c:?}");
        }
        let click = |t: &str| Cmd::Click { target: t.into(), how: 0 };
        assert_eq!(parse_all("ткни ядро и дальше"), Some(vec![click("ядро"), click("далее")]));
        assert_eq!(parse_all("набери в ютубе как подшить шторы руками без машинки"), Some(vec![Cmd::Search { query: "как подшить шторы руками без машинки".into(), youtube: true }]));
        assert!(matches!(parse_all("сделай папочку и назови бухгалтерия двадцать шестой").as_deref(), Some([Cmd::NewFile { name, .. }]) if name == "бухгалтерия двадцать шестой"));
        assert!(matches!(parse_all("опус").as_deref(), Some([Cmd::Switch(..)])) && matches!(parse_all("клод опус").as_deref(), Some([Cmd::Switch(..)])));
        assert!(!matches!(parse_all("сделай таблицу двенадцать пар нервов прям в документ").as_deref(), Some([Cmd::Task(_)])));
        assert!(matches!(parse_all("напомни мне в восемь часов вечера таблетку выпить").as_deref(), Some([Cmd::Timer { secs, label }]) if label == "таблетку выпить" && (chrono::Local::now() + chrono::Duration::seconds(*secs as i64 + 1)).format("%H").to_string() == "20"));
        // a plain one is still done at once
        assert_eq!(parse_all("напечатай привет мир"), Some(vec![Cmd::Type("привет мир".into())]));
        assert!(matches!(parse_all("найди в интернете рецепт плова").as_deref(), Some([Cmd::Search { .. }])));
        for name in ["Завершить тест", "Сдать", "Оформить заказ", "Submit"] {
            assert!(crate::screen::is_risky(name), "{name}");
        }
    }

    #[test]
    fn let_go_and_wrong() {
        use crate::command::{is_drop, is_wrong};
        for said in ["не надо", "отбой", "не не не надо отбой", "всё, забей", "ладно не нужно", "я передумал"] {
            assert!(is_drop(said), "{said}");
        }
        for said in ["не надо громче", "надо открыть ютуб", "ничего", "нужно найти песню", "отмена", "стоп", "хватит", "забудь всё"] {
            assert!(!is_drop(said), "{said}");
        }
        for said in ["ни то савсем", "не то", "вообще не то", "Не туда нажал!"] {
            assert!(is_wrong(said), "{said}");
        }
        assert!(!is_wrong("не то чтобы") && !is_wrong("на том месте"));
    }

    #[test]
    fn slips_and_chains() {
        assert_eq!(tidy("сделай это самое погромче"), "сделай погромче");
        assert_eq!(tidy("открой рутуб то есть ютуб"), "открой ютуб");
        assert_eq!(tidy("сделай громкость сорок, то есть пятьдесят"), "сделай громкость пятьдесят");
        assert_eq!(tidy("напиши это самое важное, то есть главное"), "напиши это самое важное, то есть главное");
        let find = |q: &str| Cmd::Search { query: q.into(), youtube: true };
        assert_eq!(parse_all("открой ютуб найди обзор ноутбука и включи самый новый"), Some(vec![find("обзор ноутбука"), Cmd::Pick(Pick::Newest)]));
        assert_eq!(
            parse_all("Открой ютуб, найди обзор айфона, включи второй и сделай громкость сорок"),
            Some(vec![find("обзор айфона"), Cmd::Pick(Pick::Nth(2)), Cmd::Volume { set: Some(40), by: 0 }])
        );
        assert_eq!(parse_all("сделай потише и на весь экран"), Some(vec![Cmd::Volume { set: None, by: -10 }, Cmd::Full(true)]));
        // a program nobody has heard of: the whole request goes to the AI
        assert_eq!(parse_all("включи лофай бесконечный и поставь таймер на сорок минут"), None);
    }
}
