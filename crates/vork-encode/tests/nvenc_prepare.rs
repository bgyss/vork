// Exercise native preparation with an injected loader and no NVIDIA driver.
#[cfg(target_os = "linux")]
#[test]
fn native_prepare_reports_each_failure_at_its_source() {
    use std::process::Command;

    let scratch = tempfile::tempdir().unwrap();
    let executable = scratch.path().join("nvenc-prepare");
    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let compiled = Command::new(compiler)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "tests/nvenc_prepare.c",
            "native/nvenc.c",
            "-Wl,--wrap=calloc,--wrap=dlopen,--wrap=dlclose,--wrap=dlerror,--wrap=dlsym",
            "-ldl",
            "-o",
        ])
        .arg(&executable)
        .status()
        .unwrap();
    assert!(compiled.success());
    assert!(Command::new(executable).status().unwrap().success());
}
