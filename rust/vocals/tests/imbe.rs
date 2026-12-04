//! Port of `tests/test_imbe.c`:
//!   1. the Golay (23,12) code matches the standard's g_G matrix
//!   2. channel coding round-trips with 3 errors per Golay word and 1 per
//!      Hamming word, and counts them
//!   3. every bit map assigns each quantizer bit exactly once
//!   4. encoder and decoder stay in lock-step frame after frame
//!   5. random frames never panic and decode to sane parameters

use vocals::consts::{IMBE_BITS, IMBE_LMAX, IMBE_LMIN};
use vocals::fec::golay23r_encode;
use vocals::imbe::{bit_map, fec_decode, fec_encode, ImbeState};
use vocals::{tables, Params, BW_MAX, FS, MAX_HARM};

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}

/// Parity columns of g_G, data MSB first (Section 7.3).
const GOLAY_ROWS: [u16; 12] = [
    0x63A, 0x31D, 0x7B4, 0x3DA, 0x1ED, 0x6CC, 0x366, 0x1B3, 0x6E3, 0x54B, 0x49F, 0x475,
];

#[test]
fn golay_matrix() {
    for (i, &row) in GOLAY_ROWS.iter().enumerate() {
        let d = 1u32 << (11 - i);
        assert_eq!(golay23r_encode(d), (d << 11) | row as u32, "g_G row {i}");
    }
}

/// Channel position of bit n of code vector j.
fn ch_pos(j: usize, n: usize) -> usize {
    let il = tables::imbe_interleave();
    let target = (j * 32 + n) as u8;
    for (s, pair) in il.iter().enumerate() {
        for (h, &v) in pair.iter().enumerate() {
            if v == target {
                return 2 * s + h;
            }
        }
    }
    panic!("bit ({j}, {n}) not in interleave table");
}

#[test]
fn fec_round_trip() {
    const CLEN: [usize; 8] = [23, 23, 23, 23, 15, 15, 15, 7];
    let mut rng = Rng(1);
    for t in 0..2000 {
        let mut u = [0u8; IMBE_BITS];
        for b in &mut u {
            *b = (rng.next() & 1) as u8;
        }
        let mut ch = fec_encode(&u);
        let mut want = 0i32;
        for j in 0..7 {
            let n = if t % 2 != 0 {
                if j < 4 {
                    3
                } else {
                    1
                }
            } else {
                (rng.next() % if j < 4 { 4 } else { 2 }) as usize
            };
            let mut used = [false; 23];
            for _ in 0..n {
                let mut b;
                loop {
                    b = (rng.next() as usize) % CLEN[j];
                    if !used[b] {
                        break;
                    }
                }
                used[b] = true;
                ch[ch_pos(j, b)] ^= 1;
            }
            want += n as i32;
        }
        let (out, et, _e0) = fec_decode(&ch);
        assert_eq!(u, out, "fec round trip {t}");
        assert_eq!(et, want, "fec error count {t}");
    }
}

#[test]
fn bit_maps_bijective() {
    for l in IMBE_LMIN..=IMBE_LMAX {
        let (m, bit) = bit_map(l);
        let mut seen = [[0u8; 12]; 60];
        for i in 0..IMBE_BITS {
            assert!(
                m[i] as i32 <= l + 2 && bit[i] < 12,
                "L={l} bit {i} -> b{}.{}",
                m[i],
                bit[i]
            );
            seen[m[i] as usize][bit[i] as usize] += 1;
            assert_eq!(
                seen[m[i] as usize][bit[i] as usize], 1,
                "L={l}: b{} bit {} twice",
                m[i], bit[i]
            );
        }
    }
}

fn num_harmonics(w0: f32) -> i32 {
    let f0 = w0 * FS as f32 / (2.0f32 * std::f64::consts::PI as f32);
    let l = (BW_MAX / f0) as i32;
    l.clamp(1, MAX_HARM as i32)
}

fn random_params(rng: &mut Rng) -> Params {
    let f0 = 66.0f32 + (rng.next() % 3300) as f32 / 10.0f32;
    let mut p = Params::default();
    p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
    p.l = num_harmonics(p.w0);
    for l in 1..=p.l as usize {
        p.amp[l] = 50.0f32 + (rng.next() % 3000) as f32;
        p.voiced[l] = u8::from(!rng.next().is_multiple_of(4));
    }
    p
}

#[test]
fn lockstep() {
    let mut rng = Rng(1);
    let mut enc = ImbeState::new();
    let mut dec = ImbeState::new();
    for t in 0..500 {
        let input = random_params(&mut rng);
        let u = enc.encode(&input);
        let ch = fec_encode(&u);
        let (u2, _, _) = fec_decode(&ch);
        let mut out = Params::default();
        assert_eq!(dec.decode(&u2, &mut out), 0, "decode {t}");
        assert_eq!(out.l, enc.l_prev, "L mismatch at frame {t}");
        for l in 1..=out.l as usize {
            assert!(
                ((out.amp[l] / 2.0f32).log2() - enc.lm_prev[l]).abs() < 1e-4,
                "frame {t} harmonic {l}"
            );
        }
        assert_eq!(u2[87], (t & 1) as u8, "sync bit frame {t}");
    }
}

#[test]
fn random_frames_sane() {
    let mut rng = Rng(1);
    let mut s = ImbeState::new();
    for _ in 0..5000 {
        let mut u = [0u8; IMBE_BITS];
        for b in &mut u {
            *b = (rng.next() & 1) as u8;
        }
        let mut p = Params::default();
        if s.decode(&u, &mut p) < 0 {
            continue;
        }
        assert!((IMBE_LMIN..=IMBE_LMAX).contains(&p.l), "random L {}", p.l);
        for &a in &p.amp[1..=p.l as usize] {
            assert!(a.is_finite() && a >= 0.0, "random amp");
        }
    }
}
