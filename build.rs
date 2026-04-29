use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let lkl_dir = manifest_dir.join("lkleral");
    let include_dir = lkl_dir.join("include");

    println!("cargo:rerun-if-changed=src/lkl_shim.c");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-search=native={}", lkl_dir.display());
    println!("cargo:rustc-link-lib=dylib=lkl");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lkl_dir.display());

    cc::Build::new()
        .file(manifest_dir.join("src/lkl_shim.c"))
        .include(include_dir)
        .warnings(false)
        .compile("keral_lkl_shim");
}
