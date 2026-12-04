//! Links the whole C library (through voc_codec.h, which reaches every
//! codec) against the `vocals` crate's tables, and runs every built-in mode
//! once. Fails to link if a table symbol is missing or defined twice.

use std::ffi::CString;
use vocals_cref as c;

#[test]
fn every_mode_links_and_runs() {
    for name in ["hr", "hr72", "dstar", "imbe", "imbe144", "gsm"] {
        let cname = CString::new(name).unwrap();
        unsafe {
            let m = c::voc_mode_by_name(cname.as_ptr());
            assert!(m >= 0, "{name}");
            let e = c::voc_enc_new(m);
            let d = c::voc_dec_new(m);
            assert!(!e.is_null() && !d.is_null(), "{name} not built");
            let ns = c::voc_enc_frame_samples(e) as usize;
            let nb = c::voc_enc_frame_bits(e) as usize;
            assert_eq!(ns, c::voc_dec_frame_samples(d) as usize);
            assert_eq!(nb, c::voc_dec_frame_bits(d) as usize);
            let pcm: Vec<i16> = (0..ns)
                .map(|i| (8000.0 * (i as f32 * 0.07).sin()) as i16)
                .collect();
            let mut bits = vec![0u8; nb];
            let mut out = vec![0i16; ns];
            for _ in 0..5 {
                c::voc_encode(e, pcm.as_ptr(), bits.as_mut_ptr());
                assert!(
                    c::voc_decode(d, bits.as_ptr(), out.as_mut_ptr()) >= 0,
                    "{name}"
                );
            }
            c::voc_enc_free(e);
            c::voc_dec_free(d);
        }
    }
}
