//! Differential tests for GSM 06.10: Rust `vocals::gsm610` vs C `src/gsm610.c`.

use vocals::consts::{GSM_BITS, GSM_PARAMS};
use vocals::gsm610::{pack, unpack, GsmDec, GsmEnc};
use vocals::FRAME;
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

fn assert_enc_eq(r: &GsmEnc, c: &GsmEnc, ctx: &str) {
    assert_eq!(r.z1, c.z1, "{ctx}: z1");
    assert_eq!(r.l_z2, c.l_z2, "{ctx}: l_z2");
    assert_eq!(r.mp, c.mp, "{ctx}: mp");
    // Index 0 of larpp_prev is unused (C copies uninitialized LARpp[0]).
    assert_eq!(r.larpp_prev[1..], c.larpp_prev[1..], "{ctx}: larpp_prev");
    assert_eq!(r.u, c.u, "{ctx}: u");
    assert_eq!(r.dp, c.dp, "{ctx}: dp");
}

fn assert_dec_eq(r: &GsmDec, c: &GsmDec, ctx: &str) {
    assert_eq!(r.nrp, c.nrp, "{ctx}: nrp");
    assert_eq!(r.drp, c.drp, "{ctx}: drp");
    assert_eq!(r.larpp_prev[1..], c.larpp_prev[1..], "{ctx}: larpp_prev");
    assert_eq!(r.v, c.v, "{ctx}: v");
    assert_eq!(r.msr, c.msr, "{ctx}: msr");
    assert_eq!(r.last, c.last, "{ctx}: last");
    assert_eq!(r.nbad, c.nbad, "{ctx}: nbad");
}

#[test]
fn gsm610_encode_decode_conceal_pack_bit_exact() {
    let mut rng = Rng(0x6530_6100);
    let mut re = GsmEnc::new();
    let mut ce = GsmEnc::default();
    unsafe { c::voc_gsm_enc_init(&mut ce) };
    assert_eq!(re, ce, "enc init");

    let mut rd = GsmDec::new();
    let mut cd = GsmDec::default();
    unsafe { c::voc_gsm_dec_init(&mut cd) };
    assert_eq!(rd, cd, "dec init");

    for f in 0..300 {
        let mut pcm = [0i16; FRAME];
        match f % 6 {
            0 => {} // silence
            1 => {
                // full-scale edge values including -32768 and 32767
                for s in &mut pcm {
                    *s = match rng.next() % 5 {
                        0 => i16::MIN,
                        1 => i16::MAX,
                        _ => rng.i16(),
                    };
                }
            }
            2 => {
                // loud sine pair
                for (i, s) in pcm.iter_mut().enumerate() {
                    let t = (f * FRAME + i) as f64 / 8000.0;
                    *s = (20000.0 * (2.0 * std::f64::consts::PI * 300.0 * t).sin()
                        + 10000.0 * (2.0 * std::f64::consts::PI * 1100.0 * t).cos())
                        as i16;
                }
            }
            _ => {
                for s in &mut pcm {
                    *s = rng.i16() / 2;
                }
            }
        }

        let mut rpar = [0i16; GSM_PARAMS];
        let mut cpar = [0i16; GSM_PARAMS];
        re.encode(&pcm, &mut rpar);
        unsafe { c::voc_gsm_encode(&mut ce, pcm.as_ptr(), cpar.as_mut_ptr()) };
        assert_eq!(rpar, cpar, "encode par frame {f}");
        assert_enc_eq(&re, &ce, &format!("enc state frame {f}"));

        let rbits = pack(&rpar);
        let mut cbits = [0u8; GSM_BITS];
        unsafe { c::voc_gsm_pack(cpar.as_ptr(), cbits.as_mut_ptr()) };
        assert_eq!(rbits, cbits, "pack frame {f}");

        let mut rpar2 = [0i16; GSM_PARAMS];
        let mut cpar2 = [0i16; GSM_PARAMS];
        let rr = unpack(&rbits, &mut rpar2);
        let cr = unsafe { c::voc_gsm_unpack(cbits.as_ptr(), cpar2.as_mut_ptr()) };
        assert_eq!(rr, cr, "unpack ret frame {f}");
        assert_eq!(rpar2, cpar2, "unpack par frame {f}");

        let mut rout = [0i16; FRAME];
        let mut cout = [0i16; FRAME];
        rd.decode(&rpar2, &mut rout);
        unsafe { c::voc_gsm_decode(&mut cd, cpar2.as_ptr(), cout.as_mut_ptr()) };
        assert_eq!(rout, cout, "decode pcm frame {f}");
        assert_dec_eq(&rd, &cd, &format!("dec state frame {f}"));

        if f % 30 == 15 {
            for k in 0..5 {
                let mut rout2 = [0i16; FRAME];
                let mut cout2 = [0i16; FRAME];
                rd.conceal(&mut rout2);
                unsafe { c::voc_gsm_conceal(&mut cd, cout2.as_mut_ptr()) };
                assert_eq!(rout2, cout2, "conceal pcm {f}.{k}");
                assert_dec_eq(&rd, &cd, &format!("conceal state {f}.{k}"));
            }
        }
    }

    // Random bitstreams including invalid signatures and out-of-range Nr.
    for t in 0..500 {
        let mut bits = [0u8; GSM_BITS];
        for b in &mut bits {
            *b = (rng.next() & 1) as u8;
        }
        let mut rpar = [0i16; GSM_PARAMS];
        let mut cpar = [0i16; GSM_PARAMS];
        let rr = unpack(&bits, &mut rpar);
        let cr = unsafe { c::voc_gsm_unpack(bits.as_ptr(), cpar.as_mut_ptr()) };
        assert_eq!(rr, cr, "rand unpack ret {t}");
        assert_eq!(rpar, cpar, "rand unpack par {t}");

        let mut rout = [0i16; FRAME];
        let mut cout = [0i16; FRAME];
        rd.decode(&rpar, &mut rout);
        unsafe { c::voc_gsm_decode(&mut cd, cpar.as_ptr(), cout.as_mut_ptr()) };
        assert_eq!(rout, cout, "rand decode {t}");
        assert_dec_eq(&rd, &cd, &format!("rand dec state {t}"));
    }
}
