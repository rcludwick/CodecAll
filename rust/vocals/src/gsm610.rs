//! GSM 06.10 full-rate RPE-LTP speech codec (EchoLink voice), 13 kbit/s
//! (port of `src/gsm610.c`).
//!
//! Transcribed from the fixed-point description of ETSI EN 300 961 V8.1.1
//! clause 5. Every operation is the standard's 16/32-bit arithmetic, so the
//! output is bit-exact with the C implementation and the ETSI digital test
//! sequences.

use crate::consts::{GSM_BITS, GSM_PARAMS};
use crate::FRAME;

type Word = i16;
type Longword = i32;

// ---- 5.1 arithmetic operations --------------------------------------------

#[inline]
fn sat(x: Longword) -> Word {
    if x > 32767 {
        32767
    } else if x < -32768 {
        -32768
    } else {
        x as Word
    }
}

#[inline]
fn add(a: Word, b: Word) -> Word {
    sat(a as Longword + b as Longword)
}

#[inline]
fn sub(a: Word, b: Word) -> Word {
    sat(a as Longword - b as Longword)
}

#[inline]
fn mult(a: Word, b: Word) -> Word {
    if a == -32768 && b == -32768 {
        return 32767;
    }
    ((a as Longword * b as Longword) >> 15) as Word
}

#[inline]
fn mult_r(a: Word, b: Word) -> Word {
    if a == -32768 && b == -32768 {
        return 32767;
    }
    ((a as Longword * b as Longword + 16384) >> 15) as Word
}

#[inline]
fn abs_s(a: Word) -> Word {
    if a == -32768 {
        32767
    } else if a < 0 {
        -a
    } else {
        a
    }
}

#[inline]
fn l_mult(a: Word, b: Word) -> Longword {
    (a as Longword).wrapping_mul(b as Longword).wrapping_shl(1)
}

#[inline]
fn l_add(a: Longword, b: Longword) -> Longword {
    let s = a as i64 + b as i64;
    if s > i32::MAX as i64 {
        i32::MAX
    } else if s < i32::MIN as i64 {
        i32::MIN
    } else {
        s as Longword
    }
}

#[inline]
fn l_sub(a: Longword, b: Longword) -> Longword {
    let s = a as i64 - b as i64;
    if s > i32::MAX as i64 {
        i32::MAX
    } else if s < i32::MIN as i64 {
        i32::MIN
    } else {
        s as Longword
    }
}

/// Left shifts needed to bring `l` into `[2^30, 2^31)` or `[-2^31, -2^30)`.
fn norm(mut l: Longword) -> Word {
    let mut n: Word = 0;
    if l == 0 {
        return 0;
    }
    if l < 0 {
        if l == i32::MIN {
            return 0;
        }
        l = !l;
    }
    while l < 0x4000_0000 {
        l <<= 1;
        n += 1;
    }
    n
}

/// 16-bit shifts; a negative count shifts the other way.
#[inline]
fn shl(a: Word, n: i32) -> Word {
    if n >= 0 {
        (a as i32).wrapping_shl(n as u32) as Word
    } else {
        (a as i32).wrapping_shr((-n) as u32) as Word
    }
}

#[inline]
fn shr(a: Word, n: i32) -> Word {
    if n >= 0 {
        (a as i32).wrapping_shr(n as u32) as Word
    } else {
        (a as i32).wrapping_shl((-n) as u32) as Word
    }
}

/// 5.2.5 note: fractional division, `0 < num <= denum`.
fn div_s(num: Word, denum: Word) -> Word {
    let mut l_num = num as Longword;
    let l_denum = denum as Longword;
    let mut d: Word = 0;
    if num == denum {
        return 32767;
    }
    for _ in 0..=14 {
        d = (d as i32).wrapping_shl(1) as Word;
        l_num = l_num.wrapping_shl(1);
        if l_num >= l_denum {
            l_num = l_sub(l_num, l_denum);
            d = add(d, 1);
        }
    }
    d
}

// ---- 5.4 tables -----------------------------------------------------------

const A: [Word; 9] = [0, 20480, 20480, 20480, 20480, 13964, 15360, 8534, 9036];
const B: [Word; 9] = [0, 0, 0, 2048, -2560, 94, -1792, -341, -1144];
const MIC: [Word; 9] = [0, -32, -32, -16, -16, -8, -8, -4, -4];
const MAC: [Word; 9] = [0, 31, 31, 15, 15, 7, 7, 3, 3];
const INVA: [Word; 9] = [0, 13107, 13107, 13107, 13107, 19223, 17476, 31454, 29708];
const DLB: [Word; 4] = [6554, 16384, 26214, 32767];
const QLB: [Word; 4] = [3277, 11469, 21299, 32767];
const H: [Word; 11] = [-134, -374, 0, 2054, 5741, 8192, 5741, 2054, 0, -374, -134];
const NRFAC: [Word; 8] = [29128, 26215, 23832, 21846, 20165, 18725, 17476, 16384];
const FAC: [Word; 8] = [18431, 20479, 22527, 24575, 26623, 28671, 30719, 32767];

/// Bits per parameter, Table 1.1 order.
const PAR_BITS: [u8; GSM_PARAMS] = [
    6, 6, 5, 5, 4, 4, 3, 3, //
    7, 2, 2, 6, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, //
    7, 2, 2, 6, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, //
    7, 2, 2, 6, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, //
    7, 2, 2, 6, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
];

/// Interpolation segments of 5.2.9.1.
const K_START: [usize; 4] = [0, 13, 27, 40];
const K_END: [usize; 4] = [12, 26, 39, 159];

/// GSM 06.10 encoder state (`voc_gsm_enc`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GsmEnc {
    /// 5.2.2 offset compensation.
    pub z1: i16,
    pub l_z2: i32,
    /// 5.2.3 pre-emphasis.
    pub mp: i16,
    /// 5.2.9.1, `LARpp(j-1)[1..=8]`.
    pub larpp_prev: [i16; 9],
    /// 5.2.10 short-term analysis filter.
    pub u: [i16; 8],
    /// 5.2.18, `dp[-120..-1]`.
    pub dp: [i16; 120],
}

impl Default for GsmEnc {
    fn default() -> Self {
        Self::new()
    }
}

/// GSM 06.10 decoder state (`voc_gsm_dec`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GsmDec {
    /// 5.3.2 last valid LTP lag.
    pub nrp: i16,
    /// 5.3.2, `drp[-120..-1]`.
    pub drp: [i16; 120],
    pub larpp_prev: [i16; 9],
    /// 5.3.4 short-term synthesis filter.
    pub v: [i16; 9],
    /// 5.3.5 de-emphasis.
    pub msr: i16,
    /// Last good frame, for substitution.
    pub last: [i16; GSM_PARAMS],
    pub nbad: i32,
}

impl Default for GsmDec {
    fn default() -> Self {
        Self::new()
    }
}

/// 5.2.8: `LARpp[1..=8]` from `LARc[1..=8]` (coded, MIC removed).
fn decode_lar(larc: &[Word], larpp: &mut [Word; 9]) {
    for i in 1..=8 {
        let mut temp1 = (add(larc[i - 1], MIC[i]) as i32).wrapping_shl(10) as Word;
        let temp2 = (B[i] as i32).wrapping_shl(1) as Word;
        temp1 = sub(temp1, temp2);
        temp1 = mult_r(INVA[i], temp1);
        larpp[i] = add(temp1, temp1);
    }
}

/// 5.2.9.1 and 5.2.9.2: `rp[1..=8]` for interpolation segment `seg`.
fn interpolate_rp(prev: &[Word; 9], cur: &[Word; 9], seg: usize, rp: &mut [Word; 9]) {
    for i in 1..=8 {
        let larp = match seg {
            0 => {
                let t = add(prev[i] >> 2, cur[i] >> 2);
                add(t, prev[i] >> 1)
            }
            1 => add(prev[i] >> 1, cur[i] >> 1),
            2 => {
                let t = add(prev[i] >> 2, cur[i] >> 2);
                add(t, cur[i] >> 1)
            }
            _ => cur[i],
        };
        let mut temp = abs_s(larp);
        if temp < 11059 {
            temp = (temp as i32).wrapping_shl(1) as Word;
        } else if temp < 20070 {
            temp = add(temp, 11059);
        } else {
            temp = add(temp >> 2, 26112);
        }
        rp[i] = if larp < 0 { sub(0, temp) } else { temp };
    }
}

/// 5.2.15 (second part): exponent and mantissa of `xmaxc`.
fn xmaxc_exp_mant(xmaxc: Word) -> (Word, Word) {
    let mut exp: Word = 0;
    if xmaxc > 15 {
        exp = sub(xmaxc >> 3, 1);
    }
    let mut mant = sub(xmaxc, (exp as i32).wrapping_shl(3) as Word);
    if mant == 0 {
        exp = -4;
        mant = 15;
    } else {
        let mut itest = false;
        for _ in 0..=2 {
            if mant > 7 {
                itest = true;
            }
            if !itest {
                mant = add((mant as i32).wrapping_shl(1) as Word, 1);
                exp = sub(exp, 1);
            }
        }
    }
    (exp, sub(mant, 8))
}

/// 5.2.16 and 5.2.17: `ep[0..40]` from `mc`, `xmc[0..13]`, `exp`, `mant`.
fn rpe_decode(mc: Word, xmc: &[Word], exp: Word, mant: Word, ep: &mut [Word; 40]) {
    let temp1 = FAC[mant as usize];
    let temp2 = sub(6, exp);
    let temp3 = shl(1, sub(temp2, 1) as i32);
    ep.fill(0);
    for (i, &xm) in xmc.iter().take(13).enumerate() {
        let mut temp = sub((xm as i32).wrapping_shl(1) as Word, 7);
        temp = (temp as i32).wrapping_shl(12) as Word;
        temp = mult_r(temp1, temp);
        temp = add(temp, temp3);
        ep[mc as usize + 3 * i] = shr(temp, temp2 as i32);
    }
}

impl GsmEnc {
    /// Fresh encoder state (`voc_gsm_enc_init`).
    pub fn new() -> Self {
        GsmEnc {
            z1: 0,
            l_z2: 0,
            mp: 0,
            larpp_prev: [0; 9],
            u: [0; 8],
            dp: [0; 120],
        }
    }

    /// 160 linear samples (13 MSBs used) in, 76 parameters out (`voc_gsm_encode`).
    pub fn encode(&mut self, pcm: &[i16; FRAME], par: &mut [i16; GSM_PARAMS]) {
        let mut so = [0 as Word; FRAME];
        let mut s = [0 as Word; FRAME];
        let mut d = [0 as Word; FRAME];
        let mut l_acf = [0 as Longword; 9];
        let mut r = [0 as Word; 9];
        let mut lar = [0 as Word; 9];
        let mut larpp = [0 as Word; 9];
        let mut rp = [0 as Word; 9];

        // 5.2.1, 5.2.2
        for k in 0..FRAME {
            so[k] = (((pcm[k] >> 3) as i32) << 2) as Word;
            let s1 = sub(so[k], self.z1);
            self.z1 = so[k];
            let mut l_s2 = (s1 as Longword).wrapping_shl(15);
            let msp = (self.l_z2 >> 15) as Word;
            let lsp = l_sub(self.l_z2, (msp as Longword).wrapping_shl(15)) as Word;
            let temp = mult_r(lsp, 32735);
            l_s2 = l_add(l_s2, temp as Longword);
            self.l_z2 = l_add(l_mult(msp, 32735) >> 1, l_s2);
            so[k] = (l_add(self.l_z2, 16384) >> 15) as Word;
        }

        // 5.2.3
        for k in 0..FRAME {
            s[k] = add(so[k], mult_r(self.mp, -28180));
            self.mp = so[k];
        }

        // 5.2.4
        let mut smax: Word = 0;
        for &sk in &s {
            let temp = abs_s(sk);
            if temp > smax {
                smax = temp;
            }
        }
        let scalauto = if smax == 0 {
            0
        } else {
            sub(4, norm((smax as Longword).wrapping_shl(16)))
        };
        if scalauto > 0 {
            let temp = (16384i32 >> sub(scalauto, 1)) as Word;
            for sk in &mut s {
                *sk = mult_r(*sk, temp);
            }
        }
        for k in 0..=8 {
            l_acf[k] = 0;
            for i in k..FRAME {
                l_acf[k] = l_add(l_acf[k], l_mult(s[i], s[i - k]));
            }
        }
        if scalauto > 0 {
            for sk in &mut s {
                *sk = (*sk as i32).wrapping_shl(scalauto as u32) as Word;
            }
        }

        // 5.2.5
        if l_acf[0] == 0 {
            for ri in &mut r[1..=8] {
                *ri = 0;
            }
        } else {
            let mut acf = [0 as Word; 9];
            let mut p = [0 as Word; 9];
            let mut k_arr = [0 as Word; 9];
            let temp = norm(l_acf[0]);
            for k in 0..=8 {
                acf[k] = (l_acf[k].wrapping_shl(temp as u32) >> 16) as Word;
            }
            for i in 1..=7 {
                k_arr[9 - i] = acf[i];
            }
            p.copy_from_slice(&acf);
            for n in 1..=8 {
                if p[0] < abs_s(p[1]) {
                    for ri in &mut r[n..=8] {
                        *ri = 0;
                    }
                    break;
                }
                r[n] = div_s(abs_s(p[1]), p[0]);
                if p[1] > 0 {
                    r[n] = sub(0, r[n]);
                }
                if n == 8 {
                    break;
                }
                p[0] = add(p[0], mult_r(p[1], r[n]));
                for m in 1..=8 - n {
                    p[m] = add(p[m + 1], mult_r(k_arr[9 - m], r[n]));
                    k_arr[9 - m] = add(k_arr[9 - m], mult_r(p[m + 1], r[n]));
                }
            }
        }

        // 5.2.6
        for i in 1..=8 {
            let mut temp = abs_s(r[i]);
            if temp < 22118 {
                temp >>= 1;
            } else if temp < 31130 {
                temp = sub(temp, 11059);
            } else {
                temp = (sub(temp, 26112) as i32).wrapping_shl(2) as Word;
            }
            lar[i] = if r[i] < 0 { sub(0, temp) } else { temp };
        }

        // 5.2.7
        for i in 1..=8 {
            let mut temp = mult(A[i], lar[i]);
            temp = add(temp, B[i]);
            temp = add(temp, 256);
            let mut lc = temp >> 9;
            if lc > MAC[i] {
                lc = MAC[i];
            }
            if lc < MIC[i] {
                lc = MIC[i];
            }
            par[i - 1] = sub(lc, MIC[i]);
        }

        // 5.2.8 - 5.2.10
        decode_lar(&par[0..8], &mut larpp);
        for seg in 0..4 {
            interpolate_rp(&self.larpp_prev, &larpp, seg, &mut rp);
            for k in K_START[seg]..=K_END[seg] {
                let mut di = s[k];
                let mut sav = di;
                for i in 1..=8 {
                    let temp = add(self.u[i - 1], mult_r(rp[i], di));
                    di = add(di, mult_r(rp[i], self.u[i - 1]));
                    self.u[i - 1] = sav;
                    sav = temp;
                }
                d[k] = di;
            }
        }
        self.larpp_prev = larpp;

        // 5.2.11 - 5.2.18, per sub-segment.
        for j in 0..4 {
            let dj = &d[40 * j..40 * (j + 1)];
            let mut wt = [0 as Word; 50];
            let mut dpp = [0 as Word; 40];
            let mut e = [0 as Word; 40];
            let mut x = [0 as Word; 40];
            let mut xm = [0 as Word; 13];
            let mut xmc = [0 as Word; 13];
            let mut ep = [0 as Word; 40];

            // 5.2.11
            let mut dmax: Word = 0;
            for &v in dj {
                let temp = abs_s(v);
                if temp > dmax {
                    dmax = temp;
                }
            }
            let scal = if dmax == 0 {
                0
            } else {
                let temp = norm((dmax as Longword).wrapping_shl(16));
                if temp > 6 {
                    0
                } else {
                    sub(6, temp)
                }
            };
            for k in 0..40 {
                wt[k] = dj[k] >> scal;
            }
            let mut l_max: Longword = 0;
            let mut nc: Word = 40;
            for lambda in 40..=120usize {
                let mut l_result: Longword = 0;
                for k in 0..40 {
                    l_result = l_add(l_mult(wt[k], self.dp[120 + k - lambda]), l_result);
                }
                if l_result > l_max {
                    nc = lambda as Word;
                    l_max = l_result;
                }
            }
            l_max >>= sub(6, scal);
            for k in 0..40 {
                wt[k] = self.dp[120 + k - nc as usize] >> 3;
            }
            let mut l_power: Longword = 0;
            for &w in &wt[..40] {
                l_power = l_add(l_mult(w, w), l_power);
            }
            let bc: Word = if l_max <= 0 {
                0
            } else if l_max >= l_power {
                3
            } else {
                let temp = norm(l_power);
                let rv = (l_max.wrapping_shl(temp as u32) >> 16) as Word;
                let sv = (l_power.wrapping_shl(temp as u32) >> 16) as Word;
                let mut found = 3;
                for (b, &dlb) in DLB[..3].iter().enumerate() {
                    if rv <= mult(sv, dlb) {
                        found = b as Word;
                        break;
                    }
                }
                found
            };

            // 5.2.12
            for k in 0..40 {
                dpp[k] = mult_r(QLB[bc as usize], self.dp[120 + k - nc as usize]);
                e[k] = sub(dj[k], dpp[k]);
            }

            // 5.2.13
            wt[..5].fill(0);
            wt[5..45].copy_from_slice(&e);
            wt[45..50].fill(0);
            for k in 0..40 {
                let mut l_result: Longword = 8192;
                for i in 0..=10 {
                    l_result = l_add(l_result, l_mult(wt[k + i], H[i]));
                }
                l_result = l_add(l_result, l_result);
                l_result = l_add(l_result, l_result);
                x[k] = (l_result >> 16) as Word;
            }

            // 5.2.14
            let mut em: Longword = 0;
            let mut mc: Word = 0;
            for m in 0..=3 {
                let mut l_result: Longword = 0;
                for i in 0..=12 {
                    let temp1 = x[m + 3 * i] >> 2;
                    l_result = l_add(l_mult(temp1, temp1), l_result);
                }
                if l_result > em {
                    mc = m as Word;
                    em = l_result;
                }
            }
            for i in 0..=12 {
                xm[i] = x[mc as usize + 3 * i];
            }

            // 5.2.15
            let mut xmax: Word = 0;
            for &v in &xm {
                let temp = abs_s(v);
                if temp > xmax {
                    xmax = temp;
                }
            }
            let mut exp: Word = 0;
            let mut temp = xmax >> 9;
            let mut itest = false;
            for _ in 0..=5 {
                if temp <= 0 {
                    itest = true;
                }
                temp >>= 1;
                if !itest {
                    exp = add(exp, 1);
                }
            }
            temp = add(exp, 5);
            let xmaxc = add(xmax >> temp, (exp as i32).wrapping_shl(3) as Word);
            let (exp, mant) = xmaxc_exp_mant(xmaxc);
            {
                let temp1 = sub(6, exp);
                let temp2 = NRFAC[mant as usize];
                for i in 0..=12 {
                    let t = shl(xm[i], temp1 as i32);
                    let t = mult(t, temp2);
                    xmc[i] = add(t >> 12, 4);
                }
            }

            // 5.2.16, 5.2.17
            rpe_decode(mc, &xmc, exp, mant, &mut ep);

            // 5.2.18
            self.dp.copy_within(40..120, 0);
            for k in 0..40 {
                self.dp[80 + k] = add(ep[k], dpp[k]);
            }

            let base = 8 + 17 * j;
            par[base] = nc;
            par[base + 1] = bc;
            par[base + 2] = mc;
            par[base + 3] = xmaxc;
            par[base + 4..base + 17].copy_from_slice(&xmc);
        }
    }
}

impl GsmDec {
    /// Fresh decoder state (`voc_gsm_dec_init`).
    pub fn new() -> Self {
        GsmDec {
            nrp: 40,
            drp: [0; 120],
            larpp_prev: [0; 9],
            v: [0; 9],
            msr: 0,
            last: [0; GSM_PARAMS],
            nbad: 0,
        }
    }

    /// 76 parameters in, 160 samples out (13 bits, left justified)
    /// (`voc_gsm_decode`).
    pub fn decode(&mut self, par: &[i16; GSM_PARAMS], pcm: &mut [i16; FRAME]) {
        let mut wt = [0 as Word; FRAME];
        let mut larpp = [0 as Word; 9];
        let mut rrp = [0 as Word; 9];

        // Only the valid bits of each parameter are used (5.1).
        for i in 0..GSM_PARAMS {
            self.last[i] = par[i] & ((1i16 << PAR_BITS[i]) - 1);
        }
        self.nbad = 0;

        // 5.3.1, 5.3.2, per sub-segment.
        for j in 0..4 {
            let base = 8 + 17 * j;
            let mut erp = [0 as Word; 40];
            let (exp, mant) = xmaxc_exp_mant(self.last[base + 3]);
            rpe_decode(
                self.last[base + 2],
                &self.last[base + 4..base + 17],
                exp,
                mant,
                &mut erp,
            );

            let mut nr = self.last[base];
            if !(40..=120).contains(&nr) {
                nr = self.nrp;
            }
            self.nrp = nr;
            let brp = QLB[self.last[base + 1] as usize];
            let drp = &mut wt[40 * j..40 * (j + 1)];
            for k in 0..40 {
                let idx = k as isize - nr as isize;
                let prev_val = if idx < 0 {
                    self.drp[(120 + idx) as usize]
                } else {
                    drp[idx as usize]
                };
                let drpp = mult_r(brp, prev_val);
                drp[k] = add(erp[k], drpp);
            }
            self.drp.copy_within(40..120, 0);
            self.drp[80..120].copy_from_slice(drp);
        }

        // 5.3.3, 5.3.4
        decode_lar(&self.last[0..8], &mut larpp);
        for seg in 0..4 {
            interpolate_rp(&self.larpp_prev, &larpp, seg, &mut rrp);
            for wtk in &mut wt[K_START[seg]..=K_END[seg]] {
                let mut sri = *wtk;
                for i in 1..=8 {
                    sri = sub(sri, mult_r(rrp[9 - i], self.v[8 - i]));
                    self.v[9 - i] = add(self.v[8 - i], mult_r(rrp[9 - i], sri));
                }
                *wtk = sri;
                self.v[0] = sri;
            }
        }
        self.larpp_prev = larpp;

        // 5.3.5 - 5.3.7
        for k in 0..FRAME {
            let temp = add(wt[k], mult_r(self.msr, 28180));
            self.msr = temp;
            let temp = add(temp, temp);
            pcm[k] = (((temp >> 3) as i32) << 3) as Word;
        }
    }

    /// Lost frame: repeat the last good one, then fade to silence
    /// (`voc_gsm_conceal`).
    pub fn conceal(&mut self, pcm: &mut [i16; FRAME]) {
        let mut par = self.last;
        let nbad = self.nbad + 1;
        if nbad > 2 {
            for j in 0..4 {
                let x = par[8 + 17 * j + 3] as i32 - 8;
                par[8 + 17 * j + 3] = x.max(0) as i16;
            }
        }
        self.decode(&par, pcm);
        self.last = par;
        self.nbad = nbad;
    }
}

/// RFC 3551 packing, one bit per byte (`voc_gsm_pack`).
pub fn pack(par: &[i16; GSM_PARAMS]) -> [u8; GSM_BITS] {
    let mut bits = [0u8; GSM_BITS];
    bits[0] = 1;
    bits[1] = 1;
    bits[2] = 0;
    bits[3] = 1;
    let mut n = 4usize;
    for (i, &nb) in PAR_BITS.iter().enumerate() {
        for b in (0..nb).rev() {
            bits[n] = ((par[i] >> b) & 1) as u8;
            n += 1;
        }
    }
    bits
}

/// RFC 3551 unpacking, one bit per byte (`voc_gsm_unpack`). Returns 0 on
/// success or -1 without the `0xD` signature.
pub fn unpack(bits: &[u8; GSM_BITS], par: &mut [i16; GSM_PARAMS]) -> i32 {
    let mut n = 4usize;
    for (i, &nb) in PAR_BITS.iter().enumerate() {
        let mut v = 0i32;
        for _ in 0..nb {
            v = (v << 1) | (bits[n] & 1) as i32;
            n += 1;
        }
        par[i] = v as i16;
    }
    if bits[0] == 1 && bits[1] == 1 && bits[2] == 0 && bits[3] == 1 {
        0
    } else {
        -1
    }
}
