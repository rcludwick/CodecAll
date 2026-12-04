//! Cyclic block codes (port of `src/fec.c`): binary Golay (23,12), extended
//! Golay (24,12), Hamming (15,11). Systematic encoding by polynomial
//! division, syndrome-table decoding (textbook; e.g. Lin & Costello, "Error
//! Control Coding"). Golay (23,12) is perfect: the 2048 syndromes map
//! one-to-one onto the error patterns of weight <= 3. The syndrome tables are
//! constant C data ([`crate::tables`]), so decoding is thread-safe.
//!
//! Codewords are held in the low bits of a `u32`, data in the high part
//! (systematic: codeword = data << parity_bits | parity).
//!
//! Golay (23,12) comes with two reciprocal generators. 0xAE3 has the syndrome
//! table; the AMBE 72-bit frames (D-STAR, AMBE+2 half rate) use 0xC75,
//! decoded by bit-reversing the word, which turns a 0xC75 codeword into a
//! 0xAE3 one.
//!
//! Decoders return `(data, nerr)`, where C has an `int *nerr` out-parameter.

use crate::tables;

/// x^11+x^9+x^7+x^6+x^5+x+1
const G23: u32 = 0xAE3;
/// Reciprocal: x^11+x^10+x^6+x^5+x^4+x^2+1
const G23R: u32 = 0xC75;
/// x^4+x+1
const H15: u32 = 0x13;

fn polymod(mut v: u32, nbits: i32, g: u32, deg: i32) -> u32 {
    let mut i = nbits - 1;
    while i >= deg {
        if v & (1u32 << i) != 0 {
            v ^= g << (i - deg);
        }
        i -= 1;
    }
    v
}

fn popcount(v: u32) -> i32 {
    v.count_ones() as i32
}

/// Golay (23,12) encode, generator 0xAE3. Uses the low 12 bits of `d`.
pub fn golay23_encode(d: u32) -> u32 {
    let d = d & 0xFFF;
    (d << 11) | polymod(d << 11, 23, G23, 11)
}

/// Golay (23,12) decode. Returns the corrected 12 data bits and the number
/// of corrected bits (0..3).
pub fn golay23_decode(cw: u32) -> (u32, i32) {
    let cw = cw & 0x7F_FFFF;
    let e = tables::golay23_syndrome()[polymod(cw, 23, G23, 11) as usize];
    (((cw ^ e) >> 11) & 0xFFF, popcount(e))
}

fn rev23(w: u32) -> u32 {
    let mut r = 0u32;
    for i in 0..23 {
        r = (r << 1) | ((w >> i) & 1);
    }
    r
}

/// Golay (23,12) encode with the reciprocal generator 0xC75.
pub fn golay23r_encode(d: u32) -> u32 {
    let d = d & 0xFFF;
    (d << 11) | polymod(d << 11, 23, G23R, 11)
}

/// Golay (23,12) decode with the reciprocal generator 0xC75.
pub fn golay23r_decode(cw: u32) -> (u32, i32) {
    let r = rev23(cw & 0x7F_FFFF);
    let (d, nerr) = golay23_decode(r);
    let e = golay23_encode(d) ^ r;
    ((((cw & 0x7F_FFFF) ^ rev23(e)) >> 11) & 0xFFF, nerr)
}

/// Extended Golay (24,12), reciprocal generator: [`golay23r_encode`] << 1 |
/// overall parity.
pub fn golay24r_encode(d: u32) -> u32 {
    let c = golay23r_encode(d);
    (c << 1) | (popcount(c) & 1) as u32
}

/// Extended Golay (24,12) decode, reciprocal generator. Corrects 3 errors,
/// detects 4 (`nerr` = -1).
pub fn golay24r_decode(cw: u32) -> (u32, i32) {
    let (d, _) = golay23r_decode(cw >> 1);
    let dist = popcount((golay24r_encode(d) ^ cw) & 0xFF_FFFF);
    (d, if dist <= 3 { dist } else { -1 })
}

/// Extended Golay (24,12): [`golay23_encode`] << 1 | overall parity.
pub fn golay24_encode(d: u32) -> u32 {
    let c = golay23_encode(d);
    (c << 1) | (popcount(c) & 1) as u32
}

/// Extended Golay (24,12) decode. Corrects 3 errors, detects 4 (`nerr` =
/// -1).
pub fn golay24_decode(cw: u32) -> (u32, i32) {
    let (d, _) = golay23_decode(cw >> 1);
    // Re-encode: if the overall parity disagrees after correcting n bits of
    // the 23, a fourth error is present (detected, not corrected).
    let c = golay24_encode(d);
    let dist = popcount((c ^ cw) & 0xFF_FFFF);
    (d, if dist <= 3 { dist } else { -1 })
}

/// Hamming (15,11) encode, generator x^4 + x + 1. Uses the low 11 bits.
pub fn hamming15_encode(d: u32) -> u32 {
    let d = d & 0x7FF;
    (d << 4) | polymod(d << 4, 15, H15, 4)
}

/// Hamming (15,11) decode. Corrects 1 error; `nerr` is 0 or 1.
pub fn hamming15_decode(cw: u32) -> (u32, i32) {
    let cw = cw & 0x7FFF;
    let e = tables::hamming15_syndrome()[polymod(cw, 15, H15, 4) as usize] as u32;
    (((cw ^ e) >> 4) & 0x7FF, if e != 0 { 1 } else { 0 })
}
