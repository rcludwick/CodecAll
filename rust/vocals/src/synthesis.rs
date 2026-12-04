//! MBE speech synthesis from model parameters (port of `src/synthesis.c`).
//!
//! Voiced part (US 5,701,390, expired): one sinusoid per voiced harmonic,
//! harmonic `l` of the previous frame paired with harmonic `l` of the current
//! one. Each harmonic's phase at a frame boundary is `l` times the running
//! phase of the fundamental plus a phase regenerated from the shape of the
//! spectral envelope around it.
//!
//! Before synthesis the spectral amplitudes are sharpened (US 5,247,579,
//! expired): a first-order all-pole fit gives a smoothed envelope, and
//! amplitudes above it (formants) are raised, those below it lowered, with
//! frame energy restored.
//!
//! Unvoiced part: random-phase spectrum shaped per unvoiced harmonic band,
//! inverse FFT, Hann window, 50% overlap-add.

use crate::analysis::num_harmonics;
use crate::fft::Fft;
use crate::{Params, FRAME, FS, MAX_HARM};

const SY_N: usize = FRAME;
const SY_NFFT: usize = 512;
const SY_TWOPI: f32 = std::f32::consts::TAU;
/// Cross-fade length, samples.
const SY_BETA: usize = 50;
/// Phase regeneration kernel half-length.
const SY_D: usize = 19;
/// Kernel scale.
const SY_LAMBDA: f32 = 0.44;
/// log2 roll-off per harmonic beyond L.
const SY_GAMMA: f32 = 0.72;

/// MBE speech synthesizer (`voc_synth`).
#[derive(Clone, Debug)]
pub struct Synth {
    prev: Params,
    /// Phase of the fundamental.
    psi: f32,
    /// Regenerated phases of `prev`.
    phi: [f32; MAX_HARM + 1],
    /// Cross-fade window, `ws[i] = w(i)`.
    ws: [f32; SY_N + 1],
    uv_tail: [f32; SY_N],
    hann: [f32; 2 * SY_N],
    rng: u32,
    fft: Fft,
    re: [f32; SY_NFFT],
    im: [f32; SY_NFFT],
}

impl Synth {
    /// Allocate and initialise a synthesizer (`voc_synth_new`).
    /// A zero `seed` defaults to `0x1234_5678`.
    pub fn new(seed: u32) -> Self {
        let fft = Fft::new(SY_NFFT).expect("SY_NFFT is a power of two");
        let mut hann = [0.0f32; 2 * SY_N];
        for (n, h) in hann.iter_mut().enumerate() {
            *h = 0.5f32 - 0.5f32 * (SY_TWOPI * n as f32 / (2 * SY_N) as f32).cos();
        }
        // Trapezoid: 1 for |n| <= (N-B)/2, linear to 0 at (N+B)/2;
        // w(n) + w(n-N) = 1 over the frame.
        let mut ws = [0.0f32; SY_N + 1];
        for (n, dst) in ws.iter_mut().enumerate() {
            let w = ((SY_N + SY_BETA) as f32 - 2.0f32 * n as f32) / (2.0f32 * SY_BETA as f32);
            *dst = w.clamp(0.0f32, 1.0f32);
        }
        let mut prev = Params::default();
        prev.w0 = SY_TWOPI * 100.0f32 / FS as f32;
        prev.l = num_harmonics(prev.w0);

        Synth {
            prev,
            psi: 0.0,
            phi: [0.0; MAX_HARM + 1],
            ws,
            uv_tail: [0.0; SY_N],
            hann,
            rng: if seed != 0 { seed } else { 0x1234_5678 },
            fft,
            re: [0.0; SY_NFFT],
            im: [0.0; SY_NFFT],
        }
    }

    fn rnd01(&mut self) -> f32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 * (1.0f32 / 16_777_216.0f32)
    }

    fn synth_voiced(&mut self, cur: &Params, out: &mut [f32; SY_N]) {
        let pi_f32 = std::f64::consts::PI as f32;
        let pw = self.prev.w0;
        let cw = cur.w0;
        let psi1 = wrap(self.psi + 0.5f32 * SY_N as f32 * (pw + cw));
        let mut phi = [0.0f32; MAX_HARM + 1];
        let smooth = (cw - pw).abs() < 0.1f32 * cw;
        let l_max = self.prev.l.max(cur.l);

        regen_phase(cur, &mut phi);
        for l in 1..=l_max {
            let lu = l as usize;
            let lf = l as f32;
            let vp = l <= self.prev.l && self.prev.voiced[lu] != 0 && lf * pw < pi_f32;
            let vc = l <= cur.l && cur.voiced[lu] != 0 && lf * cw < pi_f32;
            let th0 = if vp {
                wrap(lf * self.psi + self.phi[lu])
            } else {
                0.0f32
            };
            let th1 = if vc {
                wrap(lf * psi1 + phi[lu])
            } else {
                0.0f32
            };
            if vp && vc && smooth && l < 8 {
                let d = th1 - th0 - lf * 0.5f32 * SY_N as f32 * (pw + cw);
                let dw = (d - SY_TWOPI * ((d + pi_f32) / SY_TWOPI).floor()) / SY_N as f32;
                let a = lf * (cw - pw) / (2.0f32 * SY_N as f32);
                for (i, o) in out.iter_mut().enumerate() {
                    let if32 = i as f32;
                    let amp = self.ws[i] * self.prev.amp[lu] + self.ws[SY_N - i] * cur.amp[lu];
                    *o += amp * (th0 + (lf * pw + dw) * if32 + a * if32 * if32).cos();
                }
                continue;
            }
            if vp {
                for (i, o) in out.iter_mut().enumerate() {
                    if self.ws[i] > 0.0f32 {
                        *o += self.ws[i] * self.prev.amp[lu] * (th0 + lf * pw * i as f32).cos();
                    }
                }
            }
            if vc {
                for (i, o) in out.iter_mut().enumerate() {
                    if self.ws[SY_N - i] > 0.0f32 {
                        *o += self.ws[SY_N - i]
                            * cur.amp[lu]
                            * (th1 - lf * cw * (SY_N - i) as f32).cos();
                    }
                }
            }
        }
        self.psi = psi1;
        self.phi = phi;
    }

    fn synth_unvoiced(&mut self, cur: &Params, out: &mut [f32; SY_N]) {
        // Hann OLA of independent segments loses 3/4 of the power on average.
        const COMP: f32 = 1.154_700_5; // sqrt(4/3)
        let k0 = cur.w0 * SY_NFFT as f32 / SY_TWOPI;
        let mut any = false;

        self.re.fill(0.0);
        self.im.fill(0.0);
        for l in 1..=cur.l {
            let lu = l as usize;
            if cur.voiced[lu] != 0 || cur.amp[lu] <= 0.0f32 {
                continue;
            }
            let mut klo = ((l as f32 - 0.5f32) * k0).ceil() as i32;
            let mut khi = ((l as f32 + 0.5f32) * k0).ceil() as i32 - 1;
            if klo < 1 {
                klo = 1;
            }
            if khi > (SY_NFFT / 2 - 1) as i32 {
                khi = (SY_NFFT / 2 - 1) as i32;
            }
            let nb = khi - klo + 1;
            if nb <= 0 {
                continue;
            }
            // Band power M^2/2 spread over nb bins (both spectrum halves).
            let g = COMP * cur.amp[lu] * SY_NFFT as f32 / (2.0f32 * (nb as f32).sqrt());
            for k in klo as usize..=khi as usize {
                let ph = SY_TWOPI * self.rnd01();
                self.re[k] = g * ph.cos();
                self.im[k] = g * ph.sin();
                self.re[SY_NFFT - k] = self.re[k];
                self.im[SY_NFFT - k] = -self.im[k];
            }
            any = true;
        }
        if any {
            self.fft.run(&mut self.re, &mut self.im, true);
        }
        for n in 0..SY_N {
            out[n] += self.uv_tail[n] + self.re[n] * self.hann[n];
            self.uv_tail[n] = self.re[SY_N + n] * self.hann[SY_N + n];
        }
    }

    /// Synthesize one 160-sample PCM frame from model parameters (`voc_synthesize`).
    pub fn synthesize(&mut self, input: &Params, out: &mut [i16; FRAME]) {
        let mut ep = Params::default();
        enhance(input, &mut ep);

        let mut buf = [0.0f32; SY_N];
        self.synth_voiced(&ep, &mut buf);
        self.synth_unvoiced(&ep, &mut buf);
        for n in 0..SY_N {
            let v = buf[n].clamp(-32768.0f32, 32767.0f32);
            out[n] = v.round_ties_even() as i64 as i16;
        }
        self.prev = ep;
    }
}

fn wrap(ph: f32) -> f32 {
    let ph = ph % SY_TWOPI;
    if ph < 0.0f32 {
        ph + SY_TWOPI
    } else {
        ph
    }
}

/// Regenerated phase: `phi[l] = sum over odd m, |m| <= D, of (lambda/m) *
/// B[l+m]`, where `B` is the log2 magnitude, 0 at `l = 0`, mirrored for
/// `l < 0` and extrapolated with a falling slope above `L`.
fn regen_phase(p: &Params, phi: &mut [f32; MAX_HARM + 1]) {
    let mut b = [0.0f32; MAX_HARM + SY_D + 1];
    let l_cnt = p.l;

    b[0] = 0.0;
    for l in 1..=l_cnt as usize {
        b[l] = (if p.amp[l] > 1.0f32 { p.amp[l] } else { 1.0f32 }).log2();
    }
    for l in (l_cnt + 1)..=(l_cnt + SY_D as i32) {
        b[l as usize] = b[l_cnt as usize] - SY_GAMMA * (l - l_cnt) as f32;
    }
    for l in 1..=l_cnt {
        let mut sum = 0.0f32;
        let mut m = 1i32;
        while m <= SY_D as i32 {
            sum += (b[(l + m) as usize] - b[(l - m).unsigned_abs() as usize]) / m as f32;
            m += 2;
        }
        phi[l as usize] = SY_LAMBDA * sum;
    }
}

/// Formant enhancement, US 5,247,579 Eq. (3)-(6).
pub(crate) fn enhance(input: &Params, p: &mut Params) {
    let mut r0 = 0.0f32;
    let mut r1 = 0.0f32;
    let mut e = 0.0f32;
    let mut mx = 0.0f32;

    *p = *input;
    for &a in &input.amp[1..=p.l as usize] {
        if a > mx {
            mx = a;
        }
    }
    if mx <= 0.0f32 {
        return;
    }
    for l in 1..=p.l {
        let m = input.amp[l as usize] / mx;
        r0 += m * m;
        r1 += m * m * (input.w0 * l as f32).cos();
    }
    if r0 * r0 - r1 * r1 <= 0.0f32 {
        return;
    }
    let k = 0.96f32 * std::f64::consts::PI as f32 / (input.w0 * r0 * (r0 * r0 - r1 * r1));
    for l in 1..=p.l {
        let lu = l as usize;
        let m = input.amp[lu] / mx;
        let w = m.sqrt()
            * (k * (r0 * r0 + r1 * r1 - 2.0f32 * r0 * r1 * (input.w0 * l as f32).cos()))
                .powf(0.25f32);
        p.amp[lu] = (if w > 1.2f32 { 1.2f32 } else { w }) * m;
        e += p.amp[lu] * p.amp[lu];
    }
    let g = mx * (r0 / e).sqrt();
    for l in 1..=p.l as usize {
        p.amp[l] *= g;
    }
}
