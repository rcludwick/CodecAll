//! Fixed-point MBE speech synthesizer (port of `src/synthesis_fx.c`,
//! corresponding to `make FIXED=1`).
//!
//! Uses `tables::cos_q15()` (shared with `src/costab_fx.c`) for integer
//! per-sample phase synthesis and a 512-point Q15 inverse FFT for unvoiced
//! bands.

use crate::analysis::num_harmonics;
use crate::synthesis::enhance;
use crate::{tables, Params, FRAME, FS, MAX_HARM};

const SY_N: usize = FRAME;
const SY_NFFT: usize = 512;
const SY_LOG2: usize = 9;
const SY_TWOPI: f32 = std::f32::consts::TAU;
const SY_BETA: i32 = 50;
const SY_D: usize = 19;
const SY_LAMBDA: f32 = 0.44;
const SY_GAMMA: f32 = 0.72;
const AMP_MAX: f32 = 65536.0;

/// Fixed-point MBE speech synthesizer (`voc_synth` under `VOC_FIXED_SYNTH`).
#[derive(Clone, Debug)]
pub struct SynthFx {
    prev: Params,
    psi: u32,
    phi: [u32; MAX_HARM + 1],
    ws: [i32; SY_N + 1],
    uv_tail: [i32; SY_N],
    hann: [i16; 2 * SY_N],
    rng: u32,
    re: [i32; SY_NFFT],
    im: [i32; SY_NFFT],
}

fn cos_q15(ph: u32) -> i32 {
    let i = (ph >> 22) as usize;
    let fr = ((ph >> 6) & 0xFFFF) as i64;
    let tab = tables::cos_q15();
    let a = tab[i] as i32;
    let b = tab[i + 1] as i32;
    a + (((b - a) as i64 * fr) >> 16) as i32
}

fn sin_q15(ph: u32) -> i32 {
    cos_q15(ph.wrapping_sub(0x4000_0000))
}

fn w_to_inc(w: f32) -> u32 {
    ((w * (4_294_967_296.0f32 / SY_TWOPI) * 0.5f32).round_ties_even() as i64 as u32).wrapping_mul(2)
}

fn rad_to_ph(mut r: f32) -> u32 {
    r -= SY_TWOPI * (r / SY_TWOPI + 0.5f32).floor();
    ((r * (2_147_483_648.0f32 / SY_TWOPI)).round_ties_even() as i64 as i32 as u32).wrapping_mul(2)
}

fn amp_q12(mut a: f32) -> i32 {
    if a > AMP_MAX {
        a = AMP_MAX;
    }
    if a > 0.0f32 {
        (a * 4096.0f32).round_ties_even() as i64 as i32
    } else {
        0
    }
}

fn regen_phase(p: &Params, phi: &mut [u32; MAX_HARM + 1]) {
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
        phi[l as usize] = rad_to_ph(SY_LAMBDA * sum);
    }
}

fn ifft_q(re: &mut [i32; SY_NFFT], im: &mut [i32; SY_NFFT]) {
    for i in 0..SY_NFFT {
        let mut r = 0usize;
        for b in 0..SY_LOG2 {
            if i & (1 << b) != 0 {
                r |= 1 << (SY_LOG2 - 1 - b);
            }
        }
        if r > i {
            re.swap(i, r);
            im.swap(i, r);
        }
    }
    let mut len = 2usize;
    while len <= SY_NFFT {
        let half = len >> 1;
        let step = (0x1_0000_0000u64 / len as u64) as u32;
        for k in 0..half {
            let ph = step.wrapping_mul(k as u32);
            let wr = cos_q15(ph) as i64;
            let wi = sin_q15(ph) as i64;
            let mut s = 0usize;
            while s < SY_NFFT {
                let a = s + k;
                let b = a + half;
                let tr = ((re[b] as i64 * wr - im[b] as i64 * wi) >> 15) as i32;
                let ti = ((re[b] as i64 * wi + im[b] as i64 * wr) >> 15) as i32;
                re[b] = re[a].wrapping_sub(tr);
                im[b] = im[a].wrapping_sub(ti);
                re[a] = re[a].wrapping_add(tr);
                im[a] = im[a].wrapping_add(ti);
                s += len;
            }
        }
        len <<= 1;
    }
}

impl SynthFx {
    /// Allocate and initialise a fixed-point synthesizer.
    pub fn new(seed: u32) -> Self {
        let mut hann = [0i16; 2 * SY_N];
        for (n, h) in hann.iter_mut().enumerate() {
            let ph = (((n as u64) << 32) / (2 * SY_N) as u64) as u32;
            *h = ((32767 - cos_q15(ph)) >> 1) as i16;
        }
        let mut ws = [0i32; SY_N + 1];
        for (n, dst) in ws.iter_mut().enumerate() {
            let w = (32768 * (SY_N as i32 + SY_BETA - 2 * n as i32)) / (2 * SY_BETA);
            *dst = w.clamp(0, 32768);
        }
        let mut prev = Params::default();
        prev.w0 = SY_TWOPI * 100.0f32 / FS as f32;
        prev.l = num_harmonics(prev.w0);

        SynthFx {
            prev,
            psi: 0,
            phi: [0; MAX_HARM + 1],
            ws,
            uv_tail: [0; SY_N],
            hann,
            rng: if seed != 0 { seed } else { 0x1234_5678 },
            re: [0; SY_NFFT],
            im: [0; SY_NFFT],
        }
    }

    fn xorshift(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn track(&self, out: &mut [i32; SY_N], mut ph: u32, a0: i32, a1: i32, f0: u32, f1: u32) {
        let d = (f1.wrapping_sub(f0) as i32) / SY_N as i32;
        let mut f = f0.wrapping_add((d / 2) as u32);
        for (n, o) in out.iter_mut().enumerate() {
            let a = ((self.ws[n] as i64 * a0 as i64 + self.ws[SY_N - n] as i64 * a1 as i64) >> 15)
                as i32;
            *o = o.wrapping_add(((a as i64 * cos_q15(ph) as i64) >> 19) as i32);
            ph = ph.wrapping_add(f);
            f = f.wrapping_add(d as u32);
        }
    }

    fn synth_voiced(&mut self, cur: &Params, out: &mut [i32; SY_N]) {
        let pi_f32 = std::f64::consts::PI as f32;
        let pw = self.prev.w0;
        let cw = cur.w0;
        let psi1 = self
            .psi
            .wrapping_add(w_to_inc(0.5f32 * (pw + cw)).wrapping_mul(SY_N as u32));
        let mut phi = [0u32; MAX_HARM + 1];
        let smooth = (cw - pw).abs() < 0.1f32 * cw;
        let l_max = self.prev.l.max(cur.l);

        regen_phase(cur, &mut phi);
        for l in 1..=l_max {
            let lu = l as usize;
            let lf = l as f32;
            let vp = l <= self.prev.l && self.prev.voiced[lu] != 0 && lf * pw < pi_f32;
            let vc = l <= cur.l && cur.voiced[lu] != 0 && lf * cw < pi_f32;
            let th0 = (l as u32).wrapping_mul(self.psi).wrapping_add(self.phi[lu]);
            let th1 = (l as u32).wrapping_mul(psi1).wrapping_add(phi[lu]);
            if vp && vc && smooth && l < 8 {
                let sweep = w_to_inc(0.5f32 * lf * (pw + cw)).wrapping_mul(SY_N as u32);
                let dw = (th1.wrapping_sub(th0).wrapping_sub(sweep) as i32) as f32
                    * (SY_TWOPI / 4_294_967_296.0f32)
                    / SY_N as f32;
                self.track(
                    out,
                    th0,
                    amp_q12(self.prev.amp[lu]),
                    amp_q12(cur.amp[lu]),
                    w_to_inc(lf * pw + dw),
                    w_to_inc(lf * cw + dw),
                );
                continue;
            }
            if vp {
                let f = w_to_inc(lf * pw);
                self.track(out, th0, amp_q12(self.prev.amp[lu]), 0, f, f);
            }
            if vc {
                let f = w_to_inc(lf * cw);
                self.track(
                    out,
                    th1.wrapping_sub(f.wrapping_mul(SY_N as u32)),
                    0,
                    amp_q12(cur.amp[lu]),
                    f,
                    f,
                );
            }
        }
        self.psi = psi1;
        self.phi = phi;
    }

    fn synth_unvoiced(&mut self, cur: &Params, out: &mut [i32; SY_N]) {
        const COMP: f32 = 1.154_700_5;
        let k0 = cur.w0 * SY_NFFT as f32 / SY_TWOPI;
        let mut any = false;

        self.re.fill(0);
        self.im.fill(0);
        for l in 1..=cur.l {
            let lu = l as usize;
            let mut a = cur.amp[lu];
            if cur.voiced[lu] != 0 || a <= 0.0f32 {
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
            if a > AMP_MAX {
                a = AMP_MAX;
            }
            let g = (16.0f32 * COMP * a / (2.0f32 * (nb as f32).sqrt())).round_ties_even() as i64
                as i32;
            for k in klo as usize..=khi as usize {
                let ph = self.xorshift();
                self.re[k] = ((g as i64 * cos_q15(ph) as i64) >> 15) as i32;
                self.im[k] = ((g as i64 * sin_q15(ph) as i64) >> 15) as i32;
                self.re[SY_NFFT - k] = self.re[k];
                self.im[SY_NFFT - k] = -self.im[k];
            }
            any = true;
        }
        if any {
            ifft_q(&mut self.re, &mut self.im);
        }
        for n in 0..SY_N {
            out[n] = out[n].wrapping_add(
                self.uv_tail[n]
                    .wrapping_add(((self.re[n] as i64 * self.hann[n] as i64) >> 11) as i32),
            );
            self.uv_tail[n] =
                ((self.re[SY_N + n] as i64 * self.hann[SY_N + n] as i64) >> 11) as i32;
        }
    }

    /// Synthesize one 160-sample PCM frame from model parameters.
    pub fn synthesize(&mut self, input: &Params, out: &mut [i16; FRAME]) {
        let mut ep = Params::default();
        enhance(input, &mut ep);

        let mut buf = [0i32; SY_N];
        self.synth_voiced(&ep, &mut buf);
        self.synth_unvoiced(&ep, &mut buf);
        for (n, dst) in out.iter_mut().enumerate() {
            let v = (buf[n] + 128) >> 8;
            *dst = v.clamp(-32768, 32767) as i16;
        }
        self.prev = ep;
    }
}
