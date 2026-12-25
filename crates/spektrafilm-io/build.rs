fn main() {
    println!("cargo:rerun-if-changed=src/raw/apple_raw.m");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // Core Image's RAW decoder, on macOS and iOS alike (the iOS app runs the
    // engine in-process: crates/spektrafilm-ffi).
    if (os == "macos" || os == "ios") && std::env::var_os("CARGO_FEATURE_APPLE_RAW").is_some() {
        let mut build = cc::Build::new();
        build.file("src/raw/apple_raw.m").flag("-fobjc-arc").flag("-fmodules");
        if os == "macos" {
            build.flag("-mmacosx-version-min=14.0");
        }
        // iOS: cc takes the minimum from IPHONEOS_DEPLOYMENT_TARGET
        // (ios/build-engine.sh).
        build.compile("spektrafilm_apple_raw");
        for framework in ["Foundation", "CoreImage", "CoreGraphics", "ImageIO"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
