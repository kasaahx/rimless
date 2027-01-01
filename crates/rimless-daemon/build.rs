use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(virtual_only)");
    if env::var_os("CARGO_FEATURE_VIRTUAL_DRIVER").is_some()
        && env::var_os("CARGO_FEATURE_NATIVE").is_none()
    {
        println!("cargo:rustc-cfg=virtual_only");
    }
    // The unoptimized CLI dispatcher can overflow MSVC's default main stack
    // before argument parsing. Reserve space without committing it up front.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let plist = manifest_dir.join("macos/Info.plist");
    println!("cargo:rerun-if-changed={}", plist.display());
    println!(
        "cargo:rustc-link-arg-bin=rimless=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
