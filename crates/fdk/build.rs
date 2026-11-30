//! Builds the encoder parts of fdk-aac with DAB+ support (third_party/fdk-aac-dab).

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third_party/fdk-aac-dab");
    let libs = ["libAACenc", "libSBRenc", "libSACenc", "libMpegTPEnc", "libFDK", "libSYS", "libPCMutils"];
    let mut b = cc::Build::new();
    b.cpp(true).warnings(false).flag_if_supported("-fno-exceptions").flag_if_supported("-fno-rtti").flag_if_supported("-w");
    // the codec is far too slow without optimisation, also in debug builds
    b.opt_level(2);
    for l in libs.iter().chain(["libAACdec"].iter()) {
        b.include(root.join(l).join("include"));
    }
    for l in libs {
        let dir = root.join(l).join("src");
        let mut files: Vec<PathBuf> =
            std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "cpp")).collect();
        files.sort();
        b.files(files);
        b.include(&dir);
    }
    b.compile("fdk-aac-dab");
    println!("cargo:rerun-if-changed=../../third_party/fdk-aac-dab");
}
