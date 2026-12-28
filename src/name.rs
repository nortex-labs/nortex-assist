//! The assistant's name found in recognised words. The recogniser does not know the name and
//! writes what it knows: "Минти, пауза" comes out as "Митя, пауза", "Менти", "Минчик". So the words
//! are compared by how they sound, not by letters; no recordings of the owner's voice are needed.

/// Up to here a word is the name whatever follows it.
const STRONG: f32 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// how far from the name the word sounds
    pub dist: f32,
    /// what was said after it
    pub rest: String,
}

impl Hit {
    /// "Минти", "Менти", "Винти". Not "Митя": that is the name only when a request follows.
    pub fn strong(&self) -> bool {
        self.dist <= STRONG
    }
}

/// Words that may stand before the name.
const BEFORE: [&str; 12] = ["эй", "хей", "слушай", "ну", "а", "окей", "ок", "о", "так", "привет", "и", "алло"];

/// How a word sounds, roughly: unstressed vowels, voiced and soft consonants fall together.
fn sound(word: &str) -> String {
    // the name "Zero" is written as a digit
    let word = if word.trim_matches(|c: char| !c.is_alphanumeric()) == "0" { "зеро" } else { word };
    let mut w: String = word
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            Some(match c {
                'ё' => 'е',
                'а'..='я' => c,
                // an English way to write it: "Minty"
                'a' => 'а', 'b' => 'б', 'c' | 'k' | 'q' => 'к', 'd' => 'д', 'e' => 'е', 'f' => 'ф', 'g' => 'г', 'h' => 'х', 'i' | 'y' | 'j' => 'и', 'l' => 'л',
                'm' => 'м', 'n' => 'н', 'o' => 'о', 'p' => 'п', 'r' => 'р', 's' => 'с', 't' => 'т', 'u' => 'у', 'v' | 'w' => 'в', 'x' => 'к', 'z' => 'з',
                _ => return None,
            })
        })
        .collect();
    for (from, to) in [("ы", "и"), ("э", "е"), ("ия", "и"), ("ья", "и"), ("ей", "и"), ("е", "и"), ("я", "и"), ("й", ""), ("ь", ""), ("ъ", ""), ("ч", "т"), ("д", "т"), ("щ", "ш")] {
        w = w.replace(from, to);
    }
    let mut out = String::new();
    for c in w.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// Letters that are easily taken one for the other cost half.
fn swap(a: char, b: char) -> f32 {
    if a == b {
        return 0.0;
    }
    const ALIKE: [&str; 7] = ["мнв", "пб", "сз", "шж", "кг", "фв", "оа"];
    if ALIKE.iter().any(|g| g.contains(a) && g.contains(b)) { 0.5 } else { 1.0 }
}

fn distance(a: &str, b: &str) -> f32 {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<f32> = (0..=b.len()).map(|j| j as f32).collect();
    for (i, x) in a.chars().enumerate() {
        let mut cur = vec![i as f32 + 1.0];
        for (j, &y) in b.iter().enumerate() {
            cur.push((prev[j + 1] + 1.0).min(cur[j] + 1.0).min(prev[j] + swap(x, y)));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The farthest that still may be the name: a short name must fit closer.
fn limit(name: &str) -> f32 {
    match name.chars().count() {
        0..=3 => 0.5,
        4 => 1.0,
        5..=6 => 1.5,
        _ => 2.0,
    }
}

/// The name at the start of the words ("эй, Минти, …" too), or `anywhere` in them: over the sound of
/// a video the phrase does not begin with the name.
pub fn find(text: &str, name: &str, anywhere: bool) -> Option<Hit> {
    within(text, name, anywhere, 0.0)
}

/// Farther from the name than `find` allows ("Кира" for "Зиро"): enough only when the sound is also
/// like the owner's recordings of it.
pub fn near(text: &str, name: &str, anywhere: bool) -> bool {
    within(text, name, anywhere, if limit(&sound(name)) <= 1.0 { 0.5 } else { 1.0 }).is_some()
}

fn within(text: &str, name: &str, anywhere: bool, more: f32) -> Option<Hit> {
    let want = sound(name);
    if want.is_empty() {
        return None;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut best: Option<Hit> = None;
    for (i, w) in words.iter().enumerate() {
        let s = sound(w);
        let mut d = distance(&s, &want);
        let mut used = 1;
        // the name torn in two: "Мин ти"
        if let Some(next) = words.get(i + 1).filter(|_| (1..=3).contains(&s.chars().count())) {
            let two = distance(&format!("{s}{}", sound(next)), &want);
            if two < d {
                (d, used) = (two, 2);
            }
        }
        if d <= limit(&want) + more && best.as_ref().map_or(true, |b| d < b.dist) {
            let rest = words[i + used..].join(" ");
            let rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric()).to_string();
            best = Some(Hit { dist: d, rest });
        }
        let filler = BEFORE.contains(&w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()));
        if !anywhere && !filler {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_as_the_recogniser_writes_it() {
        // real answers of the recogniser to "Минти, …" in four voices, with noise and from afar
        for t in ["Минти, открой ютуб", "Митя, открой ютуб", "Мити, открой ютуб", "Мития, открой ютуб", "Минтия, открой ютуб", "Менти, открой ютуб", "Мендия, открой ютуб", "Винтей, открой ютуб", "Витя, открой ютуб", "Minty, открой ютуб", "Мин ти, открой ютуб", "Эй, Минти, открой ютуб"] {
            assert_eq!(find(t, "Минти", false).map(|h| h.rest).as_deref(), Some("открой ютуб"), "{t}");
        }
        for t in ["Минти.", "Менти.", "Менчи.", "Ненти."] {
            let h = find(t, "Минти", false).unwrap();
            assert!(h.strong() && h.rest.is_empty(), "{t}");
        }
    }

    #[test]
    fn other_words_are_not_the_name() {
        for t in ["Минута до начала", "Видите ли, вопрос сложный", "Мне надо идти", "Привет, как дела", "Минус два", "Митинг в шесть", "Нельзя так", "Мимо проехали", "Открой ютуб", "Метро закрыто", ""] {
            assert_eq!(find(t, "Минти", false), None, "{t}");
        }
        // like the name, but not enough by itself: only with a request after it
        for t in ["Митя", "Витя пришёл", "Мини юбка"] {
            assert!(!find(t, "Минти", false).unwrap().strong(), "{t}");
        }
    }

    #[test]
    fn in_the_middle_of_a_video() {
        assert_eq!(find("и вот мы приехали Минти, пауза", "Минти", false), None);
        assert_eq!(find("и вот мы приехали Минти, пауза", "Минти", true).unwrap().rest, "пауза");
    }

    #[test]
    fn near_the_name() {
        // real answers of the recogniser to "Зиро" and "Зеро"
        for t in ["Сера.", "Кира который час.", "Ира, открой Рутуб.", "Дера, включи музыку.", "0.", "Zero."] {
            assert!(near(t, "Зиро", false), "{t}");
        }
        assert!(find("0, открой ютуб", "Zero", false).unwrap().strong());
        // a sniff, and other words
        for t in ["", "Shh.", "Ш?", "Ладно.", "Сейчас.", "Понятно.", "Сегодня хорошая погода.", "Да."] {
            assert!(!near(t, "Зиро", false), "{t}");
        }
        // recording the name: another name is not taken for it
        for t in ["Олег.", "Саша.", "Алиса.", "Привет."] {
            assert!(!near(t, "Минти", false), "{t}");
        }
        assert!(near("Минти.", "Минти", false));
    }

    #[test]
    fn another_name() {
        assert!(find("Джарвис, громче", "Джарвис", false).unwrap().strong());
        assert!(find("Жарвис громче", "Джарвис", false).is_some());
        // a short name must fit closely
        assert_eq!(find("Он громче", "Ан", false).map(|h| h.strong()), Some(true));
        assert_eq!(find("Да громче", "Ан", false), None);
    }
}
