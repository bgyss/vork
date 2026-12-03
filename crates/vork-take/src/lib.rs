//! Immutable take archives. Little-endian packed arrays precede a seekable footer index.
pub mod interchange;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use vork_time::{Time, exact::Germ};

const MAGIC: &[u8; 8] = b"VTAKE001";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scalar {
    F32,
    U32,
    I32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Array {
    pub scalar: Scalar,
    pub components: u8,
    pub count: u64,
    pub semantic: String,
}
impl Array {
    fn bytes(&self) -> Result<u64> {
        ensure!(
            (1..=16).contains(&self.components),
            "invalid component count"
        );
        self.count
            .checked_mul(u64::from(self.components) * 4)
            .context("array length overflow")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Topology {
    Triangles,
    Points,
    Grid {
        dimensions: [u32; 3],
        grid_to_world: [f64; 16],
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct Span {
    array: Array,
    offset: u64,
}
#[derive(Debug, Serialize, Deserialize)]
struct Sample {
    #[serde(with = "timestamp")]
    time: Time,
    topology: Topology,
    columns: Vec<Span>,
}
mod timestamp {
    use super::Time;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(time: &Time, s: S) -> Result<S::Ok, S::Error> {
        [time.numerator(), time.denominator()].serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Time, D::Error> {
        let [num, den] = <[i64; 2]>::deserialize(d)?;
        Time::new(num, den).map_err(serde::de::Error::custom)
    }
}
#[derive(Debug, Serialize, Deserialize)]
struct Index {
    generation: String,
    outputs: BTreeMap<String, Vec<Sample>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restart: Option<serde_json::Value>,
}

pub struct Writer {
    archive: NamedTempFile,
    index: Index,
}

impl Writer {
    pub fn new(directory: &Path, generation: String) -> Result<Self> {
        ensure!(!generation.is_empty(), "missing take generation");
        let mut archive = NamedTempFile::new_in(directory)?;
        archive.write_all(MAGIC)?;
        Ok(Self {
            archive,
            index: Index {
                generation,
                outputs: BTreeMap::new(),
                restart: None,
            },
        })
    }

    pub fn append(
        &mut self,
        name: &str,
        time: Time,
        topology: Topology,
        arrays: &[(Array, &[u8])],
    ) -> Result<()> {
        ensure!(
            !name.is_empty() && !arrays.is_empty(),
            "sample needs an output name and arrays"
        );
        if let Some(last) = self.index.outputs.get(name).and_then(|s| s.last()) {
            ensure!(
                last.time < time,
                "sample times must increase within an output"
            );
        }
        let mut columns = Vec::with_capacity(arrays.len());
        for (array, data) in arrays {
            ensure!(
                array.bytes()? == data.len() as u64,
                "live count differs from payload"
            );
            columns.push(Span {
                array: array.clone(),
                offset: self.archive.stream_position()?,
            });
            self.archive.write_all(data)?;
        }
        self.index
            .outputs
            .entry(name.to_owned())
            .or_default()
            .push(Sample {
                time,
                topology,
                columns,
            });
        Ok(())
    }

    pub fn publish(mut self, path: &Path) -> Result<()> {
        let offset = self.archive.stream_position()?;
        serde_json::to_writer(&mut self.archive, &self.index)?;
        self.archive.write_all(&offset.to_le_bytes())?;
        self.archive.write_all(MAGIC)?;
        self.archive.as_file().sync_all()?;
        self.archive.persist_noclobber(path)?;
        Ok(())
    }
}

/// Transfers ownership of completed readbacks to a bounded disk writer.
/// Dropping an unfinished queue discards its unpublished generation.
pub struct PublicationQueue {
    sender: std::sync::mpsc::SyncSender<(String, Snapshot)>,
    worker: std::thread::JoinHandle<Result<Writer>>,
}

impl PublicationQueue {
    pub fn new(directory: &Path, generation: String, capacity: usize) -> Result<Self> {
        let mut writer = Writer::new(directory, generation)?;
        let (sender, receiver) = std::sync::mpsc::sync_channel::<(String, Snapshot)>(capacity);
        let worker = std::thread::Builder::new()
            .name("take-writer".into())
            .spawn(move || {
                for (name, sample) in receiver {
                    let arrays: Vec<_> = sample
                        .arrays
                        .iter()
                        .map(|(array, data)| (array.clone(), data.as_slice()))
                        .collect();
                    writer.append(&name, sample.time, sample.topology, &arrays)?;
                }
                Ok(writer)
            })?;
        Ok(Self { sender, worker })
    }

    pub fn enqueue(&self, name: String, sample: Snapshot) -> Result<()> {
        self.sender
            .send((name, sample))
            .map_err(|_| anyhow::anyhow!("take writer stopped"))
    }

    pub fn publish(self, path: &Path) -> Result<()> {
        drop(self.sender);
        self.worker
            .join()
            .map_err(|_| anyhow::anyhow!("take writer panicked"))??
            .publish(path)
    }
}

pub struct Reader {
    archive: File,
    index: Index,
}
pub struct Snapshot {
    pub time: Time,
    pub topology: Topology,
    pub arrays: Vec<(Array, Vec<u8>)>,
}

impl Reader {
    pub fn open(path: &Path, generation: &str) -> Result<Self> {
        let reader = Self::open_archive(path)?;
        ensure!(
            reader.generation() == generation,
            "take generation mismatch"
        );
        Ok(reader)
    }

    /// Open the archive selected for export, retaining the same file handle
    /// for the index and every subsequent payload read.
    pub fn open_archive(path: &Path) -> Result<Self> {
        let mut archive = File::open(path)?;
        let mut magic = [0; 8];
        archive.read_exact(&mut magic)?;
        ensure!(&magic == MAGIC, "unsupported take version");
        let footer = archive.seek(SeekFrom::End(-16))?;
        let mut offset = [0; 8];
        archive.read_exact(&mut offset)?;
        archive.read_exact(&mut magic)?;
        let offset = u64::from_le_bytes(offset);
        ensure!(
            &magic == MAGIC && (8..footer).contains(&offset),
            "invalid take footer"
        );
        archive.seek(SeekFrom::Start(offset))?;
        let index: Index = serde_json::from_reader((&mut archive).take(footer - offset))?;
        ensure!(!index.generation.is_empty(), "missing take generation");
        for samples in index.outputs.values() {
            ensure!(
                !samples.is_empty() && samples.windows(2).all(|s| s[0].time < s[1].time),
                "invalid sample times"
            );
            for span in samples.iter().flat_map(|s| &s.columns) {
                ensure!(
                    span.offset >= 8
                        && span.offset <= offset
                        && span.array.bytes()? <= offset - span.offset,
                    "array outside take payload"
                );
            }
        }
        Ok(Self { archive, index })
    }

    pub fn generation(&self) -> &str {
        &self.index.generation
    }

    pub fn outputs(&self) -> impl Iterator<Item = &str> {
        self.index.outputs.keys().map(String::as_str)
    }

    /// Exact times in ascending order, independent for each named output.
    pub fn sample_times(&self, name: &str) -> Result<impl Iterator<Item = Time> + '_> {
        let samples = self
            .index
            .outputs
            .get(name)
            .context("unknown take output")?;
        Ok(samples.iter().map(|sample| sample.time))
    }

    pub fn held_time(&self, name: &str, time: &Germ) -> Result<Time> {
        let samples = self
            .index
            .outputs
            .get(name)
            .context("unknown take output")?;
        Ok(samples[held_index(samples, time, |s| s.time)].time)
    }

    pub fn read(&mut self, name: &str, time: &Germ) -> Result<Snapshot> {
        let samples = self
            .index
            .outputs
            .get(name)
            .context("unknown take output")?;
        let sample = &samples[held_index(samples, time, |s| s.time)];
        let mut arrays = Vec::with_capacity(sample.columns.len());
        for span in &sample.columns {
            self.archive.seek(SeekFrom::Start(span.offset))?;
            let mut data = vec![0; usize::try_from(span.array.bytes()?)?];
            self.archive.read_exact(&mut data)?;
            arrays.push((span.array.clone(), data));
        }
        Ok(Snapshot {
            time: sample.time,
            topology: sample.topology.clone(),
            arrays,
        })
    }
}

fn held_index<T>(samples: &[T], time: &Germ, at: impl Fn(&T) -> Time) -> usize {
    samples
        .partition_point(|s| !time.compare_point(&at(s).exact()).is_lt())
        .saturating_sub(1)
}

pub enum Playback {
    Native(Reader),
    Interchange(interchange::Interchange),
}
impl Playback {
    pub fn open(path: &Path, generation: &str) -> Result<Self> {
        if path.is_dir() {
            Ok(Self::Interchange(interchange::Interchange::open(
                path, generation,
            )?))
        } else {
            Ok(Self::Native(Reader::open(path, generation)?))
        }
    }

    pub fn held_time(&self, name: &str, time: &Germ) -> Result<Time> {
        match self {
            Self::Native(r) => r.held_time(name, time),
            Self::Interchange(r) => r.held_time(name, time),
        }
    }

    pub fn read(&mut self, name: &str, time: &Germ) -> Result<Snapshot> {
        match self {
            Self::Native(r) => r.read(name, time),
            Self::Interchange(r) => r.read(name, time),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immutable_archive_holds_in_resource_clock_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("water.vtake");
        let writer = PublicationQueue::new(dir.path(), "first".into(), 1)?;
        let subframe = Time::new(1001, 48000)?;
        for (time, value) in [(Time::ZERO, 1f32), (subframe, 2f32)] {
            let column = Array {
                scalar: Scalar::F32,
                components: 1,
                count: 1,
                semantic: "distance".into(),
            };
            writer.enqueue(
                "water_display".into(),
                Snapshot {
                    time,
                    topology: Topology::Grid {
                        dimensions: [1; 3],
                        grid_to_world: [
                            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                        ],
                    },
                    arrays: vec![(column, value.to_le_bytes().to_vec())],
                },
            )?;
        }
        writer.publish(&path)?;
        assert!(
            Writer::new(dir.path(), "second".into())?
                .publish(&path)
                .is_err()
        );
        assert!(Reader::open(&path, "second").is_err());
        let mut reader = Reader::open(&path, "first")?;
        let export = Reader::open_archive(&path)?;
        assert_eq!(export.generation(), "first");
        assert_eq!(export.outputs().collect::<Vec<_>>(), ["water_display"]);
        assert_eq!(
            export.sample_times("water_display")?.collect::<Vec<_>>(),
            [Time::ZERO, subframe]
        );
        let current = reader.read("water_display", &Germ::point(subframe.exact()))?;
        assert_eq!(current.arrays[0].1, 2f32.to_le_bytes());
        let previous = reader.read("water_display", &Germ::left(subframe.exact()))?;
        assert_eq!(previous.arrays[0].1, 1f32.to_le_bytes());
        Ok(())
    }
}
