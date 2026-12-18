//! Drawings over every window: marks ("где тут язык" → a ring around the place), shapes and
//! words the AI draws on request. Everything lies on a canvas 1000 units high, as wide as the
//! screen's proportions say (16:9 → 1778 × 1000), as SVG paths.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// SVG path commands on the canvas
    pub d: String,
    pub color: String,
    pub width: f32,
    pub fill: bool,
    /// the size of the picture the path was drawn on (the canvas, or the screenshot the AI saw);
    /// it is stretched over the whole screen
    pub view: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color: String,
    pub size: f32,
}

/// One thing drawn on request, removed as a whole ("убери последнее").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    pub shapes: Vec<Shape>,
    pub labels: Vec<Label>,
    /// a mark for a place: goes away on its own
    pub mark: bool,
}

/// The screen (physical pixels) and its canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    pub fn canvas_width(&self) -> f32 {
        (1000.0 * self.w as f32 / self.h.max(1) as f32).round()
    }

    /// A point of the screen on the canvas.
    pub fn to_canvas(&self, x: i32, y: i32) -> (f32, f32) {
        let k = 1000.0 / self.h.max(1) as f32;
        ((x - self.x) as f32 * k, (y - self.y) as f32 * k)
    }
}

pub const ACCENT: &str = "#7c5cff";

/// The box (left, top, right, bottom) of an SVG path in its own units: M L H V C S Q T A Z, absolute
/// and relative. None: nothing to measure.
pub fn path_box(d: &str) -> Option<(f32, f32, f32, f32)> {
    // the path split into letters and numbers ("M10-5.5" → M, 10, -5.5)
    let mut tokens: Vec<String> = Vec::new();
    let mut num = String::new();
    for c in d.chars() {
        let starts_new = c == '-' && !num.is_empty() && !num.ends_with('e');
        if c.is_ascii_alphabetic() && c != 'e' {
            if !num.is_empty() {
                tokens.push(std::mem::take(&mut num));
            }
            tokens.push(c.to_string());
        } else if c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' {
            if starts_new || (c == '.' && num.contains('.') && !num.contains('e')) {
                tokens.push(std::mem::take(&mut num));
            }
            num.push(c);
        } else if !num.is_empty() {
            tokens.push(std::mem::take(&mut num));
        }
    }
    if !num.is_empty() {
        tokens.push(num);
    }
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut b: Option<(f32, f32, f32, f32)> = None;
    let add = |x: f32, y: f32, b: &mut Option<(f32, f32, f32, f32)>| {
        *b = Some(b.map_or((x, y, x, y), |o| (o.0.min(x), o.1.min(y), o.2.max(x), o.3.max(y))));
    };
    let mut cmd = 'M';
    let mut i = 0;
    let n = |i: usize| -> Option<f32> { tokens.get(i)?.parse().ok() };
    while i < tokens.len() {
        if let Some(c) = tokens[i].chars().next().filter(|c| c.is_ascii_alphabetic()) {
            cmd = c;
            i += 1;
            if c == 'Z' || c == 'z' {
                (x, y) = (sx, sy);
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let take = match cmd.to_ascii_uppercase() {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'S' | 'Q' => 4,
            'C' => 6,
            'A' => 7,
            _ => return b,
        };
        let vals: Option<Vec<f32>> = (0..take).map(|k| n(i + k)).collect();
        let Some(v) = vals else { break };
        i += take;
        match cmd.to_ascii_uppercase() {
            'H' => x = ox + v[0],
            'V' => y = oy + v[0],
            'A' => (x, y) = (ox + v[5], oy + v[6]),
            _ => {
                // control points count too: a curve stays inside their hull
                for p in v.chunks(2) {
                    add(ox + p[0], oy + p[1], &mut b);
                }
                (x, y) = (ox + v[take - 2], oy + v[take - 1]);
            }
        }
        add(x, y, &mut b);
        if cmd.to_ascii_uppercase() == 'M' {
            (sx, sy) = (x, y);
            // more pairs after M are lines
            cmd = if rel { 'l' } else { 'L' };
        }
    }
    b
}

/// Where a drawing is on the screen (physical pixels): its shapes and words together.
pub fn drawing_box(d: &Drawing, area: &Area) -> Option<(i32, i32, i32, i32)> {
    let mut b: Option<(f32, f32, f32, f32)> = None;
    let mut add = |l: f32, t: f32, r: f32, bt: f32| {
        b = Some(b.map_or((l, t, r, bt), |o| (o.0.min(l), o.1.min(t), o.2.max(r), o.3.max(bt))));
    };
    for s in &d.shapes {
        if let Some((l, t, r, bt)) = path_box(&s.d) {
            let (kx, ky) = (area.w as f32 / s.view.0.max(1.0), area.h as f32 / s.view.1.max(1.0));
            add(l * kx, t * ky, r * kx, bt * ky);
        }
    }
    let k = area.h as f32 / 1000.0;
    for t in &d.labels {
        let w = t.text.chars().count() as f32 * t.size * 0.55;
        add(t.x * k, (t.y - t.size) * k, (t.x + w) * k, (t.y + t.size * 0.3) * k);
    }
    b.map(|(l, t, r, bt)| (area.x + l as i32, area.y + t as i32, area.x + r as i32, area.y + bt as i32))
}

/// The height of the mascot by a drawing, with a little air, in canvas units.
const GUIDE: f32 = 52.0;

/// A loop as a hand draws it: not quite round, its end past its beginning.
fn hand_loop(c: (f32, f32), r: (f32, f32), start: f32, phase: f32) -> String {
    let n = 22;
    let at = |i: i32| {
        let t = i as f32 / n as f32;
        let a = start + t * 400f32.to_radians();
        let k = 0.95 + 0.09 * t + 0.035 * (a * 2.0 + phase).sin();
        (c.0 + r.0 * k * a.cos(), c.1 + r.1 * k * a.sin())
    };
    let first = at(0);
    let mut d = format!("M {:.1} {:.1}", first.0, first.1);
    for i in 1..n {
        let (p, q) = (at(i), at(i + 1));
        d += &format!(" Q {:.1} {:.1} {:.1} {:.1}", p.0, p.1, (p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
    }
    d
}

/// A marker's double ring around the place, an arrow to it from the side with more room, and the
/// hint by the arrow (the mascot stands left of it, see `guide`).
pub fn mark(area: &Area, at: (f32, f32), hint: &str) -> Drawing {
    let (x, y) = at;
    let (rx, ry) = (40.0, 31.0);
    let w = area.canvas_width();
    let sx = if x > w / 2.0 { -1.0 } else { 1.0 };
    let sy = if y > 500.0 { -1.0 } else { 1.0 };
    let (tx, ty) = (x + sx * (rx + 10.0) * 0.75, y + sy * (ry + 10.0) * 0.75);
    let (fx, fy) = (tx + sx * 84.0, ty + sy * 72.0);
    // the shaft is a little bent
    let (mx, my) = ((fx + tx) / 2.0 + sx * 20.0, (fy + ty) / 2.0 - sy * 10.0);
    let shaft = format!("M {fx:.1} {fy:.1} Q {mx:.1} {my:.1} {tx:.1} {ty:.1}");
    // the head: two short strokes back from the tip, along the bend
    let len = ((tx - mx).powi(2) + (ty - my).powi(2)).sqrt().max(1.0);
    let (ux, uy) = ((mx - tx) / len, (my - ty) / len);
    let (c, s) = (0.55f32.cos(), 0.55f32.sin());
    let h1 = (tx + 22.0 * (ux * c - uy * s), ty + 22.0 * (ux * s + uy * c));
    let h2 = (tx + 19.0 * (ux * c + uy * s), ty + 19.0 * (-ux * s + uy * c));
    let head = format!("M {:.1} {:.1} L {tx:.1} {ty:.1} L {:.1} {:.1}", h1.0, h1.1, h2.0, h2.1);
    let mut labels = Vec::new();
    if !hint.trim().is_empty() {
        let size = 21.0;
        // Segoe Print is wide
        let width = hint.trim().chars().count() as f32 * size * 0.66;
        let lx = if sx < 0.0 { fx - width } else { fx + GUIDE };
        let ly = if sy < 0.0 { fy - size * 1.8 - 8.0 } else { fy + 10.0 };
        labels.push(Label { x: lx.clamp(GUIDE + 16.0, (w - width - 24.0).max(GUIDE + 16.0)), y: ly.clamp(GUIDE, 940.0), text: hint.trim().into(), color: "#ffffff".into(), size });
    }
    let shape = |d: String, width: f32| Shape { d, color: ACCENT.into(), width, fill: false, view: (w, 1000.0) };
    let rings = [hand_loop(at, (rx, ry), -2.6, 0.4), hand_loop(at, (rx * 1.07, ry * 1.1), -2.2, 2.1)];
    let [first, second] = rings;
    Drawing { shapes: vec![shape(first, 5.0), shape(second, 2.6), shape(shaft, 4.5), shape(head, 4.5)], labels, mark: true }
}

/// Where the mascot stands by a drawing: its left bottom corner on the canvas. By the words of a
/// mark, otherwise at the drawing's left bottom corner. None: no room for it on the screen.
pub fn guide(d: &Drawing, area: &Area) -> Option<(f32, f32)> {
    if let Some(l) = d.labels.first().filter(|_| d.mark) {
        return Some((l.x - 10.0 - GUIDE, l.y + l.size * 1.8));
    }
    let b = drawing_box(d, area)?;
    let ((l, _), (_, bottom)) = (area.to_canvas(b.0, b.1), area.to_canvas(b.2, b.3));
    (l - GUIDE > 4.0).then_some((l - GUIDE - 4.0, bottom.clamp(GUIDE, 990.0)))
}

/// `iw` × `ih`: the screenshot as sent; the AI answers in its pixels, exactly what it sees.
pub fn draw_prompt(said: &str, iw: u32, ih: u32) -> String {
    format!(
        "На снимке экран компьютера, снимок {iw}×{ih} пикселей. Голосом попросили нарисовать поверх экрана: «{said}».\n\
         Координаты — в пикселях этого снимка: x от 0 до {iw}, y от 0 до {ih}, (0,0) — левый верхний угол. \
         Рисунок ляжет поверх экрана ровно там, где эти пиксели на снимке. Если нужно обвести или подчеркнуть что-то, \
         сначала точно найди на снимке границы этого места (левый, правый, верхний, нижний край) и рисуй по ним с запасом 6–10 пикселей.\n\
         Ответь только JSON: {{\"shapes\":[{{\"d\":\"M 100 100 L 300 300\",\"color\":\"#ff3b30\",\"width\":6,\"fill\":false}}],\n\
         \"texts\":[{{\"x\":100,\"y\":80,\"text\":\"…\",\"color\":\"#ff3b30\",\"size\":28}}],\"say\":\"что нарисовал, 2–5 слов\"}}\n\
         d — команды SVG path (M L H V C Q A Z) в координатах холста. Рисуй крупно и аккуратно, цвета — как просили \
         (иначе #7c5cff). Если просят обвести или показать что-то на экране — рисуй точно поверх этого места. \
         fill: true — залить фигуру. Не больше 30 фигур."
    )
}

fn number(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32).or_else(|| v.as_str()?.trim().parse().ok())
}

fn color(v: &Value) -> String {
    let c = v.as_str().unwrap_or("").trim();
    let ok = c.starts_with('#') && matches!(c.len(), 4 | 7 | 9) && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    if ok {
        c.to_string()
    } else {
        crate::memory::color_of(c).map(String::from).unwrap_or_else(|| ACCENT.into())
    }
}

/// Only what Slint's path reader takes: letters of SVG path commands, numbers, spaces, commas.
fn clean_path(d: &str) -> Option<String> {
    let ok = d.chars().all(|c| "MmLlHhVvCcSsQqTtAaZz0123456789.-+eE, \n".contains(c));
    let d = d.replace('\n', " ");
    (ok && d.trim_start().starts_with(['M', 'm']) && d.len() < 8000).then_some(d)
}

/// The AI's drawing, and what it says it drew.
pub fn from_ai(reply: &str, view: (f32, f32)) -> Option<(Drawing, String)> {
    // the words lie on the 1000-high canvas
    let k = 1000.0 / view.1.max(1.0);
    let json = reply.get(reply.find('{')?..)?;
    let v: Value = serde_json::Deserializer::from_str(json).into_iter().next()?.ok()?;
    let shapes: Vec<Shape> = v["shapes"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(30)
                .filter_map(|s| {
                    Some(Shape {
                        d: clean_path(s["d"].as_str()?)?,
                        color: color(&s["color"]),
                        width: number(&s["width"]).unwrap_or(5.0).clamp(1.0, 40.0),
                        fill: s["fill"].as_bool().unwrap_or(false),
                        view,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let labels: Vec<Label> = v["texts"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(10)
                .filter_map(|t| {
                    let text = t["text"].as_str()?.trim();
                    (!text.is_empty()).then(|| Label {
                        x: number(&t["x"]).unwrap_or(100.0) * k,
                        y: number(&t["y"]).unwrap_or(100.0) * k,
                        text: text.chars().take(120).collect(),
                        color: color(&t["color"]),
                        size: (number(&t["size"]).unwrap_or(28.0) * k).clamp(12.0, 160.0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if shapes.is_empty() && labels.is_empty() {
        return None;
    }
    let say = v["say"].as_str().unwrap_or("Нарисовал").trim().to_string();
    Some((Drawing { shapes, labels, mark: false }, say))
}

/// "Где тут …": which of the window's elements it is, with a hint for the user.
/// A question about the screen that wants a place shown: "где кнопка…", "куда нажать…",
/// "как найти настройки", "какую кнопку нажать". Anything else is answered as before.
pub fn is_where(text: &str) -> bool {
    let t = crate::command::normalize(text);
    let first = t.split(' ').next().unwrap_or("");
    let has = |l: &[&str]| l.iter().any(|w| t.contains(w));
    ["где", "куда", "откуда"].contains(&first)
        || has(&[
            "где тут", "где здесь", "где находится", "где кнопка", "куда нажать", "куда жать", "куда кликнуть", "куда тыкать", "на что нажать", "что нажать",
            "какую кнопку", "как найти", "как открыть", "покажи где", "в каком месте", "где мне", "куда мне",
        ])
}

pub fn point_prompt(listing: &str, said: &str) -> String {
    format!(
        "Элементы открытого окна (номер, тип, название):\n{listing}\n\nГолосом (с ошибками распознавания) спросили: «{said}». \
         Пользователь хочет, чтобы ему показали, куда нажать. Ответь только JSON {{\"n\": номер, \"hint\": \"подсказка\"}}: \
         n — элемент, который нажать первым (0 — подходящего нет); hint — 2–8 слов по-русски, что там и что дальше \
         («Язык — здесь», «Сначала Настройки, потом Язык»)."
    )
}

pub fn point_vision_prompt(said: &str) -> String {
    format!(
        "На снимке экран компьютера. Голосом спросили: «{said}». Пользователь хочет, чтобы ему показали, куда нажать. \
         Ответь только JSON {{\"x\": число, \"y\": число, \"hint\": \"подсказка\"}} — центр нужного места в долях экрана \
         снимка от 0 до 1000 (0,0 — левый верхний угол) и 2–8 слов по-русски, что там и что дальше; или \
         {{\"none\": true, \"hint\": \"где это обычно искать\"}}, если на экране этого нет."
    )
}

/// {"n": 3, "hint": "…"} or {"x":…, "y":…, "hint": "…"} or {"none": true, "hint": "…"}.
pub fn point_reply(reply: &str) -> (Option<usize>, Option<(f32, f32)>, String) {
    let Some(v) = reply.get(reply.find('{').unwrap_or(0)..).and_then(|j| serde_json::Deserializer::from_str(j).into_iter::<Value>().next()?.ok()) else {
        return (None, None, String::new());
    };
    let hint = v["hint"].as_str().unwrap_or("").trim().to_string();
    let n = number(&v["n"]).filter(|n| *n >= 1.0).map(|n| n as usize);
    let at = match (number(&v["x"]), number(&v["y"])) {
        (Some(x), Some(y)) if (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y) => Some((x, y)),
        _ => None,
    };
    (n, at, hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_questions() {
        for q in ["Где тут кнопка сохранить?", "куда нажать чтобы выйти", "как найти настройки звука", "Какую кнопку нажать?", "где ошибка"] {
            assert!(is_where(q), "{q}");
        }
        for q in ["реши задачу", "что тут написано", "переведи", "объясни ошибку"] {
            assert!(!is_where(q), "{q}");
        }
    }

    #[test]
    fn boxes_of_paths() {
        assert_eq!(path_box("M 388 549 H 688 Q 694 549 694 555 V 576 Z"), Some((388.0, 549.0, 694.0, 576.0)));
        assert_eq!(path_box("m10 10l5-5h10v20"), Some((10.0, 5.0, 25.0, 25.0)));
        assert_eq!(path_box("M100,100 A50,50 0 1,1 200,100"), Some((100.0, 100.0, 200.0, 100.0)));
        assert_eq!(path_box(""), None);
    }

    #[test]
    fn marks_and_replies() {
        let area = Area { x: 0, y: 0, w: 1920, h: 1080 };
        assert_eq!(area.canvas_width(), 1778.0);
        let (x, y) = area.to_canvas(960, 540);
        assert!((x - 888.9).abs() < 1.0 && (y - 500.0).abs() < 1.0);
        let m = mark(&area, (1500.0, 100.0), "Язык — здесь");
        assert_eq!(m.shapes.len(), 4);
        let g = guide(&m, &area).unwrap();
        assert!(g.0 >= 0.0 && g.0 < m.labels[0].x && g.1 >= 40.0);
        assert!(m.labels[0].x + 12.0 * 22.0 * 0.55 <= 1778.0);
        let (d, say) = from_ai(r##"```json
{"shapes":[{"d":"M 10 10 L 100 100","color":"red","width":"8"},{"d":"rm -rf"}],"texts":[{"x":5,"y":5,"text":"Привет"}],"say":"Стрелка"}
```"##, (1778.0, 1000.0))
        .unwrap();
        assert_eq!(d.shapes.len(), 1);
        assert_eq!(d.shapes[0].color, "#ff3b30");
        assert_eq!(d.shapes[0].width, 8.0);
        assert_eq!(d.labels[0].text, "Привет");
        assert_eq!(say, "Стрелка");
        assert_eq!(point_reply(r#"{"n": 4, "hint": "Язык — здесь"}"#), (Some(4), None, "Язык — здесь".into()));
        assert_eq!(point_reply(r#"{"n": 0, "x": 500, "y": 20}"#).1, Some((500.0, 20.0)));
        assert_eq!(point_reply(r#"{"none": true, "hint": "В настройках"}"#), (None, None, "В настройках".into()));
    }
}
