//! Test-only shot driver. Provider overrides never enter production profile parsing.
use anyhow::{Context, Result, bail};
use std::io::Write;
use vork_render::shot::Shot;
fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(i32::from(vork_render::failure::exit_code(&error)));
    }
}
fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--version") && args.next().is_none() {
        println!("render_test {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if command.as_deref() == Some("bench-setup") {
        anyhow::ensure!(args.next().is_none(), "render_test bench-setup takes no arguments");
        // The native cache is keyed by the executable that warms it.
        let renderer = vork_render::Renderer::new()?;
        renderer.setup_report_verbose(&mut std::io::stdout().lock(), false)?;
        return renderer.warm_setup(vork_render::SetupTier::Common);
    }
    if command.as_deref() != Some("render") {
        let executable = std::env::current_exe()?;
        let directory = executable.parent().context("driver directory")?;
        let sibling = directory.join("vork");
        let production = if sibling.is_file() && sibling != executable { sibling } else { directory.parent().context("target directory")?.join("vork") };
        let status = std::process::Command::new(production).args(std::env::args().skip(1)).status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
    let shot = render_args(args)?;
    let rendered = shot.render()?;
    writeln!(std::io::stdout().lock(), "{}", rendered.report)?;
    std::io::stdout().flush()?;
    std::io::stderr().flush()?;
    rendered.exit_process()
}

fn render_args(mut args: impl Iterator<Item = String>) -> Result<Shot> {
    let mut shot = Shot::default();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--out" => shot.out.push(args.next().context("output")?.parse().map_err(anyhow::Error::msg)?),
            "--profile" => shot.profile = Some(vork_scene::Profile::load(&args.next().context("profile")?)?),
            "--techniques" => {
                let techniques = serde_json::from_slice::<serde_json::Map<String,serde_json::Value>>(&std::fs::read(args.next().context("techniques")?)?)?;
                shot.test_techniques.extend(techniques);
            }
            "--force" => {
                let value = args.next().context("KEY=JSON")?;
                let (key,value) = value.split_once('=').context("KEY=JSON")?;
                shot.test_techniques.insert(key.into(),serde_json::from_str(value)?);
            }
            "--set" => { let (key,value) = vork_scene::CallOverrides::parse(&args.next().context("override")?)?; shot.settings.insert(key,value); }
            "--at" => shot.at = Some(args.next().context("time")?.parse()?),
            "--frame-start" => shot.frame_start = Some(args.next().context("frame")?.parse()?),
            "--frame-end" => shot.frame_end = Some(args.next().context("frame")?.parse()?),
            "--channels" => {
                let channels = args.next().context("channels")?;
                shot.outputs = if channels == "all" { Vec::new() } else {
                    channels.split(',').map(|value| value.parse().map_err(anyhow::Error::msg)).collect::<Result<_>>()?
                };
            }
            "--diagnostics" => shot.diagnostics = true,
            "--no-write" => shot.no_write = true,
            "--gpu-only" => shot.gpu_only = true,
            "--exr-codec" => shot.exr_codec = args.next().context("codec")?.parse().map_err(anyhow::Error::msg)?,
            "--png-depth" => shot.png_depth = args.next().context("depth")?.parse().map_err(anyhow::Error::msg)?,
            _ if !flag.starts_with('-') && shot.scene.as_os_str().is_empty() => shot.scene = flag.into(),
            _ => bail!("unknown test driver argument {flag}"),
        }
    }
    anyhow::ensure!(!shot.scene.as_os_str().is_empty(), "scene is required");
    Ok(shot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_techniques_file_matches_force_under_draft() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), br#"{"reflections":"environment"}"#)?;
        let resolve = |flag: &str, value: &str| {
            let shot = render_args(
                ["scene.json", "--profile", "std/draft", flag, value]
                    .into_iter().map(str::to_owned),
            )?;
            let base = shot.profile.unwrap().resolve(&shot.settings)?;
            vork_scene::test_settings(&base, &shot.test_techniques)
        };
        let file_settings = resolve("--techniques", file.path().to_str().unwrap())?;
        let forced = resolve("--force", r#"reflections="environment""#)?;
        assert_eq!(file_settings, forced);
        Ok(())
    }
}
