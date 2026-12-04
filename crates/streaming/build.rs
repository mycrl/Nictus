use std::{env, fs, path::Path};

use anyhow::{Context, Result, bail};

const WEBRTC_DEFINES: &[(&str, Option<&str>)] = &[
    ("_CONSOLE", None),
    ("USE_AURA", Some("1")),
    ("_HAS_EXCEPTIONS", Some("0")),
    ("__STD_C", None),
    ("_CRT_RAND_S", None),
    ("_CRT_SECURE_NO_DEPRECATE", None),
    ("_SCL_SECURE_NO_DEPRECATE", None),
    ("_ATL_NO_OPENGL", None),
    ("_WINDOWS", None),
    ("CERT_CHAIN_PARA_HAS_EXTRA_FIELDS", None),
    ("PSAPI_VERSION", Some("2")),
    ("WIN32", None),
    ("_SECURE_ATL", None),
    ("__WRL_NO_DEFAULT_LIB__", None),
    ("WINAPI_FAMILY", Some("WINAPI_FAMILY_DESKTOP_APP")),
    ("WIN10", Some("_WIN32_WINNT_WIN10")),
    ("WIN32_LEAN_AND_MEAN", None),
    ("NOMINMAX", None),
    ("_UNICODE", None),
    ("UNICODE", None),
    ("NTDDI_VERSION", Some("NTDDI_WIN10_RS2")),
    ("_WIN32_WINNT", Some("0x0A00")),
    ("WINVER", Some("0x0A00")),
    ("NVALGRIND", None),
    ("WEBRTC_ENABLE_PROTOBUF", Some("1")),
    ("WEBRTC_INCLUDE_INTERNAL_AUDIO_DEVICE", None),
    ("RTC_ENABLE_VP9", None),
    ("RTC_ENABLE_H265", None),
    ("WEBRTC_HAVE_SCTP", None),
    ("WEBRTC_LIBRARY_IMPL", None),
    ("WEBRTC_NON_STATIC_TRACE_EVENT_HANDLERS", Some("0")),
    ("WEBRTC_WIN", None),
    ("ABSL_ALLOCATOR_NOTHROW", Some("1")),
    ("_HAS_ITERATOR_DEBUGGING", Some("0")),
];

fn main() -> Result<()> {
    println!("cargo:rerun-if-changed=./cxx/");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=WEBRTC_DIR");

    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        bail!("the streaming C++ build currently supports Windows only");
    }

    let out_dir = env::var("OUT_DIR")?;
    let ffmpeg_dir = env::var("FFMPEG_DIR").context("FFMPEG_DIR is not set")?;
    let webrtc_src = env::var("WEBRTC_DIR").context("WEBRTC_DIR is not set")?;
    let config = "Release";
    let webrtc_out = Path::new(&webrtc_src).join("out").join(config);
    let webrtc_lib = webrtc_out.join("obj").join("webrtc.lib");

    if !webrtc_lib.is_file() {
        bail!(
            "WebRTC static library is missing at {}; run `node build.js setup`",
            webrtc_lib.display()
        );
    }

    compile_sources(&ffmpeg_dir, &webrtc_src, config)?;
    emit_links(&ffmpeg_dir, &webrtc_out);
    generate_bindings(&out_dir)?;

    Ok(())
}

fn compile_sources(ffmpeg_dir: &str, webrtc_src: &str, config: &str) -> Result<()> {
    let mut sources = fs::read_dir("./cxx")?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cpp"))
        .collect::<Vec<_>>();

    sources.sort();
    if sources.is_empty() {
        bail!("no streaming C++ sources were found");
    }

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .warnings(false)
        .static_crt(true)
        .define("LIBRTC_STATIC", None)
        .define(if config == "Debug" { "DEBUG" } else { "NDEBUG" }, None)
        .define(
            "DYNAMIC_ANNOTATIONS_ENABLED",
            if config == "Debug" {
                Some("1")
            } else {
                Some("0")
            },
        )
        .include("./cxx")
        .include(
            Path::new(webrtc_src)
                .join("third_party")
                .join("libyuv")
                .join("include"),
        )
        .include(Path::new(webrtc_src).join("third_party").join("abseil-cpp"))
        .include(webrtc_src)
        .include(Path::new(webrtc_src).join("out").join(config).join("gen"))
        .include(Path::new(ffmpeg_dir).join("include"))
        .flag("/utf-8")
        .flag("/bigobj")
        .flag("/EHsc");

    for (name, value) in WEBRTC_DEFINES {
        build.define(name, *value);
    }

    for source in sources {
        build.file(source);
    }

    build.compile("nictus_streaming_cxx");
    Ok(())
}

fn emit_links(ffmpeg_dir: &str, webrtc_out: &Path) {
    println!(
        "cargo:rustc-link-search=native={}",
        webrtc_out.join("obj").display()
    );

    println!(
        "cargo:rustc-link-search=native={}",
        Path::new(ffmpeg_dir).join("lib").display()
    );

    println!("cargo:rustc-link-lib=static=webrtc");
    println!("cargo:rustc-link-lib=dylib=avcodec");
    println!("cargo:rustc-link-lib=dylib=avutil");

    for library in [
        "d3d11",
        "dxgi",
        "winmm",
        "secur32",
        "msdmo",
        "dmoguids",
        "wmcodecdspuuid",
        "iphlpapi",
        "dbghelp",
    ] {
        println!("cargo:rustc-link-lib=dylib={library}");
    }
}

fn generate_bindings(out_dir: &str) -> Result<()> {
    bindgen::Builder::default()
        .default_enum_style(bindgen::EnumVariation::Rust {
            non_exhaustive: false,
        })
        .generate_comments(true)
        .clang_arg("-DLIBRTC_STATIC")
        .clang_arg("-fparse-all-comments")
        .prepend_enum_name(false)
        .size_t_is_usize(true)
        .header("./cxx/rtc.h")
        .generate()?
        .write_to_file(Path::new(out_dir).join("bindings.rs"))?;

    Ok(())
}
