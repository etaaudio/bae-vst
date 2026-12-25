// SPDX-License-Identifier: MPL-2.0
// BAE. Copyright (C) 2026 ETA Audio LLC.
//
// dsp.rs: the extension's Tone chain (page.js buildChain/tune), sample by sample, no host types.
// Fixed order: B-Mode -> Harmonics -> Crossfeed -> Gain -> Clip guard (the extension's default).
// ponytail: stage order is fixed; add a reorder param if anyone asks.
// Harmonics and the clip guard's soft clip run oversampled, 1x to 16x, through cascaded
// polyphase IIR half-band filters (near-zero latency, so nothing is reported to the host).

use std::f64::consts::PI;

pub const N: usize = 4097; // points per curve, as in tube.js
const SPAN: f32 = 2.0; // tube.js TUBE_SPAN, checked by tools/gen-curves.mjs
const CURVES: &[u8] = include_bytes!("curves.bin");
const BEEF_OVER_DB: f32 = 2.0;
const GUARD_RATIO: f32 = 20.0;
const GUARD_CEILING_DB: f32 = -0.3;
const FADE_S: f32 = 0.03; // stage on/off fade, as the extension's glide
const MAX_OS: usize = 4; // log2: 16x

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sat { Soft, Hard, Asym, Gentle }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Harm { Off, Tube(usize), Custom, Sat(Sat) } // Tube: index into curves.bin (300B, 845, 6SN7, 12AU7, tape, vinyl)

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Feed { Off, Light, Medium, Strong, Custom, Mono, Resistor }

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub gain_db: f32,
    pub bmode: bool,
    pub bmode_hz: f32,
    pub bmode_db: f32,
    pub harm: Harm,
    pub drive_db: f32, // tubes 0..5, saturators 0..24
    pub mix: f32,      // 0..1
    pub hp_hz: f32,    // saturators only
    pub levels: [f32; 5],
    pub phases: [f32; 5],
    pub feed: Feed,
    pub feed_db: f32,
    pub feed_hz: f32,
    pub feed_us: f32,
    pub feed_res: f32,
    pub feed_src: f32,
    pub guard: bool,
    pub os: usize, // log2 of the oversampling factor, 0..=4
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            gain_db: 0.0, bmode: false, bmode_hz: 20.0, bmode_db: 12.0,
            harm: Harm::Off, drive_db: 0.0, mix: 1.0, hp_hz: 150.0,
            levels: [-40.0, -58.0, -73.0, -86.0, -98.0], phases: [1.0; 5],
            feed: Feed::Off, feed_db: 6.0, feed_hz: 700.0, feed_us: 280.0, feed_res: 6.0, feed_src: 0.0,
            guard: true, os: 2,
        }
    }
}

// ---- curves -------------------------------------------------------------------------------

fn tube_point(tube: usize, i: usize) -> f32 {
    let at = (tube * N + i) * 4;
    f32::from_le_bytes(CURVES[at..at + 4].try_into().unwrap())
}

// harmonics.js harmonicsCurve, line for line (f64), into `y`.
fn harmonics_curve(levels: &[f32; 5], phases: &[f32; 5], y: &mut [f32]) {
    const SIGNS: [f64; 5] = [-1.0, -1.0, 1.0, 1.0, -1.0];
    const SOFT: f64 = 0.12;
    let span = SPAN as f64;
    let x = |i: usize| span * (2.0 * i as f64 / (N - 1) as f64 - 1.0);
    let amp: [f64; 5] = std::array::from_fn(|k| SIGNS[k] * phases[k] as f64 * 10f64.powf(levels[k] as f64 / 20.0));
    let terms = |v: f64| {
        let (mut t0, mut t1, mut sum) = (1.0, v, 0.0);
        for a in amp {
            let t2 = 2.0 * v * t1 - t0;
            sum += a * t2;
            t0 = t1;
            t1 = t2;
        }
        sum
    };
    let i0 = (0..N).find(|&i| x(i).abs() <= 1.0).unwrap();
    let i1 = (0..N).rev().find(|&i| x(i).abs() <= 1.0).unwrap();
    let rises = |s: f64| (i0 + 1..=i1).all(|i| x(i) + s * terms(x(i)) > x(i - 1) + s * terms(x(i - 1)));
    let mut scale = 1.0;
    if !rises(1.0) {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..30 {
            scale = (lo + hi) / 2.0;
            if rises(scale) { lo = scale } else { hi = scale }
        }
        scale = lo;
    }
    let f = |i: usize| x(i) + scale * terms(x(i));
    let mid = (N - 1) / 2;
    let zero = f(mid);
    let slope = (f(mid + 1) - f(mid - 1)) / (x(mid + 1) - x(mid - 1));
    let g = |i: usize| (f(i) - zero) / slope;
    let s1 = (g(i1) - g(i1 - 8)) / (x(i1) - x(i1 - 8));
    let s0 = (g(i0 + 8) - g(i0)) / (x(i0 + 8) - x(i0));
    for (i, out) in y.iter_mut().enumerate() {
        let xi = x(i);
        *out = if xi > 1.0 {
            g(i1) + SOFT * ((xi - 1.0) * s1 / SOFT).tanh()
        } else if xi < -1.0 {
            g(i0) - SOFT * ((-1.0 - xi) * s0 / SOFT).tanh()
        } else {
            g(i)
        } as f32;
    }
}

// harmonics.js saturatorCurve: drive built in, over its own peak.
fn saturator_curve(sat: Sat, drive_db: f32, y: &mut [f32]) {
    let f = |x: f64| match sat {
        Sat::Soft => x.tanh(),
        Sat::Hard => x.clamp(-1.0, 1.0),
        Sat::Asym => (x + 0.35).tanh() - 0.35f64.tanh(),
        Sat::Gentle => if x.abs() >= 1.5 { x.signum() } else { x - 4.0 * x * x * x / 27.0 },
    };
    let k = 10f64.powf(drive_db as f64 / 20.0);
    let peak = f(k).abs().max(f(-k).abs());
    for (i, out) in y.iter_mut().enumerate() {
        *out = (f(k * SPAN as f64 * (2.0 * i as f64 / (N - 1) as f64 - 1.0)) / peak) as f32;
    }
}

// page.js SOFT_CLIP: straight to -1.5 dB, then bends towards the ceiling; input -4..4.
fn soft_clip_curve(y: &mut [f32]) {
    let knee = 10f32.powf(-1.5 / 20.0);
    let top = 10f32.powf(GUARD_CEILING_DB / 20.0);
    for (i, out) in y.iter_mut().enumerate() {
        let x = 4.0 * (2.0 * i as f32 / (N - 1) as f32 - 1.0);
        let a = x.abs();
        *out = if a <= knee { x } else { x.signum() * (knee + (top - knee) * ((a - knee) / (top - knee)).tanh()) };
    }
}

// A WaveShaperNode lookup: u in -1..1 across the table, clamped at the ends, linear between points.
#[inline]
fn lookup(table: &[f32], u: f32) -> f32 {
    let v = (u + 1.0) * 0.5 * (N - 1) as f32;
    if v <= 0.0 { return table[0]; }
    if v >= (N - 1) as f32 { return table[N - 1]; }
    let i = v as usize;
    let t = v - i as f32;
    table[i] + t * (table[i + 1] - table[i])
}

// ---- oversampling -------------------------------------------------------------------------

// Polyphase IIR half-band coefficients (Laurent de Soras' hiir design: elliptic, two allpass paths).
fn halfband_coefs(attenuation_db: f64, transition: f64) -> Vec<f32> {
    let mut k = ((1.0 - transition * 2.0) * PI / 4.0).tan();
    k *= k;
    let kk = (1.0 - k * k).powf(0.25);
    let e = 0.5 * (1.0 - kk) / (1.0 + kk);
    let e4 = e.powi(4);
    let q = e * (1.0 + e4 * (2.0 + e4 * (15.0 + 150.0 * e4)));
    let a = 10f64.powf(-attenuation_db / 10.0);
    let a = a / (1.0 - a);
    let mut order = ((a * a / 16.0).ln() / q.ln()).ceil() as usize;
    if order % 2 == 0 { order += 1 }
    order = order.max(3);
    (1..=(order - 1) / 2)
        .map(|c| {
            let (mut num, mut i, mut sign) = (0.0, 0.0f64, 1.0);
            loop {
                let term = q.powf(i * (i + 1.0)) * ((i * 2.0 + 1.0) * c as f64 * PI / order as f64).sin() * sign;
                num += term;
                sign = -sign;
                i += 1.0;
                if term.abs() <= 1e-100 { break }
            }
            let (mut den, mut i, mut sign) = (0.0, 1.0f64, -1.0);
            loop {
                let term = q.powf(i * i) * (i * 2.0 * c as f64 * PI / order as f64).cos() * sign;
                den += term;
                sign = -sign;
                i += 1.0;
                if term.abs() <= 1e-100 { break }
            }
            let ww = num * q.powf(0.25) / (den + 0.5);
            let ww2 = ww * ww;
            let x = ((1.0 - ww2 * k) * (1.0 - ww2 / k)).sqrt() / (1.0 + ww2);
            ((1.0 - x) / (1.0 + x)) as f32
        })
        .collect()
}

type St = [f32; 2]; // left and right side by side: two independent chains the CPU runs at once

// One allpass section on both channels: y = c (x - y1) + x1.
#[inline(always)]
fn section(s: &mut St, c: f32, x1: &mut St, y1: &mut St) {
    for ch in 0..2 {
        let y = (s[ch] - y1[ch]) * c + x1[ch];
        x1[ch] = s[ch];
        y1[ch] = y;
        s[ch] = y;
    }
}

#[derive(Clone)]
struct Halfband { c: Vec<f32>, ux: Vec<St>, uy: Vec<St>, dx: Vec<St>, dy: Vec<St> }

impl Halfband {
    fn new(c: Vec<f32>) -> Self {
        let z = vec![[0.0; 2]; c.len()];
        Halfband { c, ux: z.clone(), uy: z.clone(), dx: z.clone(), dy: z }
    }
    fn reset(&mut self) {
        for v in [&mut self.ux, &mut self.uy, &mut self.dx, &mut self.dy] { v.fill([0.0; 2]) }
    }
    // Both paths per step too: even coefficients on path a, odd on b (hiir's layout).
    #[inline]
    fn up(&mut self, x: St) -> (St, St) {
        let (mut a, mut b) = (x, x);
        let n = self.c.len();
        let mut i = 0;
        while i + 1 < n {
            section(&mut a, self.c[i], &mut self.ux[i], &mut self.uy[i]);
            section(&mut b, self.c[i + 1], &mut self.ux[i + 1], &mut self.uy[i + 1]);
            i += 2;
        }
        if i < n { section(&mut a, self.c[i], &mut self.ux[i], &mut self.uy[i]) }
        (a, b)
    }
    #[inline]
    fn down(&mut self, x0: St, x1: St) -> St {
        let (mut a, mut b) = (x1, x0);
        let n = self.c.len();
        let mut i = 0;
        while i + 1 < n {
            section(&mut a, self.c[i], &mut self.dx[i], &mut self.dy[i]);
            section(&mut b, self.c[i + 1], &mut self.dx[i + 1], &mut self.dy[i + 1]);
            i += 2;
        }
        if i < n { section(&mut a, self.c[i], &mut self.dx[i], &mut self.dy[i]) }
        [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
    }
}

// Up to 16x, stereo. The first stage is steep (base rate passband); later ones are relaxed,
// since everything they must reject folds above the base band.
#[derive(Clone)]
struct Oversampler { st: Vec<Halfband> }

impl Oversampler {
    fn new() -> Self {
        let first = Halfband::new(halfband_coefs(100.0, 0.04));
        let rest = Halfband::new(halfband_coefs(100.0, 0.1));
        Oversampler { st: vec![first, rest.clone(), rest.clone(), rest] }
    }
    fn reset(&mut self) { self.st.iter_mut().for_each(Halfband::reset) }
    // One stereo sample up 2^k times, `f` on each, back down.
    #[inline]
    fn run(&mut self, x: St, k: usize, mut f: impl FnMut(St) -> St) -> St {
        if k == 0 { return f(x) }
        let (mut a, mut b) = ([[0f32; 2]; 1 << MAX_OS], [[0f32; 2]; 1 << MAX_OS]);
        a[0] = x;
        let mut len = 1;
        for s in 0..k {
            for i in 0..len {
                (b[2 * i], b[2 * i + 1]) = self.st[s].up(a[i]);
            }
            len *= 2;
            std::mem::swap(&mut a, &mut b);
        }
        for v in &mut a[..len] { *v = f(*v) }
        for s in (0..k).rev() {
            len /= 2;
            for i in 0..len { a[i] = self.st[s].down(a[2 * i], a[2 * i + 1]) }
        }
        a[0]
    }
}

// ---- small pieces -------------------------------------------------------------------------

// Direct form I biquad / first-order IIR (b2 = a2 = 0 for first order).
#[derive(Clone, Copy, Default)]
struct Iir { b0: f32, b1: f32, b2: f32, a1: f32, a2: f32, x1: f32, x2: f32, y1: f32, y2: f32 }

impl Iir {
    fn set(&mut self, b: [f64; 3], a: [f64; 3]) {
        self.b0 = (b[0] / a[0]) as f32;
        self.b1 = (b[1] / a[0]) as f32;
        self.b2 = (b[2] / a[0]) as f32;
        self.a1 = (a[1] / a[0]) as f32;
        self.a2 = (a[2] / a[0]) as f32;
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        (self.x2, self.x1, self.y2, self.y1) = (self.x1, x, self.y1, y);
        y
    }
    fn reset(&mut self) { (self.x1, self.x2, self.y1, self.y2) = (0.0, 0.0, 0.0, 0.0) }
}

// page.js beefShelf: first-order shelf, exactly `db` at `hz`, levelling off BEEF_OVER_DB further down.
fn shelf_coefs(fs: f64, hz: f64, db: f64) -> ([f64; 3], [f64; 3]) {
    let amount = db.abs();
    let top = 10f64.powf((amount + BEEF_OVER_DB as f64) / 20.0);
    let at = 10f64.powf(amount / 10.0);
    let pole = hz * ((at - 1.0) / (top * top - at)).sqrt();
    let kp = (PI * pole / fs).tan();
    let kz = (PI * pole * top / fs).tan();
    let (lift, flat) = ([1.0 + kz, kz - 1.0, 0.0], [1.0 + kp, kp - 1.0, 0.0]);
    if db > 0.0 { (lift, flat) } else { (flat, lift) }
}

// Audio EQ cookbook high-pass, Q 1/sqrt(2) (page.js: Q -3.0103 dB).
fn highpass_coefs(fs: f64, hz: f64) -> ([f64; 3], [f64; 3]) {
    let w = 2.0 * PI * hz / fs;
    let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let c = w.cos();
    ([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha])
}

#[derive(Clone, Copy)]
struct Fade { w: f32, on: bool, step: f32 }

impl Fade {
    #[inline]
    fn idle(&self) -> bool { !self.on && self.w == 0.0 }
    #[inline]
    fn tick(&mut self) -> f32 {
        self.w = if self.on { (self.w + self.step).min(1.0) } else { (self.w - self.step).max(0.0) };
        self.w
    }
}

const RING: usize = 1024; // crossfeed delay line; 700 us fits up to ~1.4 MHz

// ---- the chain ----------------------------------------------------------------------------

pub struct Dsp {
    fs: f32,
    last: Option<Settings>,
    curve_key: Option<(Harm, u32, u32, [u32; 5], [u32; 5])>,
    os: usize,
    // B-Mode
    bmode: Fade,
    pre: f32,
    shelf: [Iir; 2],
    // Harmonics
    harm: Fade,
    table: Vec<f32>,
    drive_in: f32,
    makeup: f32,
    sat: bool,
    hos: Oversampler,
    hp: [Iir; 2],
    // Crossfeed
    feed: Fade,
    direct: f32,
    cross: f32,
    lp_a: f32,
    flat: bool,
    lp: [f32; 2],
    ring: [Vec<f32>; 2],
    wpos: usize,
    delay: f32,
    // Gain
    gain: f32,
    gain_to: f32,
    gain_k: f32,
    // Clip guard
    guard: Fade,
    clip: Vec<f32>,
    gos: Oversampler,
    thr: f32,
    env: f32,
    att: f32,
    rel: f32,
}

impl Dsp {
    pub fn new(fs: f32) -> Self {
        let fade = Fade { w: 0.0, on: false, step: 1.0 / (FADE_S * fs) };
        let mut clip = vec![0.0; N];
        soft_clip_curve(&mut clip);
        let mut d = Dsp {
            fs, last: None, curve_key: None, os: 2,
            bmode: fade, pre: 1.0, shelf: [Iir::default(); 2],
            harm: fade, table: vec![0.0; N], drive_in: 1.0, makeup: 1.0, sat: false,
            hos: Oversampler::new(), hp: [Iir::default(); 2],
            feed: fade, direct: 1.0, cross: 0.0, lp_a: 0.0, flat: false, lp: [0.0; 2],
            ring: [vec![0.0; RING], vec![0.0; RING]], wpos: 0, delay: 0.0,
            gain: 1.0, gain_to: 1.0, gain_k: 1.0 - (-1.0 / (0.01 * fs)).exp(),
            guard: fade, clip, gos: Oversampler::new(), thr: 1.0, env: 0.0,
            att: 1.0 - (-1.0 / (0.001 * fs)).exp(), rel: 1.0 - (-1.0 / (0.1 * fs)).exp(),
        };
        d.set(&Settings::default());
        d
    }

    pub fn reset(&mut self) {
        let last = self.last.take();
        *self = Dsp::new(self.fs);
        if let Some(s) = last { self.set(&s) }
        self.snap();
    }

    // Jump every fade and the gain to where it is heading (start of playback: nothing to click).
    fn snap(&mut self) {
        for f in [&mut self.bmode, &mut self.harm, &mut self.feed, &mut self.guard] { f.w = if f.on { 1.0 } else { 0.0 } }
        self.gain = self.gain_to;
    }

    // Cheap unless something changed; a new Harmonics curve costs well under a millisecond.
    pub fn set(&mut self, s: &Settings) {
        if self.last == Some(*s) { return }
        let fs = self.fs as f64;
        if s.os != self.os {
            self.os = s.os.min(MAX_OS);
            self.hos.reset();
            self.gos.reset();
        }

        // B-Mode (0 dB is the same as off)
        let lifts = s.bmode && s.bmode_db > 0.0;
        self.bmode.on = s.bmode && s.bmode_db != 0.0;
        if self.bmode.on {
            let (b, a) = shelf_coefs(fs, s.bmode_hz as f64, s.bmode_db as f64);
            self.shelf.iter_mut().for_each(|f| f.set(b, a));
            self.pre = if lifts { 10f32.powf(-s.bmode_db / 20.0) } else { 1.0 }; // off: a stage fades out as it was
        }

        // Harmonics
        let was = self.harm.on;
        self.harm.on = s.harm != Harm::Off;
        if self.harm.on && self.harm.w == 0.0 && !was {
            self.hos.reset();
            self.hp.iter_mut().for_each(Iir::reset);
        }
        if self.harm.on {
            self.sat = matches!(s.harm, Harm::Sat(_));
            let drive = if self.sat { 1.0 } else { 10f32.powf(s.drive_db.min(5.0) / 20.0) };
            self.drive_in = drive / SPAN;
            self.makeup = 1.0 / drive;
        }
        if self.harm.on && self.sat {
            let (b, a) = highpass_coefs(fs * (1 << self.os) as f64, s.hp_hz as f64);
            self.hp.iter_mut().for_each(|f| f.set(b, a));
        }
        let key = (s.harm, if self.sat { s.drive_db.to_bits() } else { 0 }, s.mix.to_bits(),
            if s.harm == Harm::Custom { s.levels.map(f32::to_bits) } else { [0; 5] },
            if s.harm == Harm::Custom { s.phases.map(f32::to_bits) } else { [0; 5] });
        if self.harm.on && self.curve_key != Some(key) {
            match s.harm {
                Harm::Tube(t) => (0..N).for_each(|i| self.table[i] = tube_point(t, i)),
                Harm::Custom => harmonics_curve(&s.levels, &s.phases, &mut self.table),
                Harm::Sat(sat) => saturator_curve(sat, s.drive_db, &mut self.table),
                Harm::Off => {}
            }
            // Mix blends with a straight line inside the curve, so there is no dry path to comb against.
            for (i, v) in self.table.iter_mut().enumerate() {
                *v = s.mix * *v + (1.0 - s.mix) * SPAN * (2.0 * i as f32 / (N - 1) as f32 - 1.0);
            }
            self.curve_key = Some(key);
        }

        // Crossfeed
        self.feed.on = s.feed != Feed::Off;
        let db = match s.feed {
            Feed::Off => 0.0,
            Feed::Light => 9.5,
            Feed::Medium => 6.0,
            Feed::Strong => 4.5,
            Feed::Custom => s.feed_db,
            Feed::Mono => 0.0,
            Feed::Resistor => 20.0 * (1.0 + 10f32.powf(s.feed_res - s.feed_src)).log10(),
        };
        let amount = 10f32.powf(-db / 20.0);
        if self.feed.on {
            self.direct = 1.0 / (1.0 + amount);
            self.cross = amount / (1.0 + amount);
            self.flat = matches!(s.feed, Feed::Mono | Feed::Resistor);
            let (hz, us) = if s.feed == Feed::Custom { (s.feed_hz, s.feed_us) } else { (700.0, 280.0) };
            self.lp_a = (-2.0 * std::f32::consts::PI * hz / self.fs).exp();
            self.delay = if self.flat { 0.0 } else { (us * 1e-6 * self.fs).min((RING - 2) as f32) };
        }

        // Gain
        self.gain_to = 10f32.powf(s.gain_db / 20.0);

        // Clip guard: on only while something can push peaks past full scale (page.js overshootDb).
        let tube_over = match s.harm {
            Harm::Off => 0.0,
            Harm::Sat(_) => 6.5, // the high-pass is always on here
            _ => 0.5,
        };
        let over = s.gain_db.max(0.0) + if lifts { BEEF_OVER_DB } else { 0.0 } + tube_over;
        self.guard.on = s.guard && over > 0.0;
        let slope = 1.0 - 1.0 / GUARD_RATIO;
        self.thr = 10f32.powf((GUARD_CEILING_DB - over / GUARD_RATIO) / slope / 20.0);

        if self.last.is_none() { self.snap() }
        self.last = Some(*s);
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let k = self.os;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (mut x, mut y) = (*l, *r);

            if !self.bmode.idle() {
                let w = self.bmode.tick();
                let (a, b) = (self.shelf[0].run(x * self.pre), self.shelf[1].run(y * self.pre));
                x += w * (a - x);
                y += w * (b - y);
            }

            if !self.harm.idle() {
                let w = self.harm.tick();
                let (table, din, mk, sat) = (&self.table, self.drive_in, self.makeup, self.sat);
                let [hl, hr] = &mut self.hp;
                let [a, b] = self.hos.run([x, y], k, |[u, v]| [shape(table, hl, u, din, mk, sat), shape(table, hr, v, din, mk, sat)]);
                x += w * (a - x);
                y += w * (b - y);
            }

            if !self.feed.idle() {
                let w = self.feed.tick();
                let (fx, fy) = if self.flat { (x, y) } else {
                    let a = self.lp_a;
                    self.lp[0] = (1.0 - a) * x + a * self.lp[0];
                    self.lp[1] = (1.0 - a) * y + a * self.lp[1];
                    (self.lp[0], self.lp[1])
                };
                self.wpos = (self.wpos + 1) % RING;
                self.ring[0][self.wpos] = fx;
                self.ring[1][self.wpos] = fy;
                let p = self.wpos as f32 + RING as f32 - self.delay;
                let (i, t) = (p as usize, p.fract());
                let read = |ring: &[f32]| {
                    let (a, b) = (ring[i % RING], ring[(i + 1) % RING]);
                    a + t * (b - a)
                };
                let (cx, cy) = (read(&self.ring[0]), read(&self.ring[1]));
                let (ox, oy) = (self.direct * x + self.cross * cy, self.direct * y + self.cross * cx);
                x += w * (ox - x);
                y += w * (oy - y);
            }

            self.gain += (self.gain_to - self.gain) * self.gain_k;
            x *= self.gain;
            y *= self.gain;

            if !self.guard.idle() {
                let w = self.guard.tick();
                let peak = x.abs().max(y.abs());
                let target = if peak > self.thr { 20.0 * (peak / self.thr).log10() * (1.0 - 1.0 / GUARD_RATIO) } else { 0.0 };
                self.env += (target - self.env) * if target > self.env { self.att } else { self.rel };
                let g = if self.env > 1e-6 { 10f32.powf(-self.env / 20.0) } else { 1.0 };
                let clip = &self.clip;
                let [a, b] = self.gos.run([x * g, y * g], k, |[u, v]| [lookup(clip, u * 0.25), lookup(clip, v * 0.25)]);
                // The down-filter rings past the clip (up to +2 dB, measured); the same curve again at
                // the base rate catches it. It barely bends anything, so it adds next to no aliasing.
                let (a, b) = if k > 0 { (lookup(clip, a * 0.25), lookup(clip, b * 0.25)) } else { (a, b) };
                x += w * (a - x);
                y += w * (b - y);
            }

            (*l, *r) = (x, y);
        }
    }
}

// Harmonics at the oversampled rate. Saturators: only the band above the high-pass goes through
// the curve; the rest comes back clean as x - hp(x), at the same rate, so both line up exactly.
#[inline]
fn shape(table: &[f32], hp: &mut Iir, x: f32, drive_in: f32, makeup: f32, sat: bool) -> f32 {
    if sat {
        let h = hp.run(x);
        lookup(table, h / SPAN) + (x - h)
    } else {
        lookup(table, x * drive_in) * makeup
    }
}

// Self-checks: cargo test --release. Benchmark: cargo test --release bench -- --ignored --nocapture
#[cfg(test)]
mod tests {
    use super::*;

    fn tone(fs: f32, hz: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / fs).sin()).collect()
    }
    // Level of `hz` in `x`, as amplitude (single DFT bin, Hann window).
    fn level(x: &[f32], fs: f32, hz: f32) -> f32 {
        let n = x.len() as f64;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n).cos();
            let ph = 2.0 * PI * hz as f64 * i as f64 / fs as f64;
            re += *v as f64 * w * ph.cos();
            im += *v as f64 * w * ph.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / (n * 0.5)) as f32
    }
    fn db(a: f32) -> f32 { 20.0 * a.log10() }

    #[test]
    fn curves_match_extension() {
        // Reference values from the extension's harmonics.js (node), at these indices.
        let refs: [(usize, f64, f64, f64); 8] = [
            (0, -1.134729676410787, -1.3734948209731592, -1.0010500078836249),
            (1000, -1.0383842533731105, -1.337133275209977, -1.0001787063849168),
            (1500, -0.5403637229124016, -0.6890010609603623, -0.9596625895620966),
            (2048, 0.0, 0.0, 0.0),
            (2600, 0.5319760291992486, 0.1606620623985506, 0.4870008997489301),
            (3072, 0.9748399792735665, 0.7465071130295918, 0.49684774817692046),
            (3500, 1.09451838249359, 0.8665016892811258, 0.4970976073364929),
            (4096, 1.0948399470535954, 0.866507113027752, 0.4971068138242012),
        ];
        let (mut a, mut b, mut c) = (vec![0.0; N], vec![0.0; N], vec![0.0; N]);
        harmonics_curve(&[-40.0, -58.0, -73.0, -86.0, -98.0], &[1.0; 5], &mut a);
        harmonics_curve(&[-10.0; 5], &[1.0, -1.0, 1.0, 1.0, 1.0], &mut b);
        saturator_curve(Sat::Asym, 12.0, &mut c);
        for (i, ra, rb, rc) in refs {
            assert!((a[i] as f64 - ra).abs() < 1e-5, "custom default at {i}: {} vs {ra}", a[i]);
            assert!((b[i] as f64 - rb).abs() < 1e-5, "custom loud at {i}: {} vs {rb}", b[i]);
            assert!((c[i] as f64 - rc).abs() < 1e-5, "asym at {i}: {} vs {rc}", c[i]);
        }
        for t in 0..6 { // every tube: 0 -> 0, small-signal gain 1
            assert!(tube_point(t, 2048).abs() < 1e-4);
            let slope = (tube_point(t, 2049) - tube_point(t, 2047)) / (4.0 * SPAN / (N - 1) as f32); // two steps apart
            assert!((slope - 1.0).abs() < 0.02, "tube {t} slope {slope}");
        }
    }

    #[test]
    fn oversampler_is_clean() {
        let fs = 48000.0;
        for k in 1..=MAX_OS {
            let mut os = Oversampler::new();
            for hz in [1000.0, 18000.0] {
                let out: Vec<f32> = tone(fs, hz, 16384).iter().map(|&v| os.run([v, -v], k, |u| u)[0]).collect();
                let g = db(level(&out[4096..], fs, hz));
                assert!(g.abs() < 0.1, "{}x at {hz} Hz: {g} dB", 1 << k);
            }
        }
        // Image rejection of the steep first stage: a 15 kHz tone upsampled 2x must leave
        // nothing at its mirror, 48 - 15 = 33 kHz.
        let mut hb = Halfband::new(halfband_coefs(100.0, 0.04));
        let up: Vec<f32> = tone(48000.0, 15000.0, 8192).iter().flat_map(|&v| { let (a, b) = hb.up([v, v]); [a[0], b[0]] }).collect();
        let image = db(level(&up[4096..], 96000.0, 33000.0));
        assert!(image < -90.0, "image {image} dB");
    }

    #[test]
    fn bmode_lifts_what_it_says() {
        let fs = 48000.0;
        let (b, a) = shelf_coefs(fs as f64, 100.0, 9.0);
        let mut f = Iir::default();
        f.set(b, a);
        let out: Vec<f32> = tone(fs, 100.0, 48000).iter().map(|&v| f.run(v)).collect();
        let g = db(level(&out[24000..], fs, 100.0));
        assert!((g - 9.0).abs() < 0.1, "shelf at 100 Hz: {g} dB");
    }

    // Switching a stage off fades from its sound to the plain one: no sample may leave the range between them.
    #[test]
    fn switching_off_does_not_jump() {
        let fs = 48000.0;
        let plain = Settings { guard: false, ..Settings::default() };
        for on in [
            Settings { bmode: true, bmode_db: 12.0, ..plain },
            Settings { harm: Harm::Sat(Sat::Hard), drive_db: 24.0, ..plain },
            Settings { feed: Feed::Light, ..plain },
        ] {
            let run = |after: Settings| {
                let mut d = Dsp::new(fs);
                d.set(&on);
                d.reset();
                let (mut l, mut r) = (tone(fs, 50.0, 9600), tone(fs, 70.0, 9600));
                d.process(&mut l[..4800], &mut r[..4800]);
                d.set(&after);
                d.process(&mut l[4800..], &mut r[4800..]);
                l
            };
            let (stay, off) = (run(on), run(plain));
            // 1 ms after the switch the fade has gone 3%: it must still sound nearly as it did
            let far = (4800..4848).fold(0f32, |m, i| m.max((off[i] - stay[i]).abs()));
            assert!(far < 0.05, "jumps by {far}");
        }
    }

    #[test]
    fn everything_on_stays_finite_and_under_full_scale() {
        let fs = 48000.0;
        let mut d = Dsp::new(fs);
        let s = Settings {
            gain_db: 6.0, bmode: true, harm: Harm::Sat(Sat::Hard), drive_db: 24.0,
            feed: Feed::Strong, os: MAX_OS, ..Settings::default()
        };
        d.set(&s);
        d.reset(); // start settled, as at the start of playback
        let (mut l, mut r) = (tone(fs, 60.0, 48000), tone(fs, 3000.0, 48000));
        d.process(&mut l, &mut r);
        let peak = l.iter().chain(&r).fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak.is_finite() && peak < 1.0, "peak {peak}");
    }

    #[test]
    #[ignore]
    fn bench() {
        let fs = 48000.0;
        let secs = 10.0;
        for (name, s) in [
            ("all off", Settings { guard: false, ..Settings::default() }),
            ("B-Mode + crossfeed + guard", Settings { bmode: true, feed: Feed::Medium, gain_db: -3.0, ..Settings::default() }),
        ].into_iter().chain((0..=MAX_OS).map(|k| ("everything on", Settings {
            bmode: true, harm: Harm::Tube(0), drive_db: 3.0, feed: Feed::Medium, gain_db: 3.0, os: k, ..Settings::default()
        }))) {
            let mut d = Dsp::new(fs);
            d.set(&s);
            d.reset();
            let (mut l, mut r) = (tone(fs, 440.0, 512), tone(fs, 660.0, 512));
            let blocks = (secs * fs / 512.0) as usize;
            let t = std::time::Instant::now();
            for _ in 0..blocks { d.process(&mut l, &mut r) }
            let used = t.elapsed().as_secs_f32() / secs * 100.0;
            println!("{name:<28} {:>2}x  {used:.3}% of one core at 48 kHz", 1 << s.os);
        }
    }
}
