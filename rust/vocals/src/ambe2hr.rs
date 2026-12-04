//! Half-rate (2450 bps, 49 bits / 20 ms; 3600 bps, 72 bits with FEC) MBE
//! voice frame quantiser, reconstruction, and channel coding (port of
//! `src/ambe2hr.c`).
//!
//! Bitstream as described in US 8,359,197 B2 ("Half-rate vocoder", in force
//! in the US until about 2028-05-20; see `docs/PATENTS.md`). Built only when
//! Cargo feature `hr` is enabled (mirroring `make HR=1`).
//!
//! All data tables live in C (`src/ambe2hr_tables.c`) and are accessed via
//! [`crate::tables`].

use crate::consts::{HR_BITS, HR_CH_BITS, HR_LMAX, HR_LMIN};
use crate::fec::{golay23r_decode, golay23r_encode, golay24r_decode, golay24r_encode};
use crate::{tables, Params, FS};

const HR_RHO: f32 = 0.65;
/// As printed in Equation [6].
const HR_SQRT2: f32 = 1.414;
const HR_TWOPI: f32 = std::f32::consts::TAU;
const HR_MAG_SCALE: f32 = 2.0;
const HR_MUTE_AFTER: i32 = 3;
const HR_GAIN_EMIX: f32 = 1.0;
const HR_FLOOR: f32 = 12.0;
const HR_TONE_DOM: f32 = 0.995;

const LMAX: usize = HR_LMAX as usize;

/// Return value of [`HrState::decode`] / [`HrState::decode_n`]: voice frame.
pub const HR_VOICE: i32 = 0;
/// Return value of [`HrState::decode`] / [`HrState::decode_n`]: tone frame.
pub const HR_TONE: i32 = 1;
/// Return value of [`HrState::decode`] / [`HrState::decode_n`]: reserved/invalid pitch index.
pub const HR_INVALID: i32 = -1;

/// Half-rate codec state (`voc_hr_state`): prediction and concealment memory.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HrState {
    /// Reconstructed gain G(-1).
    pub g_prev: f32,
    /// Zero-mean log2 magnitudes, 1..=L.
    pub lm_prev: [f32; LMAX + 2],
    pub l_prev: i32,
    pub w0_prev: f32,
    /// Last good voice frame.
    pub last: Params,
    /// Consecutive concealed frames.
    pub nbad: i32,
}

impl Default for HrState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Default)]
struct HrIndex {
    fund: i32,
    vuv: i32,
    gain: i32,
    prba13: i32,
    prba47: i32,
    hoc: [i32; 4],
}

const F_FUND: usize = 0;
const F_VUV: usize = 1;
const F_GAIN: usize = 2;
const F_P13: usize = 3;
const F_P47: usize = 4;
const F_H0: usize = 5;
const F_H1: usize = 6;
const F_H2: usize = 7;
const F_H3: usize = 8;
const F_NUM: usize = 9;

/// Table 6 transmission order: `(field, hi_bit, lo_bit)`.
const T6: [(usize, i32, i32); 18] = [
    (F_FUND, 6, 3),
    (F_VUV, 4, 1),
    (F_GAIN, 4, 1),
    (F_P13, 8, 1),
    (F_P47, 6, 3),
    (F_H0, 4, 1),
    (F_H1, 3, 1),
    (F_H2, 3, 1),
    (F_H3, 2, 2),
    (F_VUV, 0, 0),
    (F_GAIN, 0, 0),
    (F_FUND, 2, 0),
    (F_P13, 0, 0),
    (F_P47, 2, 0),
    (F_H0, 0, 0),
    (F_H1, 0, 0),
    (F_H2, 0, 0),
    (F_H3, 1, 0),
];

fn dropped_bits(nbits: usize) -> [i32; F_NUM] {
    let r = &tables::hr_res_bits()[32 - (nbits - 17)];
    let mut drop = [0i32; F_NUM];
    drop[F_P13] = 9 - r[0] as i32;
    drop[F_P47] = 7 - r[1] as i32;
    drop[F_H0] = 5 - r[2] as i32;
    drop[F_H1] = 4 - r[3] as i32;
    drop[F_H2] = 4 - r[4] as i32;
    drop[F_H3] = 3 - r[5] as i32;
    drop
}

fn field_get(ix: &HrIndex, f: usize) -> i32 {
    match f {
        F_FUND => ix.fund,
        F_VUV => ix.vuv,
        F_GAIN => ix.gain,
        F_P13 => ix.prba13,
        F_P47 => ix.prba47,
        _ => ix.hoc[f - F_H0],
    }
}

fn field_mut(ix: &mut HrIndex, f: usize) -> &mut i32 {
    match f {
        F_FUND => &mut ix.fund,
        F_VUV => &mut ix.vuv,
        F_GAIN => &mut ix.gain,
        F_P13 => &mut ix.prba13,
        F_P47 => &mut ix.prba47,
        _ => &mut ix.hoc[f - F_H0],
    }
}

fn put_index(ix: &HrIndex, nbits: usize, bits: &mut [u8]) {
    let drop = dropped_bits(nbits);
    let mut b = 0usize;
    for &(f, hi, lo) in &T6 {
        for q in (lo..=hi).rev() {
            if q >= drop[f] {
                bits[b] = ((field_get(ix, f) >> q) & 1) as u8;
                b += 1;
            }
        }
    }
}

fn get_index(bits: &[u8], nbits: usize) -> HrIndex {
    let drop = dropped_bits(nbits);
    let mut ix = HrIndex::default();
    let mut b = 0usize;
    for &(f, hi, lo) in &T6 {
        for q in (lo..=hi).rev() {
            if q >= drop[f] {
                *field_mut(&mut ix, f) |= ((bits[b] & 1) as i32) << q;
                b += 1;
            }
        }
    }
    ix
}

fn hoc_cb(b: usize) -> &'static [[f32; 4]] {
    match b {
        0 => tables::hr_hoc0_cb(),
        1 => tables::hr_hoc1_cb(),
        2 => tables::hr_hoc2_cb(),
        _ => tables::hr_hoc3_cb(),
    }
}

// ---- pitch ----------------------------------------------------------------

fn quant_fund(f0: f32) -> i32 {
    if f0 > 0.0503f32 {
        return 0;
    }
    if f0 < 0.00811f32 {
        return 119;
    }
    let b = (-195.626f32 - 45.368f32 * f0.log2()).floor() as i32;
    b.clamp(0, 119)
}

fn dequant_fund(b: i32) -> f32 {
    (-(b as f32 + 0.5f32 + 195.626f32) / 45.368f32).exp2()
}

fn hr_num_harm(f0: f32) -> i32 {
    let l = (0.9254f32 * (0.5f32 / f0 + 0.25f32).floor()).floor() as i32;
    l.clamp(HR_LMIN, HR_LMAX)
}

fn vuv_band(l: i32, f0: f32) -> i32 {
    let k = (16.0f32 * l as f32 * f0 - 0.75f32).ceil() as i32;
    k.clamp(0, 7)
}

// ---- DCT pair -------------------------------------------------------------

fn dct_fwd(x: &[f32], n: usize, c: &mut [f32]) {
    let pi_f32 = std::f64::consts::PI as f32;
    for (k, ck) in c[..n].iter_mut().enumerate() {
        let mut s = 0.0f32;
        for (i, &xi) in x[..n].iter().enumerate() {
            s += xi * (pi_f32 * k as f32 * (i as f32 + 0.5f32) / n as f32).cos();
        }
        *ck = s / n as f32;
    }
}

fn dct_inv(c: &[f32], n: usize, m: usize, x: &mut [f32]) {
    let pi_f32 = std::f64::consts::PI as f32;
    let m = m.min(n);
    for (i, xi) in x[..n].iter_mut().enumerate() {
        let c1 = (pi_f32 * (i as f32 + 0.5f32) / n as f32).cos();
        let mut ckm1 = 1.0f32;
        let mut ck = c1;
        let mut s = c[0];
        for &ck_coef in &c[1..m] {
            s += 2.0f32 * ck_coef * ck;
            let t = 2.0f32 * c1 * ck - ckm1;
            ckm1 = ck;
            ck = t;
        }
        *xi = s;
    }
}

// ---- VQ and tones ---------------------------------------------------------

fn vq<const STRIDE: usize>(x: &[f32], dim: usize, cb: &[[f32; STRIDE]], step: usize) -> i32 {
    let mut best = 0usize;
    let mut be = 1e30f32;
    let mut i = 0usize;
    while i < cb.len() {
        let mut e = 0.0f32;
        for d in 0..dim {
            let t = x[d] - cb[i][d];
            e += t * t;
        }
        if e < be {
            be = e;
            best = i;
        }
        i += step;
    }
    best as i32
}

fn detect_tone(p: &Params) -> Option<(i32, f32)> {
    let mut e = 0.0f32;
    let mut emax = 0.0f32;
    let mut hm = 0i32;
    for l in 1..=p.l {
        let a = p.amp[l as usize];
        let a2 = a * a;
        e += a2;
        if a2 > emax {
            emax = a2;
            hm = l;
        }
    }
    if hm == 0 || emax < HR_TONE_DOM * e || p.voiced[hm as usize] == 0 {
        return None;
    }
    let f = hm as f32 * p.w0 * FS as f32 / HR_TWOPI;
    let q = f / 31.25f32;
    let idx = q.round_ties_even() as i64 as i32;
    if !(5..=122).contains(&idx) {
        return None;
    }
    Some((idx, p.amp[hm as usize]))
}

fn encode_tone(idx: i32, mut a: f32, bits: &mut [u8]) {
    a /= HR_MAG_SCALE;
    let amp = (8.467f32 * ((if a > 1e-3f32 { a } else { 1e-3f32 }).log2() + 1.0f32))
        .round_ties_even() as i64 as i32;
    let amp = amp.clamp(0, 127);
    bits[..HR_BITS].fill(0);
    bits[..6].fill(1);
    for i in 0..6 {
        bits[6 + i] = ((amp >> (6 - i)) & 1) as u8;
    }
    for i in 0..4 {
        for b in 0..8 {
            bits[12 + 8 * i + b] = ((idx >> (7 - b)) & 1) as u8;
        }
    }
    bits[44] = (amp & 1) as u8;
}

/// Encode a dual-tone frame for `(f1, f2)` Hz with mean sinusoid amplitude
/// `amp` (`voc_hr_encode_dual`). Returns `Some(bits)` if the pair is in
/// Appendix C, else `None`.
pub fn encode_dual(f1: i32, f2: i32, amp: f32) -> Option<[u8; HR_BITS]> {
    for (i, dt) in tables::hr_dual_tones().iter().enumerate() {
        if dt.f1 as i32 == f1 && dt.f2 as i32 == f2 {
            let mut bits = [0u8; HR_BITS];
            encode_tone(128 + i as i32, amp, &mut bits);
            return Some(bits);
        }
    }
    None
}

fn get_bits(bits: &[u8], pos: usize, n: usize) -> i32 {
    bits[pos..pos + n]
        .iter()
        .fold(0i32, |v, &b| (v << 1) | (b & 1) as i32)
}

impl HrState {
    /// Fresh state (`voc_hr_init`).
    pub fn new() -> Self {
        HrState {
            g_prev: 0.0,
            lm_prev: [0.0; LMAX + 2],
            l_prev: 30,
            w0_prev: HR_TWOPI * 0.5f32 / 30.0f32,
            last: Params::default(),
            nbad: 0,
        }
    }

    fn predict(&self, w0: f32, l_cnt: i32, pred: &mut [f32; LMAX + 1]) {
        let mut mean = 0.0f32;
        for l in 1..=l_cnt {
            let k = l as f32 * w0 / self.w0_prev;
            let n = k.floor() as i32;
            let d = k - n as f32;
            let a = if n < 1 {
                self.lm_prev[1]
            } else if n > self.l_prev {
                self.lm_prev[self.l_prev as usize]
            } else {
                self.lm_prev[n as usize]
            };
            let b = if n + 1 > self.l_prev {
                self.lm_prev[self.l_prev as usize]
            } else if n + 1 < 1 {
                self.lm_prev[1]
            } else {
                self.lm_prev[(n + 1) as usize]
            };
            let lu = l as usize;
            pred[lu] = HR_RHO * ((1.0f32 - d) * a + d * b);
            mean += pred[lu];
        }
        mean /= l_cnt as f32;
        for v in &mut pred[1..=l_cnt as usize] {
            *v -= mean;
        }
    }

    fn recon_shape(&self, ix: &HrIndex, z: &mut [f32; LMAX + 1]) {
        let f0 = dequant_fund(ix.fund);
        let w0 = HR_TWOPI * f0;
        let l_cnt = hr_num_harm(f0);
        let mut r = [0.0f32; 8];
        let mut p_arr = [0.0f32; 8];
        let mut pred = [0.0f32; LMAX + 1];
        let blen = &tables::hr_block_len()[(l_cnt - HR_LMIN) as usize];

        r[0] = 0.0;
        let p13 = &tables::hr_prba13_cb()[ix.prba13 as usize];
        r[1..4].copy_from_slice(p13);
        let p47 = &tables::hr_prba47_cb()[ix.prba47 as usize];
        r[4..8].copy_from_slice(p47);
        dct_inv(&r, 8, 8, &mut p_arr);

        self.predict(w0, l_cnt, &mut pred);
        let mut pos = 1usize;
        for j in 0..4 {
            let mut c = [0.0f32; LMAX];
            let mut t = [0.0f32; LMAX];
            let h = &hoc_cb(j)[ix.hoc[j] as usize];
            let jlen = blen[j] as usize;
            c[0] = 0.5f32 * (p_arr[2 * j] + p_arr[2 * j + 1]);
            c[1] = (p_arr[2 * j] - p_arr[2 * j + 1]) / (2.0f32 * HR_SQRT2);
            let n_hi = jlen.min(6);
            if n_hi > 2 {
                c[2..n_hi].copy_from_slice(&h[..(n_hi - 2)]);
            }
            dct_inv(&c, jlen, 6, &mut t);
            for tn in &t[..jlen] {
                z[pos] = *tn + pred[pos];
                pos += 1;
            }
        }
        let mut mean = 0.0f32;
        for &zv in &z[1..=l_cnt as usize] {
            mean += zv;
        }
        mean /= l_cnt as f32;
        for zv in &mut z[1..=l_cnt as usize] {
            *zv -= mean;
        }
    }

    fn reconstruct(&mut self, ix: &HrIndex, p: &mut Params) {
        let f0 = dequant_fund(ix.fund);
        let w0 = HR_TWOPI * f0;
        let l_cnt = hr_num_harm(f0);
        let mut z = [0.0f32; LMAX + 1];
        let g = tables::hr_gain_cb()[ix.gain as usize] + 0.5f32 * self.g_prev;
        let vmask = tables::hr_vuv_cb()[ix.vuv as usize];

        self.recon_shape(ix, &mut z);
        *p = Params::default();
        p.w0 = w0;
        p.l = l_cnt;
        for l in 1..=l_cnt {
            let lu = l as usize;
            p.amp[lu] = HR_MAG_SCALE * (z[lu] + g - 0.5f32 * (l_cnt as f32).log2()).exp2();
            p.voiced[lu] = (vmask >> (7 - vuv_band(l, f0))) & 1;
        }

        z[0] = 0.0;
        self.lm_prev[..=l_cnt as usize].copy_from_slice(&z[..=l_cnt as usize]);
        self.last = *p;
        self.nbad = 0;
        self.l_prev = l_cnt;
        self.w0_prev = w0;
        self.g_prev = g;
    }

    /// Quantise one frame of model parameters into 49 voice bits (`voc_hr_encode`).
    pub fn encode(&mut self, p: &Params) -> [u8; HR_BITS] {
        let mut bits = [0u8; HR_BITS];
        self.encode_n(p, HR_BITS, &mut bits);
        bits
    }

    /// Reduced-rate voice frames, `nbits` in `42..=49` (`voc_hr_encode_n`).
    pub fn encode_n(&mut self, input: &Params, nbits: usize, bits: &mut [u8]) {
        if nbits == HR_BITS {
            if let Some((t, a)) = detect_tone(input) {
                encode_tone(t, a, bits);
                return;
            }
        }

        let mut ix = HrIndex::default();
        let mut lm = [0.0f32; LMAX + 1];
        let mut vener = [0.0f32; 8];
        let mut vvoi = [0.0f32; 8];
        let mut pred = [0.0f32; LMAX + 1];
        let mut t_arr = [0.0f32; LMAX + 1];
        let mut p_arr = [0.0f32; 8];
        let mut r_arr = [0.0f32; 8];
        let mut hoc = [[0.0f32; 4]; 4];
        let mut hoclen = [0usize; 4];

        let f0in = input.w0 / HR_TWOPI;
        ix.fund = quant_fund(f0in);
        let f0 = dequant_fund(ix.fund);
        let w0 = HR_TWOPI * f0;
        let l_cnt = hr_num_harm(f0);
        for l in 1..=l_cnt {
            let x = l as f32 * w0 / input.w0;
            let k = x.floor() as i32;
            let kv = (x.round_ties_even() as i64 as i32).clamp(1, input.l);
            let d = x - k as f32;
            let k64 = k as i64;
            let mut a = if k < 1 {
                input.amp[1]
            } else if k > input.l {
                0.0
            } else {
                input.amp[k as usize]
            };
            let mut b = if k64 + 1 > input.l as i64 {
                0.0
            } else if k64 + 1 < 1 {
                input.amp[1]
            } else {
                input.amp[(k64 + 1) as usize]
            };
            a = (if a > 1.0f32 { a } else { 1.0f32 }).log2();
            b = (if b > 1.0f32 { b } else { 1.0f32 }).log2();
            let lu = l as usize;
            lm[lu] = (1.0f32 - d) * a + d * b - HR_MAG_SCALE.log2();
            let e = (2.0f32 * lm[lu]).exp2();
            let band = vuv_band(l, f0) as usize;
            vener[band] += e;
            if input.voiced[kv as usize] != 0 {
                vvoi[band] += e;
            }
        }

        {
            let mut mx = -1e9f32;
            for &v in &lm[1..=l_cnt as usize] {
                if v > mx {
                    mx = v;
                }
            }
            for v in &mut lm[1..=l_cnt as usize] {
                if *v < mx - HR_FLOOR {
                    *v = mx - HR_FLOOR;
                }
            }
        }

        // Voicing.
        {
            let vuv_cb = tables::hr_vuv_cb();
            let mut be = 1e30f32;
            ix.vuv = 0;
            for (i, &vmask) in vuv_cb.iter().enumerate() {
                let mut e = 0.0f32;
                for k in 0..8 {
                    let lv = if vener[k] > 0.0 {
                        vvoi[k] / vener[k]
                    } else {
                        0.0
                    };
                    let x = ((vmask >> (7 - k)) & 1) as f32;
                    e += vener[k] * (lv - x) * (lv - x);
                }
                if e < be {
                    be = e;
                    ix.vuv = i as i32;
                }
            }
        }

        let mut mean = 0.0f32;
        for &v in &lm[1..=l_cnt as usize] {
            mean += v;
        }
        mean /= l_cnt as f32;
        let g0 = mean + 0.5f32 * (l_cnt as f32).log2();

        self.predict(w0, l_cnt, &mut pred);
        for l in 1..=l_cnt as usize {
            t_arr[l] = lm[l] - mean - pred[l];
        }
        let blen = &tables::hr_block_len()[(l_cnt - HR_LMIN) as usize];
        let mut pos = 1usize;
        for j in 0..4 {
            let mut c = [0.0f32; LMAX];
            let jlen = blen[j] as usize;
            dct_fwd(&t_arr[pos..], jlen, &mut c);
            pos += jlen;
            p_arr[2 * j] = c[0] + HR_SQRT2 * c[1];
            p_arr[2 * j + 1] = c[0] - HR_SQRT2 * c[1];
            hoclen[j] = jlen.saturating_sub(2).min(4);
            for n in 0..4 {
                hoc[j][n] = if n < hoclen[j] { c[n + 2] } else { 0.0 };
            }
        }
        dct_fwd(&p_arr, 8, &mut r_arr);
        let drop = dropped_bits(nbits);
        ix.prba13 = vq(
            &r_arr[1..4],
            3,
            tables::hr_prba13_cb(),
            1usize << drop[F_P13],
        );
        ix.prba47 = vq(
            &r_arr[4..8],
            4,
            tables::hr_prba47_cb(),
            1usize << drop[F_P47],
        );
        for j in 0..4 {
            ix.hoc[j] = if hoclen[j] != 0 {
                vq(&hoc[j], hoclen[j], hoc_cb(j), 1usize << drop[F_H0 + j])
            } else {
                0
            };
        }

        // Gain.
        {
            let mut z = [0.0f32; LMAX + 1];
            let mut ein = 0.0f32;
            let mut eq = 0.0f32;
            self.recon_shape(&ix, &mut z);
            for l in 1..=l_cnt as usize {
                ein += (2.0f32 * (lm[l] - mean)).exp2();
                eq += (2.0f32 * z[l]).exp2();
            }
            let ge = g0 + 0.5f32 * (ein / eq).log2();
            let gt = (1.0f32 - HR_GAIN_EMIX) * g0 + HR_GAIN_EMIX * ge;
            let dg = gt - 0.5f32 * self.g_prev;
            let mut be = 1e30f32;
            ix.gain = 0;
            for (i, &gv) in tables::hr_gain_cb().iter().enumerate() {
                if (dg - gv).abs() < be {
                    be = (dg - gv).abs();
                    ix.gain = i as i32;
                }
            }
        }

        let mut rec = Params::default();
        self.reconstruct(&ix, &mut rec);
        put_index(&ix, nbits, bits);
    }

    fn decode_tone(&self, bits: &[u8], p: &mut Params) {
        let amp = (get_bits(bits, 6, 6) << 1) | (bits[44] & 1) as i32;
        let mut idx = 0i32;
        for b in 0..8 {
            let mut ones = 0i32;
            for i in 0..4 {
                ones += (bits[12 + 8 * i + b] & 1) as i32;
            }
            idx = (idx << 1) | i32::from(ones >= 2);
        }
        let a = HR_MAG_SCALE * (amp as f32 / 8.467f32 - 1.0f32).exp2();
        *p = Params::default();
        if (128..164).contains(&idx) {
            let d = &tables::hr_dual_tones()[(idx - 128) as usize];
            let f0 = d.f0 / FS as f32;
            p.w0 = HR_TWOPI * f0;
            p.l = hr_num_harm(f0);
            p.amp[d.h1 as usize] = a;
            p.amp[d.h2 as usize] = a;
        } else if (5..=122).contains(&idx) {
            let f = 31.25f32 * idx as f32;
            let h = (f / 400.0f32).ceil() as i32;
            let f0 = f / h as f32 / FS as f32;
            p.w0 = HR_TWOPI * f0;
            p.l = hr_num_harm(f0);
            p.amp[h as usize] = a;
        } else {
            p.w0 = self.w0_prev;
            p.l = self.l_prev;
            return;
        }
        for v in &mut p.voiced[1..=p.l as usize] {
            *v = 1;
        }
    }

    /// Decode 49 voice bits into model parameters (`voc_hr_decode`).
    /// Returns [`HR_VOICE`], [`HR_TONE`], or [`HR_INVALID`].
    pub fn decode(&mut self, bits: &[u8; HR_BITS], p: &mut Params) -> i32 {
        self.decode_n(bits, HR_BITS, p)
    }

    /// Decode a reduced-rate frame (`nbits` in `42..=49`) (`voc_hr_decode_n`).
    pub fn decode_n(&mut self, bits: &[u8], nbits: usize, p: &mut Params) -> i32 {
        if nbits == HR_BITS && get_bits(bits, 0, 6) == 0x3F {
            self.decode_tone(bits, p);
            self.nbad = 0;
            return HR_TONE;
        }
        let ix = get_index(bits, nbits);
        if ix.fund > 119 {
            self.conceal(p);
            return HR_INVALID;
        }
        self.reconstruct(&ix, p);
        HR_VOICE
    }

    /// Repeat the last good frame fading 3 dB per frame, muting after 3 frames
    /// (`voc_hr_conceal`).
    pub fn conceal(&mut self, p: &mut Params) {
        self.nbad += 1;
        *p = self.last;
        let g = if self.nbad > HR_MUTE_AFTER {
            0.0f32
        } else {
            (-0.5f32 * self.nbad as f32).exp2()
        };
        for l in 1..=p.l.max(0) as usize {
            p.amp[l] *= g;
        }
    }
}

// ---- 72-bit channel frame -------------------------------------------------

fn hr_scramble_seq(key12: u32) -> u32 {
    let mut x = 16u32.wrapping_mul(key12);
    let mut seq = 0u32;
    for _ in 0..23 {
        x = 173u32.wrapping_mul(x).wrapping_add(13849) & 0xFFFF;
        seq = (seq << 1) | (x >> 15);
    }
    seq
}

#[inline]
fn hr_ch_pos(s: usize) -> usize {
    4 * (s % 18) + s / 18
}

/// 49 voice bits -> 72 channel bits (`voc_hr_fec_encode`).
pub fn fec_encode(voice: &[u8; HR_BITS]) -> [u8; HR_CH_BITS] {
    let mut u0 = 0u32;
    let mut u1 = 0u32;
    for s in 0..12 {
        u0 = (u0 << 1) | (voice[s] & 1) as u32;
        u1 = (u1 << 1) | (voice[12 + s] & 1) as u32;
    }
    let c0 = golay24r_encode(u0);
    let c1 = golay23r_encode(u1) ^ hr_scramble_seq(u0);
    let mut ch = [0u8; HR_CH_BITS];
    for s in 0..24 {
        ch[hr_ch_pos(s)] = ((c0 >> (23 - s)) & 1) as u8;
    }
    for s in 0..23 {
        ch[hr_ch_pos(24 + s)] = ((c1 >> (22 - s)) & 1) as u8;
    }
    for s in 47..72 {
        ch[hr_ch_pos(s)] = voice[s - 23] & 1;
    }
    ch
}

/// 72 channel bits -> 49 voice bits (`voc_hr_fec_decode`).
/// Returns `(voice, nerr)`, where `nerr` is the total number of bit errors
/// corrected, or `-1` if `c0` had an uncorrectable (detected) error.
pub fn fec_decode(ch: &[u8; HR_CH_BITS]) -> ([u8; HR_BITS], i32) {
    let mut c0 = 0u32;
    let mut c1 = 0u32;
    for s in 0..24 {
        c0 = (c0 << 1) | (ch[hr_ch_pos(s)] & 1) as u32;
    }
    for s in 24..47 {
        c1 = (c1 << 1) | (ch[hr_ch_pos(s)] & 1) as u32;
    }
    let (u0, e0) = golay24r_decode(c0);
    let (u1, e1) = golay23r_decode(c1 ^ hr_scramble_seq(u0));
    let mut voice = [0u8; HR_BITS];
    for s in 0..12 {
        voice[s] = ((u0 >> (11 - s)) & 1) as u8;
        voice[12 + s] = ((u1 >> (11 - s)) & 1) as u8;
    }
    for s in 47..72 {
        voice[s - 23] = ch[hr_ch_pos(s)] & 1;
    }
    (voice, if e0 < 0 { -1 } else { e0 + e1 })
}

/// Pack 49 voice bits into 7 bytes, MSB first, last 7 bits zero (`voc_hr_pack`).
pub fn pack(bits: &[u8; HR_BITS]) -> [u8; 7] {
    let mut bytes = [0u8; 7];
    for (i, &b) in bits.iter().enumerate() {
        bytes[i >> 3] |= (b & 1) << (7 - (i & 7));
    }
    bytes
}

/// Unpack 7 bytes into 49 voice bits (`voc_hr_unpack`).
pub fn unpack(bytes: &[u8; 7]) -> [u8; HR_BITS] {
    let mut bits = [0u8; HR_BITS];
    for (i, dst) in bits.iter_mut().enumerate() {
        *dst = (bytes[i >> 3] >> (7 - (i & 7))) & 1;
    }
    bits
}
