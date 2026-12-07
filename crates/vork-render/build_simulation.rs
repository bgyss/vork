use std::{fs, path::Path};

/// Hash a whole source tree in deterministic path order.
pub(crate) fn hash_tree(path: &Path, hash: &mut blake3::Hasher) {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            hash_tree(&path, hash);
        } else {
            let name = path.to_string_lossy();
            let bytes = fs::read(&path).unwrap();
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(&bytes);
        }
    }
}
