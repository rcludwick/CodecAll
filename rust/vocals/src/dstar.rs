//! D-STAR voice (DVSI AMBE "3600x2400", 72-bit frames) encoder and decoder
//! (port of `src/dstar.c`).
//!
//! All data tables (`ds_field_bits`, `ds_env`, `ds_gain`, `ds_vuv`,
//! `ds_enc_w1`, ...) live in C (`src/dstar_tables.c`, `src/dstar_enc_tables.c`)
//! and are accessed via [`crate::tables`].

use crate::consts::{
    DS_ENC_HID, DS_ENC_IN, DS_ENC_NG, DS_ENC_OUT, DS_FRAME_BITS, DS_GRID_HI, DS_GRID_LO,
    DS_NFIELDS, DS_NG, DS_VOICE_BITS,
};
use crate::fec::{golay23r_decode, golay23r_encode, golay24r_decode, golay24r_encode};
use crate::{tables, Params, FS, MAX_HARM};

const DS_MUTE_AFTER: i32 = 3;

const PB: [u8; 7] = [0, 1, 2, 3, 4, 5, 47]; // pitch
const GB: [u8; 6] = [6, 7, 8, 9, 41, 42]; // gain
const VB: [u8; 4] = [37, 38, 39, 40]; // voicing

/// Encoder spectral correction frequencies (Hz).
const ENC_CORR_HZ: [f32; 15] = [
    137.0, 212.0, 287.0, 362.0, 450.0, 575.0, 725.0, 900.0, 1125.0, 1375.0, 1750.0, 2250.0, 2750.0,
    3250.0, 3700.0,
];
/// Encoder spectral correction, log2 amplitude at band centres.
const ENC_CORR: [f32; 15] = [
    0.0, -0.714, -0.681, -0.615, 0.033, -0.066, 0.116, 0.083, 0.017, 0.349, 0.150, 0.150, 0.183,
    0.000, 0.515,
];

/// D-STAR decoder state (`voc_dstar_state`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DstarState {
    /// Previous frame's envelope, log2.
    pub env: [f32; DS_NG],
    /// Last good frame.
    pub last: Params,
    /// Consecutive concealed frames.
    pub nbad: i32,
    /// Previous voicing index, -1 = none.
    pub prev_vuv: i32,
}

impl Default for DstarState {
    fn default() -> Self {
        Self::new()
    }
}

impl DstarState {
    /// Fresh decoder state (`voc_dstar_init`).
    pub fn new() -> Self {
        DstarState {
            env: [0.0; DS_NG],
            last: Params::default(),
            nbad: 0,
            prev_vuv: -1,
        }
    }

    /// 48 voice bits -> model parameters (`voc_dstar_decode_voice`).
    pub fn decode_voice(&mut self, v: &[u8; DS_VOICE_BITS], p: &mut Params) {
        let mut shape = [0.0f32; DS_NG];
        let mut h = [0.0f32; MAX_HARM + 1];
        let mut idx = [0i32; DS_NFIELDS];

        let mut b = field(v, &PB);
        if b > 119 {
            b = 119;
        }
        let (f0, l_cnt) = pitch_f0(b);
        let fbits = tables::ds_field_bits();
        let flen = tables::ds_field_len();
        for j in 0..DS_NFIELDS {
            idx[j] = field(v, &fbits[j][..flen[j] as usize]);
        }
        let prev_env = self.env;
        envelope(&prev_env, &idx, &mut self.env, &mut shape);
        harmonics(&shape, f0, l_cnt, &mut h);

        let vi = field(v, &VB);
        let base =
            tables::ds_gain()[field(v, &GB) as usize] - 0.5f32 * (l_cnt as f32).log2() + 1.0f32;

        *p = Params::default();
        p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0;
        p.l = l_cnt;
        let vt = vuv_table(self.prev_vuv, vi);
        self.prev_vuv = vi;
        for l in 1..=l_cnt {
            let band = (l as f32 * f0 * FS as f32 / 500.0f32) as i32;
            let lu = l as usize;
            p.amp[lu] = (h[lu] + base).exp2();
            p.voiced[lu] = vt[if band > 7 { 7 } else { band as usize }];
        }
        self.last = *p;
        self.nbad = 0;
    }

    /// Lost or corrupted frame: repeat the last one faded, then mute
    /// (`voc_dstar_conceal`).
    pub fn conceal(&mut self, p: &mut Params) {
        self.nbad += 1;
        self.prev_vuv = -1;
        *p = self.last;
        if p.l < 1 {
            p.w0 = 2.0f32 * std::f64::consts::PI as f32 * 100.0f32 / FS as f32;
            p.l = 9;
        }
        let g = if self.nbad > DS_MUTE_AFTER {
            0.0f32
        } else {
            (-0.5f32 * self.nbad as f32).exp2()
        };
        for l in 1..=p.l as usize {
            p.amp[l] *= g;
        }
    }
}

/// D-STAR encoder state (`voc_dstar_enc`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DstarEnc {
    pub dec: DstarState,
    /// Spectral fields sent last frame.
    pub prev_idx: [i32; DS_NFIELDS],
    pub have_prev: i32,
    pub prev_shape: [f32; DS_ENC_NG],
    /// Weight of the field model against our decoder's error.
    pub lambda: f32,
}

impl Default for DstarEnc {
    fn default() -> Self {
        Self::new()
    }
}

impl DstarEnc {
    /// Fresh encoder state (`voc_dstar_enc_init`).
    pub fn new() -> Self {
        DstarEnc {
            dec: DstarState::new(),
            prev_idx: [0; DS_NFIELDS],
            have_prev: 0,
            prev_shape: [0.0; DS_ENC_NG],
            lambda: 1.0,
        }
    }

    /// Model parameters -> 48 voice bits (`voc_dstar_encode`).
    pub fn encode(&mut self, p: &Params) -> [u8; DS_VOICE_BITS] {
        let mut t = [0.0f32; MAX_HARM + 1];
        let mut h = [0.0f32; MAX_HARM + 1];
        let mut env = [0.0f32; DS_NG];
        let mut shape = [0.0f32; DS_NG];
        let mut mean = 0.0f32;
        let mut tmean = 0.0f32;
        let mut x = [0.0f32; DS_ENC_IN];
        let mut lp = [0.0f32; DS_ENC_OUT];
        let mut cur = [0.0f32; DS_ENC_NG];
        let mut pat = 0i32;
        let mut off = [0usize; DS_NFIELDS];
        let mut idx = [0i32; DS_NFIELDS];
        let mut nv = 0i32;

        for &vo in &p.voiced[1..=p.l as usize] {
            nv += vo as i32;
        }
        let b = if nv == 0 || p.l < 1 {
            34
        } else {
            let raw = (-45.368f32 * (p.w0 / (2.0f32 * std::f64::consts::PI as f32)).log2()
                - 192.126f32)
                .round_ties_even() as i64 as i32;
            raw.clamp(0, 119)
        };
        let (f0, l_cnt) = pitch_f0(b);

        for l in 1..=l_cnt {
            let lu = l as usize;
            let f = l as f32 * f0;
            if p.l < 1 {
                t[lu] = -10.0;
                continue;
            }
            t[lu] = target_at(p, f);
            mean += t[lu];
            t[lu] += enc_corr_at(f * FS as f32);
            tmean += t[lu];
        }
        mean /= l_cnt as f32;
        tmean /= l_cnt as f32;
        for tv in &mut t[1..=l_cnt as usize] {
            *tv -= tmean;
        }

        // Voicing.
        let vi = {
            let mut vb8 = [0i32; 8];
            let mut nb8 = [0i32; 8];
            for k in 1..=p.l {
                let band = (k as f32 * p.w0 / (2.0f32 * std::f64::consts::PI as f32) * FS as f32
                    / 500.0f32) as i32;
                let band = if band > 7 { 7 } else { band as usize };
                vb8[band] += p.voiced[k as usize] as i32;
                nb8[band] += 1;
            }
            for j in 0..8 {
                pat = (pat << 1) | i32::from(nb8[j] != 0 && 2 * vb8[j] >= nb8[j] && nv != 0);
            }
            tables::ds_vuv_enc()[pat as usize] as i32
        };

        // Gain.
        let g_target = mean + 0.5f32 * (l_cnt as f32).log2() - 1.0f32;
        let mut best = 1e9f32;
        let mut gi = 0usize;
        for (j, &gv) in tables::ds_gain().iter().enumerate() {
            let d = (gv - g_target).abs();
            if d < best {
                best = d;
                gi = j;
            }
        }

        // Spectral fields.
        spec_features(self, p, pat, &mut cur, &mut x);
        spec_logp(&x, &mut lp);
        let flen = tables::ds_field_len();
        let fbits = tables::ds_field_bits();
        let mut k = 0usize;
        for j in 0..DS_NFIELDS {
            let n_rows = 1usize << flen[j];
            off[j] = k;
            idx[j] = 0;
            for n in 1..n_rows {
                if lp[k + n] > lp[k + idx[j] as usize] {
                    idx[j] = n as i32;
                }
            }
            k += n_rows;
        }
        let mut pass = 0;
        while pass < 3 && self.lambda < 1e5f32 {
            let mut changed = false;
            for j in 0..DS_NFIELDS {
                let n_rows = 1i32 << flen[j];
                let mut keep = idx[j];
                best = 1e30f32;
                for n in 0..n_rows {
                    let mut err = -self.lambda * lp[off[j] + n as usize];
                    idx[j] = n;
                    envelope(&self.dec.env, &idx, &mut env, &mut shape);
                    harmonics(&shape, f0, l_cnt, &mut h);
                    for l in 1..=l_cnt as usize {
                        err += (h[l] - t[l]) * (h[l] - t[l]);
                    }
                    if err < best {
                        best = err;
                        keep = n;
                    }
                }
                changed |= keep != idx[j];
                idx[j] = keep;
            }
            if !changed && pass > 0 {
                break;
            }
            pass += 1;
        }

        let mut v = [0u8; DS_VOICE_BITS];
        put(&mut v, &PB, b);
        put(&mut v, &GB, tables::ds_gain_enc()[gi] as i32);
        put(&mut v, &VB, vi);
        for j in 0..DS_NFIELDS {
            put(&mut v, &fbits[j][..flen[j] as usize], idx[j]);
            self.prev_idx[j] = idx[j];
        }
        self.prev_shape = cur;
        self.have_prev = 1;
        let mut out = Params::default();
        self.dec.decode_voice(&v, &mut out);
        v
    }
}

/// 72 channel bits (one per byte, as transmitted) -> 48 voice bits
/// (`voc_dstar_unpack`). Returns the number of corrected bits (0..=6), or -1
/// if `c0` is uncorrectable.
pub fn unpack(ch: &[u8; DS_FRAME_BITS], v: &mut [u8; DS_VOICE_BITS]) -> i32 {
    let mut c0 = 0u32;
    let mut c1 = 0u32;
    let par = ch[67] as u32;

    for g in 0..12 {
        c0 = (c0 << 1) | ch[6 * g] as u32;
    }
    for g in 0..11 {
        c0 = (c0 << 1) | ch[6 * g + 1] as u32;
    }
    let (d0, n0) = golay24r_decode((c0 << 1) | par);
    c0 = golay24r_encode(d0) >> 1;
    if n0 < 0 {
        return -1;
    }
    let mut p = 16u32.wrapping_mul(c0 >> 11);
    for g in 0..23 {
        p = 173u32.wrapping_mul(p).wrapping_add(13849) & 0xFFFF;
        let ch_idx = if g < 12 { 6 * g + 2 } else { 6 * (g - 12) + 3 };
        c1 = (c1 << 1) | (ch[ch_idx] as u32 ^ u32::from(p >= 32768));
    }
    let (d1, n1) = golay23r_decode(c1);
    c1 = golay23r_encode(d1);
    for g in 0..12 {
        v[g] = ((c0 >> (22 - g)) & 1) as u8;
        v[12 + g] = ((c1 >> (22 - g)) & 1) as u8;
        v[24 + g] = ch[6 * g + 4];
        v[36 + g] = ch[6 * g + 5];
    }
    n0 + n1
}

/// 48 voice bits -> 72 channel bits (one per byte): inverse of [`unpack`]
/// (`voc_dstar_pack`).
pub fn pack(v: &[u8; DS_VOICE_BITS]) -> [u8; DS_FRAME_BITS] {
    let mut u0 = 0u32;
    let mut u1 = 0u32;
    let mut par1 = 0u32;

    for g in 0..12 {
        u0 = (u0 << 1) | v[g] as u32;
        u1 = (u1 << 1) | v[12 + g] as u32;
    }
    let c0 = golay24r_encode(u0);
    let c1 = golay23r_encode(u1);
    for g in 0..23 {
        par1 ^= (c1 >> g) & 1;
    }
    let mut ch = [0u8; DS_FRAME_BITS];
    for g in 0..12 {
        ch[6 * g] = ((c0 >> (23 - g)) & 1) as u8;
    }
    for g in 0..11 {
        ch[6 * g + 1] = ((c0 >> (11 - g)) & 1) as u8;
    }
    ch[67] = (c0 & 1) as u8;
    let mut p = 16u32.wrapping_mul(u0);
    for g in 0..24 {
        let mut bit = if g < 23 { (c1 >> (22 - g)) & 1 } else { par1 };
        p = 173u32.wrapping_mul(p).wrapping_add(13849) & 0xFFFF;
        bit ^= u32::from(p >= 32768);
        if g < 12 {
            ch[6 * g + 2] = bit as u8;
        } else if g < 23 {
            ch[6 * (g - 12) + 3] = bit as u8;
        } else {
            ch[69] = bit as u8;
        }
    }
    for g in 0..12 {
        ch[6 * g + 4] = v[24 + g];
        ch[6 * g + 5] = v[36 + g];
    }
    ch
}

fn field(v: &[u8; DS_VOICE_BITS], bits: &[u8]) -> i32 {
    let mut x = 0i32;
    for &b in bits {
        x = (x << 1) | v[b as usize] as i32;
    }
    x
}

fn put(v: &mut [u8; DS_VOICE_BITS], bits: &[u8], x: i32) {
    let n = bits.len();
    for (i, &b) in bits.iter().enumerate() {
        v[b as usize] = ((x >> (n - 1 - i)) & 1) as u8;
    }
}

fn pitch_f0(b: i32) -> (f32, i32) {
    let f0 = (-(b as f32 + 192.126f32) / 45.368f32).exp2();
    let n = (0.9254f32 * (0.5f32 / f0 + 0.25f32).floor()).floor() as i32;
    (f0, n.clamp(9, 56))
}

fn envelope(
    prev: &[f32; DS_NG],
    idx: &[i32; DS_NFIELDS],
    env: &mut [f32; DS_NG],
    shape: &mut [f32; DS_NG],
) {
    let mut mean = 0.0f32;
    for &v in prev {
        mean += v;
    }
    mean /= DS_NG as f32;
    let rho = *tables::ds_env_rho();
    for k in 0..DS_NG {
        env[k] = rho * (prev[k] - mean);
    }
    let ds_env = tables::ds_env();
    let ds_off = tables::ds_field_off();
    for j in 0..DS_NFIELDS {
        let t = &ds_env[ds_off[j] as usize + idx[j] as usize];
        for k in 0..DS_NG {
            env[k] += t[k];
        }
    }
    mean = 0.0;
    for &v in env.iter() {
        mean += v;
    }
    mean /= DS_NG as f32;
    let scale = tables::ds_env_scale();
    for k in 0..DS_NG {
        shape[k] = scale[k] * (env[k] - mean);
    }
}

fn harmonics(shape: &[f32; DS_NG], f0: f32, l_cnt: i32, h: &mut [f32; MAX_HARM + 1]) {
    let mut mean = 0.0f32;
    for l in 1..=l_cnt {
        let x = (l as f32 * f0 * FS as f32 - DS_GRID_LO) * (DS_NG - 1) as f32
            / (DS_GRID_HI - DS_GRID_LO);
        let n = x.floor() as i32;
        let lu = l as usize;
        if n < 0 {
            h[lu] = shape[0];
        } else if n >= (DS_NG - 1) as i32 {
            h[lu] = shape[DS_NG - 1];
        } else {
            let nu = n as usize;
            h[lu] = shape[nu] + (x - n as f32) * (shape[nu + 1] - shape[nu]);
        }
        mean += h[lu];
    }
    mean /= l_cnt as f32;
    for hv in &mut h[1..=l_cnt as usize] {
        *hv -= mean;
    }
}

fn vuv_table(prev: i32, vi: i32) -> &'static [u8; 8] {
    if prev < 0 {
        &tables::ds_vuv()[vi as usize]
    } else {
        &tables::ds_vuv_prev()[prev as usize][vi as usize]
    }
}

fn enc_corr_at(hz: f32) -> f32 {
    if hz <= ENC_CORR_HZ[0] {
        return ENC_CORR[0];
    }
    for i in 1..ENC_CORR.len() {
        if hz < ENC_CORR_HZ[i] {
            return ENC_CORR[i - 1]
                + (hz - ENC_CORR_HZ[i - 1]) / (ENC_CORR_HZ[i] - ENC_CORR_HZ[i - 1])
                    * (ENC_CORR[i] - ENC_CORR[i - 1]);
        }
    }
    ENC_CORR[ENC_CORR.len() - 1]
}

fn spec_features(
    e: &DstarEnc,
    p: &Params,
    pat: i32,
    shape: &mut [f32; DS_ENC_NG],
    x: &mut [f32; DS_ENC_IN],
) {
    let mut mean = 0.0f32;
    x.fill(0.0);
    if p.l >= 1 {
        let hz = p.w0 / (2.0f32 * std::f64::consts::PI as f32) * FS as f32;
        for &av in &p.amp[1..=p.l as usize] {
            mean += (av + 1e-3f32).log2();
        }
        mean /= p.l as f32;
        for (k, sh) in shape.iter_mut().enumerate() {
            let g = 100.0f32 + k as f32 * (3800.0f32 - 100.0f32) / (DS_ENC_NG - 1) as f32;
            let l = (g / hz).floor() as i32;
            let a = if l < 1 {
                (p.amp[1] + 1e-3f32).log2()
            } else if l >= p.l {
                (p.amp[p.l as usize] + 1e-3f32).log2()
            } else {
                let lu = l as usize;
                let a0 = (p.amp[lu] + 1e-3f32).log2();
                let a1 = (p.amp[lu + 1] + 1e-3f32).log2();
                let fh = g / hz - l as f32;
                a0 + fh * (a1 - a0)
            };
            *sh = a - mean + enc_corr_at(g);
        }
    } else {
        shape.fill(0.0);
        mean = -5.0;
    }
    for k in 0..DS_ENC_NG {
        x[k] = shape[k];
        x[DS_ENC_NG + k] = if e.have_prev != 0 {
            e.prev_shape[k]
        } else {
            0.0
        };
    }
    x[2 * DS_ENC_NG] = mean;
    for k in 0..8 {
        x[2 * DS_ENC_NG + 1 + k] = ((pat >> (7 - k)) & 1) as f32;
    }
    let o = 2 * DS_ENC_NG + 9;
    if e.have_prev == 0 {
        x[DS_ENC_IN - 1] = 1.0;
    } else {
        let flen = tables::ds_field_len();
        let mut off = 0usize;
        for j in 0..DS_NFIELDS {
            x[o + off + e.prev_idx[j] as usize] = 1.0;
            off += 1usize << flen[j];
        }
    }
}

fn spec_logp(x: &[f32; DS_ENC_IN], lp: &mut [f32; DS_ENC_OUT]) {
    let mut h = [0.0f32; DS_ENC_HID];
    let w1 = tables::ds_enc_w1();
    let b1 = tables::ds_enc_b1();
    let w2 = tables::ds_enc_w2();
    let b2 = tables::ds_enc_b2();
    let flen = tables::ds_field_len();

    for i in 0..DS_ENC_HID {
        let mut a = b1[i];
        for k in 0..DS_ENC_IN {
            a += w1[i][k] * x[k];
        }
        h[i] = if a > 0.0 { a } else { 0.0 };
    }
    for i in 0..DS_ENC_OUT {
        let mut a = b2[i];
        for k in 0..DS_ENC_HID {
            a += w2[i][k] * h[k];
        }
        lp[i] = a;
    }
    let mut off = 0usize;
    for &fl in flen {
        let n = 1usize << fl;
        let mut mx = lp[off];
        for i in 1..n {
            if lp[off + i] > mx {
                mx = lp[off + i];
            }
        }
        let mut z = 0.0f32;
        for i in 0..n {
            z += (lp[off + i] - mx).exp();
        }
        z = mx + z.ln();
        for i in 0..n {
            lp[off + i] -= z;
        }
        off += n;
    }
}

fn target_at(p: &Params, f: f32) -> f32 {
    let k = f * 2.0f32 * std::f64::consts::PI as f32 / p.w0;
    let n = k.floor() as i32;
    if n < 1 {
        return (p.amp[1] + 1e-3f32).log2();
    }
    if n >= p.l {
        return (p.amp[p.l as usize] + 1e-3f32).log2();
    }
    let nu = n as usize;
    let a = (p.amp[nu] + 1e-3f32).log2();
    let b = (p.amp[nu + 1] + 1e-3f32).log2();
    a + (k - n as f32) * (b - a)
}
