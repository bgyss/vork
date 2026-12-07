//! Contiguous channel descriptors. The bevel plan can reserve their allocator layout.
use super::Channel;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Named<T>(pub(super) Vec<(String, T)>);
pub type Channels = Named<Channel>;
pub type MissingChannels = Named<Vec<u32>>;

impl<T> Default for Named<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Named<T> {
    /// Adopt a packed descriptor array whose names are unique.
    pub fn from_unique_entries(mut entries: Vec<(String, T)>) -> Self {
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        debug_assert!(entries.windows(2).all(|pair| pair[0].0 != pair[1].0));
        Self(entries)
    }

    pub fn into_entries(self) -> Vec<(String, T)> { self.0 }

    pub fn remove_entry(&mut self, name: &str) -> Option<(String, T)> {
        self.0
            .binary_search_by(|(key, _)| key.as_str().cmp(name))
            .ok()
            .map(|i| self.0.remove(i))
    }

    pub fn get(&self, name: &str) -> Option<&T> {
        self.0.binary_search_by(|(n, _)| n.as_str().cmp(name)).ok().map(|i| &self.0[i].1)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut T> {
        self.0.iter_mut().find(|(n, _)| n == name).map(|(_, ch)| ch)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, (String, T)> {
        self.0.iter()
    }
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, (String, T)> {
        self.0.iter_mut()
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|(n, _)| n)
    }
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.0.iter().map(|(_, ch)| ch)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.iter_mut().map(|(_, ch)| ch)
    }

    pub fn insert(&mut self, name: String, channel: T) {
        match self.0.binary_search_by(|(n, _)| n.cmp(&name)) {
            Ok(i) => self.0[i].1 = channel,
            Err(i) => self.0.insert(i, (name, channel)),
        }
    }
}

impl<'a, T> IntoIterator for &'a Named<T> {
    type Item = &'a (String, T);
    type IntoIter = std::slice::Iter<'a, (String, T)>;
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

impl<T> Extend<(String, T)> for Named<T> {
    fn extend<I: IntoIterator<Item = (String, T)>>(&mut self, entries: I) {
        for (name, value) in entries {
            self.insert(name, value);
        }
    }
}
impl<T> FromIterator<(String, T)> for Named<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(entries: I) -> Self {
        let mut result = Self::default();
        result.extend(entries);
        result
    }
}
impl<T> std::ops::Index<&str> for Named<T> {
    type Output = T;
    fn index(&self, key: &str) -> &T {
        self.get(key).expect("missing named channel")
    }
}

impl<T> From<BTreeMap<String, T>> for Named<T> {
    fn from(map: BTreeMap<String, T>) -> Self {
        Self(map.into_iter().collect())
    }
}

impl<T: Serialize> Serialize for Named<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(name, ch)| (name, ch)))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(deserializer).map(Self::from)
    }
}

impl<T, const N: usize> From<[(String, T); N]> for Named<T> {
    fn from(entries: [(String, T); N]) -> Self {
        Self::from(BTreeMap::from(entries))
    }
}

impl MissingChannels {
    /// Copy retained slot sets and, for a generated UV chart, include the
    /// distinct material slots which lacked authored coordinates.
    pub(super) fn copy_in<'a>(
        &self,
        generated_uv_slots: Option<&[u32]>,
        budget: &'a vork_limits::host::Budget,
        owner: &mut vork_limits::host::Reservation<'a>,
    ) -> anyhow::Result<Self> {
        let uv = "TEXCOORD_0";
        let mut combined = None;
        if let Some(slots) = generated_uv_slots {
            let previous = self.get(uv).map_or(&[][..], Vec::as_slice);
            let count = previous
                .len()
                .checked_add(slots.len())
                .ok_or(vork_limits::host::Error::Layout)?;
            let mut set = budget.buffer("bevel missing UV slot discovery", count)?;
            set.extend(previous.iter().chain(slots).copied());
            set.sort_unstable();
            set.dedup();
            combined = Some(set);
        }
        let entries = self
            .0
            .iter()
            .filter(|(name, _)| name != uv || combined.is_none())
            .map(|(name, slots)| (name.as_str(), slots.as_slice()))
            .chain(combined.as_ref().map(|slots| (uv, &slots[..])));
        let mut descriptors =
            budget.buffer("bevel missing channel descriptors", entries.clone().count())?;
        for (key, slots) in entries {
            let mut phase = vork_limits::host::Phase::default();
            let name = phase.array(key.len())?;
            let values = phase.array(slots.len())?;
            let mut reservation = phase.reserve(budget, "bevel missing channel")?;
            let name = reservation.fill(name, |i| key.as_bytes()[i])?.retain(owner);
            let values = reservation.fill(values, |i| slots[i])?.retain(owner);
            descriptors.push((String::from_utf8(name)?, values));
        }
        Ok(Self::from_unique_entries(descriptors.retain(owner)))
    }

    pub fn mark(&mut self, name: &str, slot: u32) {
        let index = match self.0.binary_search_by(|(key, _)| key.as_str().cmp(name)) {
            Ok(index) => index,
            Err(index) => {
                self.0.insert(index, (name.to_owned(), Vec::new()));
                index
            }
        };
        let slots = &mut self.0[index].1;
        if let Err(index) = slots.binary_search(&slot) {
            slots.insert(index, slot);
        }
    }
}
