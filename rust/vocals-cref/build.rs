//! Compiles the full C library, minus its `*_tables.c`, for differential
//! tests. The table symbols are resolved from the `vocals` crate's
//! `libvocals_tables.a` (built with feature `hr`), so the C reference and the
//! Rust port link against one copy of every table: no duplicate symbols, and
//! the test binaries prove the tables are shared.
//!
//! Flags follow the Makefile's float build with `HR=1`, plus
//! `-ffp-contract=off` so the C compiler does not fuse multiply-adds (Rust
//! never does), keeping float results bit-comparable. Optimization level is
//! inherited from Cargo so both C and Rust lower paired `sinf`/`cosf` calls
//! the same way in both debug and release profiles.

use std::path::PathBuf;

/// The Makefile's LIB_SRC, float synthesis, without the table files.
const LIB_SRC: &[&str] = &[
    "fft.c",
    "analysis.c",
    "synthesis.c",
    "wav.c",
    "ambe2hr.c",
    "tonedet.c",
    "fec.c",
    "dstar.c",
    "imbe.c",
    "gsm610.c",
    "codec.c",
];

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let src = root.join("src");
    let mut b = cc::Build::new();
    b.include(root.join("include"))
        .include(&src)
        .flag("-std=c99")
        .flag("-ffp-contract=off")
        .define("_DEFAULT_SOURCE", None)
        .define("VOC_ENABLE_AMBE2_HR", None)
        .warnings(false);
    for f in LIB_SRC {
        b.file(src.join(f));
    }
    b.compile("vocals_cref");

    // Any change to a C source or header rebuilds.
    for dir in [&src, &root.join("include")] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target != "macos" && target != "ios" && target != "windows" {
        println!("cargo:rustc-link-lib=m");
    }
}
