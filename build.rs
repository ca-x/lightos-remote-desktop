fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
            cc::Build::new()
                .file("native/extended.m")
                .file("native/permissions.m")
                .flag("-fobjc-arc")
                .compile("lrd_extended");
            println!("cargo:rerun-if-changed=native/extended.m");
            println!("cargo:rerun-if-changed=native/permissions.m");
        }
        Ok("windows") => {
            cc::Build::new()
                .file("native/extended.cpp")
                .cpp(true)
                .compile("lrd_extended");
            println!("cargo:rerun-if-changed=native/extended.cpp");
            println!("cargo:rustc-link-lib=delayimp");
            println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
        }
        _ => {}
    }
}
