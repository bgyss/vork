use std::io::Write as _;
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::Path,
    time::Duration,
};
use vork_render::disk_cache::{
    SeedAsset, disk_cache_enabled, downloaded_seed_files, pipeline_seed_asset,
    publish_downloaded_seed_pair,
};

#[cfg(target_os = "linux")]
use std::{os::unix::fs::MetadataExt, path::PathBuf};

/// Reuse admission for the same install, GPU selection, and set of seed files.
/// Managed seed downloads and native donor pairs are installed atomically.
/// Track those inputs so an unrelated cache publication leaves admission valid.
#[cfg(target_os = "linux")]
pub(crate) struct ProbeMemo {
    path: PathBuf,
    binary: PathBuf,
    root: PathBuf,
}

#[cfg(target_os = "linux")]
impl ProbeMemo {
    pub(crate) fn new(binary: &Path, gpu: Option<vork_render::GpuSelection>,
        memory: Option<std::num::NonZeroU32>) -> Option<Self>
    {
        if !disk_cache_enabled() { return None; }
        let root = vork_render::disk_cache::cache_root();
        let dir = root.join("pipeline-seed-probes");
        fs::create_dir_all(&dir).ok()?;
        let mut hash = Sha256::new();
        hash.update(binary.as_os_str().as_encoded_bytes());
        hash.update(format!("{gpu:?}/{memory:?}").as_bytes());
        let path = dir.join(format!("{:x}", hash.finalize()));
        Some(Self { path, binary: binary.into(), root })
    }

    fn stamp(&self) -> Option<[u8; 32]> {
        let mut hash = Sha256::new();
        for identity in ["/proc/sys/kernel/random/boot_id", "/proc/driver/nvidia/version"] {
            hash.update(&fs::read(identity).ok()?);
        }
        for name in ["VORK_GPU", "NVIDIA_VISIBLE_DEVICES", "CUDA_VISIBLE_DEVICES", "DRI_PRIME",
            "DISPLAY", "WAYLAND_DISPLAY", "WGPU_BACKEND", "LD_LIBRARY_PATH", "LD_PRELOAD",
            "VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES",
            "VK_LOADER_DRIVERS_SELECT", "VK_LOADER_DRIVERS_DISABLE",
            "VK_INSTANCE_LAYERS", "VK_LAYER_PATH", "VK_ADD_LAYER_PATH",
            "VK_LOADER_LAYERS_ENABLE", "VK_LOADER_LAYERS_DISABLE", "VK_LOADER_LAYERS_ALLOW",
        ] {
            if let Some(value) = std::env::var_os(name) {
                hash.update(name.as_bytes());
                hash.update(b"=");
                hash.update(value.as_encoded_bytes());
                hash.update(b"\0");
            }
        }
        self.stamp_files(&mut hash)?;
        Some(hash.finalize().into())
    }

    fn stamp_files(&self, hash: &mut Sha256) -> Option<()> {
        let shaders = self.binary.parent()?.join("shaders");
        let mut stamp_file = |path: &Path, include_activity: bool| -> Option<()> {
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update(b"\0");
            match fs::metadata(path) {
                Ok(meta) => {
                    for n in [meta.dev(), meta.ino()] {
                        hash.update(n.to_le_bytes());
                    }
                    if include_activity {
                        for n in [meta.size(), meta.ctime() as u64, meta.ctime_nsec() as u64] {
                            hash.update(n.to_le_bytes());
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => { hash.update(b"missing"); }
                Err(_) => return None,
            }
            Some(())
        };
        for path in [&self.binary, &shaders.join("pipeline-seed-index.json"), &shaders.join("pipeline-seeds"),
            &self.root.join("pipeline-seeds"), Path::new("/proc/driver/nvidia/gpus"),
            Path::new("/dev/nvidiactl"), Path::new("/dev/dri"), Path::new("/etc/vulkan/icd.d"),
            Path::new("/usr/share/vulkan/icd.d"),
        ] {
            stamp_file(path, true)?;
        }
        let installed = fs::read_dir(shaders.join("pipeline-seeds"));
        if let Ok(entries) = installed {
            let mut seeds = Vec::new();
            for entry in entries {
                let path = entry.ok()?.path();
                if path.extension().is_some_and(|ext| ext == "vorkseed") {
                    seeds.push(path);
                }
            }
            seeds.sort_unstable();
            for seed in seeds {
                // metadata follows the links used by shared render generations.
                stamp_file(&seed, true)?;
            }
        } else if installed.is_err_and(|error| error.kind() != io::ErrorKind::NotFound) {
            return None;
        }

        // Local donor records survive the package seed. Watch their exact
        // entries and native pairs. Ordinary portable and segment writes
        // do not change admission, and reading an entry touches its time.
        stamp_file(&self.root, false)?;
        let mut donors = Vec::new();
        for entry in fs::read_dir(&self.root).ok()? {
            let name = entry.ok()?.file_name();
            if name.to_str().is_some_and(|name| name.ends_with(".pipeline-v3.donor.entry")) {
                donors.push(name);
            }
        }
        donors.sort_unstable();
        for name in donors {
            let name = name.to_str()?;
            let prefix = name.strip_suffix(".pipeline-v3.donor.entry")?;
            stamp_file(&self.root.join(name), false)?;
            stamp_file(&self.root.join(format!("{prefix}.pipeline-v3.entry")), false)?;
            stamp_file(&self.root.join(format!("{prefix}.pipeline-keys-v3.entry")), false)?;
        }

        for variable in ["VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES"] {
            if let Some(paths) = std::env::var_os(variable) {
                for path in std::env::split_paths(&paths) {
                    stamp_file(&path, true)?;
                }
            }
        }
        Some(())
    }

    /// An unsuccessful probe operation is transient. Only driver admission
    /// and a definite absence are reusable. Serialize the first probe so
    /// simultaneous renders share one decision.
    pub(crate) fn admit(&self, mut run: impl FnMut() -> Option<bool>) -> Option<bool> {
        let read = |stamp: [u8; 32]| {
            let data = fs::read(&self.path).ok()?;
            let (key, decision) = data.split_first_chunk::<32>()?;
            if key != &stamp { return None; }
            match decision {
                [0] => Some(false),
                [1] => Some(true),
                _ => None,
            }
        };
        if let Some(admitted) = self.stamp().and_then(read) {
            return Some(admitted);
        }
        let lock = fs::OpenOptions::new().create(true).truncate(false).write(true)
            .open(self.path.with_extension("lock")).ok();
        let Some(lock) = lock.filter(|lock| lock.lock().is_ok()) else { return run(); };
        let stamp = self.stamp();
        if let Some(admitted) = stamp.and_then(read) { return Some(admitted); }
        let admitted = run()?;
        if let Some(stamp) = stamp && self.stamp() == Some(stamp) {
            let _ = (|| -> io::Result<()> {
                use std::io::Write;
                let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
                file.write_all(&stamp)?;
                file.write_all(&[u8::from(admitted)])?;
                file.persist(&self.path)?;
                Ok(())
            })();
        }
        drop(lock);
        Some(admitted)
    }
}

const CACHE_KIND: &str = if cfg!(target_os = "macos") { "Metal" } else { "NVIDIA" };

const SEED_DOWNLOAD_LIMIT: u64 =
    match u64::from_str_radix(include_str!("../seed-download-limit").trim_ascii_end(), 10) {
        Ok(limit) => limit,
        Err(_) => panic!("invalid seed download size limit"),
    };

fn visit_archive(
    bytes: &[u8],
    key: &str,
    mut visit: impl FnMut(&Path, &mut dyn Read, u64) -> io::Result<()>,
) -> io::Result<()> {
    let mut expected = BTreeSet::from(downloaded_seed_files(Path::new(""), key));
    for entry in tar::Archive::new(GzDecoder::new(bytes)).entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !entry.header().entry_type().is_file() || !expected.remove(&path) {
            return Err(io::Error::other("invalid cache archive member"));
        }
        let size = entry.size();
        visit(&path, &mut entry, size)?;
    }
    let general_only = cfg!(target_os = "macos")
        && expected == BTreeSet::from([downloaded_seed_files(Path::new(""), key)[1].clone()]);
    if !expected.is_empty() && !general_only {
        return Err(io::Error::other("incomplete cache archive"));
    }
    Ok(())
}

fn install(bytes: &[u8], digest: &str, key: &str, dir: &Path) -> Result<bool> {
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == digest,
        "cache SHA-256 mismatch"
    );
    let mut expanded = 0u64;
    visit_archive(bytes, key, |_, _, size| {
        expanded = expanded
            .checked_add(size)
            .ok_or_else(|| io::Error::other("cache archive size overflow"))?;
        Ok(())
    })?;
    let mut installed = false;
    ensure!(
        publish_downloaded_seed_pair(dir, key, expanded, |stage| {
            visit_archive(bytes, key, |path, entry, size| {
                let mut file = fs::File::create_new(stage.join(path))?;
                if io::copy(entry, &mut file)? != size {
                    return Err(io::Error::other("truncated cache archive member"));
                }
                Ok(())
            })?;
            if cfg!(target_os = "macos") && !downloaded_seed_files(stage, key)[1].is_file() {
                fs::File::create_new(stage.join("general-only"))?;
            }
            installed = true;
            Ok(())
        })?,
        "seed pair exceeds the available disk cache budget"
    );
    Ok(installed)
}

fn fetch(key: &str, dir: &Path) -> Result<Option<SeedAsset>> {
    let binary = std::env::current_exe()?.canonicalize()?;
    let index = binary
        .parent()
        .context("missing runtime")?
        .join("shaders/pipeline-seed-index.json");
    fetch_from(key, dir, &index, &super::setup_component::release_base())
}

fn fetch_from(key: &str, dir: &Path, index: &Path, base: &str) -> Result<Option<SeedAsset>> {
    if !disk_cache_enabled()
        || !index.is_file()
        || downloaded_seed_files(dir, key)
            .iter()
            .all(|file| file.is_file())
    {
        return Ok(None);
    }
    let asset = pipeline_seed_asset(&fs::read(index)?, key)?;
    Ok(fetch_asset(&asset, key, dir, base)?.then_some(asset))
}

fn fetch_asset(asset: &SeedAsset, key: &str, dir: &Path, base: &str) -> Result<bool> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .into();
    let bytes = super::setup_component::download(&agent, base, &asset.name, SEED_DOWNLOAD_LIMIT)
        .map_err(|error| anyhow::anyhow!("release download failed: {}", error.root_cause()))?;
    // A concurrent setup can publish its own pair while this download is
    // running. Its donor cannot establish provenance for these archive bytes.
    let installed = install(&bytes, &asset.sha256, key, dir)?;
    if installed {
        let _ = writeln!(std::io::stderr(), "Verified {} pipeline cache {}", CACHE_KIND, asset.name);
    }
    Ok(installed)
}

pub fn prepare(key: &str, dir: &Path) -> Option<SeedAsset> {
    match fetch(key, dir) {
        Ok(asset) => asset,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{CACHE_KIND} pipeline cache: {error}; compiling locally.");
            None
        }
    }
}

#[cfg(target_os = "linux")]
pub fn admission_record(
    asset: Option<SeedAsset>,
    admission: vork_render::PipelineSeedAdmission,
) -> Option<serde_json::Value> {
    // Qualification concerns the general pipeline used by setup. A queued
    // donor or an older local cache is insufficient evidence for that asset.
    let asset = asset.filter(|_| admission == vork_render::PipelineSeedAdmission::GeneralDonor)?;
    Some(serde_json::json!({"nvidia_seed_asset": asset.name, "sha256": asset.sha256}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[cfg(target_os = "linux")]
    #[test]
    fn seed_stamp_tracks_file_edits_and_symlink_target_replacements() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("cache");
        fs::create_dir(&root)?;
        let binary = temp.path().join("vork");
        fs::write(&binary, b"binary")?;
        let seeds = temp.path().join("shaders/pipeline-seeds");
        fs::create_dir_all(&seeds)?;
        let direct = seeds.join("direct.vorkseed");
        fs::write(&direct, b"seed")?;
        let target = temp.path().join("installed.vorkseed");
        fs::write(&target, b"seed")?;
        std::os::unix::fs::symlink(&target, seeds.join("linked.vorkseed"))?;
        let memo = ProbeMemo { path: root.join("memo"), binary, root };
        let stamp = || {
            let mut hash = Sha256::new();
            memo.stamp_files(&mut hash).expect("seed inputs available");
            hash.finalize()
        };
        let dir_modified = fs::metadata(&seeds)?.modified()?;
        let initial = stamp();
        fs::write(&direct, b"new seed")?;
        let edited = stamp();
        assert_ne!(initial, edited);
        let replacement = temp.path().join("replacement");
        fs::write(&replacement, b"next")?;
        fs::rename(replacement, &target)?;
        assert_ne!(edited, stamp());
        assert_eq!(fs::metadata(&seeds)?.modified()?, dir_modified);
        Ok(())
    }

    fn release(root: &Path) -> (PathBuf, String, [String; 2], PathBuf) {
        use flate2::{Compression, write::GzEncoder};

        let name = format!(
            "vork-seed-{}-{}-{KEY}.tar.gz",
            env!("CARGO_PKG_VERSION"), vork_render::disk_cache::SEED_PLATFORM
        );
        let files = [
            format!("{KEY}.pipeline-v3.vorkseed"),
            format!("{KEY}.queued-path.pipeline-v3.vorkseed"),
        ];
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for file in &files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(4);
            header.set_cksum();
            tar.append_data(&mut header, file, &b"seed"[..]).unwrap();
        }
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        fs::write(root.join(&name), &bytes).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let index = root.join("pipeline-seed-index.json");
        fs::write(&index, serde_json::to_vec(&serde_json::json!({
            "version": 1, "seeds": {KEY: {"name": name, "sha256": sha256}}
        })).unwrap()).unwrap();
        let base = url::Url::from_directory_path(root).unwrap().to_string();
        let dir = root.join("cache/pipeline-seeds").join(format!("{KEY}-{sha256}"));
        (index, base, files, dir)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_download_admitted_as_general_donor_has_provenance() {
        use vork_render::PipelineSeedAdmission::*;
        let asset = || Some(SeedAsset { name: "seed.tar.gz".into(), sha256: "a".repeat(64) });
        assert!(admission_record(None, GeneralDonor).is_none());
        assert!(admission_record(asset(), LocalCoveringDonor).is_none());
        assert!(admission_record(asset(), QueuedPathDonor).is_none());
        assert_eq!(admission_record(asset(), GeneralDonor).unwrap(),
                   serde_json::json!({"nvidia_seed_asset": "seed.tar.gz", "sha256": "a".repeat(64)}));
    }

    #[test]
    fn seed_pair_respects_the_disk_cache_budget() {
        const WORKER: &str = "VORK_TEST_SEED_BUDGET";
        if std::env::var_os(WORKER).is_none() {
            for budget in ["0", "12", "20"] {
                assert!(
                    std::process::Command::new(std::env::current_exe().unwrap())
                        .args([
                            "--exact",
                            "setup_seed::tests::seed_pair_respects_the_disk_cache_budget"
                        ])
                        .env(WORKER, budget)
                        .env("VORK_CACHE_BYTES", budget)
                        .status()
                        .unwrap()
                        .success(),
                    "cache budget {budget}"
                );
            }
            return;
        }
        if std::env::var(WORKER).unwrap() == "trim" {
            vork_render::disk_cache::Store::host();
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        let old = root.join("pipeline-seeds").join(KEY);
        let (index, base, files, dir) = release(tmp.path());
        if std::env::var(WORKER).unwrap() != "0" {
            fs::create_dir_all(&old).unwrap();
            for file in &files {
                fs::write(old.join(file), b"seed").unwrap();
            }
        }
        fetch_from(KEY, &dir, &index, &base).unwrap();
        if std::env::var(WORKER).unwrap() == "0" {
            assert!(!root.exists());
        } else {
            assert!(files.iter().all(|file| dir.join(file).is_file()));
            let both_fit = std::env::var(WORKER).unwrap() == "20";
            assert_eq!(old.is_dir(), both_fit);
            let entry = root.join("payload.entry");
            for file in &files {
                fs::OpenOptions::new()
                    .write(true)
                    .open(dir.join(file))
                    .unwrap()
                    .set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
                    .unwrap();
            }
            // Seed plus payload exceeds the budget. The payload alone fits.
            fs::write(&entry, b"12345678").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "setup_seed::tests::seed_pair_respects_the_disk_cache_budget",
                ])
                .env(WORKER, "trim")
                .env("VORK_CACHE_DIR", &root)
                .status()
                .unwrap();
            assert!(output.success());
            assert!(!dir.exists());
            assert_eq!(old.is_dir(), both_fit);
            assert!(entry.is_file());
        }
    }

    #[test]
    fn setup_repairs_incomplete_seed_pairs() {
        let tmp = tempfile::tempdir().unwrap();
        let (index, base, files, dir) = release(tmp.path());
        fs::create_dir_all(&dir).unwrap();
        for missing in [None, Some(&files[0]), Some(&files[1])] {
            if let Some(file) = missing {
                fs::remove_file(dir.join(file)).unwrap();
            }
            fetch_from(KEY, &dir, &index, &base).unwrap();
            for file in &files {
                assert_eq!(fs::read(dir.join(file)).unwrap(), b"seed");
            }
        }
    }

    #[test]
    fn matches_exact_key_and_rejects_invalid_index() {
        let key = "a".repeat(64);
        let name = format!(
            "vork-seed-{}-{}-{key}.tar.gz",
            env!("CARGO_PKG_VERSION"), vork_render::disk_cache::SEED_PLATFORM
        );
        let index = serde_json::json!({"version": 1, "seeds": {key.clone(): {"name": name, "sha256": "0".repeat(64)}}});
        let bytes = serde_json::to_vec(&index).unwrap();
        assert_eq!(pipeline_seed_asset(&bytes, &key).unwrap().name, name);
        assert!(pipeline_seed_asset(&bytes, &"b".repeat(64)).is_err());
        assert!(pipeline_seed_asset(b"{}", &key).is_err());
    }

    #[test]
    fn unavailable_release_reports_the_cause_and_leaves_no_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("cache");
        let base = url::Url::from_directory_path(tmp.path()).unwrap();
        let asset = SeedAsset {
            name: "missing.tar.gz".into(),
            sha256: "0".repeat(64),
        };
        let error = fetch_asset(&asset, "key", &dir, base.as_str()).unwrap_err();
        assert!(error.to_string().starts_with("release download failed: "));
        assert!(!dir.exists());
    }

    #[test]
    fn an_existing_pair_does_not_claim_the_downloaded_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let (index, base, files, dir) = release(tmp.path());
        let asset = pipeline_seed_asset(&fs::read(index).unwrap(), KEY).unwrap();
        fs::create_dir_all(&dir).unwrap();
        for file in &files {
            fs::write(dir.join(file), b"another installer").unwrap();
        }
        assert!(!fetch_asset(&asset, KEY, &dir, &base).unwrap());
        for file in files {
            assert_eq!(fs::read(dir.join(file)).unwrap(), b"another installer");
        }
    }

    #[test]
    fn refuses_digest_before_installation() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("seed");
        let err = install(b"broken", &"0".repeat(64), "key", &dest).unwrap_err();
        assert!(err.to_string().contains("SHA-256"));
        assert!(!dest.exists());
    }
}
