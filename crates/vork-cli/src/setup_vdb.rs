use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const LIMIT: u64 = 64 * 1024 * 1024;
const HELPER_DIGEST: &str = "helper.sha256";

fn download(agent: &ureq::Agent, base: &str, name: &str, limit: u64) -> Result<Vec<u8>> {
    let url = format!("{}/{name}", base.trim_end_matches('/'));
    if url.starts_with("file:") {
        let path = url::Url::parse(&url)?
            .to_file_path()
            .map_err(|()| anyhow::anyhow!("invalid local release URL {url}"))?;
        let file = fs::File::open(path).with_context(|| format!("open {url}"))?;
        return read_download(file, &url, name, limit);
    }
    let mut response = agent
        .get(&url)
        .call()
        .with_context(|| format!("download {url}"))?;
    read_download(response.body_mut().as_reader(), &url, name, limit)
}

fn read_download(reader: impl Read, url: &str, name: &str, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {url}"))?;
    ensure!(
        bytes.len() as u64 <= limit,
        "{name} exceeds its download size limit"
    );
    Ok(bytes)
}

fn valid_notice(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name.contains('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn verify(sums: &str, name: &str, bytes: &[u8]) -> Result<()> {
    let mut matches = sums.lines().filter_map(|line| {
        let (digest, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then_some(digest)
    });
    let expected = matches
        .next()
        .with_context(|| format!("release has no checksum for {name}"))?;
    ensure!(matches.next().is_none(), "duplicate checksum for {name}");
    ensure!(
        format!("{:x}", Sha256::digest(bytes)).eq_ignore_ascii_case(expected),
        "SHA-256 mismatch for {name}"
    );
    Ok(())
}

fn extract(bytes: &[u8], stage: &Path, executable: &str) -> Result<()> {
    let mut archive = tar::Archive::new(GzDecoder::new(bytes));
    let mut expanded = 0;
    fs::create_dir(stage.join("licenses"))?;
    for record in archive.entries()? {
        let mut record = record?;
        let path = record.path()?;
        let name = path
            .to_str()
            .context("invalid converter archive filename")?;
        ensure!(
            record.header().entry_type().is_file(),
            "unexpected converter archive entry {name}"
        );
        if let Some(license) = name.strip_prefix("licenses/") {
            ensure!(
                valid_notice(license),
                "invalid converter licence filename {name}"
            );
        } else {
            ensure!(
                name == executable || name == "dependencies.json",
                "unexpected converter archive entry {name}"
            );
        }
        expanded += record.size().min(LIMIT + 1);
        ensure!(
            expanded <= LIMIT,
            "converter archive exceeds its installed size limit"
        );
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(stage.join(name))?;
        let actual = io::copy(&mut record, &mut file)?;
        ensure!(actual == record.size(), "truncated converter archive entry");
    }
    ensure!(
        payload_complete(&stage.join(executable)),
        "converter archive must include the helper, licence manifest and declared notices"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(stage.join(executable), fs::Permissions::from_mode(0o755))?;
    }
    let helper = stage.join(executable);
    let digest = helper_digest(&helper)?;
    check_launch(&helper)?;
    fs::write(stage.join(HELPER_DIGEST), digest)?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct Manifest {
    components: Vec<Component>,
}

#[derive(serde::Deserialize)]
struct Component {
    notices: Vec<String>,
}

fn helper_digest(helper: &Path) -> Result<String> {
    let mut file = fs::File::open(helper)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && (1..=LIMIT).contains(&metadata.len()),
        "invalid OpenVDB converter size"
    );
    let mut digest = Sha256::new();
    let size = io::copy(&mut (&mut file).take(LIMIT + 1), &mut digest)?;
    ensure!(size == metadata.len(), "OpenVDB converter size changed");
    Ok(format!("{:x}\n", digest.finalize()))
}

fn check_launch(helper: &Path) -> Result<()> {
    let output = std::process::Command::new(helper)
        .arg("--version")
        .output()
        .with_context(|| format!("run {}", helper.display()))?;
    ensure!(
        output.status.success()
            && matches!(output.stdout.as_slice(), b"vork-vdb 1\n" | b"vork-vdb 1\r\n"),
        "OpenVDB converter at {} failed the version check ({}). stdout: {:?}, stderr: {:?}",
        helper.display(),
        output.status,
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

fn installed(helper: &Path) -> bool {
    payload_complete(helper)
        && fs::read_to_string(helper.with_file_name(HELPER_DIGEST))
            .ok()
            .zip(helper_digest(helper).ok())
            .is_some_and(|(expected, actual)| expected == actual)
        && check_launch(helper).is_ok()
}

fn payload_complete(helper: &Path) -> bool {
    if !helper.is_file() {
        return false;
    }
    let Ok(json) = fs::read_to_string(helper.with_file_name("dependencies.json")) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<Manifest>(&json) else {
        return false;
    };
    let licenses = helper.with_file_name("licenses");
    let mut notices = manifest
        .components
        .iter()
        .flat_map(|component| &component.notices)
        .peekable();
    notices.peek().is_some()
        && notices.all(|notice| valid_notice(notice) && licenses.join(notice).is_file())
}

fn release_base() -> String {
    if let Ok(base) = std::env::var("VORK_DOWNLOAD_BASE")
        && !base.is_empty()
    {
        return base;
    }
    let repo = std::env::var("VORK_REPO")
        .ok()
        .filter(|repo| !repo.is_empty())
        .unwrap_or_else(|| "voyager-so/vork".into());
    format!("https://github.com/{repo}/releases/download/v{VERSION}")
}

pub fn install_for_setup() -> Result<()> {
    if vork_render::vdb_development_build() {
        return Ok(());
    }
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            eprintln!("warning: OpenVDB converter setup failed: locate vork executable: {error}");
            return Ok(());
        }
    };
    let helper = vork_render::vdb_helper_path(&executable);
    if installed(&helper) {
        return Ok(());
    }
    let error_path = vork_render::vdb_setup_error_path(&executable);

    let lock = match lock_install(&error_path) {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("warning: OpenVDB converter setup failed: {error:#}");
            return Ok(());
        }
    };
    if !installed(&helper) {
        match install(&helper, &release_base()) {
            Ok(()) => {
                let _ = fs::remove_file(error_path);
                output!("Installed OpenVDB converter at {}", helper.display());
            }
            Err(error) => {
                let cause = format!("{error:#}");
                let recording = record_failure(&error_path, &cause);
                let detail = recording.err().map_or_else(String::new, |error| {
                    format!(" (could not save the cause: {error:#})")
                });
                eprintln!("warning: OpenVDB converter setup failed: {cause}{detail}");
            }
        }
    }
    drop(lock);
    Ok(())
}

fn lock_install(error_path: &Path) -> Result<fs::File> {
    let parent = error_path
        .parent()
        .context("find vork component directory")?;
    fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    // Keep the lock file in place so concurrent setup processes share it.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(error_path.with_extension("setup-lock"))
        .context("open converter setup lock")?;
    lock.lock().context("lock converter installation")?;
    Ok(lock)
}

fn record_failure(path: &Path, cause: &str) -> Result<()> {
    let directory = path.parent().context("find vork component directory")?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(cause.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

fn install(helper: &Path, base: &str) -> Result<()> {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("macos", "aarch64") => "darwin-arm64",
        ("windows", "x86_64") => "windows-x64",
        (os, arch) => bail!("OpenVDB setup is unavailable on {os} {arch}"),
    };
    let destination = helper
        .parent()
        .context("find converter installation directory")?;
    let parent = destination
        .parent()
        .context("find vork component directory")?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let name = format!("vork-vdb-{VERSION}-{platform}.tar.gz");
    let sums = download(&agent, base, "SHA256SUMS", 1024 * 1024)?;
    let bytes = download(&agent, base, &name, LIMIT)?;
    verify(std::str::from_utf8(&sums)?, &name, &bytes)?;

    let staging = tempfile::tempdir_in(parent)?;
    let tree = staging.path().join("tree");
    fs::create_dir(&tree)?;
    extract(
        &bytes,
        &tree,
        helper
            .file_name()
            .and_then(|name| name.to_str())
            .context("converter filename")?,
    )?;
    let previous = staging.path().join("previous");
    let replaced = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            ensure!(
                metadata.is_dir(),
                "expected a converter directory at {}",
                destination.display()
            );
            // Only retire a tree with the converter's expected file layout.
            for entry in fs::read_dir(destination)? {
                let entry = entry?;
                let expected =
                    fs::symlink_metadata(tree.join(entry.file_name())).with_context(|| {
                        format!(
                            "unexpected file in converter directory: {}",
                            entry.path().display()
                        )
                    })?;
                let kind = entry.file_type()?;
                ensure!(
                    kind == expected.file_type(),
                    "unexpected file type at {}",
                    entry.path().display()
                );
                if kind.is_dir() {
                    for notice in fs::read_dir(entry.path())? {
                        let notice = notice?;
                        ensure!(
                            notice.file_type()?.is_file()
                                && tree.join("licenses").join(notice.file_name()).is_file(),
                            "unexpected file in converter directory: {}",
                            notice.path().display()
                        );
                    }
                }
            }
            fs::rename(destination, &previous).with_context(|| {
                format!(
                    "move aside incomplete converter at {}",
                    destination.display()
                )
            })?;
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(error).with_context(|| format!("inspect {}", destination.display()));
        }
    };
    if let Err(error) = fs::rename(&tree, destination) {
        if replaced && let Err(restore) = fs::rename(&previous, destination) {
            let saved = staging.keep().join("previous");
            bail!(
                "install converter at {}: {error}; restore failed: {restore}; previous files are at {}",
                destination.display(),
                saved.display()
            );
        }
        return Err(error)
            .with_context(|| format!("install converter at {}", destination.display()));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reinstall_repairs_damaged_helpers_with_intact_notices() -> Result<()> {
        let work = tempfile::tempdir()?;
        let source = work.path().join("release");
        fs::create_dir(&source)?;
        let archive = format!("vork-vdb-{VERSION}-linux-x64.tar.gz");
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(encoder);
        for (name, bytes) in [
            (
                "vork-vdb",
                b"#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho 'vork-vdb 1'\n# witness\n"
                    .as_slice(),
            ),
            (
                "dependencies.json",
                br#"{"components":[{"notices":["openvdb-LICENSE"]}]}"#.as_slice(),
            ),
            ("licenses/openvdb-LICENSE", b"notice".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, bytes)?;
        }
        let bytes = tar.into_inner()?.finish()?;
        fs::write(source.join(&archive), &bytes)?;
        fs::write(
            source.join("SHA256SUMS"),
            format!("{:x}  {archive}\n", Sha256::digest(&bytes)),
        )?;
        let base = url::Url::from_directory_path(&source).unwrap();
        let helper = work.path().join("installed/vork-vdb");
        install(&helper, base.as_str())?;
        assert!(installed(&helper));

        fs::write(&helper, [])?;
        assert!(!installed(&helper));
        install(&helper, base.as_str())?;
        assert!(installed(&helper));

        // Preserve the size and runnable program while changing its digest.
        let mut altered = fs::read(&helper)?;
        let last_comment_byte = altered.len() - 2;
        altered[last_comment_byte] = b'X';
        fs::write(&helper, altered)?;
        check_launch(&helper)?;
        assert!(!installed(&helper));
        install(&helper, base.as_str())?;
        assert!(installed(&helper));

        fs::set_permissions(&helper, fs::Permissions::from_mode(0o644))?;
        assert!(!installed(&helper));
        install(&helper, base.as_str())?;
        assert!(installed(&helper));
        Ok(())
    }
}
