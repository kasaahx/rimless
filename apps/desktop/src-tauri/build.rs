fn main() {
    // The unoptimized CLI dispatcher can overflow MSVC's default main stack
    // before argument parsing. Reserve space without committing it up front.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    tauri_build::build()
}
