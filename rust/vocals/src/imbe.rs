//! IMBE full-rate (88 bit) frame quantiser, reconstruction and channel
//! coding (port of `src/imbe.c`): P25 Phase 1 / YSF VW voice frames, 4400
//! bps voice, 7200 bps with FEC.
//!
//! Source: TIA-102.BABA (2003), Sections 6 (parameter encoding and decoding,
//! Equations (45)-(80)) and 7 (bit prioritisation, error control coding, bit
//! modulation, interleaving), Tables 3 and 4, Annexes E-H and J (the C file
//! `src/imbe_tables.c`, reached through [`crate::tables`]). Where the
//! standard leaves the encoder free (V/UV band decisions from our
//! per-harmonic voicing, resampling onto the quantised harmonic grid) the
//! choices are ours and marked OURS.
//!
//! The voice frame is the 88 information bits u0..u7 (12, 12, 12, 12, 11,
//! 11, 11, 7 bits, each MSB first, in that order), one bit per byte; the
//! channel frame is the 144 interleaved bits of Annex H.
//!
//! Every float expression here is `float` in C (all literals carry the `f`
//! suffix), so everything is `f32`, in the C evaluation order.

use crate::consts::{IMBE_BITS, IMBE_CH_BITS, IMBE_LMAX};
use crate::fec::{golay23r_decode, golay23r_encode};
use crate::{tables, Params};

const IM_PI: f32 = std::f32::consts::PI;
/// Synthesis amplitude = 2 M (Equation (127)).
const IM_MAG_SCALE: f32 = 2.0;
/// Repeated frames before muting.
const IM_MUTE_AFTER: i32 = 3;
/// OURS: encoder dynamic-range floor, log2 units.
const IM_FLOOR: f32 = 12.0;

const LMAX: usize = IMBE_LMAX as usize;

/// Table 3: step size per bit count, in units of sigma.
const HOC_STEP: [f32; 11] = [
    0.0, 1.2, 0.85, 0.65, 0.40, 0.28, 0.15, 0.08, 0.04, 0.02, 0.01,
];
/// Table 4: standard deviation of C(i,k), k = 2..10.
const HOC_SIGMA: [f32; 11] = [
    0.0, 0.0, 0.307, 0.241, 0.207, 0.190, 0.179, 0.173, 0.165, 0.170, 0.170,
];

/// IMBE codec state (`voc_imbe_state`): prediction memory shared by encoder
/// and decoder, plus the decoder's concealment memory.
///
/// `#[repr(C)]` with the C layout, so it can cross the FFI boundary in
/// differential tests.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImbeState {
    /// log2 M(-1), 0..L(-1).
    pub lm_prev: [f32; LMAX + 2],
    /// L(-1).
    pub l_prev: i32,
    /// b(L+2) of the previous frame.
    pub sync: i32,
    /// Last good voice frame.
    pub last: Params,
    /// Consecutive concealed frames.
    pub nbad: i32,
}

impl Default for ImbeState {
    fn default() -> Self {
        Self::new()
    }
}

// ---- pitch and harmonic counts (Equations (45)-(48), (50)) ----------------

fn fund_w0(b0: i32) -> f32 {
    4.0f32 * IM_PI / (b0 as f32 + 39.5f32)
}

fn num_harm(b0: i32) -> i32 {
    (0.9254f32 * (IM_PI / fund_w0(b0) + 0.25f32).floor()).floor() as i32
}

fn num_bands(l: i32) -> i32 {
    if l <= 36 {
        (l + 2) / 3
    } else {
        12
    }
}

fn band_of(l: i32) -> i32 {
    if l <= 36 {
        (l + 2) / 3
    } else {
        12
    }
}

/// Equation (55).
fn rho(l: i32) -> f32 {
    if l <= 15 {
        0.4
    } else if l <= 24 {
        0.03f32 * l as f32 - 0.05f32
    } else {
        0.7
    }
}

/// Bits of quantizer value b_m, 3 <= m <= L+1 (Annexes F and G).
fn value_bits(l: i32, m: i32) -> i32 {
    let row = (l - 9) as usize;
    if m <= 7 {
        tables::imbe_gain_bits()[row][(m - 3) as usize] as i32
    } else {
        tables::imbe_hoc_bits()[row][(m - 8) as usize] as i32
    }
}

// ---- bit prioritisation (Section 7.1) ------------------------------------

/// For each of the 88 frame bits (u0 MSB first ... u7 LSB), the quantizer
/// value m and bit of it it carries.
#[derive(Clone, Copy, Default)]
struct BRef {
    m: u8,
    bit: u8,
}

fn bit_map_refs(l: i32) -> [BRef; IMBE_BITS] {
    let mut scan = [BRef::default(); IMBE_BITS];
    let mut map = [BRef::default(); IMBE_BITS];
    let k = num_bands(l);
    let mut ns = 0usize;
    let mut n = 0usize;

    // Figure 22: rows from bit 10 down, b3..b(L+1) left to right.
    for r in (0..=10).rev() {
        for m in 3..=l + 1 {
            if r < value_bits(l, m) {
                scan[ns] = BRef {
                    m: m as u8,
                    bit: r as u8,
                };
                ns += 1;
            }
        }
    }
    let mut put = |mm: i32, bb: i32| {
        map[n] = BRef {
            m: mm as u8,
            bit: bb as u8,
        };
        n += 1;
    };
    for i in (2..=7).rev() {
        put(0, i); // u0 bits 11-6: b0 bits 7-2
    }
    for i in (3..=5).rev() {
        put(2, i); // u0 bits 5-3: b2 bits 5-3
    }
    for s in &scan[..39] {
        put(s.m as i32, s.bit as i32); // u0 bits 2-0, u1, u2, u3
    }
    for i in (0..k).rev() {
        put(1, i); // from u4 bit 10: b1
    }
    put(2, 2);
    put(2, 1);
    for s in &scan[39..ns] {
        put(s.m as i32, s.bit as i32); // ... through u7 bit 4
    }
    put(2, 0); // u7 bits 3-0
    put(0, 1);
    put(0, 0);
    put(l + 2, 0);
    map
}

/// For tests (`voc_imbe_bit_map`): quantizer value m and bit carried by each
/// frame bit, for a harmonic count L in 9..=56 (Section 7.1). Returns
/// `(m, bit)`.
pub fn bit_map(l: i32) -> ([u8; IMBE_BITS], [u8; IMBE_BITS]) {
    let map = bit_map_refs(l);
    let mut m = [0u8; IMBE_BITS];
    let mut bit = [0u8; IMBE_BITS];
    for i in 0..IMBE_BITS {
        m[i] = map[i].m;
        bit[i] = map[i].bit;
    }
    (m, bit)
}

/// b0 from the frame alone (u0 bits 11-6, u7 bits 2-1).
fn frame_b0(bits: &[u8; IMBE_BITS]) -> i32 {
    let mut b0 = 0i32;
    for &b in &bits[..6] {
        b0 = (b0 << 1) | (b & 1) as i32;
    }
    (b0 << 2) | (((bits[85] & 1) as i32) << 1) | (bits[86] & 1) as i32
}

// ---- spectral amplitudes (Sections 6.3, 6.4) -----------------------------

/// Uniform quantizer of Equations (62)/(63).
fn quant(x: f32, step: f32, b: i32) -> i32 {
    if b == 0 {
        return 0;
    }
    let h = 1i32 << (b - 1);
    // C `(int)floorf(...)`: truncating, saturating on out-of-range like
    // the AArch64 conversion the C build uses.
    let q = (x / step).floor() as i32;
    if q < -h {
        0
    } else if q >= h {
        2 * h - 1
    } else {
        q + h
    }
}

/// Inverse quantizer, Equations (68)/(71).
fn dequant(b: i32, step: f32, bits: i32) -> f32 {
    if bits == 0 {
        0.0
    } else {
        step * ((b - (1i32 << (bits - 1))) as f32 + 0.5f32)
    }
}

impl ImbeState {
    /// Fresh state (`voc_imbe_init`).
    pub fn new() -> Self {
        let mut lm_prev = [0.0f32; LMAX + 2];
        lm_prev[0] = 0.0;
        ImbeState {
            lm_prev,
            l_prev: 30, // log2 M(-1) = 0, i.e. M = 1
            sync: 1,    // first frame sends 0
            last: Params::default(),
            nbad: 0,
        }
    }

    fn prev_lm(&self, n: i32) -> f32 {
        if n < 1 {
            0.0
        } else if n > self.l_prev {
            self.lm_prev[self.l_prev as usize]
        } else {
            self.lm_prev[n as usize]
        }
    }

    /// Prediction from the previous frame, Equations (52)-(57) and
    /// (75)-(79): `pred[l]` is everything in Equation (77) except T(l).
    fn predict(&self, l_cnt: i32, pred: &mut [f32; LMAX + 1]) {
        let r = rho(l_cnt);
        let mut mean = 0.0f32;
        for l in 1..=l_cnt {
            let k = self.l_prev as f32 / l_cnt as f32 * l as f32;
            let kf = k.floor() as i32;
            let d = k - kf as f32;
            pred[l as usize] = (1.0f32 - d) * self.prev_lm(kf) + d * self.prev_lm(kf + 1);
            mean += pred[l as usize];
        }
        mean /= l_cnt as f32;
        for p in &mut pred[1..=l_cnt as usize] {
            *p = r * (*p - mean);
        }
    }

    /// log2 M(l), 1..L, from the quantizer values (Equations (65)-(77)).
    fn reconstruct(&self, l_cnt: i32, b: &[i32; LMAX + 3], lm: &mut [f32; LMAX + 1]) {
        let row = (l_cnt - 9) as usize;
        let jl = &tables::imbe_block_len()[row];
        let mut g = [0.0f32; 7];
        let mut r = [0.0f32; 7];
        let mut pred = [0.0f32; LMAX + 1];
        let mut pos = 1usize;
        let mut mm = 8i32;

        g[1] = tables::imbe_gain_levels()[(b[2] & 63) as usize];
        for m in 3..=7i32 {
            g[(m - 1) as usize] = dequant(
                b[m as usize],
                tables::imbe_gain_step()[row][(m - 3) as usize],
                value_bits(l_cnt, m),
            );
        }
        for i in 1..=6i32 {
            r[i as usize] = 0.0;
            for m in 1..=6i32 {
                let coef = if m == 1 { 1.0f32 } else { 2.0f32 };
                r[i as usize] += coef
                    * g[m as usize]
                    * (IM_PI * (m - 1) as f32 * (i as f32 - 0.5f32) / 6.0f32).cos();
            }
        }
        self.predict(l_cnt, &mut pred);
        for i in 1..=6usize {
            let mut c = [0.0f32; 11];
            let n = jl[i - 1] as i32;
            c[1] = r[i];
            for k in 2..=n {
                let bb = value_bits(l_cnt, mm);
                c[k as usize] = dequant(
                    b[mm as usize],
                    HOC_STEP[bb as usize] * HOC_SIGMA[k as usize],
                    bb,
                );
                mm += 1;
            }
            for j in 1..=n {
                let mut s = 0.0f32;
                for k in 1..=n {
                    let coef = if k == 1 { 1.0f32 } else { 2.0f32 };
                    s += coef
                        * c[k as usize]
                        * (IM_PI * (k - 1) as f32 * (j as f32 - 0.5f32) / n as f32).cos();
                }
                lm[pos] = s + pred[pos];
                pos += 1;
            }
        }
    }

    fn remember(&mut self, l_cnt: i32, lm: &[f32; LMAX + 1]) {
        let n = l_cnt as usize;
        self.lm_prev[1..=n].copy_from_slice(&lm[1..=n]);
        self.lm_prev[0] = 0.0;
        self.l_prev = l_cnt;
    }

    // ---- encoder ----------------------------------------------------------

    /// Model parameters in, 88-bit voice frame out (`voc_imbe_encode`).
    /// `p.l` must be in 0..=64 and `p.w0` positive and finite, as from the
    /// analyzer.
    pub fn encode(&mut self, p: &Params) -> [u8; IMBE_BITS] {
        let mut b = [0i32; LMAX + 3];
        let mut lm = [0.0f32; LMAX + 1];
        let mut pred = [0.0f32; LMAX + 1];
        let mut t = [0.0f32; LMAX + 1];
        let mut vener = [0.0f32; 13];
        let mut vvoi = [0.0f32; 13];
        let mut g = [0.0f32; 7];
        let mut r = [0.0f32; 7];
        let mut mx = -1e9f32;
        let in_l = p.l;

        // Equation (45), then magnitudes and voicing resampled onto the
        // quantised harmonic grid (OURS).
        let w_in = if p.w0 > 0.0 { p.w0 } else { 0.1f32 };
        let mut b0 = (4.0f32 * IM_PI / w_in - 39.0f32).floor() as i32;
        b0 = b0.clamp(0, 207);
        b0 = best_b0(p, b0);
        let w0 = fund_w0(b0);
        let l_cnt = num_harm(b0);
        let k_cnt = num_bands(l_cnt);
        for l in 1..=l_cnt {
            let x = l as f32 * w0 / p.w0;
            let n = x.floor() as i32;
            // C `(int)lrintf(x)`: lrintf gives a long (64 bit), then the
            // conversion to int keeps the low 32 bits.
            let mut nv = x.round_ties_even() as i64 as i32;
            let d = x - n as f32;
            let n64 = n as i64;
            let mut a = if n < 1 {
                p.amp[1]
            } else if n > in_l {
                0.0
            } else {
                p.amp[n as usize]
            };
            let mut c = if n64 + 1 > in_l as i64 {
                0.0
            } else {
                p.amp[if n64 + 1 < 1 { 1 } else { (n64 + 1) as usize }]
            };
            a = (if a > 1.0f32 { a } else { 1.0f32 }).log2();
            c = (if c > 1.0f32 { c } else { 1.0f32 }).log2();
            let lu = l as usize;
            lm[lu] = (1.0f32 - d) * a + d * c - IM_MAG_SCALE.log2();
            nv = if nv < 1 {
                1
            } else if nv > in_l {
                in_l
            } else {
                nv
            };
            let band = band_of(l) as usize;
            vener[band] += (2.0f32 * lm[lu]).exp2();
            if p.voiced[nv as usize] != 0 {
                vvoi[band] += (2.0f32 * lm[lu]).exp2();
            }
            if lm[lu] > mx {
                mx = lm[lu];
            }
        }
        for v in &mut lm[1..=l_cnt as usize] {
            if *v < mx - IM_FLOOR {
                *v = mx - IM_FLOOR;
            }
        }

        // Equation (49): a band is voiced when most of its energy is (OURS).
        b[0] = b0;
        for k in 1..=k_cnt as usize {
            let v = vener[k] > 0.0 && 2.0f32 * vvoi[k] >= vener[k];
            b[1] = (b[1] << 1) | v as i32;
        }

        // Prediction residuals, six blocks, DCTs (Equations (52)-(61)).
        self.predict(l_cnt, &mut pred);
        for l in 1..=l_cnt as usize {
            t[l] = lm[l] - pred[l];
        }
        let row = (l_cnt - 9) as usize;
        let jl = &tables::imbe_block_len()[row];
        let mut pos = 1usize;
        let mut mm = 8i32;
        for i in 1..=6usize {
            let mut c = [0.0f32; 11];
            let n = jl[i - 1] as i32;
            for k in 1..=n {
                let ku = k as usize;
                c[ku] = 0.0;
                for j in 1..=n {
                    c[ku] += t[pos + j as usize - 1]
                        * (IM_PI * (k - 1) as f32 * (j as f32 - 0.5f32) / n as f32).cos();
                }
                c[ku] /= n as f32;
            }
            pos += n as usize;
            r[i] = c[1];
            for k in 2..=n as usize {
                let bb = value_bits(l_cnt, mm);
                b[mm as usize] = quant(c[k], HOC_STEP[bb as usize] * HOC_SIGMA[k], bb);
                mm += 1;
            }
        }
        for m in 1..=6i32 {
            let mu = m as usize;
            g[mu] = 0.0;
            for i in 1..=6i32 {
                g[mu] +=
                    r[i as usize] * (IM_PI * (m - 1) as f32 * (i as f32 - 0.5f32) / 6.0f32).cos();
            }
            g[mu] /= 6.0f32;
        }
        {
            let levels = tables::imbe_gain_levels();
            let mut be = 1e30f32;
            for (i, &lv) in levels.iter().enumerate() {
                if (g[1] - lv).abs() < be {
                    be = (g[1] - lv).abs();
                    b[2] = i as i32;
                }
            }
        }
        for m in 3..=7i32 {
            b[m as usize] = quant(
                g[(m - 1) as usize],
                tables::imbe_gain_step()[row][(m - 3) as usize],
                value_bits(l_cnt, m),
            );
        }

        // Equation (80).
        let li = (l_cnt + 2) as usize;
        b[li] = (self.sync == 0) as i32;
        self.sync = b[li];

        // Keep the encoder's prediction memory identical to the decoder's.
        self.reconstruct(l_cnt, &b, &mut lm);
        self.remember(l_cnt, &lm);

        let map = bit_map_refs(l_cnt);
        let mut bits = [0u8; IMBE_BITS];
        for (o, mr) in bits.iter_mut().zip(map.iter()) {
            *o = ((b[mr.m as usize] >> mr.bit) & 1) as u8;
        }
        bits
    }

    // ---- decoder ----------------------------------------------------------

    /// 88-bit voice frame in, model parameters out (`voc_imbe_decode`).
    /// Returns 0, or -1 for a reserved pitch index (the frame is concealed
    /// instead, as by [`ImbeState::conceal`]).
    pub fn decode(&mut self, bits: &[u8; IMBE_BITS], p: &mut Params) -> i32 {
        let mut b = [0i32; LMAX + 3];
        let mut lm = [0.0f32; LMAX + 1];
        let b0 = frame_b0(bits);

        if b0 > 207 {
            // reserved (Section 6.1)
            self.conceal(p);
            return -1;
        }
        let l_cnt = num_harm(b0);
        let k_cnt = num_bands(l_cnt);
        let map = bit_map_refs(l_cnt);
        for (&bit, mr) in bits.iter().zip(map.iter()) {
            b[mr.m as usize] |= ((bit & 1) as i32) << mr.bit;
        }

        self.reconstruct(l_cnt, &b, &mut lm);
        self.remember(l_cnt, &lm);
        self.sync = b[(l_cnt + 2) as usize];

        *p = Params::default();
        p.w0 = fund_w0(b0);
        p.l = l_cnt;
        for l in 1..=l_cnt {
            let lu = l as usize;
            p.amp[lu] = IM_MAG_SCALE * lm[lu].exp2();
            p.voiced[lu] = ((b[1] >> (k_cnt - band_of(l))) & 1) as u8;
        }
        self.last = *p;
        self.nbad = 0;
        0
    }

    /// Frame repeat with fade, then mute (`voc_imbe_conceal`, Sections 7.7,
    /// 7.8).
    pub fn conceal(&mut self, p: &mut Params) {
        self.nbad += 1;
        *p = self.last;
        let g = if self.nbad > IM_MUTE_AFTER {
            0.0f32
        } else {
            (-0.5f32 * self.nbad as f32).exp2()
        };
        for l in 1..=p.l.max(0) as usize {
            p.amp[l] *= g;
        }
    }
}

/// OURS: of the pitch indices next to Equation (45)'s, the one whose
/// harmonics land closest to the strong input harmonics (energy-weighted
/// distance in harmonic spacings). Equation (45)'s own index wins ties. A
/// tone then sits on a harmonic instead of between two.
fn best_b0(p: &Params, b0: i32) -> i32 {
    let mut best = 1e30f32;
    let mut pick = b0;
    for c in b0 - 2..=b0 + 2 {
        if !(0..=207).contains(&c) {
            continue;
        }
        let w = fund_w0(c);
        let mut cost = 0.0f32;
        for l in 1..=p.l {
            let x = l as f32 * p.w0 / w;
            let mut d = x - (x + 0.5f32).floor();
            if x > num_harm(c) as f32 + 0.5f32 {
                d = 0.5; // above the coded band
            }
            let a = p.amp[l as usize];
            cost += a * a * d * d;
        }
        if cost < best * 0.98f32 || (c == b0 && cost <= best) {
            best = cost;
            pick = c;
        }
    }
    pick
}

// ---- channel frame (Sections 7.3-7.5) ------------------------------------

const U_LEN: [i32; 8] = [12, 12, 12, 12, 11, 11, 11, 7];
const C_LEN: [i32; 8] = [23, 23, 23, 23, 15, 15, 15, 7];

/// g_H: parity of each data bit, data MSB first.
const HAM_PARITY: [u8; 11] = [0xF, 0xE, 0xD, 0xC, 0xB, 0xA, 0x9, 0x7, 0x6, 0x5, 0x3];

fn ham_encode(d: u32) -> u32 {
    let mut p = 0u32;
    for (i, &hp) in HAM_PARITY.iter().enumerate() {
        if (d >> (10 - i)) & 1 != 0 {
            p ^= hp as u32;
        }
    }
    (d << 4) | p
}

/// Returns `(data, nerr)`.
fn ham_decode(cw: u32) -> (u32, i32) {
    let d = cw >> 4;
    let syn = (ham_encode(d) ^ cw) & 0xF;
    let nerr = (syn != 0) as i32;
    for (i, &hp) in HAM_PARITY.iter().enumerate() {
        if syn == hp as u32 {
            return (d ^ (1u32 << (10 - i)), nerr);
        }
    }
    (d, nerr) // clean, or a parity bit was hit
}

/// Equations (84)-(93): m1..m6 from u0, MSB first.
fn modulation(u0: u32) -> [u32; 8] {
    let mut m = [0u32; 8];
    let mut pr = 16u32.wrapping_mul(u0);
    for j in 1..=6 {
        for _ in 0..C_LEN[j] {
            pr = 173u32.wrapping_mul(pr).wrapping_add(13849) & 0xFFFF;
            m[j] = (m[j] << 1) | (pr >> 15);
        }
    }
    m
}

fn take(bits: &[u8], pos: usize, n: i32) -> u32 {
    bits[pos..pos + n as usize]
        .iter()
        .fold(0u32, |v, &b| (v << 1) | (b & 1) as u32)
}

/// Section 7: Golay/Hamming coding, u0-keyed modulation, interleaving
/// (`voc_imbe_fec_encode`).
pub fn fec_encode(u: &[u8; IMBE_BITS]) -> [u8; IMBE_CH_BITS] {
    let mut uv = [0u32; 8];
    let mut c = [0u32; 8];
    let mut pos = 0usize;
    for j in 0..8 {
        uv[j] = take(u, pos, U_LEN[j]);
        pos += U_LEN[j] as usize;
    }
    let m = modulation(uv[0]);
    for j in 0..8 {
        let v = if j < 4 {
            golay23r_encode(uv[j])
        } else if j < 7 {
            ham_encode(uv[j])
        } else {
            uv[j]
        };
        c[j] = v ^ m[j];
    }
    let mut ch = [0u8; IMBE_CH_BITS];
    for (s, il) in tables::imbe_interleave().iter().enumerate() {
        let (a, b) = (il[0] as usize, il[1] as usize);
        ch[2 * s] = ((c[a >> 5] >> (a & 31)) & 1) as u8;
        ch[2 * s + 1] = ((c[b >> 5] >> (b & 31)) & 1) as u8;
    }
    ch
}

/// Inverse of [`fec_encode`] (`voc_imbe_fec_decode`). Returns `(u, total,
/// e0)`: the 88 voice bits, the total number of corrected bits (epsilon_T),
/// and the errors corrected in c0.
pub fn fec_decode(ch: &[u8; IMBE_CH_BITS]) -> ([u8; IMBE_BITS], i32, i32) {
    let mut c = [0u32; 8];
    let mut uv = [0u32; 8];
    for (s, il) in tables::imbe_interleave().iter().enumerate() {
        let (a, b) = (il[0] as usize, il[1] as usize);
        c[a >> 5] |= ((ch[2 * s] & 1) as u32) << (a & 31);
        c[b >> 5] |= ((ch[2 * s + 1] & 1) as u32) << (b & 31);
    }
    let (d0, e0) = golay23r_decode(c[0]);
    uv[0] = d0;
    let mut total = e0;
    let m = modulation(uv[0]);
    for j in 1..8 {
        let v = c[j] ^ m[j];
        let (d, e) = if j < 4 {
            golay23r_decode(v)
        } else if j < 7 {
            ham_decode(v)
        } else {
            (v, 0)
        };
        uv[j] = d;
        total += e;
    }
    let mut u = [0u8; IMBE_BITS];
    let mut pos = 0usize;
    for j in 0..8 {
        for i in (0..U_LEN[j]).rev() {
            u[pos] = ((uv[j] >> i) & 1) as u8;
            pos += 1;
        }
    }
    (u, total, e0)
}
