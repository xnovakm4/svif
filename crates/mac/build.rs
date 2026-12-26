//! Compiles the small C layer over FFmpeg and links the FFmpeg libraries, which stay separate
//! files: they are under the LGPL and the user may replace them.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = here.join("../..").canonicalize().unwrap();
    let prefix = root.join("target/ffmpeg/prefix");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let built = prefix.join("svif-build.txt");
    for f in ["shim/svif_media.c", "shim/svif_media.h"] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rerun-if-changed={}", built.display());
    if !built.exists() {
        panic!("The FFmpeg libraries are not built yet. Run scripts/ffmpeg.sh first.");
    }
    let run = |c: &mut Command| {
        let status = c.status().unwrap_or_else(|e| panic!("{c:?}: {e}"));
        assert!(status.success(), "{c:?}");
    };
    let object = out.join("svif_media.o");
    run(Command::new("clang")
        .args([
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-mmacosx-version-min=14.0",
        ])
        // Nothing of this computer gets into the program.
        .arg(format!("-ffile-prefix-map={}=/build", root.display()))
        .arg("-isystem")
        .arg(prefix.join("include"))
        .arg("-c")
        .arg(here.join("shim/svif_media.c"))
        .arg("-o")
        .arg(&object));
    let library = out.join("libsvif_media.a");
    let _ = std::fs::remove_file(&library);
    run(Command::new("ar").arg("crs").arg(&library).arg(&object));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=svif_media");
    println!("cargo:rustc-link-search=native={}", prefix.join("lib").display());
    for l in ["avformat", "avcodec", "swscale", "swresample", "avutil"] {
        println!("cargo:rustc-link-lib=dylib={l}");
    }
    // In the application the libraries are next to the program. While it is developed they are
    // where scripts/ffmpeg.sh built them; scripts/bundle.sh takes that second place out again.
    println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", prefix.join("lib").display());
}
