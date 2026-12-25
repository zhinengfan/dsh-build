fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rustc-link-arg-cdylib=-Wl,-install_name,@rpath/libdsh_build_tui.dylib");
        // Mach-O debug map entries contain absolute paths to toolchain archives.
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            println!("cargo::rustc-link-arg-cdylib=-Wl,-S");
        }
    }
}
