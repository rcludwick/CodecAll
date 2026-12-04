//! Port of `tests/test_hr.c`: lock-step, reduced-rate 42..48, concealment,
//! NXDN TS 1-A vectors (49-bit and 72-bit), requantisation idempotency,
//! single tones, fuzzing, and 16-digit DTMF round-trip.

#![cfg(feature = "hr")]

use vocals::ambe2hr::{
    encode_dual, fec_decode, fec_encode, pack, unpack, HrState, HR_INVALID, HR_TONE, HR_VOICE,
};
use vocals::analysis::{num_harmonics, Analyzer};
use vocals::consts::{HR_BITS, HR_CH_BITS};
use vocals::synthesis::Synth;
use vocals::tonedet::ToneDet;
use vocals::{Params, FRAME, FS, MAX_HARM};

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

fn random_params(rng: &mut Rng) -> Params {
    let f0 = 70.0f32 + (rng.next() % 3300) as f32 / 10.0f32;
    let mut p = Params::default();
    p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
    p.l = num_harmonics(p.w0);
    for l in 1..=p.l as usize {
        p.amp[l] = 10.0f32 + (rng.next() % 5000) as f32;
        p.voiced[l] = u8::from((rng.next() & 3) != 0);
    }
    p
}

fn hex_bits(h: &str, out: &mut [u8]) {
    let bytes = h.as_bytes();
    for (i, dst) in out.iter_mut().enumerate() {
        let c = bytes[i / 4];
        let v = if c <= b'9' {
            c - b'0'
        } else {
            (c | 32) - b'a' + 10
        };
        *dst = (v >> (3 - i % 4)) & 1;
    }
}

#[test]
fn lockstep() {
    let mut rng = Rng(1);
    let mut enc = HrState::new();
    let mut dec = HrState::new();
    for i in 0..2000 {
        let input = random_params(&mut rng);
        let bits = enc.encode(&input);
        let mut shadow = dec;
        let bytes = pack(&bits);
        let bits2 = unpack(&bytes);
        assert_eq!(bits, bits2, "pack/unpack {i}");
        let mut a = Params::default();
        let mut b = Params::default();
        assert_eq!(dec.decode(&bits2, &mut a), HR_VOICE, "frame {i}");
        shadow.decode(&bits, &mut b);
        assert_eq!(a, b, "params {i}");
        assert_eq!(enc, dec, "state {i}");
    }
}

#[test]
fn reduced_rate() {
    let mut rng = Rng(2);
    for nb in 42..=48 {
        let mut enc = HrState::new();
        let mut dec = HrState::new();
        for i in 0..300 {
            let input = random_params(&mut rng);
            let mut bits = [0xAAu8; HR_BITS];
            enc.encode_n(&input, nb, &mut bits);
            assert_eq!(bits[nb], 0xAA, "overflow at nb={nb} i={i}");
            let mut out = Params::default();
            assert_eq!(dec.decode_n(&bits, nb, &mut out), HR_VOICE);
            assert_eq!(enc, dec, "state mismatch at nb={nb} i={i}");
        }
    }
}

#[test]
fn conceal() {
    let mut rng = Rng(3);
    let mut e = HrState::new();
    let mut d = HrState::new();
    let input = random_params(&mut rng);
    let bits = e.encode(&input);
    let mut good = Params::default();
    d.decode(&bits, &mut good);

    let mut bad = [0u8; HR_BITS];
    bad[..4].fill(1);
    bad[4] = 0;
    bad[37] = 1;
    bad[38] = 1;
    bad[39] = 1;
    for i in 1..=4 {
        let want = if i > 3 {
            0.0f32
        } else {
            (-0.5f32 * i as f32).exp2()
        };
        let mut out = Params::default();
        assert_eq!(d.decode(&bad, &mut out), HR_INVALID);
        assert!(
            (out.amp[1] - want * good.amp[1]).abs() <= 1e-3f32 * good.amp[1] + 1e-6f32,
            "fade {i}"
        );
        assert_eq!(out.w0, good.w0);
    }
}

#[test]
fn nxdn_vectors() {
    let mut d = HrState::new();
    let mut b = [0u8; HR_BITS];
    hex_bits("FEE2121212100", &mut b);
    let mut p = Params::default();
    assert_eq!(d.decode(&b, &mut p), HR_TONE);
    let f0 = p.w0 * FS as f32 / (2.0f32 * std::f64::consts::PI as f32);
    let mut a = 0.0f32;
    let mut lm = 1usize;
    for (l, &amp) in p.amp.iter().enumerate().take(p.l as usize + 1).skip(1) {
        if amp > a {
            a = amp;
            lm = l;
        }
    }
    let want = 32768.0f32 * 10.0f32.powf(-25.14f32 / 20.0f32);
    assert!((lm as f32 * f0 - 1031.25f32).abs() <= 1.0f32);
    assert!((20.0f32 * (a / want).log10()).abs() <= 0.5f32);
}

#[test]
fn fec72_vectors_and_errors() {
    const VEC: [(&str, &str); 2] = [
        ("FEE2121212100", "CEA8FE83ACC458200A"),
        ("F801A99F8CE08", "B9E881526173002A6B"),
    ];
    for &(vh, chh) in &VEC {
        let mut v = [0u8; HR_BITS];
        let mut want = [0u8; HR_CH_BITS];
        hex_bits(vh, &mut v);
        hex_bits(chh, &mut want);
        let ch = fec_encode(&v);
        assert_eq!(ch, want);
        let (out, nerr) = fec_decode(&want);
        assert_eq!(nerr, 0);
        assert_eq!(out, v);
    }
    let ch_pos = |s: usize| 4 * (s % 18) + s / 18;
    let mut rng = Rng(4);
    for _ in 0..500 {
        let mut v = [0u8; HR_BITS];
        for b in &mut v {
            *b = (rng.next() & 1) as u8;
        }
        let mut ch = fec_encode(&v);
        let (out, nerr) = fec_decode(&ch);
        assert_eq!(nerr, 0);
        assert_eq!(out, v);
        ch[ch_pos((rng.next() % 24) as usize)] ^= 1;
        let j = (rng.next() % 23) as usize;
        ch[ch_pos(24 + j)] ^= 1;
        ch[ch_pos(24 + (j + 1 + (rng.next() % 22) as usize) % 23)] ^= 1;
        let (out2, nerr2) = fec_decode(&ch);
        assert!(nerr2 >= 0);
        assert_eq!(&out2[..24], &v[..24]);
    }
}

#[test]
fn requantise_idempotent() {
    let mut rng = Rng(5);
    let mut e1 = HrState::new();
    let mut d1 = HrState::new();
    let mut e2 = HrState::new();
    let n = 1000;
    let mut same = 0;
    for _ in 0..n {
        let input = random_params(&mut rng);
        let b1 = e1.encode(&input);
        let mut mid = Params::default();
        d1.decode(&b1, &mut mid);
        let b2 = e2.encode(&mid);
        if b1 == b2 {
            same += 1;
        }
    }
    assert!(same >= 950, "requantise only {same}/{n}");
}

#[test]
fn single_tone_frames() {
    const FREQS: [f32; 5] = [156.25, 406.25, 1000.0, 2031.25, 3593.75];
    for &freq in &FREQS {
        let mut e = HrState::new();
        let mut d = HrState::new();
        let f0 = freq / (freq / 400.0f32).ceil();
        let h = (freq / f0).round() as usize;
        let mut input = Params::default();
        input.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
        input.l = num_harmonics(input.w0);
        input.amp[h] = 5000.0;
        for l in 1..=input.l as usize {
            input.voiced[l] = 1;
        }
        let bits = e.encode(&input);
        let mut out = Params::default();
        assert_eq!(d.decode(&bits, &mut out), HR_TONE, "freq {freq}");
        let mut hm = 0usize;
        for l in 1..=out.l as usize {
            if out.amp[l] > out.amp[hm] {
                hm = l;
            }
        }
        let fo = hm as f32 * out.w0 * FS as f32 / (2.0f32 * std::f64::consts::PI as f32);
        assert!((fo - freq).abs() <= 0.5, "freq {freq}: got {fo}");
        assert!(
            (20.0f32 * (out.amp[hm] / 5000.0f32).log10()).abs() <= 0.5,
            "freq {freq}: amp {}",
            out.amp[hm]
        );
    }
}

#[test]
fn fuzz_random_frames() {
    let mut rng = Rng(6);
    let mut d = HrState::new();
    for _ in 0..20000 {
        let mut bits = [0u8; HR_BITS];
        for b in &mut bits {
            *b = (rng.next() & 1) as u8;
        }
        let mut p = Params::default();
        let r = d.decode(&bits, &mut p);
        if r == HR_INVALID {
            continue;
        }
        assert!(p.w0 > 0.0 && p.l >= 1 && p.l <= MAX_HARM as i32);
        for &amp in &p.amp[1..=p.l as usize] {
            assert!((0.0..1e7f32).contains(&amp));
        }
    }
}

fn tone_db(x: &[i16], f: f64, a: f64) -> f64 {
    let len = x.len();
    let mut best = 0.0f64;
    let mut df = -0.015 * f;
    while df <= 0.015 * f {
        let mut r = 0.0f64;
        let mut i2 = 0.0f64;
        let g = 2.0 * std::f64::consts::PI * (f + df) / FS as f64;
        for (n, &xn) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / len as f64).cos();
            r += xn as f64 * w * (g * n as f64).cos();
            i2 += xn as f64 * w * (g * n as f64).sin();
        }
        let pw = r * r + i2 * i2;
        if pw > best {
            best = pw;
        }
        df += 0.25;
    }
    20.0 * (2.0 * best.sqrt() / (len as f64 / 2.0) / a).log10()
}

#[test]
fn dtmf_all_16_digits() {
    const LO: [i32; 4] = [697, 770, 852, 941];
    const HI: [i32; 4] = [1209, 1336, 1477, 1633];
    let n_total = 25 * FRAME;
    let a = 6000.0f64;

    for &fl in &LO {
        for &fh in &HI {
            let mut input = vec![0i16; n_total];
            let mut output = vec![0i16; n_total];
            let mut an = Analyzer::new();
            let mut sy = Synth::new(1);
            let mut td = ToneDet::new();
            let mut e = HrState::new();
            let mut d = HrState::new();
            for (n, s) in input.iter_mut().enumerate() {
                let v = a * (2.0 * std::f64::consts::PI * fl as f64 * n as f64 / FS as f64).sin()
                    + a * (2.0 * std::f64::consts::PI * fh as f64 * n as f64 / FS as f64).sin();
                *s = v.round_ties_even() as i16;
            }
            let mut ntone = 0;
            for i in 0..25 {
                let frame: &[i16; FRAME] = input[i * FRAME..(i + 1) * FRAME].try_into().unwrap();
                let mut p = Params::default();
                an.analyze(frame, &mut p);
                let bits = td
                    .run(frame)
                    .and_then(|(f1, f2, ta)| encode_dual(f1, f2, ta))
                    .unwrap_or_else(|| e.encode(&p));
                if d.decode(&bits, &mut p) == HR_TONE {
                    ntone += 1;
                }
                let out_frame: &mut [i16; FRAME] = (&mut output[i * FRAME..(i + 1) * FRAME])
                    .try_into()
                    .unwrap();
                sy.synthesize(&p, out_frame);
            }
            let l1 = tone_db(&output[8 * FRAME..20 * FRAME], fl as f64, a);
            let l2 = tone_db(&output[8 * FRAME..20 * FRAME], fh as f64, a);
            assert!(
                ntone >= 22 && l1.abs() <= 2.0 && l2.abs() <= 2.0,
                "DTMF {fl}+{fh}: tone frames {ntone}/25, levels {l1:+.2} {l2:+.2} dB"
            );
        }
    }
}
