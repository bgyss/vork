//! Optional standard-library CLI registration; the renderer has no dependency on it.
use anyhow::{Context, Result};
use std::{
    io::{ErrorKind, Read},
    path::Path,
};

pub const HELP: &str = vork_std::HELP;

#[derive(clap::Args)]
#[command(after_help = HELP)]
pub struct Args {
    function: String,
    /// Inline JSON, a file path, or - for stdin.
    argument: String,
}
impl Args {
    pub fn run(&self) -> Result<()> {
        let result = evaluate_argument("std", &self.function, &self.argument, |s| self.evaluate(s))
            .map_err(vork_render::failure::scene)?;
        output!("{result}");
        Ok(())
    }

    fn evaluate(&self, argument: &str) -> Result<String> {
        Ok(if self.function == "environment" {
            vork_std::environment::validate_arguments(argument)?;
            let cache = vork_render::disk_cache::Store::host();
            let read = |key| vork_render::disk_cache::read(&cache.path("std-environment", 1, key));
            let write = |key, bytes: &[u8]| {
                let _ =
                    vork_render::disk_cache::write(&cache.path("std-environment", 1, key), bytes);
            };
            let options: serde_json::Value = serde_json::from_str(argument)?;
            let file = options["file"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("environment file path"))?;
            if vork_render::footage::is_media(std::path::Path::new(file)) {
                let fps: vork_scene::Time =
                    serde_json::from_value(options.get("fps").cloned().unwrap_or(24.into()))?;
                let mut source = vork_render::footage::Source::open(std::path::Path::new(file))
                    .map_err(|error| error.context(format!("open environment footage {file}")))?;
                let times = source.timeline(fps)?;
                let inputs = source.files().to_vec();
                vork_std::environment::prepare_frames(
                    argument,
                    &inputs,
                    &times,
                    |time| source.frame(time, fps, u32::MAX),
                    read,
                    write,
                )?
            } else {
                vork_std::environment::prepare(argument, read, write)?
            }
        } else {
            vork_std::evaluate(&self.function, argument)?
        })
    }
}

#[derive(clap::Args)]
pub struct GeoArgs {
    function: String,
    /// Inline JSON, a file path, or - for stdin.
    argument: String,
}
impl GeoArgs {
    pub fn run(&self) -> Result<()> {
        let result = evaluate_argument("geo", &self.function, &self.argument, |arg| {
            match self.function.as_str() {
                "terrain" => vork_std::terrain::evaluate(arg),
                "scatter" => vork_std::scatter::evaluate(arg),
                _ => anyhow::bail!("unknown geo builder {}", self.function),
            }
        })
        .map_err(vork_render::failure::scene)?;
        output!("{result}");
        Ok(())
    }
}

fn evaluate_argument(
    library: &str,
    function: &str,
    argument: &str,
    evaluate: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    if argument == "-" {
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes)?;
        return evaluate(decode(&bytes)?);
    }

    // A valid JSON value wins even if a file has the same name. Successful
    // calls only parse in the evaluator. Check syntax after a failure to
    // distinguish a possible filename from a valid value with bad options.
    let mut syntax_error = None;
    if matches!(
        argument.trim_start().as_bytes().first(),
        Some(b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n')
    ) {
        match evaluate(argument) {
            Ok(result) => return Ok(result),
            Err(error) => match serde_json::from_str::<serde_json::Value>(argument) {
                Ok(_) => return Err(error),
                Err(error) => syntax_error = Some(error),
            },
        }
    }

    let path = Path::new(argument);
    let context = || format!("read {library} argument file {path:?}");
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let bytes = std::fs::read(path).with_context(context)?;
            let invalid = || format!("invalid JSON in {library} argument file {path:?}");
            let source = decode(&bytes).with_context(invalid)?;
            evaluate(source).or_else(|error| {
                serde_json::from_str::<serde_json::Value>(source).with_context(invalid)?;
                Err(error)
            })
        }
        Ok(_) => anyhow::bail!("{library} argument path {path:?} is not a regular file"),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename
            ) =>
        {
            let error = syntax_error.unwrap_or_else(|| {
                serde_json::from_str::<serde_json::Value>(argument).unwrap_err()
            });
            Err(anyhow::Error::new(error).context(format!(
                    "vork {library} {function} expects inline JSON, a file path, or - for stdin (no such file {path:?})"
                )))
        }
        Err(error) => Err(error).with_context(context),
    }
}

// Windows PowerShell pipes and files can begin with a UTF-8 byte-order mark.
fn decode(bytes: &[u8]) -> Result<&str> {
    Ok(std::str::from_utf8(vork_scene::diagnostics::without_bom(
        bytes,
    ))?)
}
