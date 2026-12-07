//! A short admission gate protects the directory's live filename claims.
//! Each claim carries its own kernel lock for the lifetime of the writers.
use super::{Name, Token, overlaps};
use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use vork_limits::OUTPUT_FRAME_DIGITS;

const PREFIX: &str = ".vork-output-";
const SUFFIX: &str = ".claim";
const CURRENT: &str = "vork output claim v2";
const LEGACY: &str = "vork output claim v1";
type Names = Vec<Name>;

fn header(owner: &str, name: &str) -> String {
    format!("{owner} {name}\n")
}

fn open_claim(path: &Path) -> io::Result<Option<(File, Option<Names>, bool)>> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) if file.metadata()?.is_file() => file,
        _ => return Ok(None),
    };
    let mut reader = BufReader::new(&file);
    let mut actual = Vec::new();
    // Bound the read even for an unrelated file with a claim-like name.
    (&mut reader).take(512).read_until(b'\n', &mut actual)?;
    let mut legacy = true;
    let names = if actual == header(CURRENT, name).as_bytes() {
        match serde_json::from_reader::<_, Names>(reader) {
            Ok(mut names) if !names.is_empty() => {
                // A v2 reader reserves the entire list. An identity-aware
                // reader only needs the precise claims before the separator.
                if let Some(i) = names.iter().position(|n| n.tokens == [Token::Byte(0)]) {
                    legacy = false;
                    names.truncate(i);
                }
                names
            }
            _ => return Ok(None),
        }
    } else if actual == header(LEGACY, name).as_bytes() {
        let Ok(mut tokens) = serde_json::from_reader::<_, Vec<Vec<Token>>>(reader) else {
            return Ok(None);
        };
        if tokens.is_empty() {
            return Ok(None);
        }
        // A native basename cannot contain NUL. This sentinel marks our v1
        // reservation, whose precise ranges are in the accompanying v2 claim.
        if tokens.last().is_some_and(|last| last == &[Token::Byte(0)]) {
            legacy = false;
            Vec::new()
        } else {
            tokens.drain(..).map(Name::new).collect()
        }
    } else {
        let version = std::str::from_utf8(&actual)
            .ok()
            .and_then(|line| line.strip_prefix("vork output claim v"))
            .and_then(|tail| tail.strip_suffix(&format!(" {name}\n")));
        if version.is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())) {
            return Ok(Some((file, None, true)));
        }
        return Ok(None);
    };
    Ok(Some((file, Some(names), legacy)))
}

// An older v2 writer can withdraw a wider range by spelling alone. Its own
// chunk sidecar has the same literals with different numbers. Reserve that
// language for old readers, including when our whole-clip name looks ranged.
fn legacy_range(name: &Name) -> Option<Name> {
    if name.shared {
        return None;
    }
    let bytes = name
        .tokens
        .iter()
        .map(|token| match token {
            Token::Byte(byte) => Some(*byte),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    if !bytes.ends_with(b".meta.json") {
        return None;
    }
    let mut tokens = Vec::new();
    let mut ranged = false;
    let mut i = 0;
    while i < bytes.len() {
        let n = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
        if n >= OUTPUT_FRAME_DIGITS {
            tokens.extend(std::iter::repeat_n(Token::Digit, OUTPUT_FRAME_DIGITS));
            tokens.push(Token::DigitTail);
            i += n;
            ranged |= bytes.get(i) == Some(&b'-')
                && bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
                    >= OUTPUT_FRAME_DIGITS;
        } else {
            tokens.push(Token::Byte(bytes[i]));
            i += 1;
        }
    }
    ranged.then(|| Name::new(tokens))
}

fn in_use(destination: &Path) -> anyhow::Error {
    anyhow::anyhow!("another vork process is writing {} now; wait for it or choose a different output", destination.display())
        .context(crate::failure::FailureKind::Output)
}

pub(super) struct Claim {
    /// Each claim file, and whether this run created it (and so removes it when done).
    records: Vec<(File, PathBuf, bool)>,
}

/// Take over a claim file a killed run left, under the gate: reopen it for writing,
/// check it is still that claim and unlocked, and rewrite it with this run's names.
/// Reusing it keeps abandoned claims from piling up without removing them.
fn reuse(path: &Path, heading: &str, payload: &[u8]) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let Ok(mut file) = options.open(path) else { return Ok(None) };
    if !file.metadata()?.is_file() { return Ok(None); }
    let mut first = Vec::new();
    BufReader::new(&file).take(512).read_until(b'\n', &mut first)?;
    if first != heading.as_bytes() { return Ok(None); }
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    use std::io::Seek;
    file.set_len(0)?;
    file.seek(io::SeekFrom::Start(0))?;
    file.write_all(heading.as_bytes())?;
    file.write_all(payload)?;
    file.unlock()?;
    file.lock_shared()?;
    Ok(Some(file))
}

impl Claim {
    pub(super) fn acquire(directory: &Path, requests: &[(&PathBuf, Names)]) -> Result<Self> {
        let _gate = Gate::open(directory)
            .with_context(|| format!("admit outputs in {}", directory.display()))?;

        // Claims a killed run left, by header, for this run to reuse.
        let mut abandoned: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if !name
                .to_str()
                .is_some_and(|name| name.starts_with(PREFIX) && name.ends_with(SUFFIX))
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            let path = entry.path();
            let Some((file, live, legacy)) = open_claim(&path)
                .with_context(|| format!("read output claim {}", path.display()))?
            else {
                continue;
            };
            match file.try_lock() {
                Ok(()) => {
                    // An abandoned claim has no live owner lock: it is kept, and reused below.
                    file.unlock()?;
                    if live.is_some() { abandoned.push(path); }
                }
                Err(TryLockError::WouldBlock) => {
                    let Some(live) = live else {
                        return Err(in_use(requests[0].0));
                    };
                    for (destination, requested) in requests {
                        if requested
                            .iter()
                            .any(|a| live.iter().any(|b| overlaps(a, b)))
                            || (legacy
                                && requested
                                    .iter()
                                    .filter_map(legacy_range)
                                    .any(|a| live.iter().any(|b| overlaps(&a, b))))
                        {
                            return Err(in_use(destination));
                        }
                    }
                }
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }

        let mut names: Vec<_> = requests
            .iter()
            .flat_map(|(_, names)| names.iter().cloned())
            .collect();
        let broad: Vec<_> = names.iter().filter_map(legacy_range).collect();
        names.push(Name::new(vec![Token::Byte(0)]));
        names.extend(broad);
        let mut legacy: Vec<_> = names.iter().map(|name| name.tokens.as_slice()).collect();
        legacy.push(&[Token::Byte(0)]);
        let mut records = Vec::new();
        for (owner, payload) in [
            (LEGACY, serde_json::to_vec(&legacy)?),
            (CURRENT, serde_json::to_vec(&names)?),
        ] {
            let mut reused = None;
            for i in 0..abandoned.len() {
                let heading = header(owner, abandoned[i].file_name().unwrap().to_str().unwrap());
                if let Some(file) = reuse(&abandoned[i], &heading, &payload)? {
                    reused = Some((file, abandoned.swap_remove(i)));
                    break;
                }
            }
            if let Some((file, path)) = reused {
                records.push((file, path, false));
                continue;
            }
            let mut claim = tempfile::Builder::new()
                .prefix(PREFIX)
                .suffix(SUFFIX)
                .tempfile_in(directory)?;
            let heading = header(owner, claim.path().file_name().unwrap().to_str().unwrap());
            claim.write_all(heading.as_bytes())?;
            claim.write_all(&payload)?;
            claim.as_file().lock_shared()?;
            let (file, path) = claim.keep()?;
            records.push((file, path, true));
        }
        Ok(Self { records })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        // Hold the gate through unlinking and closing the name. This also
        // prevents an admission from opening a delete-pending claim on Windows.
        let gate = Gate::open(self.records[0].1.parent().unwrap());
        for (owner, path, created) in &self.records {
            if *created && gate.is_ok()
                && let Ok(Some((file, _, _))) = open_claim(path)
            {
                drop(file);
                let _ = fs::remove_file(path);
            }
            let _ = owner.unlock();
        }
    }
}

#[cfg(unix)]
pub(super) struct Gate(File);

#[cfg(unix)]
impl Gate {
    pub(super) fn open(directory: &Path) -> io::Result<Self> {
        let file = File::open(directory)?;
        file.lock()?;
        Ok(Self(file))
    }
}

#[cfg(unix)]
impl Drop for Gate {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(windows)]
pub(super) struct Gate {
    _file: File,
}

#[cfg(windows)]
impl Gate {
    pub(super) fn open(directory: &Path) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::{
            Foundation::{ERROR_SHARING_VIOLATION, GENERIC_WRITE},
            Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE},
        };

        let path = directory.join(".vork-output-admission.tmp");
        loop {
            // Only a newly created file gets delete-on-close. A sharing
            // violation means another handle currently occupies the gate.
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .access_mode(GENERIC_WRITE | DELETE)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&path)
            {
                Ok(file) => return Ok(Self { _file: file }),
                Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match File::open(&path) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(error)
                            if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) =>
                        {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                        _ => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}
