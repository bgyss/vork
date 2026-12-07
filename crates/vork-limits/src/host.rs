//! Reservations for overlapping host builder allocations.
use std::alloc::Layout;
use std::collections::TryReserveError;
use std::fmt;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Layout,
    Capacity {
        phase: &'static str,
        requested: usize,
        available: usize,
    },
    Allocation(TryReserveError),
    EntryMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Layout => write!(f, "host allocation exceeds addressable size"),
            Self::Capacity {
                phase,
                requested,
                available,
            } => write!(
                f,
                "{phase} needs {requested} new bytes of host memory with {available} bytes available"
            ),
            Self::Allocation(e) => write!(f, "host allocation failed after admission: {e}"),
            Self::EntryMismatch => write!(f, "allocation exceeds remaining phase reservation"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Budget(AtomicUsize);

impl Budget {
    pub fn available(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }

    /// A phase with a single fixed-length destination.
    pub fn array<T>(
        &self,
        name: &'static str,
        count: usize,
        init: impl FnMut(usize) -> T,
    ) -> Result<Array<'_, T>, Error> {
        let mut phase = Phase::default();
        let entry = phase.array(count)?;
        phase.reserve(self, name)?.fill(entry, init)
    }

    pub fn empty<T>(&self) -> Array<'_, T> {
        Array { values: Vec::new(), _charge: Reservation { budget: self, bytes: 0 } }
    }

    pub fn buffer<T>(&self, name: &'static str, count: usize) -> Result<Array<'_, T>, Error> {
        let mut phase = Phase::default();
        let entry = phase.array::<T>(count)?;
        phase.reserve(self, name)?.buffer(entry)
    }

    pub fn new(headroom: usize) -> Self {
        Self(AtomicUsize::new(headroom))
    }
}

#[derive(Default)]
pub struct Phase(usize);

/// Exact allocator layout and element count for one destination.
pub struct Entry<T> {
    count: usize,
    bytes: usize,
    element: PhantomData<T>,
}

pub struct Entries<T> {
    count: usize,
    bytes: usize,
    remaining: usize,
    element: PhantomData<T>,
}
impl<T> Iterator for Entries<T> {
    type Item = Entry<T>;
    fn next(&mut self) -> Option<Entry<T>> {
        self.remaining = self.remaining.checked_sub(1)?;
        Some(Entry {
            count: self.count,
            bytes: self.bytes,
            element: PhantomData,
        })
    }
}

/// Growth of an existing destination. A successful realloc increases live
/// requested bytes by the difference between the two allocator layouts.
pub struct Growth<T> {
    capacity: usize,
    bytes: usize,
    element: PhantomData<T>,
}

impl<T> Growth<T> {
    pub fn to(values: &Vec<T>, capacity: usize) -> Result<Self, Error> {
        let layout = Layout::array::<T>(capacity).map_err(|_| Error::Layout)?;
        let existing = values.capacity().saturating_mul(std::mem::size_of::<T>());
        Ok(Self {
            capacity,
            bytes: layout.size().saturating_sub(existing),
            element: PhantomData,
        })
    }
}

impl Phase {
    /// Combine destinations that must obtain their headroom atomically.
    pub fn and(self, other: Self) -> Result<Self, Error> {
        Ok(Self(self.0.checked_add(other.0).ok_or(Error::Layout)?))
    }

    pub fn bytes(&self) -> usize {
        self.0
    }

    pub fn include<T>(&mut self, growth: Growth<T>) -> Result<Growth<T>, Error> {
        self.0 = self.0.checked_add(growth.bytes).ok_or(Error::Layout)?;
        Ok(growth)
    }

    pub fn array<T>(&mut self, count: usize) -> Result<Entry<T>, Error> {
        let bytes = Layout::array::<T>(count).map_err(|_| Error::Layout)?.size();
        self.0 = self.0.checked_add(bytes).ok_or(Error::Layout)?;
        Ok(Entry {
            count,
            bytes,
            element: PhantomData,
        })
    }

    pub fn arrays<T>(&mut self, count: usize, copies: usize) -> Result<Entries<T>, Error> {
        let bytes = Layout::array::<T>(count).map_err(|_| Error::Layout)?.size();
        self.0 = self
            .0
            .checked_add(bytes.checked_mul(copies).ok_or(Error::Layout)?)
            .ok_or(Error::Layout)?;
        Ok(Entries {
            count,
            bytes,
            remaining: copies,
            element: PhantomData,
        })
    }

    pub fn reserve<'a>(
        self,
        budget: &'a Budget,
        phase: &'static str,
    ) -> Result<Reservation<'a>, Error> {
        budget
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |available| {
                available.checked_sub(self.0)
            })
            .map_err(|available| Error::Capacity {
                phase,
                requested: self.0,
                available,
            })?;
        Ok(Reservation {
            budget,
            bytes: self.0,
        })
    }
}

pub struct Reservation<'a> {
    budget: &'a Budget,
    bytes: usize,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.budget.0.fetch_add(self.bytes, Ordering::Relaxed);
    }
}

impl<'a> Reservation<'a> {
    pub fn bytes(&self) -> usize { self.bytes }

    /// Recover an array previously retained by this aggregate when moving a
    /// field to another owner, or when releasing it before its siblings.
    pub fn take_vec<T>(&mut self, values: Vec<T>) -> Result<Array<'a, T>, Error> {
        let bytes = Layout::array::<T>(values.capacity()).map_err(|_| Error::Layout)?.size();
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Error::EntryMismatch)?;
        Ok(Array { values, _charge: Reservation { budget: self.budget, bytes } })
    }

    /// Native allocator hooks report their concrete allocator layout, including
    /// STL node and bucket storage, immediately before and after allocation.
    pub fn acquire_bytes(&mut self, name: &'static str, bytes: usize) -> Result<(), Error> {
        let mut phase = Phase::default();
        phase.array::<u8>(bytes)?;
        phase.reserve(self.budget, name)?.transfer(self);
        Ok(())
    }

    pub fn release_bytes(&mut self, bytes: usize) {
        self.bytes = self.bytes.checked_sub(bytes).expect("released unowned native allocation");
        self.budget.0.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn transfer(mut self, owner: &mut Reservation<'a>) {
        assert!(std::ptr::eq(self.budget, owner.budget));
        owner.bytes += std::mem::take(&mut self.bytes);
    }

    pub fn grow<T>(
        &mut self,
        values: &mut Vec<T>,
        growth: Growth<T>,
        owner: &mut Reservation<'a>,
    ) -> Result<(), Error> {
        if !std::ptr::eq(self.budget, owner.budget)
            || growth.bytes != Growth::to(values, growth.capacity)?.bytes
        {
            return Err(Error::EntryMismatch);
        }
        let remaining = self
            .bytes
            .checked_sub(growth.bytes)
            .ok_or(Error::EntryMismatch)?;
        values
            .try_reserve_exact(growth.capacity.saturating_sub(values.len()))
            .map_err(Error::Allocation)?;
        self.bytes = remaining;
        owner.bytes += growth.bytes;
        Ok(())
    }

    pub fn fill<T>(
        &mut self,
        entry: Entry<T>,
        init: impl FnMut(usize) -> T,
    ) -> Result<Array<'a, T>, Error> {
        let count = entry.count;
        let mut array = self.buffer(entry)?;
        array.values.extend((0..count).map(init));
        Ok(array)
    }

    /// Consume a phase entry for a destination filled in traversal order.
    pub fn buffer<T>(&mut self, entry: Entry<T>) -> Result<Array<'a, T>, Error> {
        let remaining = self
            .bytes
            .checked_sub(entry.bytes)
            .ok_or(Error::EntryMismatch)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(entry.count)
            .map_err(Error::Allocation)?;
        self.bytes = remaining;
        Ok(Array {
            values,
            _charge: Reservation {
                budget: self.budget,
                bytes: entry.bytes,
            },
        })
    }
}

/// Field order releases the allocation before returning its charge.
pub struct Array<'a, T> {
    values: Vec<T>,
    _charge: Reservation<'a>,
}

impl<'a, T> Array<'a, T> {
    pub fn push(&mut self, value: T) {
        assert!(self.values.len() < self.values.capacity(), "phase destination overflow");
        self.values.push(value);
    }
    /// Admit the next batch when a topology-dependent count is discovered incrementally.
    pub fn try_push(&mut self, phase: &'static str, value: T) -> Result<(), Error> {
        if self.values.len() == self.values.capacity() {
            let capacity = self.values.capacity().checked_mul(2).ok_or(Error::Layout)?.max(1);
            let mut plan = Phase::default();
            let growth = plan.include(Growth::to(&self.values, capacity)?)?;
            plan.reserve(self._charge.budget, phase)?.grow(&mut self.values, growth, &mut self._charge)?;
        }
        self.push(value);
        Ok(())
    }
    pub fn keep(&mut self, f: impl FnMut(&T) -> bool) { self.values.retain(f); }
    pub fn extend(&mut self, values: impl IntoIterator<Item=T>) {
        for value in values { self.push(value); }
    }
    pub fn pop(&mut self) -> Option<T> { self.values.pop() }
    pub fn remove(&mut self, index: usize) -> T { self.values.remove(index) }
    pub fn clear(&mut self) { self.values.clear(); }
    pub fn drain(&mut self) -> std::vec::Drain<'_, T> { self.values.drain(..) }
    pub fn dedup_by(&mut self, same: impl FnMut(&mut T, &mut T) -> bool) { self.values.dedup_by(same); }
    pub fn dedup(&mut self) where T: PartialEq { self.values.dedup(); }

    /// Move the allocation into an aggregate owner that shares this budget.
    pub fn retain(self, owner: &mut Reservation<'a>) -> Vec<T> {
        self._charge.transfer(owner);
        self.values
    }
}

impl<T: fmt::Debug> fmt::Debug for Array<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.values.fmt(f) }
}

impl<'b,T> IntoIterator for &'b Array<'_,T> {
    type Item = &'b T;
    type IntoIter = std::slice::Iter<'b,T>;
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}
impl<T> Deref for Array<'_, T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.values
    }
}

impl<T> DerefMut for Array<'_, T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contending_phases_refuse_atomically_while_retaining_prior_buffers() {
        let budget = Budget::new(5);
        let rendezvous = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let run = || {
                let retained = budget.array("prior phase", 2, |_| 0u8).unwrap();
                rendezvous.wait();
                let mut phase = Phase::default();
                phase.array::<u8>(1).unwrap();
                phase.array::<u8>(1).unwrap();
                assert!(matches!(phase.reserve(&budget, "next phase"),
                    Err(Error::Capacity { requested: 2, available: 1, .. })));
                assert_eq!(budget.available(), 1);
                rendezvous.wait();
                drop(retained);
            };
            scope.spawn(run);
            run();
        });
        assert_eq!(budget.available(), 5);
    }

    #[test]
    fn exact_fit_and_retained_array_across_phases() {
        let budget = Budget::new(19);
        let mut phase = Phase::default();
        let indices = phase.array::<u32>(4).unwrap();
        let scratch = phase.array::<u8>(3).unwrap();
        let mut reservation = phase.reserve(&budget, "split").unwrap();
        let indices = reservation.fill(indices, |i| i as u32).unwrap();
        drop(reservation.fill(scratch, |_| 0).unwrap());
        drop(reservation);
        let mut next = Phase::default();
        next.array::<u8>(4).unwrap();
        assert!(matches!(
            next.reserve(&budget, "fill"),
            Err(Error::Capacity { available: 3, .. })
        ));
        drop(indices);
        assert_eq!(budget.0.load(Ordering::Relaxed), 19);
    }
}
