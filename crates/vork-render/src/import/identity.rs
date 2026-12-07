//! Source addresses mapped to dense document indices for asset installation.
use anyhow::{Context, Result, bail};
use std::collections::HashMap;

fn escape(name: &str) -> String {
    name.replace('%', "%25")
        .replace('/', "%2F")
        .replace('#', "%23")
}

pub(super) fn segment(name: &str, id: i64, duplicate: bool) -> String {
    let name = escape(name);
    if duplicate || name.is_empty() {
        format!("{name}#{id}")
    } else {
        name
    }
}

struct Entry {
    index: usize,
    id: Option<i64>,
    /// The parent entry's position, for a node of a glTF tree.
    parent: Option<usize>,
    /// The address below the parent: one escaped segment in a glTF tree, or
    /// the whole source path (USD prims, FBX nodes, materials). A tree entry
    /// keeps no copy of its ancestors' segments, so a deep hierarchy costs
    /// one segment per node (audit 379-4).
    segment: String,
}

/// Source addresses, indexed once by number, full path and leaf alias so a
/// lookup costs its own matches, not a scan of the whole document (a retarget
/// of thousands of joints resolves every one).
pub(crate) struct Identities {
    entries: Vec<Entry>,
    ids: Vec<usize>,
    /// Entry positions ordered by (parent, segment).
    paths: Vec<usize>,
    leaves: Vec<Leaf>,
    /// Entries form a glTF tree, so full paths are composed from segments.
    tree: bool,
}

struct Leaf {
    position: usize,
    decoded: Option<String>,
}

impl Leaf {
    fn name<'a>(&'a self, entries: &'a [Entry]) -> &'a str {
        self.decoded
            .as_deref()
            .unwrap_or_else(|| leaf_name(&entries[self.position]))
    }
}

fn leaf_name(entry: &Entry) -> &str {
    entry.segment.rsplit('/').next().unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    /// Entries a lookup examined, for the indexing test.
    static EXAMINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Entries examined by lookups on this thread so far.
#[cfg(test)]
pub(crate) fn examined() -> usize {
    EXAMINED.with(std::cell::Cell::get)
}

impl Identities {
    fn new(entries: Vec<Entry>) -> Result<Self> {
        let room = vork_limits::host::Budget::new(usize::MAX);
        let mut owner = vork_limits::host::Phase::default().reserve(&room, "asset addresses")?;
        Self::indexed(entries, &room, &mut owner)
    }

    fn indexed<'a>(
        entries: Vec<Entry>,
        room: &'a vork_limits::host::Budget,
        owner: &mut vork_limits::host::Reservation<'a>,
    ) -> Result<Self> {
        let mut ids = room.buffer(
            "asset source numbers",
            entries.iter().filter(|e| e.id.is_some()).count(),
        )?;
        let mut paths = room.array("asset path index", entries.len(), |i| i)?;
        let mut leaves = room.empty();
        for (position, entry) in entries.iter().enumerate() {
            if entry.id.is_some() {
                ids.push(position);
            }
            let leaf = leaf_name(entry);
            leaves.try_push(
                "asset leaf index",
                Leaf {
                    position,
                    decoded: None,
                },
            )?;
            let name = leaf.split('#').next().unwrap_or_default();
            if name != leaf || name.contains('%') {
                // Decode into admitted storage. Invalid UTF-8 has no decoded alias.
                let mut bytes = room.buffer("asset decoded alias", name.len())?;
                let mut input = name.as_bytes();
                while let Some((&first, rest)) = input.split_first() {
                    input = rest;
                    if first == b'%'
                        && let [a, b, tail @ ..] = rest
                        && let (Some(hi), Some(lo)) =
                            (char::from(*a).to_digit(16), char::from(*b).to_digit(16))
                    {
                        bytes.push((hi * 16 + lo) as u8);
                        input = tail;
                    } else {
                        bytes.push(first);
                    }
                }
                if std::str::from_utf8(&bytes).is_ok() && &*bytes != leaf.as_bytes() {
                    leaves.try_push(
                        "asset leaf index",
                        Leaf {
                            position,
                            decoded: Some(String::from_utf8(bytes.retain(owner))?),
                        },
                    )?;
                }
            }
        }
        ids.sort_unstable_by_key(|&p| (entries[p].id, p));
        paths.sort_unstable_by(|&a, &b| {
            let key = |p: usize| (entries[p].parent, entries[p].segment.as_str());
            key(a).cmp(&key(b)).then(a.cmp(&b))
        });
        leaves.sort_unstable_by(|a, b| {
            a.name(&entries)
                .cmp(b.name(&entries))
                .then(a.position.cmp(&b.position))
        });
        Ok(Self {
            entries,
            ids: ids.retain(owner),
            paths: paths.retain(owner),
            leaves: leaves.retain(owner),
            tree: false,
        })
    }

    /// The entry's full source path, composed from its ancestors' segments.
    fn path(&self, position: usize) -> String {
        let mut segments = Vec::new();
        let mut current = Some(position);
        while let Some(position) = current {
            let entry = &self.entries[position];
            segments.push(entry.segment.as_str());
            current = entry.parent;
        }
        segments.reverse();
        if self.tree {
            format!("/{}", segments.join("/"))
        } else {
            segments.join("/")
        }
    }

    /// Entries whose full path is `key`: a whole source path, or a glTF tree
    /// path matched one segment per level.
    fn full_path(&self, key: &str) -> Vec<usize> {
        let below = |parent: Option<usize>, segment: &str| {
            let key = |&p: &usize| (self.entries[p].parent, self.entries[p].segment.as_str());
            let start = self.paths.partition_point(|p| key(p) < (parent, segment));
            let end = self.paths.partition_point(|p| key(p) <= (parent, segment));
            &self.paths[start..end]
        };
        if !self.tree {
            return below(None, key).to_vec();
        }
        let Some(rest) = key.strip_prefix('/') else {
            return Vec::new();
        };
        let mut frontier = vec![None];
        for segment in rest.split('/') {
            frontier = frontier
                .into_iter()
                .flat_map(|parent| below(parent, segment))
                .map(|&position| Some(position))
                .collect();
            if frontier.is_empty() {
                break;
            }
        }
        frontier.into_iter().flatten().collect()
    }

    pub(crate) fn resolve(&self, key: &str) -> Result<usize> {
        // Full paths are composed only for the message.
        let alternatives = |positions: &mut dyn Iterator<Item = usize>| {
            use std::fmt::Write;
            let mut names = String::new();
            for position in (&mut *positions).take(3) {
                if !names.is_empty() {
                    names.push_str(", ");
                }
                write!(names, "{:.256}", self.path(position)).unwrap();
            }
            if positions.next().is_some() {
                names.push_str(", …");
            }
            names
        };
        let id = key.strip_prefix('#').and_then(|s| s.parse::<i64>().ok());
        if id.is_some() && !self.entries.is_empty() && self.ids.is_empty() {
            bail!(
                "USD overrides use composed prim paths. Use one of {}",
                alternatives(&mut (0..self.entries.len()))
            );
        }
        fn matching<T>(items: &[T], cmp: impl Fn(&T) -> std::cmp::Ordering) -> &[T] {
            &items[items.partition_point(|x| cmp(x).is_lt())
                ..items.partition_point(|x| !cmp(x).is_gt())]
        }
        let paths = if key.starts_with('/') {
            self.full_path(key)
        } else {
            Vec::new()
        };
        let positions = if let Some(id) = id {
            matching(&self.ids, |&i| self.entries[i].id.cmp(&Some(id)))
        } else {
            &paths
        };
        let aliases = if id.is_none() && positions.is_empty() {
            matching(&self.leaves, |leaf| leaf.name(&self.entries).cmp(key))
        } else {
            &[]
        };
        #[cfg(test)]
        EXAMINED.with(|examined| examined.set(examined.get() + positions.len() + aliases.len()));
        let mut matches = positions
            .iter()
            .copied()
            .chain(aliases.iter().map(|a| a.position));
        let Some(first) = matches.next() else {
            bail!("unknown asset override {key:?}. Inspect the asset and use a source path.");
        };
        if let Some(second) = matches.next() {
            bail!(
                "ambiguous asset override {key:?}. Use one of {}",
                alternatives(&mut [first, second].into_iter().chain(matches))
            );
        }
        Ok(self.entries[first].index)
    }
}

pub(crate) fn bind_node_overrides(
    doc: &gltf::Document,
    fbx: bool,
    overrides: &mut vork_scene::Table<vork_scene::AssetNodeOverrides>,
) -> Result<()> {
    if overrides.is_empty() {
        return Ok(());
    }
    let identities = nodes(doc, fbx)?;
    for (key, value) in std::mem::take(overrides) {
        let key = format!("#{}", identities.resolve(&key)?);
        anyhow::ensure!(
            overrides.insert(key.clone(), value).is_none(),
            "multiple overrides target {key}"
        );
    }
    Ok(())
}

fn node_leaf(name: &str, fbx: bool) -> &str {
    if fbx {
        name.rsplit('/')
            .next()
            .unwrap_or("")
            .split('#')
            .next()
            .unwrap_or("")
    } else {
        name
    }
}

/// External clips bind by the original object name across files. FBX document
/// names carry escaped hierarchy paths for overrides.
pub(crate) fn clip_node_name(name: Option<&str>, fbx: bool) -> Option<std::borrow::Cow<'_, str>> {
    let leaf = node_leaf(name?, fbx);
    if leaf.is_empty() {
        None
    } else if fbx {
        urlencoding::decode(leaf).ok()
    } else {
        Some(leaf.into())
    }
}

/// Scene names retain unique glTF names. FBX uses the escaped leaf of its
/// source path. Unnamed and repeated leaves use the source number.
pub(crate) fn usd_document(doc: &gltf::Document) -> bool {
    doc.as_json().asset.generator.as_deref() == Some("vork OpenUSD")
}

/// The namespace of a document-backed asset placement in the evaluated scene.
pub(crate) fn scene_prefix(name: &str, index: usize) -> std::borrow::Cow<'_, str> {
    if name.is_empty() { format!("#{index}").into() } else { name.into() }
}

/// An import can only own names inside its placement namespace.
pub(crate) fn in_scene_namespace(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn scene_names(doc: &gltf::Document, fbx: bool, prefix: &str) -> Result<Vec<String>> {
    if usd_document(doc) {
        return doc
            .nodes()
            .map(|n| {
                Ok(format!(
                    "{prefix}{}",
                    n.name().context("missing USD prim path")?
                ))
            })
            .collect();
    }
    let mut counts = HashMap::new();
    for node in doc.nodes() {
        *counts
            .entry(node_leaf(node.name().unwrap_or(""), fbx))
            .or_insert(0usize) += 1;
    }
    doc.nodes()
        .map(|node| {
            let name = node_leaf(node.name().unwrap_or(""), fbx);
            let key = if !name.is_empty()
                && counts[&name] == 1
                && !name
                    .strip_prefix('#')
                    .is_some_and(|n| n.parse::<i64>().is_ok())
            {
                name.to_owned()
            } else {
                let id = if fbx {
                    imported(node.index(), node.name(), node.extras())?
                        .id
                        .context("FBX node without a unique leaf needs a source ID")?
                } else {
                    node.index() as i64
                };
                format!("#{id}")
            };
            Ok(format!("{prefix}/{key}"))
        })
        .collect()
}

fn source_id(extras: &gltf::json::Extras) -> Result<Option<i64>> {
    #[derive(serde::Deserialize)]
    struct Source {
        source_id: Option<i64>,
    }
    let source: Source =
        serde_json::from_str(extras.as_ref().context("missing FBX identity")?.get())?;
    Ok(source.source_id)
}

fn imported(index: usize, path: Option<&str>, extras: &gltf::json::Extras) -> Result<Entry> {
    Ok(Entry {
        index,
        id: source_id(extras)?,
        parent: None,
        segment: path.context("missing FBX path")?.into(),
    })
}

fn children(parent: &str, siblings: &[(usize, &str)]) -> Vec<Entry> {
    let mut counts = HashMap::<_, usize>::new();
    for &(_, name) in siblings {
        *counts.entry(name).or_default() += 1;
    }
    siblings
        .iter()
        .map(|&(index, name)| {
            let id = index as i64;
            Entry {
                index,
                id: Some(id),
                parent: None,
                segment: format!("{parent}/{}", segment(name, id, counts[name] > 1)),
            }
        })
        .collect()
}

/// Internal material variants inherit the original source slot's overrides.
pub(crate) fn source_slot(material: &gltf::Material) -> Option<usize> {
    #[derive(serde::Deserialize)]
    struct Variant {
        source_slot: usize,
    }
    serde_json::from_str::<Variant>(material.extras().as_ref()?.get())
        .ok()
        .map(|variant| variant.source_slot)
}

pub(crate) fn materials(doc: &gltf::Document, fbx: bool) -> Result<Identities> {
    if usd_document(doc) {
        return Identities::new(
            doc.materials()
                .filter(|m| source_slot(m).is_none())
                .map(|m| Entry {
                    index: m.index().unwrap(),
                    id: None,
                    parent: None,
                    segment: m.name().unwrap_or_default().into(),
                })
                .collect(),
        );
    }

    if fbx {
        return doc
            .materials()
            .filter(|m| source_slot(m).is_none())
            .map(|m| imported(m.index().unwrap(), m.name(), m.extras()))
            .collect::<Result<_>>()
            .and_then(Identities::new);
    }
    let names = doc
        .materials()
        .map(|m| (m.index().unwrap(), m.name().unwrap_or("")))
        .collect::<Vec<_>>();
    Identities::new(children("/Materials", &names))
}

pub(crate) fn nodes(doc: &gltf::Document, fbx: bool) -> Result<Identities> {
    Ok(nodes_in(doc, fbx, &vork_limits::host::Budget::new(usize::MAX))?.0)
}

/// Imported node addresses. Construct each escaped path in its final allocation,
/// retaining its charge until the caller drops the address table.
pub(crate) fn nodes_in<'a>(
    doc: &gltf::Document,
    fbx: bool,
    room: &'a vork_limits::host::Budget,
) -> Result<(Identities, vork_limits::host::Reservation<'a>)> {
    use std::io::Write;
    use vork_limits::host::Phase;
    let mut owner = Phase::default().reserve(room, "imported node identities")?;
    let usd = usd_document(doc);
    let count = doc.nodes().filter(|n| !usd || n.extras().is_some()).count();
    let mut entries = room.buffer("imported node identities", count)?;
    if usd || fbx {
        for node in doc.nodes().filter(|n| !usd || n.extras().is_some()) {
            let (name, id) = if usd {
                (node.name().unwrap_or_default(), None)
            } else {
                (
                    node.name().context("missing FBX path")?,
                    source_id(node.extras())?,
                )
            };
            let bytes = room.array("imported source path", name.len(), |i| name.as_bytes()[i])?;
            entries.push(Entry {
                index: node.index(),
                id,
                parent: None,
                segment: String::from_utf8(bytes.retain(&mut owner))?,
            });
        }
    } else {
        let nodes = &doc.as_json().nodes;
        let mut roots = room.array("imported root flags", nodes.len(), |_| true)?;
        for child in doc.nodes().flat_map(|n| n.children()) {
            roots[child.index()] = false;
        }
        let mut pending = room.empty();
        let mut siblings = room.empty();
        // Queue siblings in document order. Equal names receive their numeric suffix.
        let mut queue = |parent: Option<usize>,
                         siblings: &mut vork_limits::host::Array<'_, (usize, bool, usize)>,
                         pending: &mut vork_limits::host::Array<'a, Entry>|
         -> Result<()> {
            let name = |i: usize| nodes[i].name.as_deref().unwrap_or("");
            siblings.sort_unstable_by(|a, b| name(a.0).cmp(name(b.0)).then(a.0.cmp(&b.0)));
            for group in siblings.chunk_by_mut(|a, b| name(a.0) == name(b.0)) {
                let duplicate = group.len() > 1;
                for entry in group {
                    entry.1 = duplicate;
                }
            }
            // Restore the document order used by ambiguity diagnostics.
            siblings.sort_unstable_by_key(|s| s.2);
            for &(i, duplicate, _) in &**siblings {
                let leaf = name(i);
                let mut suffix = [0u8; 24];
                let digits = if duplicate || leaf.is_empty() {
                    let mut writer = &mut suffix[..];
                    write!(writer, "#{i}")?;
                    24 - writer.len()
                } else {
                    0
                };
                let escaped = leaf
                    .bytes()
                    .filter(|c| matches!(c, b'%' | b'/' | b'#'))
                    .count();
                // One escaped segment: ancestors stay in their own entries.
                let len = leaf
                    .len()
                    .checked_add(
                        escaped
                            .checked_mul(2)
                            .context("imported node path too large")?,
                    )
                    .and_then(|n| n.checked_add(digits))
                    .context("imported node path too large")?;
                let mut path = room.buffer("imported node path", len)?;
                for byte in leaf.bytes() {
                    match byte {
                        b'%' => path.extend(*b"%25"),
                        b'/' => path.extend(*b"%2F"),
                        b'#' => path.extend(*b"%23"),
                        _ => path.push(byte),
                    }
                }
                path.extend(suffix[..digits].iter().copied());
                pending.try_push(
                    "imported pending node addresses",
                    Entry {
                        index: i,
                        id: Some(i as i64),
                        parent,
                        segment: String::from_utf8(path.retain(&mut owner))?,
                    },
                )?;
            }
            Ok(())
        };
        for (i, &root) in roots.iter().enumerate() {
            if root {
                siblings.try_push("imported root addresses", (i, false, siblings.len()))?;
            }
        }
        queue(None, &mut siblings, &mut pending)?;
        while let Some(entry) = pending.pop() {
            siblings.clear();
            if let Some(children) = &nodes[entry.index].children {
                for c in children {
                    siblings.try_push(
                        "imported sibling addresses",
                        (c.value(), false, siblings.len()),
                    )?;
                }
            }
            queue(Some(entries.len()), &mut siblings, &mut pending)?;
            entries.try_push("imported node identities", entry)?;
        }
    }
    let mut table = Identities::indexed(entries.retain(&mut owner), room, &mut owner)?;
    table.tree = !(usd || fbx);
    Ok((table, owner))
}

#[cfg(test)]
pub(super) fn assert_scene_target(
    doc: &gltf::Document,
    fbx: bool,
    target: &str,
    local: usize,
) -> Result<()> {
    let names = scene_names(doc, fbx, "actor")?;
    let mut nodes = vec![
        crate::EvalNode {
            node: serde_json::from_value(serde_json::json!({"name":"observer","target":target}))?,
            world: glam::Mat4::IDENTITY,
            parent: None,
            dynamic: false,
            camera: None,
            embedded: None,
        },
        crate::EvalNode {
            node: serde_json::from_value(serde_json::json!({"name":"actor"}))?,
            world: glam::Mat4::IDENTITY,
            parent: None,
            dynamic: false,
            camera: None,
            embedded: None,
        },
    ];
    crate::lights::import(
        doc,
        1,
        0,
        glam::Mat4::IDENTITY,
        &names,
        &[target].into_iter().collect(),
        &Default::default(),
        &mut nodes,
        &mut Default::default(),
    )?;
    let plan = crate::targets::Plan::compile(&mut nodes)?;
    let index = plan.aims[0].unwrap().node().unwrap();
    assert_eq!(nodes[index].embedded.unwrap().1, local);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The linear scan the index replaced, as the oracle.
    fn scanned(ids: &Identities, key: &str) -> std::result::Result<usize, Vec<String>> {
        let id = key.strip_prefix('#').and_then(|s| s.parse::<i64>().ok());
        let paths: Vec<String> = (0..ids.entries.len()).map(|p| ids.path(p)).collect();
        let full_path = key.starts_with('/') && paths.iter().any(|path| path == key);
        let matches: Vec<_> = ids
            .entries
            .iter()
            .zip(&paths)
            .filter(|(entry, path)| {
                if let Some(id) = id {
                    return entry.id == Some(id);
                }
                if full_path {
                    return *path == key;
                }
                let leaf = path.rsplit('/').next().unwrap_or_default();
                let name = leaf.split('#').next().unwrap_or_default();
                leaf == key || urlencoding::decode(name).is_ok_and(|s| s == key)
            })
            .collect();
        match matches.as_slice() {
            [(one, _)] => Ok(one.index),
            _ => Err(matches.iter().map(|(_, path)| (*path).clone()).collect()),
        }
    }

    /// Audit 379-4: a single override binds through this index. Holding each
    /// node's full path cost depth²/2 segments: about 100 MB at 4,000 deep and
    /// 2 GB at 20,000, which the deep-chain install peaked at.
    #[test]
    fn deep_trees_index_one_segment_per_node() -> Result<()> {
        let depth = 4_000usize;
        let nodes: Vec<_> = (0..depth)
            .map(|i| {
                let mut node = serde_json::json!({"name":format!("n{i}")});
                if i + 1 < depth {
                    node["children"] = serde_json::json!([i + 1]);
                }
                node
            })
            .collect();
        let doc = gltf::Gltf::from_slice(
            serde_json::json!({"asset":{"version":"2.0"},"nodes":nodes})
                .to_string()
                .as_bytes(),
        )?
        .document;
        let (ids, held) = crate::test_heap::peak(|| nodes_of(&doc));
        let ids = ids?;
        assert!(
            held < 8 << 20,
            "{held} bytes held to index {depth} nested nodes"
        );
        assert_eq!(ids.resolve(&format!("n{}", depth - 1))?, depth - 1);
        assert_eq!(ids.resolve("/n0/n1/n2/n3")?, 3);
        assert!(ids.resolve("/n0/n2").is_err());
        Ok(())
    }

    #[test]
    fn indexed_lookups_match_the_scan_and_examine_only_their_matches() -> Result<()> {
        // Audit 090b item 7: thousands of uniquely named siblings, plus
        // repeated, escaped and empty names. Every address resolves as the old
        // scan did, and examines only its own matches.
        let mut nodes =
            vec![serde_json::json!({"name":"root","children":(1..4007).collect::<Vec<_>>()})];
        for i in 0..4000 {
            nodes.push(serde_json::json!({"name":format!("joint{i}")}));
        }
        for name in ["twin", "twin", "a/b", "50%", "", "x#y"] {
            nodes.push(serde_json::json!({"name":name}));
        }
        let doc = gltf::Gltf::from_slice(
            serde_json::json!({"asset":{"version":"2.0"},"nodes":nodes})
                .to_string()
                .as_bytes(),
        )?
        .document;
        let ids = nodes_of(&doc)?;
        let mut keys: Vec<String> = (0..ids.entries.len())
            .flat_map(|p| {
                let path = ids.path(p);
                let leaf = path.rsplit('/').next().unwrap_or_default().to_owned();
                [path, leaf, format!("#{}", ids.entries[p].index)]
            })
            .collect();
        keys.extend(
            [
                "twin", "a/b", "a%2Fb", "50%", "x#y", "missing", "/nope", "#999999",
            ]
            .map(String::from),
        );
        for key in &keys {
            let indexed = ids.resolve(key);
            match (scanned(&ids, key), &indexed) {
                (Ok(a), Ok(b)) => assert_eq!(a, *b, "{key:?}"),
                (Err(paths), Err(error)) if paths.len() > 1 => {
                    for path in paths {
                        assert!(error.to_string().contains(&path), "{key:?}: {error}");
                    }
                }
                (Err(_), Err(_)) => {}
                (scan, _) => panic!("{key:?}: scan {scan:?}, index {indexed:?}"),
            }
        }
        let names: Vec<String> = (0..4000).map(|i| format!("joint{i}")).collect();
        let before = examined();
        for name in &names {
            ids.resolve(name)?;
        }
        assert_eq!(examined() - before, names.len());
        Ok(())
    }

    fn nodes_of(doc: &gltf::Document) -> Result<Identities> {
        nodes(doc, false)
    }

    #[test]
    fn usd_override_addresses() -> Result<()> {
        let doc = gltf::Gltf::from_slice(
            br#"{"asset":{"version":"2.0","generator":"vork OpenUSD"},"nodes":[
            {"name":"/Asset/Links/strap","extras":{"usd_path":"/Asset/Links/strap"}},
            {"name":"/Other/strap","extras":{"usd_path":"/Other/strap"}}
        ],"materials":[{"name":"/Asset/Looks/cloth"}]}"#,
        )?
        .document;
        let ids = nodes(&doc, false)?;
        assert_eq!(ids.resolve("/Asset/Links/strap")?, 0);
        assert!(
            ids.resolve("strap")
                .unwrap_err()
                .to_string()
                .contains("ambiguous")
        );
        assert!(
            ids.resolve("#1")
                .unwrap_err()
                .to_string()
                .contains("/Other/strap")
        );
        assert_eq!(materials(&doc, false)?.resolve("/Asset/Looks/cloth")?, 0);
        Ok(())
    }

    #[test]
    fn gltf_scene_target_uses_document_index() -> Result<()> {
        let doc = gltf::Gltf::from_slice(br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1]}],"nodes":[{"name":"Body"},{"translation":[4,0,0]}]}"#)?.document;
        super::assert_scene_target(&doc, false, "actor/#1", 1)?;
        super::assert_scene_target(&doc, false, "actor/Body", 0)
    }

    #[test]
    fn imported_node_paths_fit_the_measured_allocator_boundary() -> Result<()> {
        use vork_limits::host::Budget;
        let doc = gltf::Gltf::from_slice(br##"{"asset":{"version":"2.0"},"nodes":[{"name":"A/%#","children":[2,1]},{"name":"Part"},{"name":"Part"}]}"##)?.document;
        let unlimited = Budget::new(usize::MAX);
        let (ids, bytes) = crate::test_heap::peak(|| nodes_in(&doc, false, &unlimited));
        let (table, charge) = ids?;
        assert_eq!(table.resolve("/A%2F%25%23/Part#2")?, 2);
        drop((table, charge));
        let exact = Budget::new(bytes as usize);
        drop(nodes_in(&doc, false, &exact)?);
        let short = Budget::new(bytes as usize - 1);
        let err = nodes_in(&doc, false, &short)
            .err()
            .expect("short imported node table");
        assert!(err.is::<vork_limits::host::Error>());
        assert_eq!(short.available(), bytes as usize - 1);
        Ok(())
    }

    #[test]
    fn gltf_override_addresses() -> Result<()> {
        let doc = gltf::Gltf::from_slice(br##"{"asset":{"version":"2.0"},"nodes":[{"name":"A/%#","children":[1,2]},{"name":"Part"},{"name":"Part"}],"materials":[{"name":"Coat"},{"name":"Coat"}]}"##)?.document;
        let nodes = nodes(&doc, false)?;
        for key in ["/A%2F%25%23/Part#2", "Part#2", "#2"] {
            assert_eq!(nodes.resolve(key)?, 2);
        }
        assert!(
            nodes
                .resolve("Part")
                .unwrap_err()
                .to_string()
                .contains("/A%2F%25%23/Part#1")
        );
        let materials = materials(&doc, false)?;
        for key in ["/Materials/Coat#1", "Coat#1", "#1"] {
            assert_eq!(materials.resolve(key)?, 1);
        }
        Ok(())
    }
}
