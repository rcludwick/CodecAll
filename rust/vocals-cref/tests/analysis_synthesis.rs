//! Differential tests for MBE analysis, synthesis, and end-to-end P25 IMBE:
//! Rust `vocals::{analysis, synthesis, imbe}` vs C `src/{analysis, synthesis, imbe}.c`.

use std::ffi::CString;
use std::os::raw::c_int;
use vocals::analysis::{num_harmonics, Analyzer};
use vocals::consts::{IMBE_BITS, IMBE_CH_BITS};
use vocals::imbe::{fec_decode, fec_encode, ImbeState};
use vocals::synthesis::Synth;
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

#[test]
fn num_harmonics_exact() {
    for hz_x10 in 500..=5000 {
        let f0 = hz_x10 as f32 * 0.1;
        let w0 = 2.0f32 * std::f64::consts::PI as f32 * f0 / FS as f32;
        assert_eq!(
            num_harmonics(w0),
            unsafe { c::voc_num_harmonics(w0) },
            "f0={f0}"
        );
    }
}

/// Generate a diverse sequence of 160-sample frames covering silence, voiced
/// speech-like harmonic stacks, pitch glides, white noise, quiet room tones
/// (exercising the level gate after 25+ frames), and clipped bursts.
fn make_test_frames(nframes: usize) -> Vec<[i16; FRAME]> {
    let mut rng = Rng(0x2026_1128);
    let mut frames = Vec::with_capacity(nframes);
    let mut ph = 0.0f64;
    for f in 0..nframes {
        let mut pcm = [0i16; FRAME];
        match f {
            0..=3 => {
                // Digital silence
            }
            4..=45 => {
                // Quiet room noise with a weak fan tone (exercises level gate once eh_n >= 25)
                for (i, s) in pcm.iter_mut().enumerate() {
                    let t = (f * FRAME + i) as f64 / FS as f64;
                    let tone = 15.0 * (2.0 * std::f64::consts::PI * 340.0 * t).sin();
                    let noise = ((rng.i16() as f64) / 32768.0) * 12.0;
                    *s = (tone + noise) as i16;
                }
            }
            46..=90 => {
                // Harmonic pulse-like voiced speech with pitch glide 110..260 Hz
                let f0 = 110.0 + (f - 46) as f64 * 3.3;
                for s in &mut pcm {
                    ph += 2.0 * std::f64::consts::PI * f0 / FS as f64;
                    let mut v = 0.0;
                    for h in 1..=10 {
                        v += (6000.0 / h as f64) * (h as f64 * ph).sin();
                    }
                    *s = v.clamp(-32768.0, 32767.0) as i16;
                }
            }
            91..=115 => {
                // Unvoiced broadband noise (fricative)
                for s in &mut pcm {
                    *s = rng.i16() / 4;
                }
            }
            _ => {
                // Mixed voiced + noise + high pitch
                let f0 = 320.0 - ((f - 116) % 20) as f64 * 8.0;
                for s in &mut pcm {
                    ph += 2.0 * std::f64::consts::PI * f0 / FS as f64;
                    let v =
                        9000.0 * ph.sin() + 5000.0 * (2.0 * ph).cos() + (rng.i16() as f64) * 0.15;
                    *s = v.clamp(-32768.0, 32767.0) as i16;
                }
            }
        }
        frames.push(pcm);
    }
    frames
}

#[test]
fn analysis_and_synthesis_bit_exact() {
    let frames = make_test_frames(150);
    let mut ran = Analyzer::new();
    let can = unsafe { c::voc_analyzer_new() };
    assert!(!can.is_null());

    let mut rsy = Synth::new(1);
    let csy = unsafe { c::voc_synth_new(1) };
    assert!(!csy.is_null());

    for (i, pcm) in frames.iter().enumerate() {
        let mut rp = Params::default();
        let mut cp = Params::default();
        ran.analyze(pcm, &mut rp);
        unsafe { c::voc_analyze(can, pcm.as_ptr(), &mut cp) };
        assert_params_bit_eq(&rp, &cp, &format!("analyze frame {i}"));

        let mut rout = [0i16; FRAME];
        let mut cout = [0i16; FRAME];
        rsy.synthesize(&rp, &mut rout);
        unsafe { c::voc_synthesize(csy, &cp, cout.as_mut_ptr()) };
        assert_eq!(rout, cout, "synthesize frame {i}");
    }

    unsafe {
        c::voc_analyzer_free(can);
        c::voc_synth_free(csy);
    }
}

#[test]
fn p25_end_to_end_bit_exact() {
    let frames = make_test_frames(150);
    for (name, with_fec) in [("imbe", false), ("imbe144", true)] {
        let cname = CString::new(name).unwrap();
        let mode = unsafe { c::voc_mode_by_name(cname.as_ptr()) };
        let cenc = unsafe { c::voc_enc_new(mode) };
        let cdec = unsafe { c::voc_dec_new(mode) };
        assert!(!cenc.is_null() && !cdec.is_null());

        let mut an = Analyzer::new();
        let mut enc = ImbeState::new();
        let mut dec = ImbeState::new();
        let mut sy = Synth::new(1);

        let nbits = if with_fec { IMBE_CH_BITS } else { IMBE_BITS };
        for (i, pcm) in frames.iter().enumerate() {
            let mut p = Params::default();
            an.analyze(pcm, &mut p);
            let u = enc.encode(&p);
            let rbits: Vec<u8> = if with_fec {
                fec_encode(&u).to_vec()
            } else {
                u.to_vec()
            };

            let mut cbits = vec![0u8; nbits];
            unsafe { c::voc_encode(cenc, pcm.as_ptr(), cbits.as_mut_ptr()) };
            assert_eq!(rbits, cbits, "{name} encode frame {i}");

            let mut dp = Params::default();
            let rret: c_int = if with_fec {
                let ch: &[u8; IMBE_CH_BITS] = rbits.as_slice().try_into().unwrap();
                let (u2, et, e0) = fec_decode(ch);
                if e0 >= 2 && et >= 10 {
                    dec.conceal(&mut dp);
                    -1
                } else if dec.decode(&u2, &mut dp) < 0 {
                    -1
                } else {
                    0
                }
            } else {
                let u2: &[u8; IMBE_BITS] = rbits.as_slice().try_into().unwrap();
                dec.decode(u2, &mut dp)
            };
            let mut rout = [0i16; FRAME];
            sy.synthesize(&dp, &mut rout);

            let mut cout = [0i16; FRAME];
            let cret = unsafe { c::voc_decode(cdec, cbits.as_ptr(), cout.as_mut_ptr()) };
            assert_eq!(rret, cret, "{name} decode ret frame {i}");
            assert_eq!(rout, cout, "{name} decode pcm frame {i}");
        }

        unsafe {
            c::voc_enc_free(cenc);
            c::voc_dec_free(cdec);
        }
    }
}
