//! Scene and builder outputs use the same buffer encoding and publication order.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use vork_limits::MIN_SCENE_BUFFER_SIDECAR_BYTES;
use vork_scene::v2::{Buffer, BufferType};
use vork_std::scatter;

const BUILDER_BUFFERS: &str = "vork-builder-buffers";

#[derive(Deserialize)]
struct ResourceSlots {
    root: Slot,
    defs: BTreeMap<String, Slot>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Slot {
    file: bool,
    #[serde(rename = "ref")]
    reference: Option<String>,
    branches: Vec<Slot>,
    key_prefixes: Vec<KeyPrefix>,
    key_values: Vec<KeyValue>,
    properties: BTreeMap<String, Slot>,
    items: Option<Box<Slot>>,
    values: Option<Box<Slot>>,
}

type Pattern = Vec<Option<String>>;

#[derive(Deserialize)]
struct KeyPrefix {
    path: Pattern,
    repeat: bool,
}

#[derive(Deserialize)]
struct KeyValue {
    paths: Vec<Pattern>,
    value: Slot,
}

static RESOURCE_SLOTS: LazyLock<ResourceSlots> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../packages/python/vork/_resource_slots.json"
    ))
    .expect("generated scene resource graph")
});

impl Slot {
    fn files<'a>(&self, value: &Value, path: &mut Vec<String>, files: &mut BTreeSet<Vec<String>>) {
        if self.file && value.is_string() {
            files.insert(path.clone());
        }
        if let Some(reference) = &self.reference {
            RESOURCE_SLOTS.defs[reference].files(value, path, files);
        }
        for branch in &self.branches {
            branch.files(value, path, files);
        }
        if let Some(object) = value.as_object() {
            if !self.key_values.is_empty()
                && let (Some(track), Some(keys)) =
                    (value["path"].as_array(), value["keys"].as_array())
                && let Some(slot) = self.track_value(track)
            {
                path.push("keys".into());
                for (index, pair) in keys.iter().enumerate() {
                    if let Some(key) = pair.as_array().and_then(|pair| pair.get(1)) {
                        path.extend([index.to_string(), "1".into()]);
                        slot.files(key, path, files);
                        path.truncate(path.len() - 2);
                    }
                }
                path.pop();
            }
            for (key, child) in object {
                if let Some(slot) = self.properties.get(key) {
                    visit_slot(child, key, slot, path, files);
                }
                if let Some(slot) = &self.values {
                    visit_slot(child, key, slot, path, files);
                }
            }
        } else if let (Some(items), Some(slot)) = (value.as_array(), &self.items) {
            for (index, item) in items.iter().enumerate() {
                visit_slot(item, &index.to_string(), slot, path, files);
            }
        }
    }

    fn track_value(&self, mut path: &[Value]) -> Option<&Slot> {
        let matches = |path: &[Value], pattern: &Pattern| {
            path.len() >= pattern.len()
                && path
                    .iter()
                    .zip(pattern)
                    .all(|(key, name)| name.as_ref().is_none_or(|s| key == s.as_str()))
        };
        for prefix in &self.key_prefixes {
            while matches(path, &prefix.path) {
                path = &path[prefix.path.len()..];
                if !prefix.repeat {
                    break;
                }
            }
        }
        self.key_values
            .iter()
            .find(|entry| {
                entry
                    .paths
                    .iter()
                    .any(|pattern| path.len() == pattern.len() && matches(path, pattern))
            })
            .map(|entry| &entry.value)
    }
}

fn visit_slot(
    value: &Value,
    key: &str,
    slot: &Slot,
    path: &mut Vec<String>,
    files: &mut BTreeSet<Vec<String>>,
) {
    path.push(key.to_owned());
    slot.files(value, path, files);
    path.pop();
}

fn physical(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Ok(path.to_owned());
            };
            Ok(physical(parent)?.join(name))
        }
        Err(error) => Err(error).with_context(|| format!("resolve {}", path.display())),
    }
}

fn relative(path: &Path, directory: &Path) -> PathBuf {
    let common = path
        .components()
        .zip(directory.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return path.to_owned();
    }
    directory
        .components()
        .skip(common)
        .map(|_| std::ffi::OsStr::new(".."))
        .chain(path.components().skip(common).map(|part| part.as_os_str()))
        .collect()
}

fn relocate(scene: &mut Value, base: &Path, directory: &Path) -> Result<()> {
    let mut files = BTreeSet::new();
    RESOURCE_SLOTS
        .root
        .files(scene, &mut Vec::new(), &mut files);
    for path in files {
        let mut slot = &mut *scene;
        for key in path {
            slot = if slot.is_array() {
                &mut slot[key.parse::<usize>()?]
            } else {
                &mut slot[key]
            };
        }
        let source = base.join(slot.as_str().expect("resource file"));
        let relocated = match (source.parent(), source.file_name()) {
            (Some(parent), Some(name)) => relative(&physical(parent)?.join(name), directory),
            _ => relative(&physical(&source)?, directory),
        };
        *slot = relocated
            .to_str()
            .context("scene resource path must be UTF-8")?
            .into();
    }
    Ok(())
}

fn pack_buffer(
    name: &str,
    object: &Map<String, Value>,
    layout: BufferType,
    data: &[Value],
) -> Result<(u32, Vec<u8>)> {
    let count = u32::try_from(data.len())
        .with_context(|| format!("buffer {name}: element count must fit u32"))?;
    ensure!(
        ["file", "count"]
            .iter()
            .all(|key| object.get(*key).is_none_or(Value::is_null))
            && object
                .get("offset")
                .is_none_or(|v| v.is_null() || v.as_f64() == Some(0.)),
        "buffer {name}: inline data cannot have file, offset or count"
    );
    if let Some(dims) = object.get("dims").filter(|v| !v.is_null()) {
        let dims: [u32; 3] = serde_json::from_value(dims.clone()).with_context(|| {
            format!("buffer {name}: data length must match positive dims product")
        })?;
        ensure!(
            dims.into_iter().try_fold(1u32, u32::checked_mul) == Some(count),
            "buffer {name}: data length must match positive dims product"
        );
    }
    let buffer = Buffer {
        element_type: layout,
        data: None,
        file: None,
        grid: None,
        dims: None,
        offset: 0,
        count: None,
    };
    let packed: Vec<_> = buffer
        .inline_words(data)
        .with_context(|| format!("buffer {name}"))?
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    Ok((count, packed))
}

type BufferObject<'a> = (String, &'a mut Map<String, Value>, BufferType);

fn buffers<'a>(value: &'a mut Value, path: &str, out: &mut Vec<BufferObject<'a>>) {
    match value {
        Value::Object(object) => {
            if let Some(kind) = object.get("type").and_then(Value::as_str)
                && (object.get("data").is_some_and(Value::is_array)
                    || object.get("file").is_some_and(Value::is_string))
                && let Ok(layout) = BufferType::deserialize(serde::de::value::StrDeserializer::<
                    serde::de::value::Error,
                >::new(kind))
            {
                out.push((path.to_owned(), object, layout));
                return;
            }
            for (key, child) in object {
                buffers(child, &format!("{path}.{key}"), out);
            }
        }
        // Numeric arrays cannot contain buffer declarations.
        Value::Array(values) => {
            for (index, child) in values.iter_mut().enumerate() {
                if child.is_object() || child.is_array() {
                    buffers(child, &format!("{path}[{index}]"), out);
                }
            }
        }
        _ => {}
    }
}

/// A failed save leaves its temporary in place: dropping it would unlink
/// whatever file then holds that name.
fn staged(directory: &Path) -> Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.disable_cleanup(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    Ok(builder.tempfile_in(directory)?)
}

struct Packed<T = Vec<u8>> {
    filename: String,
    bytes: T,
}

impl<T: AsRef<[u8]>> Packed<T> {
    /// Publish the immutable sidecar unless an identical one already exists.
    fn publish(&self, directory: &Path) -> Result<()> {
        let path = directory.join(&self.filename);
        vork_render::publish_immutable(&path, self.bytes.as_ref()).with_context(|| {
            format!("invalid existing buffer sidecar or publication failure: {}", path.display())
        })
    }
}

#[derive(Default)]
struct Packing {
    bytes: Vec<u8>,
    shared: HashMap<[u8; 32], usize>,
}

impl Packing {
    fn append(&mut self, packed: Vec<u8>) -> usize {
        let hash = Sha256::digest(&packed).into();
        if let Some(&offset) = self.shared.get(&hash)
            && self.bytes.get(offset..offset + packed.len()) == Some(packed.as_slice())
        {
            return offset;
        }
        let offset = self.bytes.len();
        if self.bytes.is_empty() {
            self.bytes = packed;
        } else {
            self.bytes.extend_from_slice(&packed);
        }
        self.shared.insert(hash, offset);
        offset
    }
}

fn externalize(
    scene: &mut Value,
    prefix: Option<&str>,
    columns: BTreeMap<String, scatter::Column>,
) -> Result<Option<Packed>> {
    scene.sort_all_objects();
    let mut packing = Packing::default();
    let mut column_buffers = Map::new();
    let mut column_references = Vec::new();
    // Scatter's top-level buffers precede the nodes in canonical order.
    // Keep the same offsets and deduplication as inline buffer packing.
    for (name, column) in columns {
        let layout = column.layout();
        let stride = layout.width() * 4;
        let buffer = if column.len().saturating_mul(stride) < MIN_SCENE_BUFFER_SIDECAR_BYTES {
            serde_json::to_value(column)?
        } else {
            let (count, packed) = column
                .pack()
                .with_context(|| format!("buffer scene.buffers.{name}"))
                .context(vork_render::failure::FailureKind::BufferValue)?;
            column_references.push((name.clone(), packing.append(packed), count));
            serde_json::json!({"type": layout})
        };
        column_buffers.insert(name, buffer);
    }

    let mut objects = Vec::new();
    buffers(scene, "scene", &mut objects);
    let mut references = Vec::new();
    for (name, object, layout) in objects {
        let Some(data) = object.get("data").and_then(Value::as_array) else {
            continue;
        };
        let stride = layout.width() * 4;
        if data.len().saturating_mul(stride) < MIN_SCENE_BUFFER_SIDECAR_BYTES {
            continue;
        }
        let (count, packed) = pack_buffer(&name, object, layout, data)
            .context(vork_render::failure::FailureKind::BufferValue)?;
        references.push((object, packing.append(packed), count));
    }
    if references.is_empty() && column_references.is_empty() {
        if !column_buffers.is_empty() {
            scene["buffers"] = Value::Object(column_buffers);
        }
        return Ok(None);
    }
    let bytes = packing.bytes;
    let hash = Sha256::digest(&bytes);
    let filename = match prefix {
        Some(prefix) => format!("{prefix}.buffers.{hash:x}.bin"),
        None => format!("{BUILDER_BUFFERS}/{hash:x}.bin"),
    };
    for (name, offset, count) in column_references {
        let object = column_buffers[&name]
            .as_object_mut()
            .expect("generated buffer");
        set_file_view(object, &filename, offset, count);
    }
    for (object, offset, count) in references {
        set_file_view(object, &filename, offset, count);
    }
    if !column_buffers.is_empty() {
        scene["buffers"] = Value::Object(column_buffers);
    }
    Ok(Some(Packed { filename, bytes }))
}

fn set_file_view(object: &mut Map<String, Value>, filename: &str, offset: usize, count: u32) {
    object.remove("data");
    object.insert("file".into(), filename.into());
    object.insert("offset".into(), offset.into());
    object.insert("count".into(), count.into());
}

/// Saves publish immutable, content-named sidecars and never delete one:
/// another scene may reference any sidecar an earlier save wrote. Stdout
/// builders share a directory of sidecars independent of any destination.
pub(crate) fn write(
    document: Value,
    destination: Option<&Path>,
    base: &Path,
    builder: bool,
) -> Result<Option<Vec<u8>>> {
    write_document(document, destination, base, builder, BTreeMap::new())
}

/// Bevel owns its typed mesh through the final write. Its buffers and JSON
/// fragment have already been admitted and need no intermediate value tree.
pub(crate) fn write_bevel(
    scene: &mut Value,
    base: &Path,
    key: &str,
    destination: Option<&Path>,
    inline: bool,
) -> Result<()> {
    let directory = match destination {
        Some(path) => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent)?;
            fs::canonicalize(parent)?
        }
        None => std::env::current_dir()?,
    };
    let prefix = if let Some(path) = destination {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("give a UTF-8 scene filename")?;
        format!("{name}.buffers.")
    } else {
        format!("{BUILDER_BUFFERS}/")
    };
    vork_render::publish_bevel_fragment(
        scene,
        base,
        key,
        (!inline).then_some((&prefix, MIN_SCENE_BUFFER_SIDECAR_BYTES)),
        |json, packed| {
            let publish = |packed: Option<(&str, &[u8])>| -> Result<()> {
                if let Some((name, bytes)) = packed {
                    let _sidecar_lock = if destination.is_none() {
                        fs::create_dir_all(directory.join(BUILDER_BUFFERS))?;
                        Some(lock(&directory.join(name))?)
                    } else {
                        None
                    };
                    Packed {
                        filename: name.to_owned(),
                        bytes,
                    }
                    .publish(&directory)?;
                }
                Ok(())
            };
            if let Some(path) = destination {
                let path = directory.join(path.file_name().context("give a scene filename")?);
                let _lock = lock(&path)?;
                let mode = destination_mode(&path)?;
                publish(packed)?;
                persist_json(&directory, &path, mode, json)?;
            } else {
                publish(packed)?;
                let mut stdout = std::io::stdout().lock();
                stdout
                    .write_all(json)
                    .and_then(|()| stdout.write_all(b"\n"))
                    .map_err(crate::output::error)?;
            }
            Ok(())
        },
    )
}

pub(crate) fn write_scatter(
    fragment: scatter::Fragment,
    destination: Option<&Path>,
    base: &Path,
) -> Result<Option<Vec<u8>>> {
    let document = if fragment.nodes.is_empty() {
        serde_json::json!({})
    } else {
        Value::Object(Map::from_iter([(
            "nodes".into(),
            Value::Array(fragment.nodes),
        )]))
    };
    write_document(document, destination, base, false, fragment.buffers)
}

fn write_document(
    mut document: Value,
    destination: Option<&Path>,
    base: &Path,
    builder: bool,
    columns: BTreeMap<String, scatter::Column>,
) -> Result<Option<Vec<u8>>> {
    fn scene(document: &mut Value, builder: bool) -> &mut Value {
        if builder {
            document.get_mut("scene").expect("simulation builder reply")
        } else {
            document
        }
    }
    let Some(destination) = destination else {
        let packed = externalize(scene(&mut document, builder), None, columns)?;
        let json = serde_json::value_to_vec(&document)?;
        if let Some(packed) = packed {
            let directory = fs::canonicalize(base)?;
            fs::create_dir_all(directory.join(BUILDER_BUFFERS))?;
            let _lock = lock(&directory.join(&packed.filename))?;
            packed.publish(&directory)?;
        }
        return Ok(Some(json));
    };
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let directory = fs::canonicalize(parent)?;
    let prefix = destination
        .file_name()
        .and_then(|name| name.to_str())
        .context("give a UTF-8 scene filename")?;
    let destination = directory.join(prefix);
    let _lock = lock(&destination)?;
    let mode = destination_mode(&destination)?;
    let scene = scene(&mut document, builder);
    relocate(scene, &physical(base)?, &directory)?;
    if let Some(packed) = externalize(scene, Some(prefix), columns)? {
        packed.publish(&directory)?;
    }
    persist_json(
        &directory,
        &destination,
        mode,
        &serde_json::value_to_vec_pretty(&document)?,
    )?;
    Ok(None)
}

fn destination_mode(destination: &Path) -> Result<Option<fs::Permissions>> {
    Ok(match fs::symlink_metadata(destination) {
        Ok(info) => {
            ensure!(
                info.is_file(),
                "scene destination must be a regular file, not a symbolic link or directory"
            );
            Some(info.permissions())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    })
}

fn persist_json(
    directory: &Path,
    destination: &Path,
    mode: Option<fs::Permissions>,
    bytes: &[u8],
) -> Result<()> {
    let mut temp = staged(directory)?;
    temp.write_all(bytes)?;
    temp.write_all(b"\n")?;
    if let Some(mode) = mode {
        temp.as_file().set_permissions(mode)?;
    }
    temp.persist(&destination)?;
    Ok(())
}

fn lock(destination: &Path) -> Result<File> {
    let locks = std::env::temp_dir().join("vork-scene-writes");
    fs::create_dir_all(&locks)?;
    let key = Sha256::digest(destination.as_os_str().as_encoded_bytes());
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locks.join(format!("{key:x}.lock")))?;
    file.lock()?;
    Ok(file)
}
