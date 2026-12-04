//! Differential tests for `tonedet` and `ambe2hr`: Rust vs C, bit for bit.

use std::os::raw::c_int;
use vocals::ambe2hr::{encode_dual, fec_decode, fec_encode, pack, unpack, HrState};
use vocals::analysis::num_harmonics;
use vocals::consts::{HR_BITS, HR_CH_BITS};
use vocals::tonedet::ToneDet;
use vocals::{Params, FRAME, FS, MAX_HARM};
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
    fn i16(&mut self) -> i16 {
        (self.next() >> 16) as i16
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

fn assert_hr_state_bit_eq(r: &HrState, cs: &HrState, ctx: &str) {
    assert_eq!(r.g_prev.to_bits(), cs.g_prev.to_bits(), "{ctx}: g_prev");
    assert_eq!(r.l_prev, cs.l_prev, "{ctx}: l_prev");
    assert_eq!(r.w0_prev.to_bits(), cs.w0_prev.to_bits(), "{ctx}: w0_prev");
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
fn tonedet_bit_exact() {
    let mut rng = Rng(0x704E_DE71);
    let mut rtd = ToneDet::new();
    let mut ctd = ToneDet::default();
    unsafe { c::voc_tonedet_init(&mut ctd) };
    assert_eq!(rtd, ctd);

    let pairs = [
        (697, 1209),
        (941, 1633),
        (350, 440),
        (480, 630),
        (500, 1000),
    ];
    for f in 0..100 {
        let mut pcm = [0i16; FRAME];
        match f / 10 {
            0..=4 => {
                let (f1, f2) = pairs[f / 10];
                for (i, s) in pcm.iter_mut().enumerate() {
                    let t = (f * FRAME + i) as f64 / FS as f64;
                    let v = 6000.0 * (2.0 * std::f64::consts::PI * f1 as f64 * t).sin()
                        + 5000.0 * (2.0 * std::f64::consts::PI * f2 as f64 * t).sin();
                    *s = v as i16;
                }
            }
            5 => {} // silence
            _ => {
                for s in &mut pcm {
                    *s = rng.i16() / 4;
                }
            }
        }
        let rres = rtd.run(&pcm);
        let mut cf1: c_int = 0;
        let mut cf2: c_int = 0;
        let mut camp: f32 = 0.0;
        let cret =
            unsafe { c::voc_tonedet_run(&mut ctd, pcm.as_ptr(), &mut cf1, &mut cf2, &mut camp) };
        assert_eq!(rtd, ctd, "state frame {f}");
        match (rres, cret) {
            (None, 0) => {}
            (Some((rf1, rf2, ramp)), 1) => {
                assert_eq!((rf1, rf2), (cf1, cf2), "freqs frame {f}");
                assert_eq!(ramp.to_bits(), camp.to_bits(), "amp frame {f}");
            }
            _ => panic!("mismatch at frame {f}: rust={rres:?} c={cret}"),
        }
    }
}

fn random_params(rng: &mut Rng) -> Params {
    let f0 = 65.0f32 + (rng.next() % 3370) as f32 / 10.0f32;
    let mut p = Params::default();
    p.w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
    p.l = num_harmonics(p.w0);
    for l in 1..=p.l as usize {
        p.amp[l] = 10.0f32 + (rng.next() % 5000) as f32;
        p.voiced[l] = u8::from((rng.next() & 3) != 0);
    }
    p
}

#[test]
fn ambe2hr_encode_decode_reduced_tones_fec_bit_exact() {
    let mut rng = Rng(0xA4BE_2049);

    // Dual tones
    for &(f1, f2) in &[(697, 1209), (941, 1633), (350, 440), (100, 200)] {
        let mut cbits = [0u8; HR_BITS];
        let cret = unsafe { c::voc_hr_encode_dual(f1, f2, 4321.5f32, cbits.as_mut_ptr()) };
        let rres = encode_dual(f1, f2, 4321.5f32);
        match (rres, cret) {
            (None, 0) => {}
            (Some(rbits), 1) => assert_eq!(rbits, cbits, "dual {f1}+{f2}"),
            _ => panic!("dual mismatch {f1}+{f2}"),
        }
    }

    // Voice, single tones, reduced rates, conceal, pack/unpack, fec72
    let mut re = HrState::new();
    let mut ce = HrState::default();
    unsafe { c::voc_hr_init(&mut ce) };
    assert_hr_state_bit_eq(&re, &ce, "init");

    let mut rd = HrState::new();
    let mut cd = HrState::default();
    unsafe { c::voc_hr_init(&mut cd) };

    for t in 0..500 {
        let p = if t % 25 == 0 {
            // Single tone
            let mut tp = Params::default();
            tp.w0 = 2.0f32 * std::f64::consts::PI as f32 * 250.0f32 / FS as f32;
            tp.l = num_harmonics(tp.w0);
            tp.amp[4] = 8000.0;
            for l in 1..=tp.l as usize {
                tp.voiced[l] = 1;
            }
            tp
        } else {
            random_params(&mut rng)
        };

        let nbits = if t % 7 == 0 { 42 + (t % 7) } else { HR_BITS };
        let mut rbits = [0u8; HR_BITS];
        let mut cbits = [0u8; HR_BITS];
        re.encode_n(&p, nbits, &mut rbits);
        unsafe { c::voc_hr_encode_n(&mut ce, &p, nbits as c_int, cbits.as_mut_ptr()) };
        assert_eq!(rbits, cbits, "encode_n {t} nbits={nbits}");
        assert_hr_state_bit_eq(&re, &ce, &format!("enc state {t}"));

        if nbits == HR_BITS {
            let rbytes = pack(&rbits);
            let mut cbytes = [0u8; 7];
            unsafe { c::voc_hr_pack(cbits.as_ptr(), cbytes.as_mut_ptr()) };
            assert_eq!(rbytes, cbytes, "pack {t}");

            let runp = unpack(&rbytes);
            let mut cunp = [0u8; HR_BITS];
            unsafe { c::voc_hr_unpack(cbytes.as_ptr(), cunp.as_mut_ptr()) };
            assert_eq!(runp, cunp, "unpack {t}");

            let rch = fec_encode(&rbits);
            let mut cch = [0u8; HR_CH_BITS];
            unsafe { c::voc_hr_fec_encode(cbits.as_ptr(), cch.as_mut_ptr()) };
            assert_eq!(rch, cch, "fec_encode {t}");

            let mut noisy = rch;
            for _ in 0..(rng.next() % 8) {
                noisy[(rng.next() as usize) % HR_CH_BITS] ^= 1;
            }
            let (rv, rn) = fec_decode(&noisy);
            let mut cv = [0u8; HR_BITS];
            let cn = unsafe { c::voc_hr_fec_decode(noisy.as_ptr(), cv.as_mut_ptr()) };
            assert_eq!(rn, cn, "fec_decode nerr {t}");
            assert_eq!(rv, cv, "fec_decode bits {t}");
        }

        let mut rp = Params::default();
        let mut cp = Params::default();
        let rr = rd.decode_n(&rbits, nbits, &mut rp);
        let cr = unsafe { c::voc_hr_decode_n(&mut cd, cbits.as_ptr(), nbits as c_int, &mut cp) };
        assert_eq!(rr, cr, "decode_n ret {t}");
        assert_params_bit_eq(&rp, &cp, &format!("decode_n params {t}"));
        assert_hr_state_bit_eq(&rd, &cd, &format!("dec state {t}"));

        if t % 40 == 13 {
            for k in 0..5 {
                let mut rp2 = Params::default();
                let mut cp2 = Params::default();
                rd.conceal(&mut rp2);
                unsafe { c::voc_hr_conceal(&mut cd, &mut cp2) };
                assert_params_bit_eq(&rp2, &cp2, &format!("conceal {t}.{k}"));
                assert_hr_state_bit_eq(&rd, &cd, &format!("conceal state {t}.{k}"));
            }
        }
    }

    // Random 49-bit frames (including tones, dual tones, reserved/invalid).
    for t in 0..2000 {
        let mut bits = [0u8; HR_BITS];
        for b in &mut bits {
            *b = (rng.next() & 1) as u8;
        }
        if t % 10 == 0 {
            bits[..6].fill(1); // exercise tone frames including invalid tone indices
        }
        let mut rp = Params::default();
        let mut cp = Params::default();
        let rr = rd.decode(&bits, &mut rp);
        let cr = unsafe { c::voc_hr_decode(&mut cd, bits.as_ptr(), &mut cp) };
        assert_eq!(rr, cr, "rand decode ret {t}");
        assert_params_bit_eq(&rp, &cp, &format!("rand decode params {t}"));
        assert_hr_state_bit_eq(&rd, &cd, &format!("rand decode state {t}"));
    }
}
