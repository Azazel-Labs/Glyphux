//! Compiles the core of msdfgen (C++) when `MSDFGEN_DIR` names a checkout of it. Without it the
//! bench still runs, against the Rust crates only.
use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_msdfgen)");
    println!("cargo::rerun-if-env-changed=MSDFGEN_DIR");
    println!("cargo::rerun-if-changed=cpp/shim.cpp");
    let Ok(dir) = std::env::var("MSDFGEN_DIR") else {
        return;
    };
    let core = Path::new(&dir).join("core");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .warnings(false)
        .define("MSDFGEN_PUBLIC", "")
        .define("MSDFGEN_USE_CPP11", None)
        .define("NDEBUG", None)
        .include(&dir)
        .file("cpp/shim.cpp");
    for entry in std::fs::read_dir(&core).unwrap_or_else(|e| panic!("{}: {e}", core.display())) {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "cpp") {
            build.file(path);
        }
    }
    build.compile("msdfgen_core");
    println!("cargo::rustc-cfg=has_msdfgen");
}
