//! Differential tests for D-STAR AMBE: Rust `vocals::dstar` vs C `src/dstar.c`.

use vocals::analysis::num_harmonics;
use vocals::consts::{DS_FRAME_BITS, DS_VOICE_BITS};
use vocals::dstar::{pack, unpack, DstarEnc, DstarState};
use vocals::{Params, FS, MAX_HARM};
use vocals_cref as c;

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

fn assert_params_bit_eq(r: &Params, cp: &Params, ctx: &str) {
    assert_eq!(r.w0.to_bits(), cp.w0.to_bits(), "{ctx}: w0");
    assert_eq!(r.l, cp.l, "{ctx}: L");
    for i in 0..=MAX_HARM {
        assert_eq!(r.amp[i].to_bits(), cp.amp[i].to_bits(), "{ctx}: amp[{i}]");
        assert_eq!(r.voiced[i], cp.voiced[i], "{ctx}: voiced[{i}]");
    }
}

fn assert_state_bit_eq(r: &DstarState, cs: &DstarState, ctx: &str) {
    for i in 0..r.env.len() {
        assert_eq!(r.env[i].to_bits(), cs.env[i].to_bits(), "{ctx}: env[{i}]");
    }
    assert_eq!(r.nbad, cs.nbad, "{ctx}: nbad");
    assert_eq!(r.prev_vuv, cs.prev_vuv, "{ctx}: prev_vuv");
    assert_params_bit_eq(&r.last, &cs.last, &format!("{ctx}.last"));
}

fn random_params(rng: &mut Rng) -> Params {
    let f0 = 65.0f32 + (rng.next() % 3350) as f32 / 10.0f32;
    let mut p = Params::default();
    p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
    p.l = num_harmonics(p.w0);
    let all_uv = rng.next().is_multiple_of(5);
    for l in 1..=p.l as usize {
        p.amp[l] = (rng.next() % 5000) as f32;
        p.voiced[l] = if all_uv {
            0
        } else {
            u8::from(!rng.next().is_multiple_of(3))
        };
    }
    p
}

#[test]
fn dstar_pack_unpack_exact() {
    let mut rng = Rng(0xD57A_0001);
    for t in 0..1000 {
        let mut v = [0u8; DS_VOICE_BITS];
        for b in &mut v {
            *b = (rng.next() & 1) as u8;
        }
        let rch = pack(&v);
        let mut cch = [0u8; DS_FRAME_BITS];
        unsafe { c::voc_dstar_pack(v.as_ptr(), cch.as_mut_ptr()) };
        assert_eq!(rch, cch, "pack {t}");

        let mut noisy = rch;
        let nflips = (rng.next() % 10) as usize;
        for _ in 0..nflips {
            noisy[(rng.next() as usize) % DS_FRAME_BITS] ^= 1;
        }
        let mut rv = [0xAAu8; DS_VOICE_BITS];
        let mut cv = [0xAAu8; DS_VOICE_BITS];
        let rn = unpack(&noisy, &mut rv);
        let cn = unsafe { c::voc_dstar_unpack(noisy.as_ptr(), cv.as_mut_ptr()) };
        assert_eq!(rn, cn, "unpack ret {t}");
        assert_eq!(rv, cv, "unpack bits {t}");
    }
}

#[test]
fn dstar_encode_decode_conceal_bit_exact() {
    let mut rng = Rng(0xD57A_0002);
    let mut renc = DstarEnc::new();
    let mut cenc = DstarEnc::default();
    unsafe { c::voc_dstar_enc_init(&mut cenc) };

    let mut rdec = DstarState::new();
    let mut cdec = DstarState::default();
    unsafe { c::voc_dstar_init(&mut cdec) };
    assert_state_bit_eq(&rdec, &cdec, "init");

    // Conceal before any valid frame (tests p.l < 1 fallback).
    {
        let mut rp = Params::default();
        let mut cp = Params::default();
        rdec.conceal(&mut rp);
        unsafe { c::voc_dstar_conceal(&mut cdec, &mut cp) };
        assert_params_bit_eq(&rp, &cp, "conceal initial");
        assert_state_bit_eq(&rdec, &cdec, "conceal initial state");
    }

    for t in 0..100 {
        let p = if t == 7 {
            Params::default() // L == 0 edge case
        } else {
            random_params(&mut rng)
        };
        let rv = renc.encode(&p);
        let mut cv = [0u8; DS_VOICE_BITS];
        unsafe { c::voc_dstar_encode(&mut cenc, &p, cv.as_mut_ptr()) };
        assert_eq!(rv, cv, "encode frame {t}");
        assert_state_bit_eq(&renc.dec, &cenc.dec, &format!("enc.dec frame {t}"));

        let mut rp = Params::default();
        let mut cp = Params::default();
        rdec.decode_voice(&rv, &mut rp);
        unsafe { c::voc_dstar_decode_voice(&mut cdec, cv.as_ptr(), &mut cp) };
        assert_params_bit_eq(&rp, &cp, &format!("decode frame {t}"));
        assert_state_bit_eq(&rdec, &cdec, &format!("dec state frame {t}"));

        if t % 20 == 10 {
            for k in 0..5 {
                let mut rp2 = Params::default();
                let mut cp2 = Params::default();
                rdec.conceal(&mut rp2);
                unsafe { c::voc_dstar_conceal(&mut cdec, &mut cp2) };
                assert_params_bit_eq(&rp2, &cp2, &format!("conceal {t}.{k}"));
                assert_state_bit_eq(&rdec, &cdec, &format!("conceal state {t}.{k}"));
            }
        }
    }
}
