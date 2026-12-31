fn main() {
    println!("cargo:rustc-check-cfg=cfg(system_x264)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rerun-if-env-changed=X264_INCLUDE_DIR");
        let include = std::env::var_os("X264_INCLUDE_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                (std::env::var_os("HOST") == std::env::var_os("TARGET"))
                    .then(|| std::path::PathBuf::from("/usr/include"))
            });
        if let Some(include) = include.filter(|dir| dir.join("x264.h").is_file()) {
            println!(
                "cargo:rerun-if-changed={}",
                include.join("x264.h").display()
            );
            println!("cargo:rerun-if-changed=src/native/x264.c");
            cc::Build::new()
                .include(include)
                .file("src/native/x264.c")
                .compile("desktop_avc");
            println!("cargo:rustc-link-lib=dl");
            println!("cargo:rustc-cfg=system_x264");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        cc::Build::new()
            .cpp(true)
            .file("src/native/mf.cpp")
            .file("src/native/nvidia.cpp")
            .file("src/native/texture.cpp")
            .flag("/std:c++17")
            .compile("lrd_mf");
        for lib in [
            "mfplat", "mfuuid", "d3d11", "dxgi", "ole32", "oleaut32", "uuid", "strmiids",
        ] {
            println!("cargo:rustc-link-lib={lib}");
        }
        for path in [
            "mf.cpp",
            "nvidia.cpp",
            "nvidia_scale.h",
            "texture.cpp",
            "nvEncodeAPI.h",
        ] {
            println!("cargo:rerun-if-changed=src/native/{path}");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/videotoolbox.m")
            .flag("-fobjc-arc")
            .compile("lightos_videotoolbox");
        for framework in [
            "Foundation",
            "VideoToolbox",
            "CoreVideo",
            "CoreMedia",
            "CoreGraphics",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rerun-if-changed=src/videotoolbox.m");
    }
}
