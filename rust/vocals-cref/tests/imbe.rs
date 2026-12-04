//! Differential tests for IMBE (P25 Phase 1): Rust `vocals::imbe` vs C `src/imbe.c`.

use std::os::raw::c_int;
use vocals::consts::{IMBE_BITS, IMBE_CH_BITS, IMBE_LMAX, IMBE_LMIN};
use vocals::imbe::{bit_map, fec_decode, fec_encode, ImbeState};
use vocals::{Params, BW_MAX, FS, MAX_HARM};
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

fn assert_state_bit_eq(r: &ImbeState, cs: &ImbeState, ctx: &str) {
    assert_eq!(r.l_prev, cs.l_prev, "{ctx}: l_prev");
    assert_eq!(r.sync, cs.sync, "{ctx}: sync");
    assert_eq!(r.nbad, cs.nbad, "{ctx}: nbad");
    for i in 0..r.lm_prev.len() {
        assert_eq!(
            r.lm_prev[i].to_bits(),
            cs.lm_prev[i].to_bits(),
            "{ctx}: lm_prev[{i}]"
        );
    }
    assert_params_bit_eq(&r.last, &cs.last, &format!("{ctx}.last"));
}

#[test]
fn imbe_bit_map_exact() {
    for l in IMBE_LMIN..=IMBE_LMAX {
        let (rm, rb) = bit_map(l);
        let mut cm = [0u8; IMBE_BITS];
        let mut cb = [0u8; IMBE_BITS];
        unsafe { c::voc_imbe_bit_map(l as c_int, cm.as_mut_ptr(), cb.as_mut_ptr()) };
        assert_eq!(rm, cm, "L={l} m");
        assert_eq!(rb, cb, "L={l} bit");
    }
}

#[test]
fn imbe_fec_exact() {
    let mut rng = Rng(0xDEAD_BEEF);
    for t in 0..2000 {
        let mut u = [0u8; IMBE_BITS];
        for b in &mut u {
            // Include noisy high bits to verify masking matches C.
            *b = (rng.next() & 0xFF) as u8;
        }
        let rch = fec_encode(&u);
        let mut cch = [0u8; IMBE_CH_BITS];
        unsafe { c::voc_imbe_fec_encode(u.as_ptr(), cch.as_mut_ptr()) };
        assert_eq!(rch, cch, "fec_encode trial {t}");

        // Inject random noise (including heavy errors) and compare fec_decode.
        let mut noisy = rch;
        let nflips = (rng.next() % 20) as usize;
        for _ in 0..nflips {
            let idx = (rng.next() as usize) % IMBE_CH_BITS;
            noisy[idx] ^= 1;
        }
        let (ru, rtot, re0) = fec_decode(&noisy);
        let mut cu = [0u8; IMBE_BITS];
        let mut ce0: c_int = -999;
        let ctot = unsafe { c::voc_imbe_fec_decode(noisy.as_ptr(), cu.as_mut_ptr(), &mut ce0) };
        assert_eq!(ru, cu, "fec_decode u trial {t}");
        assert_eq!(rtot, ctot, "fec_decode total trial {t}");
        assert_eq!(re0, ce0, "fec_decode e0 trial {t}");
    }
}

fn random_params(rng: &mut Rng) -> Params {
    let f0 = 65.0f32 + (rng.next() % 3370) as f32 / 10.0f32;
    let mut p = Params {
        w0: 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32,
        l: ((BW_MAX / f0) as i32).clamp(1, MAX_HARM as i32),
        ..Params::default()
    };
    for l in 1..=p.l as usize {
        p.amp[l] = match rng.next() % 10 {
            0 => 0.0,
            1 => 0.5,
            _ => 10.0f32 + (rng.next() % 8000) as f32,
        };
        p.voiced[l] = u8::from(!rng.next().is_multiple_of(3));
    }
    p
}

#[test]
fn imbe_encode_decode_conceal_bit_exact() {
    let mut rng = Rng(0xCAFE_BABE);
    let mut re = ImbeState::new();
    let mut ce = ImbeState::default();
    unsafe { c::voc_imbe_init(&mut ce) };
    assert_state_bit_eq(&re, &ce, "init");

    let mut rd = ImbeState::new();
    let mut cd = ImbeState::default();
    unsafe { c::voc_imbe_init(&mut cd) };

    for t in 0..1000 {
        let p = random_params(&mut rng);
        let rbits = re.encode(&p);
        let mut cbits = [0u8; IMBE_BITS];
        unsafe { c::voc_imbe_encode(&mut ce, &p, cbits.as_mut_ptr()) };
        assert_eq!(rbits, cbits, "encode bits frame {t}");
        assert_state_bit_eq(&re, &ce, &format!("enc state frame {t}"));

        let mut rp = Params::default();
        let mut cp = Params::default();
        let rr = rd.decode(&rbits, &mut rp);
        let cr = unsafe { c::voc_imbe_decode(&mut cd, cbits.as_ptr(), &mut cp) };
        assert_eq!(rr, cr, "decode ret frame {t}");
        assert_params_bit_eq(&rp, &cp, &format!("decode params frame {t}"));
        assert_state_bit_eq(&rd, &cd, &format!("dec state frame {t}"));

        if t % 50 == 17 {
            for k in 0..5 {
                let mut rp2 = Params::default();
                let mut cp2 = Params::default();
                rd.conceal(&mut rp2);
                unsafe { c::voc_imbe_conceal(&mut cd, &mut cp2) };
                assert_params_bit_eq(&rp2, &cp2, &format!("conceal frame {t}.{k}"));
                assert_state_bit_eq(&rd, &cd, &format!("conceal state {t}.{k}"));
            }
        }
    }

    // Random bitstreams including reserved b0 > 207.
    for t in 0..2000 {
        let mut bits = [0u8; IMBE_BITS];
        for b in &mut bits {
            *b = (rng.next() & 1) as u8;
        }
        let mut rp = Params::default();
        let mut cp = Params::default();
        let rr = rd.decode(&bits, &mut rp);
        let cr = unsafe { c::voc_imbe_decode(&mut cd, bits.as_ptr(), &mut cp) };
        assert_eq!(rr, cr, "random decode ret {t}");
        assert_params_bit_eq(&rp, &cp, &format!("random decode params {t}"));
        assert_state_bit_eq(&rd, &cd, &format!("random decode state {t}"));
    }
}
