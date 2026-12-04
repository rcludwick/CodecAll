//! The C data tables, linked from `src/*_tables.c` (compiled by `build.rs`).
//!
//! The tables are generated or transcribed data and live only in C, so that
//! nobody edits them in two places. Each one is declared here `extern "C"`
//! with exactly its C element type and dimensions, and exposed through a safe
//! accessor that returns a `&'static` reference.
//!
//! # Soundness
//!
//! Reading an extern static is `unsafe` because Rust cannot check the
//! declaration against the definition. The accessors are sound because:
//!
//! - every table is a `const` object in C (placed in read-only data), never
//!   written by anyone, so a shared `&'static` reference can't alias a write;
//! - every declaration below matches the C definition's type and size
//!   (element type, every dimension; `ds_env`, declared `[][DS_NG]` in
//!   `dstar.h`, has 112 rows in `dstar_tables.c`);
//! - the symbols are always linked: `build.rs` compiles every table file this
//!   module declares (the half-rate tables only with feature `hr`, which is
//!   also when they are declared).
//!
//! Size mismatches would be a bug here; `vocals-cref` links the C library
//! against these same objects, and the tests there exercise them.

use crate::consts::*;

macro_rules! tables {
    ($( $(#[$m:meta])* $name:ident = $sym:ident : $ty:ty; )*) => {
        mod ffi {
            #[allow(unused_imports)]
            use super::*;
            extern "C" {
                $( pub(super) static $sym: $ty; )*
            }
        }
        $(
            $(#[$m])*
            #[inline]
            pub fn $name() -> &'static $ty {
                // SAFETY: immutable C `const` data of exactly this type and
                // size, always linked (see the module docs).
                unsafe { &ffi::$sym }
            }
        )*
    };
}

tables! {
    // ---- fec_tables.c ----
    /// Golay (23,12) syndrome -> error pattern (generator 0xAE3).
    golay23_syndrome = voc_golay23_syndrome: [u32; 2048];
    /// Hamming (15,11) syndrome -> error pattern.
    hamming15_syndrome = voc_hamming15_syndrome: [u16; 16];

    // ---- costab_fx.c ----
    /// Q15 cosine, 1024 points per cycle plus a guard point.
    cos_q15 = voc_cos_q15: [i16; 1025];

    // ---- imbe_tables.c ----
    /// IMBE gain quantizer levels.
    imbe_gain_levels = imbe_gain_levels: [f32; 64];
    /// IMBE gain bit allocation, per L - 9.
    imbe_gain_bits = imbe_gain_bits: [[u8; 5]; 48];
    /// IMBE gain step sizes, per L - 9.
    imbe_gain_step = imbe_gain_step: [[f32; 5]; 48];
    /// IMBE higher-order coefficient bit allocation, per L - 9.
    imbe_hoc_bits = imbe_hoc_bits: [[u8; 50]; 48];
    /// IMBE block lengths, per L - 9.
    imbe_block_len = imbe_block_len: [[u8; 6]; 48];
    /// IMBE channel interleave table.
    imbe_interleave = imbe_interleave: [[u8; 2]; 72];

    // ---- dstar_tables.c ----
    /// Bit positions of each D-STAR voice field.
    ds_field_bits = ds_field_bits: [[u8; DS_MAXFB]; DS_NFIELDS];
    /// Length of each D-STAR voice field, bits.
    ds_field_len = ds_field_len: [u8; DS_NFIELDS];
    /// Offset of each field's rows in the envelope tables.
    ds_field_off = ds_field_off: [u16; DS_NFIELDS];
    /// Spectral envelope rows.
    ds_env = ds_env: [[f32; DS_NG]; DS_ENV_ROWS];
    /// Envelope prediction scale per grid point.
    ds_env_scale = ds_env_scale: [f32; DS_NG];
    /// Envelope prediction coefficient.
    ds_env_rho = ds_env_rho: f32;
    /// Gain levels.
    ds_gain = ds_gain: [f32; 64];
    /// Gain encoder map.
    ds_gain_enc = ds_gain_enc: [u8; 64];
    /// Voicing patterns.
    ds_vuv = ds_vuv: [[u8; 8]; 16];
    /// Voicing patterns given the previous index.
    ds_vuv_prev = ds_vuv_prev: [[[u8; 8]; 16]; 16];
    /// Voicing encoder map.
    ds_vuv_enc = ds_vuv_enc: [u8; 256];

    // ---- dstar_enc_tables.c ----
    /// Encoder field model, first layer weights.
    ds_enc_w1 = ds_enc_w1: [[f32; DS_ENC_IN]; DS_ENC_HID];
    /// Encoder field model, first layer biases.
    ds_enc_b1 = ds_enc_b1: [f32; DS_ENC_HID];
    /// Encoder field model, second layer weights.
    ds_enc_w2 = ds_enc_w2: [[f32; DS_ENC_HID]; DS_ENC_OUT];
    /// Encoder field model, second layer biases.
    ds_enc_b2 = ds_enc_b2: [f32; DS_ENC_OUT];
}

/// `hr_dual_tone` from `ambe2hr.h`: a dual tone carried by two harmonics.
#[cfg(feature = "hr")]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HrDualTone {
    /// First tone frequency, Hz (C `short`).
    pub f1: i16,
    /// Second tone frequency, Hz.
    pub f2: i16,
    /// MBE fundamental used to carry them, Hz.
    pub f0: f32,
    /// Harmonic number of the first tone.
    pub h1: u8,
    /// Harmonic number of the second tone.
    pub h2: u8,
}

#[cfg(feature = "hr")]
mod hr {
    use super::HrDualTone;

    tables! {
        // ---- ambe2hr_tables.c (feature `hr`) ----
        /// Half-rate voicing codebook.
        hr_vuv_cb = hr_vuv_cb: [u8; 32];
        /// Half-rate gain codebook.
        hr_gain_cb = hr_gain_cb: [f32; 32];
        /// Half-rate block lengths, per L - 9.
        hr_block_len = hr_block_len: [[u8; 4]; 48];
        /// Half-rate residual bit allocation.
        hr_res_bits = hr_res_bits: [[u8; 6]; 8];
        /// PRBA 1-3 codebook.
        hr_prba13_cb = hr_prba13_cb: [[f32; 3]; 512];
        /// PRBA 4-7 codebook.
        hr_prba47_cb = hr_prba47_cb: [[f32; 4]; 128];
        /// Higher-order coefficient codebook, block 0.
        hr_hoc0_cb = hr_hoc0_cb: [[f32; 4]; 32];
        /// Higher-order coefficient codebook, block 1.
        hr_hoc1_cb = hr_hoc1_cb: [[f32; 4]; 16];
        /// Higher-order coefficient codebook, block 2.
        hr_hoc2_cb = hr_hoc2_cb: [[f32; 4]; 16];
        /// Higher-order coefficient codebook, block 3.
        hr_hoc3_cb = hr_hoc3_cb: [[f32; 4]; 8];
        /// Dual-tone table.
        hr_dual_tones = hr_dual_tones: [HrDualTone; 36];
    }
}

#[cfg(feature = "hr")]
pub use hr::*;
