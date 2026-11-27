use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        compile_macos_capture();
    }
    tauri_build::build();
}

fn compile_macos_capture() {
    println!("cargo:rerun-if-changed=src/macos_capture.m");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let obj = out_dir.join("macos_capture.o");
    let lib = out_dir.join("libkuku_macos_capture.a");

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x86_64",
        _ => "arm64",
    };

    let status = Command::new("clang")
        .args([
            "-fobjc-arc",
            "-fmodules",
            "-O2",
            "-arch",
            arch,
            "-mmacosx-version-min=13.0",
            "-c",
            "src/macos_capture.m",
            "-o",
        ])
        .arg(&obj)
        .status()
        .expect("failed to invoke clang for macos_capture.m");
    assert!(status.success(), "clang failed compiling src/macos_capture.m");

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libkuku_macos_capture.a");
    assert!(ar_status.success(), "ar failed creating libkuku_macos_capture.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kuku_macos_capture");
    println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
    println!("cargo:rustc-link-lib=framework=VideoToolbox");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rustc-link-lib=framework=CoreVideo");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
    println!("cargo:rustc-link-lib=framework=ApplicationServices");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
