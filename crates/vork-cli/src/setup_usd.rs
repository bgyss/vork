//! The optional OpenUSD reader: `vork setup --usd` requires it; `vork setup --all`
//! installs it after GPU setup and only warns when it cannot.
use super::component_source::ComponentSource;
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use std::{
    fs,
    io::Write,
    path::{Component, Path},
    time::Duration,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `vork setup --usd`: a reader that cannot be installed fails the command.
pub(super) fn install() -> Result<()> {
    install_component(true)
}

/// `vork setup --all`, after GPU setup: a failure warns and leaves setup's exit status alone.
pub(super) fn install_for_setup() {
    if vork_render::usd_component().is_none() {
        return;
    }
    if let Err(error) = install_component(false) {
        let _ = writeln!(std::io::stderr(), "warning: OpenUSD reader not installed: {error:#}. USD import needs it; retry with `vork setup --usd`."
        );
    }
}

fn install_component(required: bool) -> Result<()> {
    let (platform, library) = vork_render::usd_component().with_context(|| {
        format!(
            "USD import is not yet available on {}",
            std::env::consts::OS
        )
    })?;
    let executable = std::env::current_exe()?.canonicalize()?;
    let runtime = executable.parent().context("find vork runtime directory")?;
    install_from(
        &runtime.join("usd").join(VERSION),
        platform,
        library,
        || ComponentSource::for_usd(runtime),
        required,
    )
}

fn install_from(
    destination: &Path,
    platform: &str,
    library: &str,
    source: impl FnOnce() -> Result<Option<ComponentSource>>,
    required: bool,
) -> Result<()> {
    let parent = destination
        .parent()
        .context("missing USD install directory")?;
    // The lock sits beside the version directory: usd/<version>.setup-lock.
    let _lock = super::setup_component::lock_install(&parent.join(format!("{VERSION}.setup")))?;
    if vork_render::validate_usd_reader(&destination.join(library)).is_ok() {
        return Ok(());
    }
    let name = format!("vork-usd-{VERSION}-{platform}.tar.gz");
    let source = source()?.with_context(|| {
        format!(
            "vork v{VERSION} is a development build and no {name} is published for it; set VORK_DOWNLOAD_BASE to a directory or URL holding SHA256SUMS and {name}"
        )
    })?;

    let base = &source.base;
    output!("OpenUSD reader source: {}", source.label);
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into();
    let sums = super::setup_component::download_checksums(&agent, base, VERSION)?;
    if !sums.lines().any(|line| {
        line.split_once(char::is_whitespace)
            .is_some_and(|(_, file)| file.trim_start().trim_start_matches('*') == name)
    }) {
        ensure!(!required, "SHA256SUMS has no checksum for {name}");
        output!("USD reader unavailable in this source for {platform}; continuing setup");
        return Ok(());
    }
    let bytes = super::setup_component::download(&agent, base, &name, 64 << 20)?;
    super::setup_component::verify(&sums, &name, &bytes)?;
    let staging = tempfile::tempdir_in(parent)?;
    let mut archive = tar::Archive::new(GzDecoder::new(bytes.as_slice()));
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        ensure!(
            path.components().all(|c| matches!(c, Component::Normal(_)))
                && (path.starts_with("lib") || path.starts_with("licenses")),
            "unexpected USD archive path {}",
            path.display()
        );
        let target = staging.path().join(&path);
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        ensure!(
            entry.header().entry_type().is_file(),
            "unexpected USD archive member {}",
            path.display()
        );
        total = total
            .checked_add(entry.size())
            .context("USD archive size overflow")?;
        ensure!(
            total <= 256 << 20,
            "USD archive exceeds installed size limit"
        );
        fs::create_dir_all(target.parent().context("invalid USD archive path")?)?;
        let mut out = fs::File::create_new(target)?;
        let written = std::io::copy(&mut entry, &mut out)?;
        ensure!(written == entry.size(), "truncated USD archive");
        out.flush()?;
    }
    for required in [
        library,
        "lib/usd/omniUsdPhysicsDeformableSchema/resources/generatedSchema.usda",
        "lib/usd/physxSchema/resources/generatedSchema.usda",
        "lib/usd/plugInfo.json",
        "lib/usd/usdPhysics/resources/generatedSchema.usda",
        "licenses/OpenUSD-LICENSE.txt",
    ] {
        ensure!(
            staging.path().join(required).is_file(),
            "USD archive missing {required}"
        );
    }
    vork_render::validate_usd_reader(&staging.path().join(library))
        .with_context(|| format!("validate release USD reader {name}"))?;
    // An earlier reader for this version can predate the native ABI in the
    // executable. Move it aside only after the replacement validates.
    let backup = tempfile::tempdir_in(parent)?;
    let old = backup.path().join("previous");
    if destination.exists() {
        fs::rename(destination, &old).context("set aside the previous USD reader")?;
    }
    if let Err(error) = fs::rename(staging.path(), destination) {
        if old.exists()
            && let Err(restore) = fs::rename(&old, destination)
        {
            let backup = backup.keep();
            anyhow::bail!(
                "install USD reader: {error}; cannot restore previous reader: {restore}; kept at {}",
                backup.display()
            );
        }
        return Err(error)
            .with_context(|| format!("install USD reader in {}", destination.display()));
    }
    output!("Installed USD reader at {}", destination.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhaustive_setup_can_continue_when_release_omits_usd() -> Result<()> {
        let release = tempfile::tempdir()?;
        let installed = tempfile::tempdir()?;
        // A release whose only advertised artifact is the CLI package.
        fs::write(
            release.path().join("SHA256SUMS"),
            "abc123  vork-linux-x64.tar.gz\n",
        )?;
        let base = url::Url::from_directory_path(release.path()).unwrap();
        let destination = installed.path().join("usd");
        install_from(
            &destination,
            "linux-x64",
            "lib/libvork_usd_reader.so",
            || {
                Ok(Some(ComponentSource {
                    base: base.to_string(),
                    label: "test mirror",
                }))
            },
            false,
        )?;
        assert!(!destination.exists());

        let error = install_from(
            &destination,
            "linux-x64",
            "lib/libvork_usd_reader.so",
            || {
                Ok(Some(ComponentSource {
                    base: base.to_string(),
                    label: "test mirror",
                }))
            },
            true,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("vork-usd-"));
        let name = format!("vork-usd-{}-linux-x64.tar.gz", env!("CARGO_PKG_VERSION"));
        fs::write(
            release.path().join("SHA256SUMS"),
            format!("abc123  {name}\n"),
        )?;
        let error = install_from(
            &destination,
            "linux-x64",
            "lib/libvork_usd_reader.so",
            || {
                Ok(Some(ComponentSource {
                    base: base.to_string(),
                    label: "test mirror",
                }))
            },
            false,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains(&name));
        Ok(())
    }

    #[test]
    fn checksum_mismatch_installs_nothing() -> Result<()> {
        let release = tempfile::tempdir()?;
        let installed = tempfile::tempdir()?;
        let name = format!("vork-usd-{VERSION}-linux-x64.tar.gz");
        fs::write(release.path().join(&name), b"not the published archive")?;
        fs::write(
            release.path().join("SHA256SUMS"),
            format!("{}  {name}\n", "0".repeat(64)),
        )?;
        let base = url::Url::from_directory_path(release.path()).unwrap();
        let destination = installed.path().join("usd");
        for required in [false, true] {
            let error = install_from(
                &destination,
                "linux-x64",
                "lib/libvork_usd_reader.so",
                || {
                    Ok(Some(ComponentSource {
                        base: base.to_string(),
                        label: "test mirror",
                    }))
                },
                required,
            )
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("SHA-256 mismatch"),
                "{error:#}"
            );
            assert!(!destination.exists());
        }
        Ok(())
    }

    #[test]
    fn unpublished_release_fails_without_a_download() {
        let installed = tempfile::tempdir().unwrap();
        let error = install_from(
            &installed.path().join("usd"),
            "linux-x64",
            "lib/libvork_usd_reader.so",
            || Ok(None),
            false,
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains(&format!("vork-usd-{VERSION}-linux-x64.tar.gz")),
            "{message}"
        );
        assert!(message.contains("VORK_DOWNLOAD_BASE"), "{message}");
    }
}
