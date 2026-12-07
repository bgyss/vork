#[path = "src/path_queue_tail.rs"]
mod path_queue_tail;
#[path = "src/object_abi.rs"]
#[allow(dead_code)]
mod object_abi;
#[path = "src/binding_abi.rs"]
#[allow(dead_code)]
mod binding_abi;
use std::{fs, path::Path};
#[path = "build_slang.rs"]
mod slang;
#[path = "build_shader_cache.rs"]
mod shader_cache;
#[path = "build_simulation.rs"]
mod simulation;
use simulation::hash_tree;
#[path = "../vork-media/build_avformat.rs"]
mod avformat;
fn build_hwdecode() {
    println!("cargo:rerun-if-changed=../vork-media/native");
    println!("cargo:rerun-if-changed=../vork-media/build_avformat.rs");
    println!("cargo:rerun-if-changed=../vork-encode/native/gpu_status.h");
    println!("cargo:rustc-check-cfg=cfg(vork_nvdecode)");
    println!("cargo:rustc-check-cfg=cfg(vork_vtdecode)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=native/hwdecode");
        let mut decoder = cc::Build::new();
        let Some(avformat) = avformat::configure(&mut decoder) else {
            println!("cargo:warning=FFmpeg headers unavailable, using portable footage reader");
            return;
        };
        decoder.include("../vork-media/native");
        // The Metal compiler receives a string with no filesystem include path.
        let shader = include_str!("native/hwdecode/nv12.metal")
            .replace("#include \"nv12.h\"", include_str!("native/hwdecode/nv12.h"));
        fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("nv12.metal"), shader).unwrap();
        decoder.file("native/hwdecode/reference.c").file("native/hwdecode/decoder.c").compile("vork_vtdecode");
        cc::Build::new().flag("-fobjc-arc").files(["native/hwdecode/metal.m", "native/hwdecode/metal_vectors.m"]).compile("vork_vtplanes");
        for framework in ["Metal", "Foundation", "CoreVideo"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rustc-cfg=vork_vtdecode");
        println!("cargo:rustc-env=VORK_NATIVE_FOOTAGE_READER=videotoolbox:{avformat}");
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") { return; }
    println!("cargo:rerun-if-changed=../vork-encode/native/nvcodec");
    let dir = "native/hwdecode";
    println!("cargo:rerun-if-changed={dir}");
    // libav structures are versioned. A build without the tested headers keeps
    // the portable reader. The shared libraries are resolved at runtime.
    let mut decoder = cc::Build::new();
    if avformat::configure(&mut decoder).is_none() { return; }
    decoder.include("../vork-media/native");
    let ptx = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("nv12.ptx");
    let result = std::process::Command::new("clang++").args([
        "-O2", "-x", "cuda", "--cuda-device-only", "-nocudainc", "-nocudalib",
        "--cuda-gpu-arch=sm_75", "-S", "native/hwdecode/nv12.cu", "-o",
    ]).arg(ptx).status();
    if !result.is_ok_and(|s| s.success()) { return; }
    decoder.file("native/hwdecode/reference.c").file("native/hwdecode/nvdec.c").compile("vork_nvdecode");
    println!("cargo:rustc-cfg=vork_nvdecode");
    println!("cargo:rustc-env=VORK_NATIVE_FOOTAGE_READER=nvdec:60");
}
/// Identity of the code that determines retained simulation state. Track
/// whole trees so a new module or include is covered immediately. Cargo
/// watches those same directories, including new files, and the build does
/// not depend on dep-info from a previous compilation.
fn simulation_identity() {
    let mut hash = blake3::Hasher::new();
    for tree in [
        "src", "../vork-slang/src",
        "../../vendor/wgpu", "../../vendor/wgpu-core", "../../vendor/wgpu-hal", "../../vendor/wgpu-types",
    ] {
        println!("cargo:rerun-if-changed={tree}");
        hash_tree(Path::new(tree), &mut hash);
    }
    let lock = fs::read_to_string("../../Cargo.lock").unwrap();
    for package in lock.split("[[package]]") {
        if package.lines().any(|line| line.starts_with("name = \"wgpu") || line == "name = \"naga\"") {
            hash.update(package.as_bytes());
        }
    }
    println!("cargo:rustc-env=VORK_SIMULATION_ID={}", hash.finalize());
}
fn main() {
    build_hwdecode();
    println!("cargo:rustc-env=VORK_BUILD_PROFILE={}", std::env::var("PROFILE").unwrap());
    // Explicit opt-in: directory layout must not change test admission.
    println!("cargo:rustc-check-cfg=cfg(vork_private_tests)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VORK_PRIVATE_TESTS");
    if std::env::var("VORK_PRIVATE_TESTS").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=vork_private_tests");
    }
    // Texture bytes depend on codecs, not unrelated rendering changes or GPU IDs.
    let mut textures = blake3::Hasher::new();
    for file in [
        "src/compressed_textures.rs",
        "src/gpu_bc7.rs",
        "src/constants.rs",
        "shaders/mip.slang",
        "shaders/bc7.slang",
        "shaders/bc7_refine.slangh",
        "../../Cargo.lock",
        "../../dist/slang.json",
    ] {
        println!("cargo:rerun-if-changed={file}");
        textures.update(&fs::read(file).unwrap());
    }
    hash_tree(Path::new("../../vendor/basisu_c_sys"), &mut textures);
    println!("cargo:rerun-if-changed=../../vendor/basisu_c_sys");
    hash_tree(Path::new("shaders/third_party/directxtex"), &mut textures);
    println!("cargo:rerun-if-changed=shaders/third_party/directxtex");
    println!(
        "cargo:rustc-env=VORK_TEXTURE_BUILD_ID={}",
        textures.finalize()
    );
    let mut hash = blake3::Hasher::new();
    // One conservative build identity covers every host generator, pipeline
    // descriptor and shader. Consumer code and Git history are not cache inputs.
    for tree in [
        "src",
        "shaders",
        "../vork-scene/src",
        "../vork-slang/src",
        "../vork-mesh/src",
        "../vork-std/src",
    ] {
        println!("cargo:rerun-if-changed={tree}");
        hash_tree(Path::new(tree), &mut hash);
    }
    let closure = std::env::var("DEP_VORK_OPENPBR_CLOSURE").unwrap();
    println!("cargo:rustc-env=VORK_CLOSURE_WGSL={closure}");
    let out = std::env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("gpu_object.rs"), object_abi::rust()).unwrap();
    let closure_dir = Path::new(&closure).parent().unwrap();
    let (slang, shader_sources) = slang::compile(Path::new(&out), closure_dir);
    // Native Slang output is portable across devices and unrelated host builds.
    // Include shader generators as well as their inputs; pipeline descriptors and
    // scene loading do not participate in this artifact's identity.
    let mut shaders = blake3::Hasher::new();
    shaders.update(slang.as_bytes());
    shaders.update(shader_sources.as_bytes());
    for tree in ["shaders", "../vork-slang/src"] {
        hash_tree(Path::new(tree), &mut shaders);
    }
    for file in [
        closure.as_str(),
        "build_slang.rs",
        "src/slang_forward.rs",
        "src/programs.rs",
        "src/forward_variant.rs",
        "src/surface_native.rs",
        "src/camera_native.rs",
        "../../libraries/std/openpbr_core.slang",
    ] {
        let bytes = fs::read(file).unwrap();
        shaders.update(&(bytes.len() as u64).to_le_bytes());
        shaders.update(&bytes);
    }
    println!("cargo:rustc-env=VORK_SHADER_ID={}", shaders.finalize());
    hash.update(slang.as_bytes());
    hash.update(shader_sources.as_bytes());
    for file in [
        closure.as_str(),
        "build.rs",
        "build_slang.rs",
        "../../libraries/std/openpbr_core.slang",
        "src/forward_variant.rs",
        "Cargo.toml",
        "../../Cargo.toml",
        "../../Cargo.lock",
        "../vork-mesh/Cargo.toml",
        "../vork-scene/Cargo.toml",
        "../vork-scene/build.rs",
        "../vork-slang/Cargo.toml",
    ] {
        println!("cargo:rerun-if-changed={file}");
        let bytes = fs::read(file).unwrap();
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    // Reflected programs and generated native code depend on these sources,
    // not the host executable's target, optimization level or GPU adapter.
    println!("cargo:rustc-env=VORK_PORTABLE_ID={}", hash.finalize());
    let portable = blake3::Hasher::new()
        .update(hash.finalize().as_bytes())
        .update(shaders.finalize().as_bytes()).finalize();
    println!("cargo:rustc-env=VORK_PORTABLE_CATALOGUE={portable}");
    for variable in ["TARGET", "OPT_LEVEL", "CARGO_ENCODED_RUSTFLAGS"] {
        println!("cargo:rerun-if-env-changed={variable}");
        let value = std::env::var(variable).unwrap_or_default();
        hash.update(&(value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    println!("cargo:rustc-env=VORK_BUILD_ID={}", hash.finalize());
    // Naga translates the validated shader-module path. A passthrough module
    // already contains the target program and does not depend on this compiler.
    let lock = fs::read_to_string("../../Cargo.lock").unwrap();
    let naga = lock.split("[[package]]").filter(|package| {
        package.lines().any(|line| line == r#"name = "naga""#)
    }).collect::<Vec<_>>();
    assert_eq!(naga.len(), 1, "identify the Naga compiler used by wgpu");
    println!("cargo:rustc-env=VORK_NAGA_COMPILER={}", blake3::hash(naga[0].trim().as_bytes()));
    simulation_identity();

    // Export proof also covers local edits to the canvas, sound and output
    // implementations. These sources are separate from renderer cache inputs.
    for tree in [
        "native/hwdecode",
        "native/curves",
        "../moda-assets/src",
        "../moda-color/src",
        "../moda-engine/src",
        "../moda-plain-text/src",
        "../moda-scene/src",
        "../moda-shaders/src",
        "../moda-shaders/wgsl",
        "../moda-text/src",
        "../moda-text-draw/src",
        "../vork-audio/src",
        "../vork-encode/native",
        "../vork-encode/src",
        "../vork-media/src",
        "../vork-media/native",
        "../vork-splat/src",
        "../vork-time/src",
    ] {
        println!("cargo:rerun-if-changed={tree}");
        hash_tree(Path::new(tree), &mut hash);
    }
    println!("cargo:rustc-env=VORK_EXPORT_BUILD_ID={}", hash.finalize());
    // Solver includes and callback adapters can be supplied to Slang from the
    // executable, without a filesystem observation in the program receipt.
    for tree in ["../../libraries/sim", "../vork-take/src"] {
        println!("cargo:rerun-if-changed={tree}");
        hash_tree(Path::new(tree), &mut hash);
    }
    println!("cargo:rustc-env=VORK_REPLAY_BUILD_ID={}", hash.finalize());
}
