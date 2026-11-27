use std::env;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_libghostty_vt)");
    println!("cargo::rerun-if-env-changed=GHOSTTY_VT_LIB_DIR");
    println!("cargo::rerun-if-changed=vendor/ghostty-vt");

    if let Some(lib_dir) = find_libghostty_vt_dir() {
        println!("cargo::rustc-link-search=native={}", lib_dir.display());
        println!("cargo::rustc-link-lib=static=ghostty-vt");
        println!("cargo::rustc-cfg=has_libghostty_vt");
    }
}

fn find_libghostty_vt_dir() -> Option<PathBuf> {
    if let Ok(custom) = env::var("GHOSTTY_VT_LIB_DIR") {
        let path = PathBuf::from(custom);
        if has_static_archive(&path) {
            return Some(path);
        }
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
    let candidates = [
        manifest_dir.join("vendor/ghostty-vt/ghostty-vt.xcframework/macos-arm64_x86_64"),
        manifest_dir.join("vendor/ghostty-vt/ghostty-vt.xcframework/macos-arm64"),
        manifest_dir.join("vendor/ghostty-vt/lib"),
        PathBuf::from("/opt/homebrew/lib"),
        PathBuf::from("/usr/local/lib"),
    ];

    candidates.into_iter().find(|dir| has_static_archive(dir))
}

fn has_static_archive(dir: &Path) -> bool {
    dir.join("libghostty-vt.a").is_file()
}
