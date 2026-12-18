//! Text from a picture with the recogniser built into Windows (Windows.Media.Ocr): no internet,
//! no API key, nothing leaves the computer. It reads the languages installed in Windows.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

/// Recognised lines joined with line breaks. `None`: no recogniser for the Windows languages,
/// or it failed; `Some("")`: there is no text in the picture.
pub fn recognize(w: u32, h: u32, rgba: &[u8]) -> Option<String> {
    match run(w, h, rgba) {
        Ok(t) => Some(t),
        Err(e) => {
            crate::logging::log_err(&format!("ocr: {e}"));
            None
        }
    }
}

/// Every installed recogniser language reads the picture, the cleanest result wins: an English
/// recogniser turns Russian into "3aaaHb,1e", the Russian one may spoil English.
fn run(w: u32, h: u32, rgba: &[u8]) -> windows::core::Result<String> {
    let bitmap = to_bitmap(w, h, rgba)?;
    let mut best: Option<(i32, String)> = None;
    let langs = OcrEngine::AvailableRecognizerLanguages()?;
    for lang in &langs {
        let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) else { continue };
        let text = read(&engine, &bitmap)?;
        let s = score(&text);
        if best.as_ref().map_or(true, |(b, _)| s > *b) {
            best = Some((s, text));
        }
    }
    match best {
        Some((_, t)) => Ok(t),
        None => read(&OcrEngine::TryCreateFromUserProfileLanguages()?, &bitmap),
    }
}

/// A recognised line and where it is, in the pixels of the picture given.
#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// left, top, right, bottom of the whole line
    pub rect: (i32, i32, i32, i32),
    /// the first word: a radio button's circle is just left of it
    pub first: (i32, i32, i32, i32),
}

/// The lines of text with their places, read by the best recogniser for them.
pub fn lines(w: u32, h: u32, rgba: &[u8]) -> Vec<Line> {
    (|| -> windows::core::Result<Vec<Line>> {
        let max = OcrEngine::MaxImageDimension()?;
        let (nw, ..) = fit(w, h, rgba, max);
        let k = nw as f32 / w as f32;
        let bitmap = to_bitmap(w, h, rgba)?;
        let mut best: Option<(i32, Vec<Line>)> = None;
        let mut engines = Vec::new();
        for lang in &OcrEngine::AvailableRecognizerLanguages()? {
            if let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang) {
                engines.push(e);
            }
        }
        if engines.is_empty() {
            engines.push(OcrEngine::TryCreateFromUserProfileLanguages()?);
        }
        for engine in engines {
            let result = engine.RecognizeAsync(&bitmap)?.get()?;
            let mut out = Vec::new();
            for line in result.Lines()? {
                let mut rect: Option<(i32, i32, i32, i32)> = None;
                let mut first = None;
                for word in line.Words()? {
                    let r = word.BoundingRect()?;
                    let wr = ((r.X / k) as i32, (r.Y / k) as i32, ((r.X + r.Width) / k) as i32, ((r.Y + r.Height) / k) as i32);
                    first.get_or_insert(wr);
                    rect = Some(rect.map_or(wr, |a| (a.0.min(wr.0), a.1.min(wr.1), a.2.max(wr.2), a.3.max(wr.3))));
                }
                if let (Some(rect), Some(first)) = (rect, first) {
                    out.push(Line { text: fix_line(&line.Text()?.to_string_lossy()), rect, first });
                }
            }
            let sc = score(&out.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"));
            if best.as_ref().map_or(true, |(b, _)| sc > *b) {
                best = Some((sc, out));
            }
        }
        Ok(best.map(|b| b.1).unwrap_or_default())
    })()
    .unwrap_or_else(|e| {
        crate::logging::log_err(&format!("ocr lines: {e}"));
        Vec::new()
    })
}

fn read(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> windows::core::Result<String> {
    let result = engine.RecognizeAsync(bitmap)?.get()?;
    let mut out = Vec::new();
    for line in result.Lines()? {
        out.push(fix_line(&line.Text()?.to_string_lossy()));
    }
    Ok(out.join("\n").trim().to_string())
}

/// Russian letters that look like Latin ones, and their Latin twins.
const TWINS: [(char, char); 18] = [
    ('А', 'A'), ('В', 'B'), ('С', 'C'), ('Е', 'E'), ('Н', 'H'), ('К', 'K'), ('М', 'M'), ('О', 'O'), ('Р', 'P'),
    ('Т', 'T'), ('Х', 'X'), ('а', 'a'), ('с', 'c'), ('е', 'e'), ('о', 'o'), ('р', 'p'), ('х', 'x'), ('у', 'y'),
];

fn latin_twin(c: char) -> char {
    TWINS.iter().find(|(r, _)| *r == c).map_or(c, |(_, l)| *l)
}

fn is_cyr(c: char) -> bool {
    matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')
}

/// The Russian recogniser reads lone Latin letters as Russian ones ("А) 5", "х2") and the digit 3
/// as "З": such tokens are put right by the words around them.
fn fix_line(line: &str) -> String {
    let words: Vec<&str> = line.split(' ').collect();
    let core = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    let latin = words.iter().filter(|w| { let c = core(w); c.chars().count() > 1 && c.chars().all(|c| c.is_ascii_alphabetic()) }).count();
    let cyr = words.iter().filter(|w| { let c = core(w); c.chars().count() > 1 && c.chars().all(is_cyr) }).count();
    words
        .iter()
        .map(|w| {
            let c = core(w);
            let n = c.chars().count();
            if c == "З" || c == "з" {
                return w.replacen(c.as_str(), "3", 1);
            }
            let has_digit = c.chars().any(|ch| ch.is_ascii_digit());
            // "х2", "4х": a letter in a formula is Latin; a lone letter in an English line too
            if (has_digit && n <= 6) || (n == 1 && latin > cyr) {
                return w.chars().map(latin_twin).collect();
            }
            w.to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words made of letters of one alphabet count for, words mixing alphabets with digits or
/// odd marks inside count against.
fn score(text: &str) -> i32 {
    let mut s = 0;
    for word in text.split_whitespace() {
        let w = word.trim_matches(|c: char| !c.is_alphanumeric());
        if w.chars().count() < 2 {
            continue;
        }
        let latin = w.chars().all(|c| c.is_ascii_alphabetic());
        let cyr = w.chars().all(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'));
        let other = w.chars().all(|c| c.is_alphabetic());
        let number = w.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',');
        // "ypaBHeHme": a capital after a small letter is a misread word
        let chars: Vec<char> = w.chars().collect();
        let jumpy = chars.windows(2).any(|p| p[0].is_lowercase() && p[1].is_uppercase());
        if jumpy {
            s -= 2;
        } else if latin || cyr || number {
            s += 2;
        } else if other {
            s += 1;
        } else {
            s -= 2;
        }
    }
    s
}

fn to_bitmap(w: u32, h: u32, rgba: &[u8]) -> windows::core::Result<SoftwareBitmap> {
    // the recogniser has a size limit; a bigger picture is scaled down first
    let max = OcrEngine::MaxImageDimension()?;
    let (w, h, px) = fit(w, h, rgba, max);
    // BGRA is what the recogniser takes
    let mut bgra = px;
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let buffer = writer.DetachBuffer()?;
    SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w as i32, h as i32)
}

#[cfg(test)]
mod tests {
    use super::{fix_line, score};

    #[test]
    fn lookalike_letters_are_put_right() {
        assert_eq!(fix_line("Задание З. Решите уравнение х2 - 4х"), "Задание 3. Решите уравнение x2 - 4x");
        assert_eq!(fix_line("Choose the correct answer. А) 5 and -1 В) 4 and 1"), "Choose the correct answer. A) 5 and -1 B) 4 and 1");
        assert_eq!(fix_line("Ответ: а) Канберра"), "Ответ: а) Канберра");
    }

    #[test]
    fn clean_text_scores_higher() {
        assert!(score("Задание 3. Решите уравнение") > score("3aaaHb,1e 3. Pei-IJVlTe ypaBHeHme"));
        assert!(score("Choose the correct answer") > score("Сhооsе thе соrrесt аnswеr"));
    }
}

/// Too big for the recogniser: scaled down; a small area: scaled up twice, small letters are read better.
fn fit(w: u32, h: u32, rgba: &[u8], max: u32) -> (u32, u32, Vec<u8>) {
    let side = w.max(h);
    let k = if max > 0 && side > max {
        max as f32 / side as f32
    } else if side < 900 {
        if max > 0 { (max as f32 / side as f32).min(2.0) } else { 2.0 }
    } else {
        return (w, h, rgba.to_vec());
    };
    let (nw, nh) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
    match image::RgbaImage::from_raw(w, h, rgba.to_vec()) {
        Some(img) => (nw, nh, image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle).into_raw()),
        None => (w, h, rgba.to_vec()),
    }
}
