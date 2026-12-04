//! Differential tests: the Rust port against the C library, bit for bit.

use std::os::raw::c_int;
use vocals::{fec, fft::Fft};
use vocals_cref as c;

type CDecode = unsafe extern "C" fn(u32, *mut c_int) -> u32;

fn c_dec(f: CDecode, cw: u32) -> (u32, i32) {
    let mut n: c_int = 12345;
    let d = unsafe { f(cw, &mut n) };
    (d, n)
}

/// Every codeword of `bits` bits (so every data word with every error
/// pattern), Rust vs C, data and nerr.
fn exhaustive(bits: u32, rs: fn(u32) -> (u32, i32), cf: CDecode, name: &str) {
    // Also feed junk in the bits above the codeword: both must mask it.
    for cw in 0..(1u32 << bits) {
        for hi in [0u32, 0xFF00_0000 & !((1 << bits) - 1)] {
            let w = cw | hi;
            assert_eq!(rs(w), c_dec(cf, w), "{name} decode {w:#x}");
        }
    }
}

#[test]
fn encoders_all_data() {
    for d in 0..(1u32 << 12) {
        for x in [d, d | 0xABC000] {
            unsafe {
                assert_eq!(fec::golay23_encode(x), c::voc_golay23_encode(x));
                assert_eq!(fec::golay23r_encode(x), c::voc_golay23r_encode(x));
                assert_eq!(fec::golay24_encode(x), c::voc_golay24_encode(x));
                assert_eq!(fec::golay24r_encode(x), c::voc_golay24r_encode(x));
            }
        }
    }
    for d in 0..(1u32 << 11) {
        for x in [d, d | 0x5A800] {
            unsafe { assert_eq!(fec::hamming15_encode(x), c::voc_hamming15_encode(x)) };
        }
    }
}

// Exhaustive over every received word covers all data values with every
// error pattern (0..=23/24 flips), including the 0..4 flip cases.
#[test]
fn golay23_decode_exhaustive() {
    exhaustive(23, fec::golay23_decode, c::voc_golay23_decode, "golay23");
}

#[test]
fn golay23r_decode_exhaustive() {
    exhaustive(23, fec::golay23r_decode, c::voc_golay23r_decode, "golay23r");
}

#[test]
fn golay24_decode_exhaustive() {
    exhaustive(24, fec::golay24_decode, c::voc_golay24_decode, "golay24");
}

#[test]
fn golay24r_decode_exhaustive() {
    exhaustive(24, fec::golay24r_decode, c::voc_golay24r_decode, "golay24r");
}

#[test]
fn hamming15_decode_exhaustive() {
    exhaustive(
        15,
        fec::hamming15_decode,
        c::voc_hamming15_decode,
        "hamming15",
    );
}

/// xorshift32, deterministic.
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
    /// Uniform-ish in [-1, 1), with occasional large and tiny values.
    fn sample(&mut self) -> f32 {
        let u = (self.next() >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
        match self.next() % 16 {
            0 => u * 32768.0,
            1 => u * 1e-6,
            _ => u,
        }
    }
}

#[test]
fn fft_bit_exact() {
    let mut rng = Rng(0x1234_5678);
    let mut n = 2usize;
    while n <= 1024 {
        let rf = Fft::new(n).unwrap();
        let cf = unsafe { c::voc_fft_new(n as c_int) };
        assert!(!cf.is_null());
        assert_eq!(rf.size(), unsafe { c::voc_fft_size(cf) } as usize);
        for trial in 0..20 {
            for inverse in [false, true] {
                let re: Vec<f32> = (0..n).map(|_| rng.sample()).collect();
                let im: Vec<f32> = (0..n).map(|_| rng.sample()).collect();
                let (mut rr, mut ri) = (re.clone(), im.clone());
                let (mut cr, mut ci) = (re, im);
                rf.run(&mut rr, &mut ri, inverse);
                unsafe { c::voc_fft_run(cf, cr.as_mut_ptr(), ci.as_mut_ptr(), inverse as c_int) };
                for i in 0..n {
                    assert_eq!(
                        (rr[i].to_bits(), ri[i].to_bits()),
                        (cr[i].to_bits(), ci[i].to_bits()),
                        "n={n} trial={trial} inverse={inverse} i={i}"
                    );
                }
            }
        }
        unsafe { c::voc_fft_free(cf) };
        n *= 2;
    }
}

#[test]
fn fft_rejects_bad_sizes() {
    for n in [0usize, 1, 3, 6, 100, 1000] {
        assert!(Fft::new(n).is_none());
        assert!(unsafe { c::voc_fft_new(n as c_int) }.is_null());
    }
}
