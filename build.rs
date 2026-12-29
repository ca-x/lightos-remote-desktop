fn main() {
    println!("cargo:rerun-if-changed=native/pen.h");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
            cc::Build::new()
                .file("native/viewport.m")
                .file("native/focus.m")
                .file("native/pen.m")
                .file("native/hdr.m")
                .file("native/permissions.m")
                .file("native/input-source.m")
                .file("native/clipboard.m")
                .flag("-fobjc-arc")
                .compile("lrd_viewport");
            println!("cargo:rerun-if-changed=native/viewport.m");
            println!("cargo:rerun-if-changed=native/focus.m");
            println!("cargo:rerun-if-changed=native/pen.m");
            println!("cargo:rerun-if-changed=native/hdr.m");
            println!("cargo:rerun-if-changed=native/permissions.m");
            println!("cargo:rerun-if-changed=native/input-source.m");
            println!("cargo:rerun-if-changed=native/clipboard.m");
            println!("cargo:rustc-link-lib=framework=ImageIO");
            println!("cargo:rustc-link-lib=framework=Carbon");
            println!("cargo:rustc-link-lib=framework=AppKit");
        }
        Ok("windows") => {
            cc::Build::new()
                .file("native/viewport.cpp")
                .file("native/focus.cpp")
                .file("native/pen.cpp")
                .file("native/hdr.cpp")
                .file("native/windows-vdd.cpp")
                .cpp(true)
                .compile("lrd_viewport");
            println!("cargo:rerun-if-changed=native/viewport.cpp");
            println!("cargo:rerun-if-changed=native/focus.cpp");
            println!("cargo:rerun-if-changed=native/pen.cpp");
            println!("cargo:rerun-if-changed=native/hdr.cpp");
            println!("cargo:rerun-if-changed=native/windows-vdd.cpp");
            println!("cargo:rustc-link-lib=dxgi");
            println!("cargo:rustc-link-lib=ole32");
            println!("cargo:rustc-link-lib=setupapi");
            println!("cargo:rustc-link-lib=cfgmgr32");
            println!("cargo:rustc-link-lib=newdev");
            println!("cargo:rerun-if-changed=native/viewport_nv.h");
            println!("cargo:rustc-link-lib=delayimp");
            println!("cargo:rustc-link-lib=powrprof");
            println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
        }
        Ok("linux") => {
            cc::Build::new().file("native/pen.c").compile("lrd_pen");
            println!("cargo:rerun-if-changed=native/pen.c");
        }
        _ => {}
    }
}
