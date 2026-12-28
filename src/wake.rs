//! Waiting for the assistant's name, entirely on this computer: the sound is cut into phrases by
//! loudness, and a short phrase is compared (MFCC features + time warping) with the owner's own
//! recordings of the name. Nothing is sent anywhere until the name is heard. It is a filter, not a
//! lock: a similar voice or a recording can pass.

use crate::voice::RATE;
use serde::{Deserialize, Serialize};

/// How many times the name is recorded.
pub const SAMPLES: usize = 5;

const FRAME: usize = (RATE / 50) as usize; // 20 ms, for loudness
const WIN: usize = 400; // 25 ms
const HOP: usize = 160; // 10 ms
const FFT: usize = 512;
const MELS: usize = 26;
const CEPS: usize = 12;
/// Half a second of the room before the voice: with less the recogniser loses the first word (the
/// name: 54 of 60 phrases with 0.2 s, 56 with 0.5 s).
const PREROLL: usize = RATE as usize / 2;
/// Looser than the stored limit: live measurements of the owner's name went up to 1.05 of it,
/// other phrases started at 1.6.
const SLACK: f32 = 1.2;

pub type Features = Vec<[f32; CEPS]>;

#[derive(Serialize, Deserialize, Clone)]
pub struct Profile {
    pub name: String,
    templates: Vec<Vec<[f32; CEPS]>>,
    threshold: f32,
    /// the name as heard in daily use (other rooms, distance, a cold): the newest few
    #[serde(default)]
    learned: Vec<Vec<[f32; CEPS]>>,
}

impl Profile {
    /// From the recordings of the name. The allowed difference comes from how much they differ
    /// from each other.
    pub fn new(name: String, templates: Vec<Features>) -> Profile {
        // a recording of something else (a cough, half of the word) is unlike most of the others: left out
        let like = |a: &Features| templates.iter().filter(|b| distance(a, b) < f32::MAX).count();
        let good: Vec<Features> = templates.iter().filter(|t| like(t) * 2 > templates.len()).cloned().collect();
        let templates = if good.len() < 2 { templates } else { good };
        let worst = templates
            .iter()
            .enumerate()
            .map(|(i, a)| templates.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| distance(a, b)).fold(f32::MAX, f32::min))
            .filter(|d| *d < f32::MAX)
            .fold(0.0, f32::max);
        Profile { name, templates, threshold: worst * 1.2, learned: Vec::new() }
    }

    /// (the closest recording's difference, the allowed one)
    pub fn score(&self, sound: &[i16]) -> (f32, f32) {
        let (d, _) = self.find(sound);
        (d, self.threshold * SLACK)
    }

    /// The name at the start of the phrase, maybe with the request right after it ("Минти, открой…"):
    /// (difference, where the name ends in samples).
    pub fn find(&self, sound: &[i16]) -> (f32, usize) {
        let mut best = (f32::MAX, sound.len());
        // a sniff is as close to a short name as the name itself
        if !has_voice(sound) {
            return best;
        }
        let (raw, first) = voiced_frames(sound);
        for t in self.templates.iter().chain(&self.learned) {
            let l = t.len();
            let (lo, hi) = (l * 7 / 10, (l * 14 / 10).min(raw.len()));
            let mut k = lo.max(15);
            while k <= hi {
                let d = distance(&normalized(&raw[..k]), t);
                if d < best.0 {
                    best = (d, ((first + k) * HOP + WIN).min(sound.len()));
                }
                k += 2;
            }
        }
        best
    }

    /// Remember how the name sounded when it was barely recognised but the request after it was real.
    pub fn learn(&mut self, f: Features) {
        if (20..=200).contains(&f.len()) {
            if self.learned.len() >= 5 {
                self.learned.remove(0);
            }
            self.learned.push(f);
        }
    }

    #[allow(dead_code)]
    pub fn matches(&self, sound: &[i16]) -> bool {
        let (d, max) = self.score(sound);
        d <= max
    }

    pub fn load(dir: &std::path::Path) -> Option<Profile> {
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("wake.json")).ok()?).ok()?;
        // up to 1.6.1 one odd recording made the limit endless: anything was the name, and the file
        // could not be read again
        let broken = v["threshold"].is_null();
        if broken {
            v["threshold"] = 0.0.into();
        }
        let mut p: Profile = serde_json::from_value(v).ok()?;
        if broken {
            p = Profile { learned: p.learned, ..Profile::new(p.name, p.templates) };
        }
        (!p.templates.is_empty()).then_some(p)
    }

    pub fn save(&self, dir: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(dir.join("wake.json"), serde_json::to_vec(self)?)
    }
}

/// Cuts a stream of sound into phrases: loud enough, ended by a pause.
pub struct Segmenter {
    rest: Vec<i16>,
    before: Vec<i16>,
    phrase: Vec<i16>,
    noise: f64,
    loud: usize,
    quiet: usize,
    /// loud frames of the phrase being heard
    voiced: usize,
    /// how loud the voice of the phrase is: a noisy room next to it is a pause
    peak: f64,
    /// the pause that ends a phrase, in 20 ms frames
    pub pause: usize,
}

impl Segmenter {
    pub fn new() -> Segmenter {
        Segmenter { rest: Vec::new(), before: Vec::new(), phrase: Vec::new(), noise: 150.0, loud: 0, quiet: 0, voiced: 0, peak: 0.0, pause: 20 }
    }

    pub fn speaking(&self) -> bool {
        !self.phrase.is_empty()
    }

    /// How much sound there is in the phrase so far, without the pauses.
    pub fn speech_ms(&self) -> u32 {
        if self.speaking() { self.voiced as u32 * 20 } else { 0 }
    }

    pub fn feed(&mut self, sound: &[i16]) -> Vec<Vec<i16>> {
        let mut done = Vec::new();
        self.rest.extend_from_slice(sound);
        let whole = self.rest.len() / FRAME * FRAME;
        for frame in self.rest.drain(..whole).collect::<Vec<i16>>().chunks(FRAME) {
            let rms = (frame.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / FRAME as f64).sqrt();
            let loud = rms > (self.noise * 2.5).clamp(250.0, 900.0);
            if self.phrase.is_empty() {
                // the room's noise: follows down at once, up slowly
                self.noise = if rms < self.noise { rms } else { self.noise * 0.98 + rms * 0.02 };
                self.before.extend_from_slice(frame);
                let extra = self.before.len().saturating_sub(PREROLL);
                self.before.drain(..extra);
                self.loud = if loud { self.loud + 1 } else { 0 };
                if self.loud >= 3 {
                    self.phrase = std::mem::take(&mut self.before);
                    self.quiet = 0;
                    self.voiced = 3;
                    self.peak = rms;
                }
            } else {
                self.phrase.extend_from_slice(frame);
                self.peak = if rms > self.peak { self.peak * 0.7 + rms * 0.3 } else { self.peak };
                let loud = loud && rms > self.peak * 0.15;
                self.quiet = if loud { 0 } else { self.quiet + 1 };
                self.voiced += loud as usize;
                // twenty seconds at most
                if self.quiet >= self.pause || self.phrase.len() >= RATE as usize * 20 {
                    done.push(std::mem::take(&mut self.phrase));
                    self.loud = 0;
                }
            }
        }
        done
    }
}

fn fft(re: &mut [f32; FFT], im: &mut [f32; FFT]) {
    let mut j = 0;
    for i in 1..FFT {
        let mut bit = FFT >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= FFT {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..FFT).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        len <<= 1;
    }
}

/// The shape of the voice over time without the silence around it, and the first voiced frame.
fn voiced_frames(sound: &[i16]) -> (Features, usize) {
    let mel = |f: f32| 2595.0 * (1.0 + f / 700.0).log10();
    let hz = |m: f32| 700.0 * (10f32.powf(m / 2595.0) - 1.0);
    let (lo, hi) = (mel(100.0), mel(7600.0));
    let edges: Vec<f32> = (0..MELS + 2).map(|i| hz(lo + (hi - lo) * i as f32 / (MELS + 1) as f32) * FFT as f32 / RATE as f32).collect();
    let mut frames: Vec<([f32; CEPS], f32)> = Vec::new();
    let mut start = 0;
    while start + WIN <= sound.len() {
        let (mut re, mut im) = ([0.0f32; FFT], [0.0f32; FFT]);
        let mut energy = 0.0;
        for i in 0..WIN {
            let x = sound[start + i] as f32 / 32768.0;
            let prev = if start + i > 0 { sound[start + i - 1] as f32 / 32768.0 } else { 0.0 };
            re[i] = (x - 0.97 * prev) * (0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / (WIN - 1) as f32).cos());
            energy += x * x;
        }
        fft(&mut re, &mut im);
        let mut bands = [0.0f32; MELS];
        for (m, band) in bands.iter_mut().enumerate() {
            let (a, b, c) = (edges[m], edges[m + 1], edges[m + 2]);
            for k in (a.ceil() as usize)..=(c.floor() as usize).min(FFT / 2) {
                let f = k as f32;
                let w = if f <= b { (f - a) / (b - a) } else { (c - f) / (c - b) };
                *band += w * (re[k] * re[k] + im[k] * im[k]);
            }
            *band = (*band + 1e-6).ln();
        }
        let mut ceps = [0.0f32; CEPS];
        for (n, out) in ceps.iter_mut().enumerate() {
            *out = bands.iter().enumerate().map(|(m, v)| v * (std::f32::consts::PI * (n + 1) as f32 * (m as f32 + 0.5) / MELS as f32).cos()).sum();
        }
        frames.push((ceps, (energy / WIN as f32).sqrt()));
        start += HOP;
    }
    let loudest = frames.iter().map(|f| f.1).fold(0.0, f32::max);
    let voiced = |f: &([f32; CEPS], f32)| f.1 > loudest * 0.08;
    let (Some(first), Some(last)) = (frames.iter().position(voiced), frames.iter().rposition(voiced)) else { return (Vec::new(), 0) };
    (frames[first..=last].iter().map(|f| f.0).collect(), first)
}

/// Someone's voice is in it, not only breath: vowels repeat themselves 70-400 times a second, a sniff,
/// a sigh or a rustle does not. Measured: at most 1 such frame in 76 made-up sniffs, 7 and more in words.
pub fn has_voice(sound: &[i16]) -> bool {
    const LONGEST: usize = RATE as usize / 70;
    // without the rumble of breath on the microphone
    let x: Vec<f32> = sound.windows(2).map(|w| w[1] as f32 - 0.97 * w[0] as f32).collect();
    let power = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
    let frames: Vec<&[f32]> = x.windows(WIN + LONGEST).step_by(HOP).collect();
    let loudest = frames.iter().map(|f| power(&f[..WIN])).fold(0.0, f32::max);
    let repeats = |f: &&&[f32]| {
        let own = power(&f[..WIN]);
        own > loudest * 0.01
            && (RATE as usize / 400..=LONGEST).any(|lag| {
                let moved = &f[lag..lag + WIN];
                let same: f32 = f[..WIN].iter().zip(moved).map(|(a, b)| a * b).sum();
                same > 0.4 * (own * power(moved)).sqrt()
            })
    };
    frames.iter().filter(repeats).nth(3).is_some()
}

/// Without the microphone's colour (the average of the phrase).
fn normalized(f: &[[f32; CEPS]]) -> Features {
    let mut mean = [0.0f32; CEPS];
    f.iter().for_each(|x| (0..CEPS).for_each(|i| mean[i] += x[i] / f.len() as f32));
    f.iter().map(|x| std::array::from_fn(|i| x[i] - mean[i])).collect()
}

pub fn features(sound: &[i16]) -> Features {
    normalized(&voiced_frames(sound).0)
}

/// Time warping: the same word said faster or slower still fits. Very different lengths do not.
fn distance(a: &[[f32; CEPS]], b: &[[f32; CEPS]]) -> f32 {
    let (n, m) = (a.len(), b.len());
    if n < 15 || m < 15 || n * 10 > m * 16 || m * 10 > n * 16 {
        return f32::MAX;
    }
    let mut prev = vec![f32::MAX; m + 1];
    let mut cur = vec![f32::MAX; m + 1];
    prev[0] = 0.0;
    for i in 1..=n {
        cur.fill(f32::MAX);
        for j in 1..=m {
            let d = (0..CEPS).map(|k| (a[i - 1][k] - b[j - 1][k]).powi(2)).sum::<f32>().sqrt();
            let best = prev[j - 1].min(prev[j]).min(cur[j - 1]);
            if best < f32::MAX {
                cur[j] = best + d;
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m] / (n + m) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up "word": two tones one after the other.
    fn word(first: f64, second: f64, seconds: f64) -> Vec<i16> {
        let n = (seconds * RATE as f64) as usize;
        (0..n)
            .map(|i| {
                let f = if i < n / 2 { first } else { second };
                let t = i as f64 / RATE as f64;
                (6000.0 * (2.0 * std::f64::consts::PI * f * t).sin() + 2000.0 * (2.0 * std::f64::consts::PI * f * 2.7 * t).sin()) as i16
            })
            .collect()
    }

    #[test]
    fn a_noisy_room_does_not_hold_the_phrase() {
        // a quiet second, a second of voice, then a fan louder than the room was
        let tone = |n: usize, amp: f32| (0..n).map(|i| ((i as f32 * 0.35).sin() * amp) as i16).collect::<Vec<i16>>();
        let mut s = Segmenter::new();
        s.pause = 45;
        let r = RATE as usize;
        let sound: Vec<i16> = [tone(r, 60.0), tone(r, 7000.0), tone(r * 4, 700.0)].concat();
        let got: Vec<Vec<i16>> = sound.chunks(800).flat_map(|c| s.feed(c)).collect();
        assert!(!got.is_empty() && got[0].len() < r * 27 / 10, "{:?}", got.iter().map(|g| g.len()).collect::<Vec<_>>());
    }

    #[test]
    fn the_same_word_is_told_from_another() {
        let t = [0.6, 0.65, 0.7, 0.62, 0.68].iter().map(|&s| features(&word(300.0, 1400.0, s))).collect();
        let p = Profile::new("Минти".into(), t);
        assert!(p.matches(&word(300.0, 1400.0, 0.66)));
        assert!(!p.matches(&word(2200.0, 500.0, 0.66)));
        assert!(!p.matches(&word(300.0, 1400.0, 2.5)));
        // the name, and the request right after it
        let mut both = word(300.0, 1400.0, 0.66);
        both.extend(word(2200.0, 500.0, 1.5));
        let (d, cut) = p.find(&both);
        assert!(d <= p.threshold * SLACK, "{d}");
        assert!((cut as i64 - (0.66 * RATE as f64) as i64).abs() < 3000, "{cut}");
    }

    #[test]
    fn a_sniff_is_not_a_voice() {
        // hiss that swells and fades, on top of a slow rumble
        let mut seed = 1u32;
        let sniff: Vec<i16> = (0..8000)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let t = i as f32 / 8000.0;
                let hiss = (seed >> 16) as f32 / 32768.0 - 1.0;
                ((hiss * 6000.0 + (i as f32 * 0.012).sin() * 3000.0) * (t * std::f32::consts::PI).sin()) as i16
            })
            .collect();
        assert!(!has_voice(&sniff));
        // even next to recordings just like it
        let p = Profile::new("Зиро".into(), vec![features(&sniff); SAMPLES]);
        assert!(!p.matches(&sniff));
        assert!(has_voice(&word(150.0, 220.0, 0.5)));
    }

    #[test]
    fn one_odd_recording_does_not_open_the_door() {
        let mut t: Vec<Features> = [0.6, 0.65, 0.7, 0.62].iter().map(|&s| features(&word(300.0, 1400.0, s))).collect();
        t.push(features(&word(300.0, 1400.0, 0.2)));
        let p = Profile::new("Олег".into(), t.clone());
        assert!(p.threshold.is_finite() && p.templates.len() == 4);
        assert!(p.matches(&word(300.0, 1400.0, 0.66)) && !p.matches(&word(2200.0, 500.0, 0.66)));
        // the file such a recording left behind is read and put right
        let dir = std::env::temp_dir().join(format!("nortex-wake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Profile { name: "Олег".into(), templates: t, threshold: f32::INFINITY, learned: Vec::new() }.save(&dir).unwrap();
        let p = Profile::load(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(p.name == "Олег" && p.threshold.is_finite() && p.threshold > 0.0);
    }

    #[test]
    fn phrases_are_cut_by_pauses() {
        let mut s = Segmenter::new();
        let mut sound = vec![0i16; RATE as usize];
        sound.extend(word(300.0, 1400.0, 0.7));
        sound.extend(vec![0i16; RATE as usize]);
        let got: Vec<Vec<i16>> = sound.chunks(1000).flat_map(|c| s.feed(c)).collect();
        assert_eq!(got.len(), 1);
    }
}
