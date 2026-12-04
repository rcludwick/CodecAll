//! Constants from the private C headers (`src/*.h`), named without their
//! `VOC_` prefix. Table dimensions in [`crate::tables`] use these.

// ---- src/imbe.h (P25 phase 1 full rate) ----
/// Voice bits per IMBE frame.
pub const IMBE_BITS: usize = 88;
/// Channel bits per IMBE frame (after FEC).
pub const IMBE_CH_BITS: usize = 144;
/// Fewest harmonics IMBE codes.
pub const IMBE_LMIN: i32 = 9;
/// Most harmonics IMBE codes.
pub const IMBE_LMAX: i32 = 56;

// ---- src/dstar.h ----
/// Channel bits per D-STAR voice frame.
pub const DS_FRAME_BITS: usize = 72;
/// Voice bits per D-STAR frame.
pub const DS_VOICE_BITS: usize = 48;
/// Number of bit fields in a D-STAR voice frame.
pub const DS_NFIELDS: usize = 11;
/// Most bits in one field.
pub const DS_MAXFB: usize = 5;
/// Spectral envelope grid points.
pub const DS_NG: usize = 64;
/// First grid point, Hz.
pub const DS_GRID_LO: f32 = 100.0;
/// Last grid point, Hz.
pub const DS_GRID_HI: f32 = 3800.0;
/// Rows of `ds_env` (declared `[][DS_NG]` in C; counted in dstar_tables.c).
pub const DS_ENV_ROWS: usize = 112;
/// Spectrum points for the encoder's field model.
pub const DS_ENC_NG: usize = 32;
/// Encoder network inputs.
pub const DS_ENC_IN: usize = 186;
/// Encoder network hidden units.
pub const DS_ENC_HID: usize = 256;
/// Encoder network outputs.
pub const DS_ENC_OUT: usize = 112;

// ---- src/ambe2hr.h ----
/// Voice bits per half-rate frame.
pub const HR_BITS: usize = 49;
/// Fewest harmonics the half-rate frame codes.
pub const HR_LMIN: i32 = 9;
/// Most harmonics the half-rate frame codes.
pub const HR_LMAX: i32 = 56;
/// Channel bits per half-rate frame.
pub const HR_CH_BITS: usize = 72;

// ---- src/gsm610.h ----
/// Coded parameters per GSM 06.10 frame.
pub const GSM_PARAMS: usize = 76;
/// Bits per RFC 3551 GSM 06.10 RTP frame.
pub const GSM_BITS: usize = 264;
