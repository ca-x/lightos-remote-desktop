fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
            cc::Build::new()
                .file("native/viewport.m")
                .file("native/permissions.m")
                .file("native/input-source.m")
                .flag("-fobjc-arc")
                .compile("lrd_viewport");
            println!("cargo:rerun-if-changed=native/viewport.m");
            println!("cargo:rerun-if-changed=native/permissions.m");
            println!("cargo:rerun-if-changed=native/input-source.m");
            println!("cargo:rustc-link-lib=framework=Carbon");
            println!("cargo:rustc-link-lib=framework=AppKit");
        }
        Ok("windows") => {
            cc::Build::new()
                .file("native/viewport.cpp")
                .cpp(true)
                .compile("lrd_viewport");
            println!("cargo:rerun-if-changed=native/viewport.cpp");
            println!("cargo:rustc-link-lib=delayimp");
            println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
        }
        _ => {}
    }
}
