//! Dual-tone (DTMF / Knox / call progress) detector on PCM using a Goertzel
//! filter bank (port of `src/tonedet.c`).

use crate::{FRAME, FS};

const TD_N: usize = 2 * FRAME;
const TD_PURITY: f64 = 0.90;
const TD_TWIST: f64 = 10.0;

const CAND: [i32; 21] = [
    350, 440, 480, 490, 606, 630, 672, 697, 743, 770, 820, 852, 941, 1052, 1162, 1209, 1297, 1336,
    1430, 1477, 1633,
];

/// Dual-tone detector state (`voc_tonedet`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToneDet {
    /// Previous frame, for a 40 ms window.
    pub hist: [i16; FRAME],
}

impl Default for ToneDet {
    fn default() -> Self {
        Self::new()
    }
}

/// Power of `x` at frequency `f` (Hz), Hann-windowed, scaled so a sinusoid of
/// amplitude `A` gives about `A^2/2` when `f` is on the tone.
fn goertzel(x: &[f64; TD_N], f: f64) -> f64 {
    let w = 2.0f64 * std::f64::consts::PI * f / FS as f64;
    let c = 2.0f64 * w.cos();
    let mut s1 = 0.0f64;
    let mut s2 = 0.0f64;
    for &xn in x {
        let s0 = xn + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    2.0f64 * (s1 * s1 + s2 * s2 - c * s1 * s2) / ((TD_N as f64 / 2.0f64) * (TD_N as f64 / 2.0f64))
}

impl ToneDet {
    /// Fresh detector state (`voc_tonedet_init`).
    pub fn new() -> Self {
        ToneDet { hist: [0; FRAME] }
    }

    /// Feeds one 20 ms frame (`voc_tonedet_run`). Returns `Some((f1, f2, amp))`
    /// with `f1 < f2` (Hz) and mean sinusoid amplitude `amp` if the 40 ms
    /// window ending with this frame is a clean pair of tones from the
    /// candidate list; else `None`.
    pub fn run(&mut self, input: &[i16; FRAME]) -> Option<(i32, i32, f32)> {
        let mut x = [0.0f64; TD_N];
        let mut p = [0.0f64; CAND.len()];
        let mut etot = 0.0f64;
        let mut wsum = 0.0f64;

        for (n, xn) in x.iter_mut().enumerate() {
            let w =
                0.5f64 - 0.5f64 * (2.0f64 * std::f64::consts::PI * n as f64 / TD_N as f64).cos();
            let v = if n < FRAME {
                self.hist[n] as f64
            } else {
                input[n - FRAME] as f64
            };
            *xn = v * w;
            etot += v * v * w * w;
            wsum += w * w;
        }
        self.hist = *input;
        etot /= wsum;
        if etot < 100.0f64 {
            return None;
        }
        let mut a: isize = -1;
        let mut b: isize = -1;
        for (i, &cf) in CAND.iter().enumerate() {
            p[i] = goertzel(&x, cf as f64);
            if a < 0 || p[i] > p[a as usize] {
                b = a;
                a = i as isize;
            } else if b < 0 || p[i] > p[b as usize] {
                b = i as isize;
            }
        }
        let au = a as usize;
        let bu = b as usize;
        if (p[au] + p[bu]) < TD_PURITY * etot {
            return None;
        }
        if 10.0f64 * (p[au] / (p[bu] + 1e-9f64)).log10() > TD_TWIST {
            return None;
        }
        let (f1, f2) = if CAND[au] < CAND[bu] {
            (CAND[au], CAND[bu])
        } else {
            (CAND[bu], CAND[au])
        };
        let amp = (0.5f64 * ((2.0f64 * p[au]).sqrt() + (2.0f64 * p[bu]).sqrt())) as f32;
        Some((f1, f2, amp))
    }
}
