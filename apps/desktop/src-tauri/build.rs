use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    // The unoptimized CLI dispatcher can overflow MSVC's default main stack
    // before argument parsing. Reserve space without committing it up front.
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    if target_os == "macos" {
        let manifest_dir =
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let src = manifest_dir.join("src/native/macos_panel.m");
        let obj = out_dir.join("macos_panel.o");
        let lib = out_dir.join("librmls_desktop_panel.a");
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "arm64".into());
        let clang_arch = match arch.as_str() {
            "aarch64" => "arm64",
            other => other,
        };
        println!("cargo:rerun-if-changed={}", src.display());
        let status = Command::new("xcrun")
            .args([
                "clang",
                "-c",
                "-O2",
                "-fobjc-arc",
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
            .expect("failed to invoke xcrun clang for macos_panel.m");
        assert!(status.success(), "xcrun clang failed on {}", src.display());
        let ar = Command::new("ar")
            .args(["rcs"])
            .arg(&lib)
            .arg(&obj)
            .status()
            .expect("failed to invoke ar for librmls_desktop_panel.a");
        assert!(ar.success(), "ar failed for {}", lib.display());
        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=rmls_desktop_panel");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Carbon");
        println!("cargo:rustc-link-lib=framework=Quartz");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }

    tauri_build::build()
}
