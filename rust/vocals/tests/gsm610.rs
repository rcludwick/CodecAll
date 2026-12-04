//! Port of `tests/test_gsm.c`: RFC 3551 packing and tone-pair round-trip SNR.

use vocals::consts::{GSM_BITS, GSM_PARAMS};
use vocals::gsm610::{pack, unpack, GsmDec, GsmEnc};
use vocals::FRAME;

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

#[test]
fn pack_round_trip_and_signature() {
    const NB: [u8; 17] = [7, 2, 2, 6, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3];
    const LB: [u8; 8] = [6, 6, 5, 5, 4, 4, 3, 3];
    let mut rng = Rng(7);
    let mut par = [0i16; GSM_PARAMS];
    let mut back = [0i16; GSM_PARAMS];
    let mut bits = [0u8; GSM_BITS];

    for t in 0..1000 {
        for i in 0..GSM_PARAMS {
            let nb = if i < 8 { LB[i] } else { NB[(i - 8) % 17] };
            par[i] = (rng.next() % (1u32 << nb)) as i16;
        }
        bits = pack(&par);
        assert_eq!(unpack(&bits, &mut back), 0, "signature {t}");
        assert_eq!(par, back, "pack round trip {t}");
    }
    bits[0] = 0;
    assert!(unpack(&bits, &mut back) < 0, "missing signature accepted");
}

#[test]
fn tone_pair_snr() {
    let mut enc = GsmEnc::new();
    let mut dec = GsmDec::new();
    let mut sig = 0.0f64;
    let mut err = 0.0f64;

    for f in 0..100 {
        let mut input = [0i16; FRAME];
        let mut output = [0i16; FRAME];
        let mut par = [0i16; GSM_PARAMS];
        let mut par2 = [0i16; GSM_PARAMS];
        for (i, s) in input.iter_mut().enumerate() {
            let t = (f * FRAME + i) as f64 / 8000.0;
            *s = (6000.0 * (2.0 * std::f64::consts::PI * 220.0 * t).sin()
                + 3000.0 * (2.0 * std::f64::consts::PI * 660.0 * t).sin()) as i16;
        }
        enc.encode(&input, &mut par);
        let bits = pack(&par);
        assert_eq!(&bits[..4], &[1, 1, 0, 1]);
        assert_eq!(unpack(&bits, &mut par2), 0);
        dec.decode(&par2, &mut output);
        if f >= 10 {
            for i in 0..FRAME {
                sig += input[i] as f64 * input[i] as f64;
                let d = output[i] as f64 - input[i] as f64;
                err += d * d;
            }
        }
    }
    let snr = 10.0 * (sig / err).log10();
    assert!(snr > 8.0, "round trip SNR too low: {snr:.1} dB");
}
