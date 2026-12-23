//! Builds vendored libde265 (1.1.3), x265 (4.1, 8-bit + 10-bit), and libheif
//! (1.23.7) statically with the `cc` crate: no system codec libraries, no
//! cmake/nasm/vcpkg needed, and identical HEIC decoding & encoding on every
//! native platform.

use std::path::{Path, PathBuf};

fn collect_sources(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_sources(&path, exts, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e))
        {
            out.push(path);
        }
    }
}

fn find_apple_cxx() -> Option<String> {
    if std::env::var_os("CXX").is_some() {
        return None;
    }
    let out = std::process::Command::new("xcrun")
        .args(["--find", "clang++"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn configure_cpp(build: &mut cc::Build, target: &str, std_ver: &str, apple_cxx: Option<&str>) {
    build.cpp(true).warnings(false);
    if let Some(cxx) = apple_cxx {
        build.compiler(cxx);
    }
    if target.contains("msvc") {
        build
            .flag(&format!("/std:{std_ver}"))
            .flag("/EHsc")
            .flag("/bigobj")
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("NOMINMAX", None)
            .define("WIN32_LEAN_AND_MEAN", None);
    } else {
        build.std(std_ver).flag_if_supported("-w");
    }
}

fn write_generated_headers(include_dir: &Path) {
    let de265_dir = include_dir.join("libde265");
    let heif_dir = include_dir.join("libheif");
    std::fs::create_dir_all(&de265_dir).unwrap();
    std::fs::create_dir_all(&heif_dir).unwrap();

    std::fs::write(
        de265_dir.join("de265-version.h"),
        r#"#ifndef LIBDE265_VERSION_H
#define LIBDE265_VERSION_H
#define LIBDE265_NUMERIC_VERSION 0x01010300
#define LIBDE265_VERSION "1.1.3"
#endif
"#,
    )
    .unwrap();

    std::fs::write(
        include_dir.join("x265_config.h"),
        r#"#ifndef X265_CONFIG_H
#define X265_CONFIG_H
#define X265_BUILD 215
#endif
"#,
    )
    .unwrap();

    std::fs::write(
        heif_dir.join("heif_version.h"),
        r#"#ifndef LIBHEIF_HEIF_VERSION_H
#define LIBHEIF_HEIF_VERSION_H
#define LIBHEIF_NUMERIC_VERSION ((1<<24) | (23<<16) | (7<<8) | 0)
#define LIBHEIF_VERSION "1.23.7"
#define LIBHEIF_PLUGIN_DIRECTORY ""
#endif
"#,
    )
    .unwrap();
}

fn build_libde265(root: &Path, gen_inc: &Path, target: &str, apple_cxx: Option<&str>) {
    let de265_root = root.join("libde265");
    let mut files = Vec::new();
    collect_sources(&de265_root.join("libde265"), &["cc"], &mut files);
    files.retain(|f| {
        let name = f.file_name().unwrap().to_string_lossy();
        name != "en265.cc"
    });

    let mut build = cc::Build::new();
    configure_cpp(&mut build, target, "c++17", apple_cxx);
    build
        .include(&de265_root)
        .include(&de265_root.join("libde265"))
        .include(gen_inc)
        .define("LIBDE265_STATIC_BUILD", None)
        .define("HAVE_STDINT_H", "1")
        .define("DE265_LOG_ERROR", None)
        .files(&files);
    if target.contains("windows") {
        build.define("WIN32", None);
    } else {
        build.define("HAVE_POSIX_MEMALIGN", "1");
    }
    build.compile("negs_libde265");

    if target.contains("windows") {
        let mut cbuild = cc::Build::new();
        cbuild
            .warnings(false)
            .include(&de265_root)
            .include(&de265_root.join("extra"))
            .define("LIBDE265_STATIC_BUILD", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("WIN32", None)
            .file(de265_root.join("extra/win32cond.c"));
        cbuild.compile("negs_libde265_win32");
    }
}

fn x265_sources(x265_root: &Path, target: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_sources(&x265_root.join("source/common"), &["cpp"], &mut files);
    collect_sources(&x265_root.join("source/encoder"), &["cpp"], &mut files);
    if !target.contains("windows") {
        files.retain(|f| f.file_name().unwrap().to_string_lossy() != "winxp.cpp");
    }
    files
}

fn build_x265_variant(
    x265_root: &Path,
    gen_inc: &Path,
    target: &str,
    apple_cxx: Option<&str>,
    is_10bit: bool,
) {
    let files = x265_sources(x265_root, target);
    let mut build = cc::Build::new();
    configure_cpp(&mut build, target, "c++14", apple_cxx);
    build
        .include(x265_root.join("source"))
        .include(x265_root.join("source/common"))
        .include(x265_root.join("source/encoder"))
        .include(gen_inc)
        .define("X265_VERSION", "4.1")
        .define("HAVE_INT_TYPES_H", "1")
        .define("ENABLE_ASSEMBLY", "0")
        .define("ENABLE_HDR10_PLUS", "0")
        .define("ENABLE_SVT_HEVC", "0")
        .define("ENABLE_ALPHA", "0")
        .define("ENABLE_MULTIVIEW", "0")
        .define("ENABLE_SCC_EXT", "0")
        .define("ENABLE_LIBVMAF", "0")
        .define("X265_BUILD", "215")
        .files(&files);

    if is_10bit {
        build
            .define("HIGH_BIT_DEPTH", "1")
            .define("X265_DEPTH", "10")
            .define("EXPORT_C_API", "0")
            .define("X265_NS", "x265_10bit");
    } else {
        build
            .define("HIGH_BIT_DEPTH", "0")
            .define("X265_DEPTH", "8")
            .define("EXPORT_C_API", "1")
            .define("LINKED_10BIT", "1")
            .define("X265_NS", "x265");
    }

    if target.contains("windows") {
        build
            .define("WIN32", None)
            .define("_WIN32_WINNT", "0x0601");
    } else {
        build.define("HAVE_STRTOK_R", "1");
        if target.contains("apple") {
            build.define("MACOS", "1");
        }
    }
    if target.contains("x86_64") || target.contains("i686") {
        build.define("X265_ARCH_X86", "1");
        if target.contains("x86_64") {
            build.define("X86_64", "1");
        }
    }
    // Intentionally omit X265_ARCH_ARM64 when ENABLE_ASSEMBLY=0: x265 4.1's
    // common/cpu.cpp unconditionally includes the omitted aarch64/cpu.h and
    // checks `#ifdef ENABLE_ASSEMBLY` (true even when defined to 0), breaking
    // Android ARM64, Apple Silicon, and Linux ARM64 pure-C++ builds.

    let lib_name = if is_10bit {
        "negs_x265_10bit"
    } else {
        "negs_x265_8bit"
    };
    build.compile(lib_name);
}

fn build_libheif(root: &Path, gen_inc: &Path, target: &str, apple_cxx: Option<&str>) {
    let heif_root = root.join("libheif");
    let de265_root = root.join("libde265");
    let x265_root = root.join("x265");

    let mut files = Vec::new();
    collect_sources(&heif_root.join("libheif"), &["cc"], &mut files);
    files.retain(|f| {
        let name = f.file_name().unwrap().to_string_lossy();
        name != "heif_experimental.cc"
            && name != "plugins_unix.cc"
            && name != "plugins_windows.cc"
    });
    files.push(PathBuf::from("src/shim.cpp"));

    let mut build = cc::Build::new();
    configure_cpp(&mut build, target, "c++20", apple_cxx);
    build
        .include(&heif_root)
        .include(heif_root.join("libheif"))
        .include(heif_root.join("libheif/api"))
        .include(&de265_root)
        .include(x265_root.join("source"))
        .include(gen_inc)
        .define("LIBHEIF_STATIC_BUILD", None)
        .define("LIBDE265_STATIC_BUILD", None)
        .define("HAVE_LIBDE265", "1")
        .define("HAVE_X265", "1")
        .define("ENABLE_PLUGIN_LOADING", "0")
        .define("ENABLE_MULTITHREADING_SUPPORT", "1")
        .define("ENABLE_PARALLEL_TILE_DECODING", "1")
        .define("HAVE_BIT", "1")
        .files(&files);
    if !target.contains("windows") {
        build.define("HAVE_UNISTD_H", "1");
    } else {
        build.define("WIN32", None);
    }
    build.compile("negs_libheif");
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let vendor_root = manifest_dir.join("../../vendor");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let gen_inc = out_dir.join("include");
    let target = std::env::var("TARGET").unwrap();
    let apple_cxx = if target.contains("apple") {
        find_apple_cxx()
    } else {
        None
    };

    write_generated_headers(&gen_inc);
    // Link order matters for GNU ld on Linux/Android: callers before callees
    // (libheif -> libde265 + x265 8-bit -> x265 10-bit via LINKED_10BIT).
    build_libheif(&vendor_root, &gen_inc, &target, apple_cxx.as_deref());
    build_libde265(&vendor_root, &gen_inc, &target, apple_cxx.as_deref());
    build_x265_variant(&vendor_root.join("x265"), &gen_inc, &target, apple_cxx.as_deref(), false);
    build_x265_variant(&vendor_root.join("x265"), &gen_inc, &target, apple_cxx.as_deref(), true);

    if target.contains("linux") && !target.contains("android") {
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=m");
    } else if target.contains("android") {
        println!("cargo:rustc-link-lib=m");
    }

    println!("cargo:rerun-if-changed=src/shim.cpp");
    println!("cargo:rerun-if-changed=../../vendor/libde265");
    println!("cargo:rerun-if-changed=../../vendor/x265");
    println!("cargo:rerun-if-changed=../../vendor/libheif");
}
