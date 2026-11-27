use std::{env, path::Path};

fn join(root: &str, next: &str) -> String {
    Path::new(root)
        .join(next)
        .to_str()
        .unwrap()
        .replace("\\\\?\\", "")
        .replace("\\", "/")
        .to_string()
}

fn main() -> anyhow::Result<()> {
    println!("cargo:rerun-if-changed=cxx");
    println!("cargo:rerun-if-env-changed=LIBPLACEBO_DIR");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");

    let out_dir = env::var("OUT_DIR")?;
    let ffmpeg_dir = env::var("FFMPEG_DIR")?;
    let libplacebo_dir = env::var("LIBPLACEBO_DIR")?;

    println!(
        "cargo:rustc-link-search=native={}",
        join(&ffmpeg_dir, "./lib")
    );

    println!(
        "cargo:rustc-link-search=native={}",
        join(&libplacebo_dir, "./lib")
    );

    println!("cargo:rustc-link-lib=dylib=libplacebo");
    println!("cargo:rustc-link-lib=dylib=swresample");
    println!("cargo:rustc-link-lib=dylib=avutil");
    println!("cargo:rustc-link-lib=dylib=d3d11");
    println!("cargo:rustc-link-lib=dylib=dxgi");

    {
        cc::Build::new()
            .file("cxx/convert.cpp")
            .cpp(true)
            .warnings(false)
            .include("cxx/src")
            .include(join(&ffmpeg_dir, "./include"))
            .include(join(&libplacebo_dir, "./include"))
            .compile("placebo_convert");
    }

    {
        bindgen::Builder::default()
            .default_enum_style(bindgen::EnumVariation::Rust {
                non_exhaustive: false,
            })
            .generate_comments(true)
            .clang_arg("-fparse-all-comments")
            .prepend_enum_name(false)
            .size_t_is_usize(true)
            .header("cxx/convert.h")
            .generate()?
            .write_to_file(join(&out_dir, "./bindings.rs"))?;
    }

    Ok(())
}
