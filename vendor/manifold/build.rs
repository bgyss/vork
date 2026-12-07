use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-changed=provenance.cpp");
    let mut build = cc::Build::new();
    build
        .file("provenance.cpp")
        .cpp(true)
        .std("c++17")
        .warnings(false)
        .include("native/include")
        .include("native/bindings/c/include")
        .define("MANIFOLD_PAR", "-1")
        .define("MANIFOLD_CROSS_SECTION", None);
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        build
            .define("NOMINMAX", None)
            .flag("/EHsc")
            .flag("/fp:precise")
            .flag("/bigobj");
    } else {
        build.flag("-ffp-contract=off");
    }
    for dir in [
        "native/src",
        "native/src/cross_section",
        "native/bindings/c",
    ] {
        let mut sources = fs::read_dir(Path::new(dir))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "cpp"))
            .collect::<Vec<_>>();
        sources.sort();
        build.files(sources);
    }
    build.compile("manifoldc");
}
