use std::process::{Command, Stdio};

fn stdout_test_command(root: &std::path::Path) -> impl Fn(&[&str]) -> Command {
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_vork"));
    let executable = root.join(source.file_name().unwrap());
    if std::fs::hard_link(source, &executable).is_err() {
        std::fs::copy(source, &executable).unwrap();
    }
    // Carry a native helper that passes setup's installed-converter protocol probe.
    let helper = vork_render::vdb_helper_path(&executable);
    let licenses = helper.with_file_name("licenses");
    std::fs::create_dir_all(&licenses).unwrap();
    let probe = root.join("converter_fixture.rs");
    std::fs::write(&probe, r#"fn main() {
        assert_eq!(std::env::args().nth(1).as_deref(), Some("--version"));
        println!("vork-vdb 1");
    }"#).unwrap();
    let compiler = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(compiler).arg(&probe).arg("-o").arg(&helper).output().unwrap();
    assert!(output.status.success(), "compile converter fixture: {output:?}");
    let digest = <sha2::Sha256 as sha2::Digest>::digest(std::fs::read(&helper).unwrap());
    std::fs::write(helper.with_file_name("helper.sha256"), format!("{digest:x}\n")).unwrap();
    std::fs::write(licenses.join("test-LICENSE.txt"), b"fixture notice").unwrap();
    std::fs::write(
        helper.with_file_name("dependencies.json"),
        br#"{"components":[{"notices":["test-LICENSE.txt"]}]}"#,
    ).unwrap();

    let download_base = url::Url::from_directory_path(root.join("no-downloads")).unwrap();
    move |args| {
        let mut command = Command::new(&executable);
        command.args(args)
            .env("VORK_NO_UPDATE_NOTIFIER", "1")
            .env("VORK_DOWNLOAD_BASE", download_base.as_str());
        command
    }
}

#[test]
fn closed_consumers_terminate_successfully_without_panics() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("project");
    let project = root.to_str().unwrap();
    let command = stdout_test_command(fixture.path());
    for args in [vec!["std", "rounded_box", "{}"], vec!["help", "programs", "--all"],
        vec!["init", project], vec!["setup"], vec!["--help"], vec!["--version"]] {
        let mut child = command(&args)
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn real_stdout_errors_are_filesystem_failures() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("project");
    let command = stdout_test_command(fixture.path());
    for args in [vec!["std", "rounded_box", "{}"], vec!["help"],
        vec!["init", root.to_str().unwrap()], vec!["setup"], vec!["--help"], vec!["--version"]] {
        let output = command(&args)
            .stdout(std::fs::File::options().write(true).open("/dev/full").unwrap()).output().unwrap();
        assert_eq!(output.status.code(), Some(5), "{args:?}: {output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"), "{output:?}");
    }
}

#[test]
fn consumer_can_close_after_reading_a_prefix() {
    use std::io::Read;
    let mut child = Command::new(env!("CARGO_BIN_EXE_vork")).args(["std", "rounded_box", "{}"])
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_exact(&mut [0u8; 1]).unwrap();
    drop(stdout);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn gpu_status_output_uses_the_same_stdout_policy() {
    if std::env::var("VORK_GPU_TESTS").as_deref() != Ok("1") {
        eprintln!("SKIP GPU stdout test: set VORK_GPU_TESTS=1 on a supported GPU");
        return;
    }
    use std::io::{BufRead, BufReader};
    let mut setup = Command::new(env!("CARGO_BIN_EXE_vork")).arg("setup")
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut headers = BufReader::new(setup.stdout.take().unwrap());
    // Setup may report converter status before the CLI version, OS and FFmpeg.
    let mut line = String::new();
    loop {
        assert!(headers.read_line(&mut line).unwrap() > 0);
        if line.starts_with("FFmpeg version:") { break; }
        line.clear();
    }
    drop(headers);
    let output = setup.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"), "{output:?}");

    let root = std::env::temp_dir().join(format!("vork-gpu-stdout-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let scene = root.join("scene.json");
    std::fs::write(&scene, r#"{"version":2,"nodes":[{"type":"camera"}],"render":{"resolution":[1,1]}}"#).unwrap();
    for full in [false, true] {
        if full && !cfg!(target_os = "linux") { continue; }
        let stdout = if full { Stdio::from(std::fs::File::options().write(true).open("/dev/full").unwrap()) }
            else { Stdio::piped() };
        let mut child = Command::new(env!("CARGO_BIN_EXE_vork")).arg("render").arg(&scene)
            .args(["--profile", "std/draft", "--set", "denoise=false", "--set", "samples=1", "--out"])
            .arg(root.join("frame.png")).stdout(stdout).stderr(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(if full {5} else {0}), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"), "{output:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}
