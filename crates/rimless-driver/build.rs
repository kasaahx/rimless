use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    println!("cargo:rustc-check-cfg=cfg(native_macos)");
    println!("cargo:rustc-check-cfg=cfg(native_windows)");
    if env::var_os("CARGO_FEATURE_NATIVE").is_none() {
        return;
    }
    if target_os == "windows" {
        println!("cargo:rustc-cfg=native_windows");
    }
    if target_os != "macos" {
        return;
    }

    println!("cargo:rustc-cfg=native_macos");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let lib = out_dir.join("librmls_cursor_shield.a");

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "arm64".into());
    let clang_arch = match arch.as_str() {
        "aarch64" => "arm64",
        other => other,
    };

    let mut objects = Vec::new();
    for name in ["cursor_shield", "pasteboard", "syskeys", "capture"] {
        let src = manifest_dir.join(format!("src/macos/{name}.m"));
        let obj = out_dir.join(format!("{name}.o"));
        println!("cargo:rerun-if-changed={}", src.display());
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
            .expect("failed to invoke xcrun clang for AppKit bridge");
        assert!(
            status.success(),
            "xcrun clang failed to compile {}",
            src.display()
        );

        objects.push(obj);
    }
    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .args(objects)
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
    println!("cargo:rustc-link-lib=framework=Carbon");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
}
