//! The roots used by fontdb 0.23. Linux configuration can include other files
//! and directories, so resolve it again before trusting the list of font paths.
use std::{env, path::PathBuf};

#[cfg(target_os = "macos")]
pub(super) fn system_roots() -> Vec<PathBuf> {
    let mut dirs = vec!["/Library/Fonts".into(), "/System/Library/Fonts".into()];
    if let Ok(entries) = std::fs::read_dir("/System/Library/AssetsV2") {
        dirs.extend(
            entries
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("com_apple_MobileAsset_Font")
                })
                .map(|e| e.path()),
        );
    }
    dirs.push("/Network/Library/Fonts".into());
    dirs.extend(env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Fonts")));
    dirs
}

#[cfg(target_os = "windows")]
pub(super) fn system_roots() -> Vec<PathBuf> {
    let mut dirs =
        vec![
            PathBuf::from(env::var_os("SYSTEMROOT").unwrap_or_else(|| r"C:\Windows".into()))
                .join("Fonts"),
        ];
    if let Some(home) = env::var_os("USERPROFILE") {
        let home = PathBuf::from(home);
        for scope in ["Local", "Roaming"] {
            dirs.push(
                home.join("AppData")
                    .join(scope)
                    .join("Microsoft/Windows/Fonts"),
            );
        }
    }
    dirs
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
pub(super) fn system_roots() -> Vec<PathBuf> {
    use std::path::Path;
    let home = env::var_os("HOME").map(PathBuf::from);
    let mut config = fontconfig_parser::FontConfig::default();
    if let Ok(file) = env::var("FONTCONFIG_FILE") {
        let _ = config.merge_config(Path::new(&file));
    } else {
        let user = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|p| p.join(".config")));
        if !user.is_some_and(|p| {
            config
                .merge_config(&p.join("fontconfig/fonts.conf"))
                .is_ok()
        }) {
            let _ = config.merge_config(Path::new("/etc/fonts/local.conf"));
        }
        let _ = config.merge_config(Path::new("/etc/fonts/fonts.conf"));
    }
    if config.dirs.is_empty() {
        let mut dirs = vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into()];
        if let Some(home) = home {
            dirs.extend([home.join(".fonts"), home.join(".local/share/fonts")]);
        }
        return dirs;
    }
    config
        .dirs
        .into_iter()
        .filter_map(|d| match d.path.strip_prefix("~") {
            Ok(rest) => home.as_ref().map(|home| home.join(rest)),
            Err(_) => Some(d.path),
        })
        .collect()
}

#[cfg(not(any(target_os = "windows", all(unix, not(target_os = "android")))))]
pub(super) fn system_roots() -> Vec<PathBuf> {
    Vec::new()
}
