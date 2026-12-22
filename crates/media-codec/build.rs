fn main() {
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
