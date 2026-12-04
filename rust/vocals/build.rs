//! Compiles the C data tables (and only the tables) into `libvocals_tables.a`.
//!
//! The tables are the single source of truth for both the C library and this
//! crate: Rust declares them `extern "C"` (src/tables.rs) instead of keeping
//! a second copy.

use std::path::PathBuf;

const TABLES: &[&str] = &[
    "fec_tables.c",
    "imbe_tables.c",
    "dstar_tables.c",
    "dstar_enc_tables.c",
    "costab_fx.c",
];

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let src = root.join("src");
    let mut b = cc::Build::new();
    b.include(root.join("include"))
        .include(&src)
        .flag_if_supported("-std=c99")
        .define("_DEFAULT_SOURCE", None);

    let mut files: Vec<&str> = TABLES.to_vec();
    // Feature `hr` mirrors `make HR=1` (US 8,359,197; docs/PATENTS.md).
    if std::env::var_os("CARGO_FEATURE_HR").is_some() {
        b.define("VOC_ENABLE_AMBE2_HR", None);
        files.push("ambe2hr_tables.c");
    }
    for f in &files {
        let p = src.join(f);
        println!("cargo:rerun-if-changed={}", p.display());
        b.file(p);
    }
    for h in ["fec.h", "imbe.h", "dstar.h", "ambe2hr.h"] {
        println!("cargo:rerun-if-changed={}", src.join(h).display());
    }
    println!(
        "cargo:rerun-if-changed={}",
        root.join("include/voc.h").display()
    );
    b.compile("vocals_tables");
}
