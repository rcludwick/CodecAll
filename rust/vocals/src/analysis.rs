//! MBE parameter estimation: pitch, V/UV, spectral magnitudes (port of
//! `src/analysis.c`).
//!
//! Method (all standard textbook/academic techniques):
//! 1. A Hamming window of 321 samples centred on the analysis point is
//!    transformed with a 1024-point FFT.
//! 2. For each candidate fundamental the spectrum is partitioned into
//!    harmonic bands and each band is least-squares fitted with the window
//!    transform centred on the harmonic. The normalised residual over the
//!    whole 0..3.8 kHz range is the pitch error `E(f0)`.
//! 3. Coarse log-spaced grid search, golden-section refinement of local
//!    minima, then the highest `f0` whose error is within a tolerance of the
//!    global minimum is chosen (sub-multiples of the true pitch fit equally
//!    well, so preferring the highest avoids octave-down errors).
//! 4. Per band: voiced if the harmonic fit explains most of the band energy.
//!    Magnitude = equivalent sinusoid amplitude derived from band energy.

use crate::fft::Fft;
use crate::{Params, BW_MAX, F0_MAX, F0_MIN, FRAME, FS, MAX_HARM};

const AN_M: usize = 160;
const AN_N: usize = 2 * AN_M + 1;
const AN_NFFT: usize = 1024;
/// Oversampling of the window transform table.
const AN_OS: usize = 16;
/// Kernel half-width, FFT bins.
const AN_KSPAN: usize = 8;
/// Coarse pitch grid ratio.
const AN_GRID: f32 = 1.004;
const AN_MAXCAND: usize = 12;
const AN_REFINE_IT: usize = 20;
/// Previous frame counts as voiced below this.
const AN_TRACK_ERR: f32 = 0.35;
/// +/-20% continuation window.
const AN_TRACK_RANGE: f32 = 1.2;
/// Band residual below this => voiced.
const AN_VUV_TH: f32 = 0.4;
const AN_NOISE_FIT: f32 = 5.3;
const AN_NOISE_UV: f32 = 0.6;
const AN_FLOOR_N: usize = 100;
const AN_FLOOR_DB: f32 = 6.0;
const AN_FLOOR_MAX: f32 = -45.0;
const AN_FLOOR_ERR: f32 = 0.1;

/// Number of harmonics used for a given fundamental `w0` (radians/sample)
/// (`voc_num_harmonics`).
pub fn num_harmonics(w0: f32) -> i32 {
    let f0 = w0 * FS as f32 / (2.0f32 * std::f64::consts::PI as f32);
    let mut l = (BW_MAX / f0) as i32;
    if l < 1 {
        l = 1;
    }
    if l > MAX_HARM as i32 {
        l = MAX_HARM as i32;
    }
    l
}

/// MBE speech analyzer (`voc_analyzer`).
#[derive(Clone, Debug)]
pub struct Analyzer {
    hist: [f32; AN_N],
    win: [f32; AN_N],
    wtab: [f32; AN_KSPAN * AN_OS + 2],
    /// Sum over all bins of |W(k)|^2.
    wnorm: f32,
    /// DC blocker state.
    hp_x1: f32,
    hp_y1: f32,
    prev_f0: f32,
    /// Pitch fit error of the previous frame.
    prev_err: f32,
    /// Recent frame energies, for the floor.
    ehist: [f32; AN_FLOOR_N],
    eh_n: usize,
    eh_i: usize,
    fft: Fft,
    re: [f32; AN_NFFT],
    im: [f32; AN_NFFT],
    pw: [f32; AN_NFFT / 2 + 1],
    /// `cpw[k]` = sum of `pw[0..k]`.
    cpw: [f64; AN_NFFT / 2 + 2],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    /// Allocate and initialise an analyzer (`voc_analyzer_new`).
    pub fn new() -> Self {
        let nbig = AN_NFFT * AN_OS;
        let fft = Fft::new(AN_NFFT).expect("AN_NFFT is a power of two");
        let big = Fft::new(nbig).expect("nbig is a power of two");
        let mut br = vec![0.0f32; nbig];
        let mut bi = vec![0.0f32; nbig];
        let mut win = [0.0f32; AN_N];
        let mut e = 0.0f64;

        for (n, w) in win.iter_mut().enumerate() {
            *w = (0.54f64
                - 0.46f64 * (2.0f64 * std::f64::consts::PI * n as f64 / (AN_N - 1) as f64).cos())
                as f32;
            e += (*w * *w) as f64;
        }
        let wnorm = (e * AN_NFFT as f64) as f32;

        // Window transform, window centred on time 0 so the transform is real.
        for n in -(AN_M as isize)..=(AN_M as isize) {
            let idx = (n + nbig as isize) as usize % nbig;
            br[idx] = win[(n + AN_M as isize) as usize];
        }
        big.run(&mut br, &mut bi, false);
        let mut wtab = [0.0f32; AN_KSPAN * AN_OS + 2];
        wtab.copy_from_slice(&br[..AN_KSPAN * AN_OS + 2]);

        Analyzer {
            hist: [0.0; AN_N],
            win,
            wtab,
            wnorm,
            hp_x1: 0.0,
            hp_y1: 0.0,
            prev_f0: 100.0,
            prev_err: 1.0,
            ehist: [0.0; AN_FLOOR_N],
            eh_n: 0,
            eh_i: 0,
            fft,
            re: [0.0; AN_NFFT],
            im: [0.0; AN_NFFT],
            pw: [0.0; AN_NFFT / 2 + 1],
            cpw: [0.0; AN_NFFT / 2 + 2],
        }
    }

    /// Window transform at an offset of `d` FFT bins (linear interpolation).
    fn wt(&self, d: f32) -> f32 {
        let x = d.abs() * AN_OS as f32;
        let i = x as i32;
        if i >= (AN_KSPAN * AN_OS) as i32 {
            return 0.0;
        }
        let fr = x - i as f32;
        let iu = i as usize;
        self.wtab[iu] + fr * (self.wtab[iu + 1] - self.wtab[iu])
    }

    /// Least-squares fit of one harmonic at bin position `kc` over bins
    /// `[klo, khi]`. Returns `(explained_energy, eband)`.
    fn band_fit(&self, kc: f32, klo: i32, khi: i32) -> (f32, f32) {
        let mut sr = 0.0f32;
        let mut si = 0.0f32;
        let mut sw = 0.0f32;
        let eband = (self.cpw[(khi + 1) as usize] - self.cpw[klo as usize]) as f32;
        let mut k0 = (kc - AN_KSPAN as f32).ceil() as i32;
        let mut k1 = (kc + AN_KSPAN as f32).floor() as i32;
        if k0 < klo {
            k0 = klo;
        }
        if k1 > khi {
            k1 = khi;
        }
        for k in k0..=k1 {
            let w = self.wt(k as f32 - kc);
            let ku = k as usize;
            sr += self.re[ku] * w;
            si += self.im[ku] * w;
            sw += w * w;
        }
        let fit = if sw > 0.0 {
            (sr * sr + si * si) / sw
        } else {
            0.0
        };
        (fit, eband)
    }

    fn fit_error(&self, f0: f32, etot: f32, kmax: i32) -> f32 {
        let k0 = f0 * AN_NFFT as f32 / FS as f32;
        let mut sum = 0.0f32;
        let l_cnt = num_harmonics(2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32);
        for l in 1..=l_cnt {
            let (klo, khi) = band_edges(k0, l, kmax);
            if klo > khi {
                break;
            }
            let (fit, _eb) = self.band_fit(l as f32 * k0, klo, khi);
            sum += fit;
        }
        1.0f32 - sum / etot
    }

    /// Golden-section minimisation of `fit_error` on `[lo, hi]`.
    fn refine(&self, mut lo: f32, mut hi: f32, etot: f32, kmax: i32) -> (f32, f32) {
        const G: f32 = 0.618_034;
        let mut x1 = hi - G * (hi - lo);
        let mut x2 = lo + G * (hi - lo);
        let mut e1 = self.fit_error(x1, etot, kmax);
        let mut e2 = self.fit_error(x2, etot, kmax);
        for _ in 0..AN_REFINE_IT {
            if e1 < e2 {
                hi = x2;
                x2 = x1;
                e2 = e1;
                x1 = hi - G * (hi - lo);
                e1 = self.fit_error(x1, etot, kmax);
            } else {
                lo = x1;
                x1 = x2;
                e1 = e2;
                x2 = lo + G * (hi - lo);
                e2 = self.fit_error(x2, etot, kmax);
            }
        }
        if e1 < e2 {
            (x1, e1)
        } else {
            (x2, e2)
        }
    }

    fn estimate_pitch(&self, etot: f32, kmax: i32) -> (f32, f32) {
        let mut cf = [0.0f32; 600];
        let mut ce = [0.0f32; 600];
        let mut rf = [0.0f32; AN_MAXCAND];
        let mut re_ = [0.0f32; AN_MAXCAND];
        let mut idx = [0usize; AN_MAXCAND];
        let mut nc = 0usize;
        let mut nm = 0usize;

        let mut f = F0_MIN;
        while f <= F0_MAX && nc < 600 {
            cf[nc] = f;
            ce[nc] = self.fit_error(f, etot, kmax);
            nc += 1;
            f *= AN_GRID;
        }

        // Collect the AN_MAXCAND deepest local minima.
        for i in 0..nc {
            let lm = (i == 0 || ce[i] <= ce[i - 1]) && (i == nc - 1 || ce[i] <= ce[i + 1]);
            if !lm {
                continue;
            }
            if nm < AN_MAXCAND {
                idx[nm] = i;
                nm += 1;
            } else {
                let mut w = 0usize;
                for j in 1..nm {
                    if ce[idx[j]] > ce[idx[w]] {
                        w = j;
                    }
                }
                if ce[i] < ce[idx[w]] {
                    idx[w] = i;
                }
            }
        }

        let mut emin = 2.0f32;
        for j in 0..nm {
            let i0 = idx[j];
            let lo = if i0 > 0 { cf[i0 - 1] } else { cf[i0] };
            let hi = if i0 < nc - 1 { cf[i0 + 1] } else { cf[i0] };
            let (f_ref, e_ref) = self.refine(lo, hi, etot, kmax);
            rf[j] = f_ref;
            re_[j] = e_ref;
            if re_[j] < emin {
                emin = re_[j];
            }
        }

        let tol = 0.05f32 + 0.3f32 * emin;
        let mut best = 0.0f32;
        let mut best_err = emin;

        // Pitch tracking: after a well-voiced frame, keep the candidate that
        // continues the previous pitch if it fits nearly as well as the best.
        if self.prev_err < AN_TRACK_ERR {
            let mut te = 2.0f32;
            for j in 0..nm {
                let r = rf[j] / self.prev_f0;
                if r > 1.0f32 / AN_TRACK_RANGE && r < AN_TRACK_RANGE && re_[j] < te {
                    te = re_[j];
                    best = rf[j];
                }
            }
            if best > 0.0 && te <= emin + tol {
                return (best, te);
            }
            best = 0.0;
        }
        for j in 0..nm {
            if re_[j] <= emin + tol && rf[j] > best {
                best = rf[j];
                best_err = re_[j];
            }
        }
        (if best > 0.0 { best } else { self.prev_f0 }, best_err)
    }

    /// Analyze one 160-sample PCM frame into model parameters (`voc_analyze`).
    pub fn analyze(&mut self, input: &[i16; FRAME], p: &mut Params) {
        let kmax = (BW_MAX * AN_NFFT as f32 / FS as f32) as i32;
        let mut etot = 0.0f32;

        // Shift history and append DC-blocked input.
        self.hist.copy_within(FRAME..AN_N, 0);
        for (n, &s) in input.iter().enumerate() {
            let x = s as f32;
            let y = x - self.hp_x1 + 0.995f32 * self.hp_y1;
            self.hp_x1 = x;
            self.hp_y1 = y;
            self.hist[AN_N - FRAME + n] = y;
        }

        self.re.fill(0.0);
        self.im.fill(0.0);
        for n in -(AN_M as isize)..=(AN_M as isize) {
            let idx = (n + AN_NFFT as isize) as usize % AN_NFFT;
            let h = (n + AN_M as isize) as usize;
            self.re[idx] = self.hist[h] * self.win[h];
        }
        self.fft.run(&mut self.re, &mut self.im, false);
        self.cpw[0] = 0.0;
        for k in 0..=AN_NFFT / 2 {
            self.pw[k] = self.re[k] * self.re[k] + self.im[k] * self.im[k];
            self.cpw[k + 1] = self.cpw[k] + self.pw[k] as f64;
        }
        for &v in &self.pw[1..=kmax as usize] {
            etot += v;
        }

        *p = Params::default();
        if etot < self.wnorm * 1e-2f32 {
            // Digital silence (rms well under 1 LSB): keep pitch, no energy.
            p.w0 = 2.0f32 * std::f64::consts::PI as f32 * self.prev_f0 / FS as f32;
            p.l = num_harmonics(p.w0);
            self.prev_err = 1.0;
            return;
        }

        self.ehist[self.eh_i] = etot;
        self.eh_i = (self.eh_i + 1) % AN_FLOOR_N;
        if self.eh_n < AN_FLOOR_N {
            self.eh_n += 1;
        }
        let mut efloor = etot;
        for &v in &self.ehist[..self.eh_n] {
            if v < efloor {
                efloor = v;
            }
        }

        let (f0, err) = self.estimate_pitch(etot, kmax);
        self.prev_f0 = f0;
        self.prev_err = err;
        p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
        p.l = num_harmonics(p.w0);
        let k0 = f0 * AN_NFFT as f32 / FS as f32;
        let mu = AN_NOISE_FIT / k0;
        let noise = err / (1.0f32 - if mu > 0.85f32 { 0.85f32 } else { mu }) > AN_NOISE_UV
            || (self.eh_n >= AN_FLOOR_N / 4
                && err > AN_FLOOR_ERR
                && etot < efloor * 10.0f32.powf(AN_FLOOR_DB / 10.0f32)
                && efloor
                    < self.wnorm
                        * 0.5f32
                        * 32768.0f32
                        * 32768.0f32
                        * 10.0f32.powf(AN_FLOOR_MAX / 10.0f32));

        for l in 1..=p.l {
            let (klo, khi) = band_edges(k0, l, kmax);
            if klo > khi {
                break;
            }
            let (fit, eb) = self.band_fit(l as f32 * k0, klo, khi);
            let lu = l as usize;
            p.amp[lu] = 2.0f32 * (eb / self.wnorm).sqrt();
            if eb < etot * 1e-5f32 {
                p.voiced[lu] = u8::from(err < 0.3f32);
            } else {
                p.voiced[lu] = u8::from((1.0f32 - fit / eb) < AN_VUV_TH);
            }
            if noise {
                p.voiced[lu] = 0;
            }
        }
    }
}

fn band_edges(k0: f32, l: i32, kmax: i32) -> (i32, i32) {
    let mut klo = ((l as f32 - 0.5f32) * k0).ceil() as i32;
    let mut khi = ((l as f32 + 0.5f32) * k0).ceil() as i32 - 1;
    if klo < 1 {
        klo = 1;
    }
    if khi > kmax {
        khi = kmax;
    }
    (klo, khi)
}
