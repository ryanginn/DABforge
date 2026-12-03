//! Builds toolame-dab (third_party/toolame-dab), the MPEG-1/2 Layer II encoder of ODR-AudioEnc.

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third_party/toolame-dab");
    let files = [
        "common.c",
        "encode.c",
        "ieeefloat.c",
        "toolame.c",
        "portableio.c",
        "psycho_n1.c",
        "psycho_0.c",
        "psycho_1.c",
        "psycho_2.c",
        "psycho_3.c",
        "psycho_4.c",
        "fft.c",
        "subband.c",
        "bitstream.c",
        "mem.c",
        "crc.c",
        "tables.c",
        "availbits.c",
        "ath.c",
        "encode_new.c",
        "utils.c",
    ];
    let mut b = cc::Build::new();
    b.warnings(false).flag_if_supported("-w").flag("-std=c99").flag_if_supported("-fomit-frame-pointer").define("NEWENCODE", None).include(&root);
    // far too slow without optimisation, also in debug builds
    b.opt_level(2);
    for f in files {
        b.file(root.join(f));
    }
    b.compile("toolame-dab");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rerun-if-changed=../../third_party/toolame-dab");
}
