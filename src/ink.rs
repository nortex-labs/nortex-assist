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
/// and relative. A curve is followed along its way, not by its control points. None: nothing to measure.
pub fn path_box(d: &str) -> Option<(f32, f32, f32, f32)> {
    let s = d.as_bytes();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while *i < s.len() && (s[*i].is_ascii_whitespace() || s[*i] == b',') {
            *i += 1;
        }
    };
    // a number as SVG writes them: "10-5.5" is two, ".5.5" is two, "1e2" is one
    let number = |i: &mut usize| -> Option<f32> {
        skip(i);
        let from = *i;
        if *i < s.len() && (s[*i] == b'-' || s[*i] == b'+') {
            *i += 1;
        }
        let mut dot = false;
        while *i < s.len() && (s[*i].is_ascii_digit() || (s[*i] == b'.' && !dot)) {
            dot |= s[*i] == b'.';
            *i += 1;
        }
        if *i < s.len() && (s[*i] == b'e' || s[*i] == b'E') {
            let sign = matches!(s.get(*i + 1), Some(b'-' | b'+')) as usize;
            if s.get(*i + 1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                *i += 1 + sign;
                while *i < s.len() && s[*i].is_ascii_digit() {
                    *i += 1;
                }
            }
        }
        d.get(from..*i)?.parse().ok()
    };
    // the two flags of an arc may stand without spaces: "a80 80 0 10160 0"
    let flag = |i: &mut usize| -> Option<f32> {
        skip(i);
        let c = *s.get(*i)?;
        *i += 1;
        matches!(c, b'0' | b'1').then_some((c - b'0') as f32)
    };
    let mut b: Option<(f32, f32, f32, f32)> = None;
    let mut add = |x: f32, y: f32| {
        if x.is_finite() && y.is_finite() {
            b = Some(b.map_or((x, y, x, y), |o| (o.0.min(x), o.1.min(y), o.2.max(x), o.3.max(y))));
        }
    };
    let (mut p, mut start) = ((0f32, 0f32), (0f32, 0f32));
    // the last control point, for the smooth curves
    let mut ctrl: Option<(char, (f32, f32))> = None;
    let mut cmd = ' ';
    loop {
        skip(&mut i);
        let Some(&c) = s.get(i) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c as char;
            i += 1;
            if cmd.eq_ignore_ascii_case(&'Z') {
                p = start;
                continue;
            }
        } else if cmd == ' ' || cmd.eq_ignore_ascii_case(&'Z') {
            break;
        }
        let up = cmd.to_ascii_uppercase();
        let (ox, oy) = if cmd.is_ascii_lowercase() { p } else { (0.0, 0.0) };
        let need = match up {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'S' | 'Q' => 4,
            'C' => 6,
            'A' => 7,
            _ => break,
        };
        let v: Option<Vec<f32>> = (0..need).map(|k| if up == 'A' && (k == 3 || k == 4) { flag(&mut i) } else { number(&mut i) }).collect();
        let Some(v) = v else { break };
        let at = |k: usize| (ox + v[k], oy + v[k + 1]);
        let mirror = |kind: &str| ctrl.filter(|c| kind.contains(c.0)).map_or(p, |c| (2.0 * p.0 - c.1 .0, 2.0 * p.1 - c.1 .1));
        let mut next_ctrl = None;
        let cubic = |a: (f32, f32), c1: (f32, f32), c2: (f32, f32), e: (f32, f32), add: &mut dyn FnMut(f32, f32)| {
            for n in 0..=16 {
                let t = n as f32 / 16.0;
                let u = 1.0 - t;
                let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                add(k[0] * a.0 + k[1] * c1.0 + k[2] * c2.0 + k[3] * e.0, k[0] * a.1 + k[1] * c1.1 + k[2] * c2.1 + k[3] * e.1);
            }
        };
        let end = match up {
            'H' => (ox + v[0], p.1),
            'V' => (p.0, oy + v[0]),
            'C' | 'S' => {
                let (c1, c2, e) = if up == 'C' { (at(0), at(2), at(4)) } else { (mirror("CS"), at(0), at(2)) };
                cubic(p, c1, c2, e, &mut add);
                next_ctrl = Some((up, c2));
                e
            }
            'Q' | 'T' => {
                let (q, e) = if up == 'Q' { (at(0), at(2)) } else { (mirror("QT"), at(0)) };
                let third = |a: (f32, f32)| (a.0 + (q.0 - a.0) * 2.0 / 3.0, a.1 + (q.1 - a.1) * 2.0 / 3.0);
                cubic(p, third(p), third(e), e, &mut add);
                next_ctrl = Some((up, q));
                e
            }
            'A' => {
                let e = at(5);
                arc(p, (v[0], v[1]), v[2], v[3] > 0.5, v[4] > 0.5, e, &mut add);
                e
            }
            _ => at(0),
        };
        if up == 'M' {
            start = end;
            // more pairs after M are lines
            cmd = if cmd == 'm' { 'l' } else { 'L' };
        } else {
            add(p.0, p.1);
        }
        add(end.0, end.1);
        p = end;
        ctrl = next_ctrl;
    }
    b
}

/// The points along an SVG arc (the formulas of the SVG standard, appendix B.2.4).
fn arc(a: (f32, f32), r: (f32, f32), turn: f32, large: bool, sweep: bool, e: (f32, f32), add: &mut dyn FnMut(f32, f32)) {
    let (mut rx, mut ry) = (r.0.abs(), r.1.abs());
    if rx < 0.01 || ry < 0.01 {
        return;
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    let (hx, hy) = ((a.0 - e.0) / 2.0, (a.1 - e.1) / 2.0);
    let (x, y) = (cos * hx + sin * hy, -sin * hx + cos * hy);
    let over = (x * x) / (rx * rx) + (y * y) / (ry * ry);
    if over > 1.0 {
        rx *= over.sqrt();
        ry *= over.sqrt();
    }
    let below = rx * rx * y * y + ry * ry * x * x;
    if below <= f32::EPSILON {
        return;
    }
    let k = ((rx * rx * ry * ry - below) / below).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx1, cy1) = (k * rx * y / ry, -k * ry * x / rx);
    let c = (cos * cx1 - sin * cy1 + (a.0 + e.0) / 2.0, sin * cx1 + cos * cy1 + (a.1 + e.1) / 2.0);
    let from = ((y - cy1) / ry).atan2((x - cx1) / rx);
    let mut by = ((-y - cy1) / ry).atan2((-x - cx1) / rx) - from;
    let full = 2.0 * std::f32::consts::PI;
    if sweep && by < 0.0 {
        by += full;
    } else if !sweep && by > 0.0 {
        by -= full;
    }
    for n in 0..=24 {
        let t = from + by * n as f32 / 24.0;
        add(c.0 + rx * t.cos() * cos - ry * t.sin() * sin, c.1 + rx * t.cos() * sin + ry * t.sin() * cos);
    }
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

/// The hint by a ring is written with Segoe Print, which is wide.
const HINT_WIDTH: f32 = 0.66;

/// Where a drawing's cross stands (its left top corner, physical pixels), `side` pixels big. Every
/// drawing has one, whatever the AI drew: by its top right corner, or right after a ring's words;
/// nothing to measure or all of it off the screen: in the screen's top right corner.
pub fn cross_at(d: &Drawing, area: &Area, side: i32) -> (i32, i32) {
    let (right, bottom) = (area.x + area.w as i32, area.y + area.h as i32);
    let fit = |x: i32, y: i32| (x.clamp(area.x + 4, (right - side - 4).max(area.x + 4)), y.clamp(area.y + 4, (bottom - side - 4).max(area.y + 4)));
    let k = area.h as f32 / 1000.0;
    if let Some(l) = d.labels.first().filter(|_| d.mark) {
        let x = l.x + l.text.chars().count() as f32 * l.size * HINT_WIDTH + 22.0;
        let y = l.y + l.size * 0.75;
        return fit(area.x + (x * k) as i32, area.y + (y * k) as i32 - side / 2);
    }
    match drawing_box(d, area) {
        Some(b) if b.2 > area.x && b.0 < right && b.3 > area.y && b.1 < bottom => fit(b.2 + 6, b.1 - side - 6),
        _ => fit(right, area.y),
    }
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
        let width = hint.trim().chars().count() as f32 * size * HINT_WIDTH;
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
        assert_eq!(path_box(""), None);
        let near = |d: &str, want: (f32, f32, f32, f32)| {
            let b = path_box(d).unwrap();
            assert!([(b.0, want.0), (b.1, want.1), (b.2, want.2), (b.3, want.3)].iter().all(|(a, w)| (a - w).abs() < 2.0), "{d}: {b:?}");
        };
        // arcs by their way, not by their ends: half a circle, a whole one, its flags without spaces
        near("M100,100 A50,50 0 1,1 200,100", (100.0, 50.0, 200.0, 100.0));
        near("M 400 300 A 80 80 0 1 0 560 300 A 80 80 0 1 0 400 300", (400.0, 220.0, 560.0, 380.0));
        near("M400 300a80 80 0 10160 0a80 80 0 10-160 0", (400.0, 220.0, 560.0, 380.0));
        // a curve does not reach its control point
        near("M 0 100 Q 50 0 100 100", (0.0, 50.0, 100.0, 100.0));
        near("M +100 +120 L 1e2 3E2", (100.0, 120.0, 100.0, 300.0));
    }

    #[test]
    fn every_drawing_has_a_cross_on_the_screen() {
        let area = Area { x: -1920, y: 0, w: 1920, h: 1200 };
        let side = 38;
        let paths = [
            "M 100 100 L 300 300", "M 5 5 H 1360 V 760 H 5 Z", "M 1200 5 H 1364 V 80 H 1200 Z", "M 1400 -80 L 1700 -20", "M -500 -500 L -400 -400", "M 9999 9999 L 99999 99999",
            "M", "M 10", "m 0 0", "M 400 300 A 80 80 0 1 0 560 300", "A", "M 0 0 A 0 0 0 0 0 0 0", "M 1e30 1e30 L 1e38 1e38", "",
        ];
        for d in paths {
            let shape = Shape { d: d.into(), color: ACCENT.into(), width: 5.0, fill: false, view: (1366.0, 854.0) };
            let (x, y) = cross_at(&Drawing { shapes: vec![shape], labels: vec![], mark: false }, &area, side);
            assert!(x >= area.x && x + side <= area.x + 1920 && y >= 0 && y + side <= 1200, "{d}: {x} {y}");
        }
        assert_eq!(cross_at(&Drawing::default(), &area, side), (-side - 4, 4));
        for at in [(5.0, 5.0), (1590.0, 5.0), (5.0, 995.0), (1590.0, 995.0), (800.0, 500.0)] {
            for hint in ["Здесь", "Сначала Настройки, потом Язык и регион", ""] {
                let (x, y) = cross_at(&mark(&area, at, hint), &area, side);
                assert!(x >= area.x && x + side <= area.x + 1920 && y >= 0 && y + side <= 1200, "{at:?} {hint}: {x} {y}");
            }
        }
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
