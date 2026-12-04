//! FFI declarations for the C vocals library, compiled by `build.rs`, for
//! differential tests of the Rust port (`vocals`). Not published.
//!
//! The C library here is built without its `*_tables.c`; the table symbols
//! come from the `vocals` crate (feature `hr`), which this crate depends on
//! so that its static library is linked in. Signatures are hand-written from
//! the C headers; later ports add theirs here.

use std::os::raw::c_int;

// Force the vocals rlib (and its libvocals_tables.a) into every link that
// uses this crate, even if the test binary references nothing from it.
#[doc(hidden)]
pub use vocals as _vocals;

/// Opaque `voc_fft`.
#[repr(C)]
pub struct VocFft {
    _private: [u8; 0],
}

/// Opaque `voc_analyzer`.
#[repr(C)]
pub struct VocAnalyzer {
    _private: [u8; 0],
}

/// Opaque `voc_synth`.
#[repr(C)]
pub struct VocSynth {
    _private: [u8; 0],
}

extern "C" {
    // ---- include/voc.h ----
    pub fn voc_num_harmonics(w0: f32) -> c_int;
    pub fn voc_analyzer_new() -> *mut VocAnalyzer;
    pub fn voc_analyzer_free(a: *mut VocAnalyzer);
    pub fn voc_analyze(a: *mut VocAnalyzer, input: *const i16, out: *mut vocals::Params);
    pub fn voc_synth_new(seed: u32) -> *mut VocSynth;
    pub fn voc_synth_free(s: *mut VocSynth);
    pub fn voc_synthesize(s: *mut VocSynth, p: *const vocals::Params, out: *mut i16);

    // ---- src/fec.h ----
    pub fn voc_golay23_encode(data12: u32) -> u32;
    pub fn voc_golay23_decode(cw23: u32, nerr: *mut c_int) -> u32;
    pub fn voc_golay24_encode(data12: u32) -> u32;
    pub fn voc_golay24_decode(cw24: u32, nerr: *mut c_int) -> u32;
    pub fn voc_golay23r_encode(data12: u32) -> u32;
    pub fn voc_golay23r_decode(cw23: u32, nerr: *mut c_int) -> u32;
    pub fn voc_golay24r_encode(data12: u32) -> u32;
    pub fn voc_golay24r_decode(cw24: u32, nerr: *mut c_int) -> u32;
    pub fn voc_hamming15_encode(data11: u32) -> u32;
    pub fn voc_hamming15_decode(cw15: u32, nerr: *mut c_int) -> u32;

    // ---- src/fft.h ----
    pub fn voc_fft_new(n: c_int) -> *mut VocFft;
    pub fn voc_fft_free(f: *mut VocFft);
    pub fn voc_fft_size(f: *const VocFft) -> c_int;
    pub fn voc_fft_run(f: *const VocFft, re: *mut f32, im: *mut f32, inverse: c_int);

    // ---- src/imbe.h ----
    pub fn voc_imbe_init(s: *mut vocals::imbe::ImbeState);
    pub fn voc_imbe_encode(
        s: *mut vocals::imbe::ImbeState,
        in_p: *const vocals::Params,
        bits: *mut u8,
    );
    pub fn voc_imbe_decode(
        s: *mut vocals::imbe::ImbeState,
        bits: *const u8,
        p: *mut vocals::Params,
    ) -> c_int;
    pub fn voc_imbe_conceal(s: *mut vocals::imbe::ImbeState, p: *mut vocals::Params);
    pub fn voc_imbe_fec_encode(u: *const u8, ch: *mut u8);
    pub fn voc_imbe_fec_decode(ch: *const u8, u: *mut u8, e0: *mut c_int) -> c_int;
    pub fn voc_imbe_bit_map(l: c_int, m: *mut u8, bit: *mut u8);

    // ---- src/dstar.h ----
    pub fn voc_dstar_init(s: *mut vocals::dstar::DstarState);
    pub fn voc_dstar_unpack(ch: *const u8, v: *mut u8) -> c_int;
    pub fn voc_dstar_decode_voice(
        s: *mut vocals::dstar::DstarState,
        v: *const u8,
        p: *mut vocals::Params,
    );
    pub fn voc_dstar_conceal(s: *mut vocals::dstar::DstarState, p: *mut vocals::Params);
    pub fn voc_dstar_enc_init(e: *mut vocals::dstar::DstarEnc);
    pub fn voc_dstar_encode(e: *mut vocals::dstar::DstarEnc, p: *const vocals::Params, v: *mut u8);
    pub fn voc_dstar_pack(v: *const u8, ch: *mut u8);

    // ---- src/gsm610.h ----
    pub fn voc_gsm_enc_init(s: *mut vocals::gsm610::GsmEnc);
    pub fn voc_gsm_dec_init(s: *mut vocals::gsm610::GsmDec);
    pub fn voc_gsm_encode(s: *mut vocals::gsm610::GsmEnc, pcm: *const i16, par: *mut i16);
    pub fn voc_gsm_decode(s: *mut vocals::gsm610::GsmDec, par: *const i16, pcm: *mut i16);
    pub fn voc_gsm_conceal(s: *mut vocals::gsm610::GsmDec, pcm: *mut i16);
    pub fn voc_gsm_pack(par: *const i16, bits: *mut u8);
    pub fn voc_gsm_unpack(bits: *const u8, par: *mut i16) -> c_int;

    // ---- src/tonedet.h ----
    pub fn voc_tonedet_init(t: *mut vocals::tonedet::ToneDet);
    pub fn voc_tonedet_run(
        t: *mut vocals::tonedet::ToneDet,
        input: *const i16,
        f1: *mut c_int,
        f2: *mut c_int,
        amp: *mut f32,
    ) -> c_int;

    // ---- src/ambe2hr.h ----
    pub fn voc_hr_init(s: *mut vocals::ambe2hr::HrState);
    pub fn voc_hr_encode(s: *mut vocals::ambe2hr::HrState, p: *const vocals::Params, bits: *mut u8);
    pub fn voc_hr_encode_n(
        s: *mut vocals::ambe2hr::HrState,
        p: *const vocals::Params,
        nbits: c_int,
        bits: *mut u8,
    );
    pub fn voc_hr_decode(
        s: *mut vocals::ambe2hr::HrState,
        bits: *const u8,
        p: *mut vocals::Params,
    ) -> c_int;
    pub fn voc_hr_decode_n(
        s: *mut vocals::ambe2hr::HrState,
        bits: *const u8,
        nbits: c_int,
        p: *mut vocals::Params,
    ) -> c_int;
    pub fn voc_hr_conceal(s: *mut vocals::ambe2hr::HrState, p: *mut vocals::Params);
    pub fn voc_hr_encode_dual(f1: c_int, f2: c_int, amp: f32, bits: *mut u8) -> c_int;
    pub fn voc_hr_fec_encode(voice: *const u8, ch: *mut u8);
    pub fn voc_hr_fec_decode(ch: *const u8, voice: *mut u8) -> c_int;
    pub fn voc_hr_pack(bits: *const u8, bytes: *mut u8);
    pub fn voc_hr_unpack(bytes: *const u8, bits: *mut u8);
}

/// Opaque `voc_enc`.
#[repr(C)]
pub struct VocEnc {
    _private: [u8; 0],
}

/// Opaque `voc_dec`.
#[repr(C)]
pub struct VocDec {
    _private: [u8; 0],
}

extern "C" {
    // ---- include/voc_codec.h (modes are the C enum, passed as int) ----
    pub fn voc_mode_by_name(name: *const std::os::raw::c_char) -> c_int;
    pub fn voc_enc_new(m: c_int) -> *mut VocEnc;
    pub fn voc_dec_new(m: c_int) -> *mut VocDec;
    pub fn voc_enc_free(e: *mut VocEnc);
    pub fn voc_dec_free(d: *mut VocDec);
    pub fn voc_enc_frame_samples(e: *const VocEnc) -> c_int;
    pub fn voc_enc_frame_bits(e: *const VocEnc) -> c_int;
    pub fn voc_dec_frame_samples(d: *const VocDec) -> c_int;
    pub fn voc_dec_frame_bits(d: *const VocDec) -> c_int;
    pub fn voc_codec_link(e: *mut VocEnc, d: *mut VocDec);
    pub fn voc_encode(e: *mut VocEnc, pcm: *const i16, bits: *mut u8);
    pub fn voc_decode(d: *mut VocDec, bits: *const u8, pcm: *mut i16) -> c_int;
    pub fn voc_decode_erasure(d: *mut VocDec, pcm: *mut i16);
    pub fn voc_decode_params(d: *mut VocDec, bits: *const u8, params: *mut vocals::Params)
        -> c_int;
    pub fn voc_encode_params(e: *mut VocEnc, params: *const vocals::Params, bits: *mut u8)
        -> c_int;
}
