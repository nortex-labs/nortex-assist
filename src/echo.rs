//! The sound of the speakers taken out of the microphone, so that "Минти, пауза" is heard over a
//! video. Windows gives a copy of what the speakers play (loopback); a filter learns how the room
//! changes it on the way to the microphone and subtracts it (a partitioned-block frequency-domain
//! Kalman filter, Enzner and Vary 2006: it does not lose its way when the user speaks over the
//! sound). The sound stays in memory, nothing of it is kept or sent.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

const RATE: i64 = 16_000;
/// 16 ms at a time, the echo up to 0.32 s long.
const B: usize = 256;
const N: usize = 2 * B;
const F: usize = B + 1;
const PARTS: usize = 20;
/// How fast the room may change.
const STEADY: f32 = 0.9995;

type Spectrum = [(f32, f32); F];

/// Radix-2 transform of N points with its table of turns.
struct Fft {
    turns: Vec<(f32, f32)>,
}

impl Fft {
    fn new() -> Fft {
        Fft { turns: (0..N / 2).map(|k| { let a = -2.0 * std::f64::consts::PI * k as f64 / N as f64; (a.cos() as f32, a.sin() as f32) }).collect() }
    }

    fn run(&self, v: &mut [(f32, f32); N]) {
        let mut j = 0;
        for i in 1..N {
            let mut bit = N >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                v.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= N {
            let (half, step) = (len / 2, N / len);
            for chunk in v.chunks_exact_mut(len) {
                let (lo, hi) = chunk.split_at_mut(half);
                for k in 0..half {
                    let (c, s) = self.turns[k * step];
                    let t = (hi[k].0 * c - hi[k].1 * s, hi[k].0 * s + hi[k].1 * c);
                    hi[k] = (lo[k].0 - t.0, lo[k].1 - t.1);
                    lo[k] = (lo[k].0 + t.0, lo[k].1 + t.1);
                }
            }
            len <<= 1;
        }
    }

    fn forward(&self, x: &[f32; N]) -> Spectrum {
        let mut v = [(0.0, 0.0); N];
        for (a, b) in v.iter_mut().zip(x) {
            a.0 = *b;
        }
        self.run(&mut v);
        std::array::from_fn(|k| v[k])
    }

    fn back(&self, s: &Spectrum) -> [f32; N] {
        // the inverse of a real signal's spectrum: the conjugate, forward, over N
        let mut v = [(0.0, 0.0); N];
        for k in 0..N {
            v[k] = if k < F { (s[k].0, -s[k].1) } else { s[N - k] };
        }
        self.run(&mut v);
        std::array::from_fn(|i| v[i].0 / N as f32)
    }
}

pub struct Filter {
    fft: Fft,
    /// the last blocks of the speakers, newest first
    x: VecDeque<Box<Spectrum>>,
    /// how the room changes them, part by part, and how unsure that is yet
    w: Vec<Box<Spectrum>>,
    unsure: Vec<Box<[f32; F]>>,
    noise: [f32; F],
    last: [f32; B],
    turn: usize,
    /// smoothed loudness of the microphone and of what is left
    loud: (f32, f32),
    worse: u32,
    quiet: u32,
}

impl Filter {
    pub fn new() -> Filter {
        Filter {
            fft: Fft::new(),
            x: (0..PARTS).map(|_| Box::new([(0.0, 0.0); F])).collect(),
            w: (0..PARTS).map(|_| Box::new([(0.0, 0.0); F])).collect(),
            unsure: (0..PARTS).map(|_| Box::new([1.0; F])).collect(),
            noise: [1e-3; F],
            last: [0.0; B],
            turn: 0,
            loud: (0.0, 0.0),
            worse: 0,
            quiet: 0,
        }
    }

    /// One block: `mic` with the sound of `played` taken out.
    pub fn block(&mut self, mic: &[f32; B], played: &[f32; B]) -> [f32; B] {
        // the speakers have been silent for longer than the echo lasts: nothing to take out
        if played.iter().all(|v| v.abs() < 2e-5) {
            self.quiet += 1;
            if self.quiet > PARTS as u32 + 1 {
                self.last = *played;
                return *mic;
            }
        } else {
            self.quiet = 0;
        }
        let mut t = [0.0; N];
        t[..B].copy_from_slice(&self.last);
        t[B..].copy_from_slice(played);
        self.last = *played;
        let mut newest = self.x.pop_back().unwrap();
        *newest = self.fft.forward(&t);
        self.x.push_front(newest);
        let mut y = [(0.0f32, 0.0f32); F];
        for (x, w) in self.x.iter().zip(&self.w) {
            for k in 0..F {
                let (a, b) = (x[k], w[k]);
                y[k].0 += a.0 * b.0 - a.1 * b.1;
                y[k].1 += a.0 * b.1 + a.1 * b.0;
            }
        }
        let y = self.fft.back(&y);
        let left: [f32; B] = std::array::from_fn(|i| mic[i] - y[B + i]);
        let mut t = [0.0; N];
        t[B..].copy_from_slice(&left);
        let e = self.fft.forward(&t);
        let mut den = [1e-6f32; F];
        for k in 0..F {
            self.noise[k] = 0.8 * self.noise[k] + 0.2 * (e[k].0 * e[k].0 + e[k].1 * e[k].1);
            den[k] += 2.0 * self.noise[k];
        }
        for (x, c) in self.x.iter().zip(&self.unsure) {
            for k in 0..F {
                den[k] += c[k] * (x[k].0 * x[k].0 + x[k].1 * x[k].1);
            }
        }
        const A2: f32 = STEADY * STEADY;
        for p in 0..PARTS {
            let (x, w, c) = (&self.x[p], &mut self.w[p], &mut self.unsure[p]);
            for k in 0..F {
                let mu = c[k] / den[k];
                let (a, b) = (x[k], e[k]);
                w[k].0 += mu * (a.0 * b.0 + a.1 * b.1);
                w[k].1 += mu * (a.0 * b.1 - a.1 * b.0);
                let p2 = a.0 * a.0 + a.1 * a.1;
                c[k] = (A2 * (1.0 - 0.5 * mu * p2) * c[k] + (1.0 - A2) * (w[k].0 * w[k].0 + w[k].1 * w[k].1)).max(1e-9);
            }
        }
        // each part is an echo of B samples and no longer: kept so for two parts at a time
        for p in [self.turn % PARTS, (self.turn + PARTS / 2) % PARTS] {
            let mut g = self.fft.back(&self.w[p]);
            g[B..].fill(0.0);
            *self.w[p] = self.fft.forward(&g);
        }
        self.turn += 1;
        let power = |v: &[f32; B]| v.iter().map(|s| s * s).sum::<f32>() / B as f32;
        self.loud = (0.9 * self.loud.0 + 0.1 * power(mic), 0.9 * self.loud.1 + 0.1 * power(&left));
        if self.loud.1 > self.loud.0 * 1.05 {
            // it only makes things worse: the sound shifted in time or the speakers changed. Anew
            self.worse += 1;
            if self.worse > 12 {
                self.worse = 0;
                self.w.iter_mut().for_each(|w| w.fill((0.0, 0.0)));
                self.unsure.iter_mut().for_each(|c| c.fill(1.0));
                self.loud = (0.0, 0.0);
            }
            return *mic;
        }
        self.worse = 0;
        left
    }
}

fn to_f(v: &[i16]) -> [f32; B] {
    std::array::from_fn(|i| v[i] as f32 / 32768.0)
}

fn to_i(v: [f32; B], out: &mut Vec<i16>) {
    out.extend(v.iter().map(|s| (s * 32768.0).clamp(-32768.0, 32767.0) as i16));
}

/// What the room does to the sound is remembered from one recording to the next.
static ROOM: Mutex<Option<Filter>> = Mutex::new(None);

/// What the speakers played, by the time it was played (in samples of the common clock).
struct Played {
    from: i64,
    sound: VecDeque<i16>,
}

impl Played {
    fn end(&self) -> i64 {
        self.from + self.sound.len() as i64
    }

    fn add(&mut self, at: i64, sound: &[i16]) {
        if self.sound.is_empty() {
            self.from = at;
        }
        let gap = at - self.end();
        // a trembling clock is not a gap: the pieces are put one after another
        if gap.abs() > RATE / 100 {
            if gap > 0 && gap < RATE * 2 {
                self.sound.extend(std::iter::repeat(0).take(gap as usize));
            } else {
                self.sound.clear();
                self.from = at;
            }
        }
        self.sound.extend(sound);
        let extra = self.sound.len().saturating_sub(RATE as usize * 3);
        self.sound.drain(..extra);
        self.from += extra as i64;
    }

    /// Silence where nothing was played.
    fn piece(&self, at: i64) -> [i16; B] {
        std::array::from_fn(|i| usize::try_from(at + i as i64 - self.from).ok().and_then(|j| self.sound.get(j)).copied().unwrap_or(0))
    }
}

/// The speakers being listened to; stops when the last one who needs it is gone.
pub struct Speakers {
    played: Mutex<Played>,
    alive: AtomicBool,
}

static SPEAKERS: Mutex<Weak<Speakers>> = Mutex::new(Weak::new());

/// Now on the common clock, in samples.
fn clock() -> i64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    static FREQ: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let f = *FREQ.get_or_init(|| {
        let mut f = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    let mut t = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    (t as i128 * RATE as i128 / f as i128) as i64
}

fn speakers() -> Arc<Speakers> {
    let mut s = SPEAKERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = s.upgrade() {
        return a;
    }
    let a = Arc::new(Speakers { played: Mutex::new(Played { from: 0, sound: VecDeque::new() }), alive: AtomicBool::new(false) });
    *s = Arc::downgrade(&a);
    let w = Arc::downgrade(&a);
    std::thread::spawn(move || unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        while w.strong_count() > 0 {
            if let Err(e) = listen(&w) {
                crate::logging::trace(&format!("звук колонок не читается: {e}"));
            }
            if let Some(s) = w.upgrade() {
                s.alive.store(false, SeqCst);
            }
            // no speakers, or they changed: again a little later
            for _ in 0..10 {
                if w.strong_count() > 0 {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
        if com {
            CoUninitialize();
        }
    });
    a
}

/// Reads what the default speakers play until they change or nobody needs it.
unsafe fn listen(to: &Weak<Speakers>) -> windows::core::Result<()> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let speaker = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let id = |d: &IMMDevice| d.GetId().ok().map(|p| { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as _)); s });
    let which = id(&speaker);
    let client: IAudioClient = speaker.Activate(CLSCTX_ALL, None)?;
    let fmt = client.GetMixFormat()?;
    let (rate, ch, bits) = ((*fmt).nSamplesPerSec, (*fmt).nChannels as usize, (*fmt).wBitsPerSample);
    let opened = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None);
    CoTaskMemFree(Some(fmt as _));
    opened?;
    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let mut thin = Thinner::new(rate);
    let mut mono: Vec<f32> = Vec::new();
    let mut looked = std::time::Instant::now();
    let done = loop {
        std::thread::sleep(Duration::from_millis(10));
        let Some(s) = to.upgrade() else { break Ok(()) };
        s.alive.store(true, SeqCst);
        if looked.elapsed() > Duration::from_secs(3) {
            looked = std::time::Instant::now();
            if devices.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|d| id(&d)) != which {
                break Ok(());
            }
        }
        let read = loop {
            let mut data = std::ptr::null_mut();
            let (mut n, mut flags, mut at) = (0u32, 0u32, 0u64);
            match capture.GetNextPacketSize() {
                Ok(0) => break Ok(()),
                Ok(_) => {}
                Err(e) => break Err(e),
            }
            if let Err(e) = capture.GetBuffer(&mut data, &mut n, &mut flags, None, Some(&mut at)) {
                break Err(e);
            }
            mono.clear();
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                mono.resize(n as usize, 0.0);
            } else if bits == 32 {
                let v = std::slice::from_raw_parts(data as *const f32, n as usize * ch);
                mono.extend(v.chunks_exact(ch).map(|c| c.iter().sum::<f32>() / ch as f32));
            } else if bits == 16 {
                let v = std::slice::from_raw_parts(data as *const i16, n as usize * ch);
                mono.extend(v.chunks_exact(ch).map(|c| c.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / ch as f32));
            }
            let _ = capture.ReleaseBuffer(n);
            // the time is in 100 ns
            let out = thin.feed(&mono);
            let at = (at as i128 * RATE as i128 / 10_000_000) as i64;
            if let Ok(mut p) = s.played.lock() {
                p.add(at, &out);
            }
        };
        if read.is_err() {
            break read;
        }
    };
    let _ = client.Stop();
    done
}

/// Any rate of the speakers brought to 16 kHz, without the frequencies it cannot hold.
struct Thinner {
    step: f64,
    at: f64,
    past: Vec<f32>,
    table: Vec<[f32; Thinner::TAPS]>,
}

impl Thinner {
    const TAPS: usize = 48;
    const PHASES: usize = 64;

    fn new(rate: u32) -> Thinner {
        let step = rate as f64 / RATE as f64;
        let cut = (1.0 / step).min(1.0) * 0.92;
        let table = (0..=Self::PHASES)
            .map(|p| {
                let mut t: [f32; Self::TAPS] = std::array::from_fn(|i| {
                    let x = i as f64 - (Self::TAPS / 2 - 1) as f64 - p as f64 / Self::PHASES as f64;
                    let a = std::f64::consts::PI * x * cut;
                    let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
                    let w = 0.5 + 0.5 * (std::f64::consts::PI * x / (Self::TAPS / 2) as f64).cos();
                    (sinc * w.max(0.0) * cut) as f32
                });
                let sum: f32 = t.iter().sum();
                t.iter_mut().for_each(|v| *v /= sum);
                t
            })
            .collect();
        Thinner { step, at: 0.0, past: vec![0.0; Self::TAPS], table }
    }

    fn feed(&mut self, x: &[f32]) -> Vec<i16> {
        self.past.extend_from_slice(x);
        let mut out = Vec::with_capacity((x.len() as f64 / self.step) as usize + 1);
        while self.at as usize + Self::TAPS <= self.past.len() {
            let (i, f) = (self.at as usize, self.at.fract());
            let t = &self.table[(f * Self::PHASES as f64).round() as usize];
            let v: f32 = self.past[i..i + Self::TAPS].iter().zip(t).map(|(a, b)| a * b).sum();
            out.push((v * 32768.0).clamp(-32768.0, 32767.0) as i16);
            self.at += self.step;
        }
        let used = (self.at as usize).min(self.past.len());
        self.past.drain(..used);
        self.at -= used as f64;
        out
    }
}

/// The microphone on its way to the listener: what the speakers play is taken out. The sound comes
/// out up to 60 ms later, when the copy of the same moment from the speakers is there.
pub struct Cleaner {
    speakers: Arc<Speakers>,
    waiting: VecDeque<i16>,
    /// the time of the first waiting sample; how many samples came so far, and the earliest time
    /// the first one can have by the pieces' arrival
    at: Option<i64>,
    came: i64,
}

impl Cleaner {
    pub fn new() -> Cleaner {
        Cleaner { speakers: speakers(), waiting: VecDeque::new(), at: None, came: 0 }
    }

    /// A piece that has just come from the microphone (or none), and what is ready now.
    pub fn feed(&mut self, mic: &[i16]) -> Vec<i16> {
        if !mic.is_empty() {
            self.waiting.extend(mic);
            self.came += mic.len() as i64;
            let first = clock() - self.waiting.len() as i64;
            match &mut self.at {
                None => self.at = Some(first),
                // the arrival trembles only to the later side: in the first second the earliest is
                // the truest; after it the time is left alone unless pieces were lost
                Some(at) if (self.came < RATE && first < *at) || (first - *at).abs() > RATE / 8 => *at = first,
                _ => {}
            }
        }
        self.ready(false)
    }

    /// All that still waits.
    pub fn rest(&mut self) -> Vec<i16> {
        let mut out = self.ready(true);
        out.extend(self.waiting.drain(..));
        out
    }

    fn ready(&mut self, now: bool) -> Vec<i16> {
        let mut out = Vec::new();
        let Some(at) = &mut self.at else { return out };
        let mut room = ROOM.lock().unwrap_or_else(|e| e.into_inner());
        let room = room.get_or_insert_with(Filter::new);
        while self.waiting.len() >= B {
            let played = {
                let p = self.speakers.played.lock().unwrap_or_else(|e| e.into_inner());
                // the speakers' copy of this moment is on its way (silence sends none)
                if !now && p.end() < *at + B as i64 && clock() < *at + B as i64 + RATE * 6 / 100 {
                    break;
                }
                p.piece(*at)
            };
            let mic: Vec<i16> = self.waiting.drain(..B).collect();
            to_i(room.block(&to_f(&mic), &to_f(&played)), &mut out);
            *at += B as i64;
        }
        out
    }
}

/// For the checks: the microphone and the speakers from files, the same number of samples of both.
#[cfg(feature = "lab")]
pub fn clean_pair(mic: &[i16], played: &[i16]) -> Vec<i16> {
    static LEFT: Mutex<(Vec<i16>, Vec<i16>)> = Mutex::new((Vec::new(), Vec::new()));
    let mut l = LEFT.lock().unwrap();
    l.0.extend_from_slice(mic);
    l.1.extend_from_slice(played);
    let mut out = Vec::new();
    let mut room = ROOM.lock().unwrap();
    let room = room.get_or_insert_with(Filter::new);
    while l.0.len() >= B {
        let (m, p): (Vec<i16>, Vec<i16>) = (l.0.drain(..B).collect(), l.1.drain(..B).collect());
        to_i(room.block(&to_f(&m), &to_f(&p)), &mut out);
    }
    out
}

/// For the checks: listens to the speakers for some seconds; (seconds heard, loudness, reading at all).
#[cfg(feature = "lab")]
pub fn probe(secs: u64) -> (f32, f32, bool) {
    let s = speakers();
    std::thread::sleep(Duration::from_secs(secs));
    let alive = s.alive.load(SeqCst);
    let p = s.played.lock().unwrap();
    let rms = (p.sound.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / p.sound.len().max(1) as f64).sqrt();
    (p.sound.len() as f32 / RATE as f32, rms as f32, alive)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.4
    }

    /// 12 s of coloured noise from the speakers through a made-up room into the microphone.
    fn room(delay: usize) -> (Vec<f32>, Vec<f32>) {
        let mut s = 7u64;
        let mut low = 0.0;
        let played: Vec<f32> = (0..16_000 * 12).map(|_| { low = 0.7 * low + noise(&mut s); low }).collect();
        let h: Vec<f32> = (0..1500).map(|i| noise(&mut s) * (-(i as f32) / 350.0).exp()).collect();
        let mic = (0..played.len()).map(|t| h.iter().enumerate().filter(|(i, _)| t >= i + delay).map(|(i, k)| k * played[t - i - delay]).sum()).collect();
        (played, mic)
    }

    fn run(f: &mut Filter, mic: &[f32], played: &[f32]) -> Vec<f32> {
        mic.chunks_exact(B).zip(played.chunks_exact(B)).flat_map(|(m, p)| f.block(m.try_into().unwrap(), p.try_into().unwrap())).collect()
    }

    fn db(a: &[f32], b: &[f32]) -> f32 {
        let p = |v: &[f32]| v.iter().map(|s| s * s).sum::<f32>() + 1e-12;
        10.0 * (p(a) / p(b)).log10()
    }

    #[test]
    fn the_speakers_are_taken_out_and_the_voice_stays() {
        let (played, mut mic) = room(640);
        let clean = run(&mut Filter::new(), &mic, &played);
        let from = 16_000 * 6;
        let got = db(&mic[from..clean.len()], &clean[from..]);
        assert!(got > 20.0, "only {got} dB quieter");
        // a voice over it: comes out as it was
        let voice: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.09).sin() * 0.1 * ((i as f32 * 0.0008).sin()).abs()).collect();
        for (i, v) in voice.iter().enumerate() {
            mic[16_000 * 10 + i] += v;
        }
        let out = run(&mut Filter::new(), &mic, &played);
        let part = &out[16_000 * 10..16_000 * 11];
        let off: Vec<f32> = part.iter().zip(&voice).map(|(a, b)| a - b).collect();
        assert!(db(&voice, &off) > 8.0, "the voice is spoiled: {} dB", db(&voice, &off));
    }

    #[test]
    fn silence_changes_nothing_and_a_shift_is_learned_anew() {
        let mut f = Filter::new();
        let mic = [0.1; B];
        for _ in 0..PARTS + 5 {
            f.block(&mic, &[0.0; B]);
        }
        assert_eq!(f.block(&mic, &[0.0; B]), mic);
        let ((played, mic), (_, later)) = (room(300), room(900));
        let mut f = Filter::new();
        run(&mut f, &mic[..16_000 * 6], &played[..16_000 * 6]);
        let out = run(&mut f, &later, &played);
        // never louder than it came
        let start = db(&later[..16_000], &out[..16_000]);
        assert!(start > -1.0, "{start}");
        let end = db(&later[16_000 * 9..out.len()], &out[16_000 * 9..]);
        assert!(end > 15.0, "{end}");
    }

    #[test]
    fn the_rate_is_brought_down() {
        for rate in [44_100u32, 48_000, 96_000, 16_000] {
            let mut t = Thinner::new(rate);
            let tone = |hz: f32| -> Vec<f32> { (0..rate).map(|i| (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect() };
            let mut out = Vec::new();
            for c in tone(1000.0).chunks(441) {
                out.extend(t.feed(c));
            }
            assert!((out.len() as i64 - RATE).abs() < 60, "{rate}: {}", out.len());
            let rms = |v: &[i16]| (v.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt() / 32768.0;
            assert!((rms(&out[500..]) - 0.3535).abs() < 0.02, "{rate}: {}", rms(&out[500..]));
            if rate > 40_000 {
                // what 16 kHz cannot hold must not come back as another tone
                assert!(rms(&Thinner::new(rate).feed(&tone(11_000.0))[500..]) < 0.02, "{rate}");
            }
        }
    }

    #[test]
    fn pieces_by_their_time() {
        let mut p = Played { from: 0, sound: VecDeque::new() };
        p.add(1000, &[1; 160]);
        // the clock trembles by a few samples: no hole
        p.add(1163, &[2; 160]);
        assert_eq!(p.end(), 1320);
        // nothing was played for a while: silence in between
        p.add(2320, &[3; 160]);
        assert_eq!((p.piece(1300)[0], p.piece(1400)[0], p.piece(2320)[0], p.piece(9000)[0]), (2, 0, 3, 0));
        p.add(90_000, &[4; 16]);
        assert_eq!((p.from, p.sound.len()), (90_000, 16));
    }
}
