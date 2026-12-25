use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let src = manifest_dir.join("src/macos/cursor_shield.m");
    let obj = out_dir.join("cursor_shield.o");
    let lib = out_dir.join("librmls_cursor_shield.a");

    println!("cargo:rerun-if-changed={}", src.display());

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "arm64".into());
    let clang_arch = match arch.as_str() {
        "aarch64" => "arm64",
        other => other,
    };

    let status = Command::new("xcrun")
        .args([
            "clang",
            "-c",
            "-O2",
            "-fobjc-arc",
            "-fblocks",
            "-Wall",
            "-Wextra",
            "-Werror=implicit-function-declaration",
            "-arch",
            clang_arch,
            "-mmacosx-version-min=11.0",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("failed to invoke xcrun clang for cursor_shield.m");
    assert!(
        status.success(),
        "xcrun clang failed to compile {}",
        src.display()
    );

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for librmls_cursor_shield.a");
    assert!(
        ar_status.success(),
        "ar failed to archive {}",
        lib.display()
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=rmls_cursor_shield");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
