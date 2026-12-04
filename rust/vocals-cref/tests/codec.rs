//! End-to-end differential tests of the unified codec facade (`vocals::codec`
//! vs `src/codec.c`) across every built-in mode: `model`, `imbe`, `imbe144`,
//! `dstar`, `gsm`, `hr`, and `hr72`.

use std::ffi::CString;
use vocals::codec::{Decoder, Encoder, Mode};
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

fn make_signal(nframes: usize) -> Vec<[i16; FRAME]> {
    let mut rng = Rng(0xC0DE_C001);
    let mut frames = Vec::with_capacity(nframes);
    let mut ph = 0.0f64;
    for f in 0..nframes {
        let mut pcm = [0i16; FRAME];
        match f {
            0..=3 => {} // silence
            4..=18 => {
                // DTMF 697+1209 Hz (exercises hr/hr72 tone detector path)
                for (i, s) in pcm.iter_mut().enumerate() {
                    let t = (f * FRAME + i) as f64 / FS as f64;
                    let v = 6000.0 * (2.0 * std::f64::consts::PI * 697.0 * t).sin()
                        + 6000.0 * (2.0 * std::f64::consts::PI * 1209.0 * t).sin();
                    *s = v as i16;
                }
            }
            19..=45 => {
                // Voiced speech-like harmonic stack with pitch glide
                let f0 = 120.0 + (f - 19) as f64 * 4.0;
                for s in &mut pcm {
                    ph += 2.0 * std::f64::consts::PI * f0 / FS as f64;
                    let mut v = 0.0;
                    for h in 1..=8 {
                        v += (5000.0 / h as f64) * (h as f64 * ph).sin();
                    }
                    *s = v.clamp(-32768.0, 32767.0) as i16;
                }
            }
            _ => {
                // Unvoiced noise + mixed speech
                for s in &mut pcm {
                    *s = rng.i16() / 4;
                }
            }
        }
        frames.push(pcm);
    }
    frames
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
fn all_modes_encode_decode_erasure_bit_exact() {
    let frames = make_signal(60);
    let mut rng = Rng(0xBADF_00D0);

    for name in ["model", "imbe", "imbe144", "dstar", "gsm", "hr", "hr72"] {
        let mode = Mode::by_name(name).unwrap();
        assert_eq!(mode.name(), name);
        let mut renc = Encoder::new(mode).unwrap();
        let mut rdec = Decoder::new(mode).unwrap();

        let cname = CString::new(name).unwrap();
        let cmode = unsafe { c::voc_mode_by_name(cname.as_ptr()) };
        let cenc = unsafe { c::voc_enc_new(cmode) };
        let cdec = unsafe { c::voc_dec_new(cmode) };
        assert!(!cenc.is_null() && !cdec.is_null());
        if mode == Mode::Model {
            unsafe { c::voc_codec_link(cenc, cdec) };
        }

        assert_eq!(
            renc.frame_samples(),
            unsafe { c::voc_enc_frame_samples(cenc) } as usize
        );
        assert_eq!(renc.frame_bits(), unsafe { c::voc_enc_frame_bits(cenc) }
            as usize);
        assert_eq!(
            rdec.frame_samples(),
            unsafe { c::voc_dec_frame_samples(cdec) } as usize
        );
        assert_eq!(rdec.frame_bits(), unsafe { c::voc_dec_frame_bits(cdec) }
            as usize);

        let nb = renc.frame_bits();
        for (i, pcm) in frames.iter().enumerate() {
            let mut rbits = vec![0u8; nb];
            let mut cbits = vec![0u8; nb];
            renc.encode(pcm, &mut rbits);
            unsafe { c::voc_encode(cenc, pcm.as_ptr(), cbits.as_mut_ptr()) };
            assert_eq!(rbits, cbits, "{name} encode frame {i}");

            // Inject channel bit errors on a few frames for FEC modes.
            if nb > 0 && (i == 25 || i == 35 || i == 42) {
                let flips = if i == 42 { 15 } else { 2 };
                for _ in 0..flips {
                    let pos = (rng.next() as usize) % nb;
                    rbits[pos] ^= 1;
                    cbits[pos] ^= 1;
                }
            }

            let mut rout = [0i16; FRAME];
            let mut cout = [0i16; FRAME];
            if mode == Mode::Model {
                let p = *renc.last_params().unwrap();
                rdec.decode_model(&p, &mut rout);
                let cret = unsafe { c::voc_decode(cdec, std::ptr::null(), cout.as_mut_ptr()) };
                assert_eq!(cret, 0);
            } else {
                let rret = rdec.decode(&rbits, &mut rout);
                let cret = unsafe { c::voc_decode(cdec, cbits.as_ptr(), cout.as_mut_ptr()) };
                assert_eq!(rret, cret, "{name} decode ret frame {i}");
            }
            assert_eq!(rout, cout, "{name} decode pcm frame {i}");

            if i == 30 {
                for k in 0..4 {
                    let mut rer = [0i16; FRAME];
                    let mut cer = [0i16; FRAME];
                    rdec.decode_erasure(&mut rer);
                    unsafe { c::voc_decode_erasure(cdec, cer.as_mut_ptr()) };
                    assert_eq!(rer, cer, "{name} erasure {k}");
                }
            }
        }

        unsafe {
            c::voc_enc_free(cenc);
            c::voc_dec_free(cdec);
        }
    }
}

#[test]
fn transcoding_params_api_bit_exact() {
    let frames = make_signal(30);
    for (src, dst) in [("imbe144", "hr72"), ("hr49", "imbe")] {
        let src_name = if src == "hr49" { "hr" } else { src };
        let m_src = Mode::by_name(src_name).unwrap();
        let m_dst = Mode::by_name(dst).unwrap();

        let mut renc_src = Encoder::new(m_src).unwrap();
        let mut rdec_src = Decoder::new(m_src).unwrap();
        let mut renc_dst = Encoder::new(m_dst).unwrap();

        let c_src = CString::new(src_name).unwrap();
        let c_dst = CString::new(dst).unwrap();
        let cenc_src = unsafe { c::voc_enc_new(c::voc_mode_by_name(c_src.as_ptr())) };
        let cdec_src = unsafe { c::voc_dec_new(c::voc_mode_by_name(c_src.as_ptr())) };
        let cenc_dst = unsafe { c::voc_enc_new(c::voc_mode_by_name(c_dst.as_ptr())) };

        let nb_src = renc_src.frame_bits();
        let nb_dst = renc_dst.frame_bits();
        for (i, pcm) in frames.iter().enumerate() {
            let mut rbits = vec![0u8; nb_src];
            let mut cbits = vec![0u8; nb_src];
            renc_src.encode(pcm, &mut rbits);
            unsafe { c::voc_encode(cenc_src, pcm.as_ptr(), cbits.as_mut_ptr()) };
            assert_eq!(rbits, cbits, "{src}->{dst} src encode {i}");

            let mut rp = Params::default();
            let mut cp = Params::default();
            let rdr = rdec_src.decode_params(&rbits, &mut rp);
            let cdr = unsafe { c::voc_decode_params(cdec_src, cbits.as_ptr(), &mut cp) };
            assert_eq!(rdr, cdr, "{src}->{dst} decode_params ret {i}");
            assert_params_bit_eq(&rp, &cp, &format!("{src}->{dst} params {i}"));

            let mut rdst_bits = vec![0u8; nb_dst];
            let mut cdst_bits = vec![0u8; nb_dst];
            let rer = renc_dst.encode_params(&rp, &mut rdst_bits);
            let cer = unsafe { c::voc_encode_params(cenc_dst, &cp, cdst_bits.as_mut_ptr()) };
            assert_eq!(rer, cer, "{src}->{dst} encode_params ret {i}");
            assert_eq!(rdst_bits, cdst_bits, "{src}->{dst} encode_params bits {i}");
        }

        unsafe {
            c::voc_enc_free(cenc_src);
            c::voc_dec_free(cdec_src);
            c::voc_enc_free(cenc_dst);
        }
    }
}
