//! # vocals
//!
//! Rust port of the "vocals" clean-room multiband-excitation vocoder
//! (Griffin & Lim, "Multiband Excitation Vocoder", IEEE Trans. ASSP 36(8),
//! 1988). Each 20 ms frame of 8 kHz speech is described by a fundamental
//! frequency `w0`, a number of harmonics `L`, one spectral magnitude per
//! harmonic, and a voiced/unvoiced decision per harmonic band ([`Params`]).
//!
//! The code is ported from the C library in `../src`, function by function.
//! The constant data tables are **not** ported: `build.rs` compiles the C
//! `*_tables.c` files and [`tables`] declares them `extern "C"`, so each table
//! lives in exactly one place.
//!
//! ## Float exactness
//!
//! The port is meant to be bit-exact against the C library (built with
//! `-ffp-contract=off`), which the `vocals-cref` crate checks. Every module
//! follows these rules:
//!
//! - C `float` is `f32` and C `double` is `f64`; keep the C type of every
//!   intermediate.
//! - Keep the C evaluation order: `a * b / c` is `(a * b) / c`; don't
//!   reassociate or factor.
//! - A C literal without the `f` suffix (`2.0`, `M_PI`) is a `double` and
//!   promotes the whole expression to `double`. Mirror it with `f64`
//!   arithmetic and an explicit `as f32` where C converts back.
//! - `sinf`/`cosf`/`sqrtf`/... become `f32` methods; `sin`/`cos`/... on
//!   doubles become `f64` methods.
//! - Never use `mul_add` (C is compiled without FMA contraction).
//! - Integer-to-float conversions happen where C performs them
//!   (`1.0f / n` is `1.0f32 / n as f32`).
//!
//! ## Features
//!
//! - `hr`: AMBE+2-compatible half-rate frame tables (US 8,359,197, in force
//!   in the US until about 2028-05-20; see `docs/PATENTS.md`). Off by
//!   default, mirroring `make HR=1`.

#[cfg(feature = "hr")]
pub mod ambe2hr;
pub mod analysis;
pub mod codec;
pub mod consts;
pub mod dstar;
pub mod fec;
pub mod fft;
pub mod gsm610;
pub mod imbe;
pub mod synthesis;
pub mod synthesis_fx;
pub mod tables;
pub mod tonedet;

/// Sample rate, Hz.
pub const FS: i32 = 8000;
/// Samples per 20 ms frame.
pub const FRAME: usize = 160;
/// Maximum harmonics per frame.
pub const MAX_HARM: usize = 64;
/// Lower end of the pitch search range, Hz.
pub const F0_MIN: f32 = 64.97;
/// Upper end of the pitch search range, Hz.
pub const F0_MAX: f32 = 402.5;
/// End-to-end delay of analysis + synthesis, samples.
pub const DELAY: i32 = 161;
/// Highest frequency represented by harmonics, Hz.
pub const BW_MAX: f32 = 3800.0;

/// Model parameters for one frame (`voc_params`). Index 0 of `amp` and
/// `voiced` is unused so that harmonic `l` lives at index `l` (1..=L).
///
/// `#[repr(C)]` with the same layout as the C struct, so it can cross the
/// FFI boundary in differential tests.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Fundamental, radians/sample.
    pub w0: f32,
    /// Number of harmonics (C `int`).
    pub l: i32,
    /// Equivalent sinusoid amplitude per harmonic.
    pub amp: [f32; MAX_HARM + 1],
    /// 1 = voiced band, 0 = unvoiced.
    pub voiced: [u8; MAX_HARM + 1],
}

impl Default for Params {
    /// All zero, like a `memset`/`= {0}` C struct.
    fn default() -> Self {
        Params {
            w0: 0.0,
            l: 0,
            amp: [0.0; MAX_HARM + 1],
            voiced: [0; MAX_HARM + 1],
        }
    }
}
