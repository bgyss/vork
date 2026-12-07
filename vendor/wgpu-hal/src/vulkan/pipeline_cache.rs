//! Keep prepared Vulkan cache data out of the writable batch.
use alloc::vec::Vec;
use ash::vk;
use core::cell::Cell;
use parking_lot::Mutex;

use super::{Device, PipelineCache};

std::thread_local! {
    static RECIPE: Cell<Option<[u8; 32]>> = const { Cell::new(None) };
}

/// Associate the next synchronous driver creation with its cache recipe.
pub fn with_pipeline_cache_recipe<T>(key: Option<[u8; 32]>, create: impl FnOnce() -> T) -> T {
    struct Restore(Option<[u8; 32]>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RECIPE.set(self.0);
        }
    }
    let _restore = Restore(RECIPE.replace(key));
    create()
}

#[derive(Debug, Default)]
pub(super) struct IncrementalCache {
    completed: Mutex<Vec<CompletedPipelineCache>>,
}

type CompletedPipelineCache = (vk::PipelineCache, Option<[u8; 32]>);

fn finish_batch<T>(
    finished: Vec<CompletedPipelineCache>,
    capture: impl FnOnce(&[CompletedPipelineCache]) -> Result<T, vk::Result>,
    mut destroy: impl FnMut(vk::PipelineCache),
) -> Result<T, vk::Result> {
    let result = capture(&finished);
    // The pipelines are already live. Retrying a failed optional capture
    // would keep the allocations that contributed to the driver's failure.
    for (cache, _) in finished {
        destroy(cache);
    }
    result
}

pub struct PipelineCacheSegment {
    pub data: Vec<u8>,
    pub recipes: Vec<[u8; 32]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PipelineCacheLookup {
    Probe,
    Capture,
}

impl Device {
    /// Whether this device was opened with compile-required pipeline creation.
    pub fn supports_pipeline_cache_segments(&self) -> bool {
        self.shared.pipeline_creation_cache_control
    }

    /// Enable independent writable batches on this renderer-owned cache.
    pub fn enable_pipeline_cache_segments(&self, cache: &PipelineCache) {
        assert!(self.supports_pipeline_cache_segments());
        cache.incremental.write().get_or_insert_with(Default::default);
    }

    /// Open a validated renderer-store segment for this device and merge it.
    ///
    /// # Safety
    /// The renderer must check ownership and integrity before handing us bytes
    /// previously exported for this physical device and driver.
    pub unsafe fn import_pipeline_cache_segment(&self, cache: &PipelineCache, data: &[u8]) -> bool {
        let _exclusive = cache.incremental.write();
        let device = self.raw_device();
        let info = vk::PipelineCacheCreateInfo::default().initial_data(data);
        let Ok(segment) = (unsafe { device.create_pipeline_cache(&info, None) }) else { return false; };
        let result = unsafe { device.merge_pipeline_caches(cache.raw, &[segment]) };
        unsafe { device.destroy_pipeline_cache(segment, None) };
        result.is_ok()
    }

    /// Probe prepared entries or go directly to an independently owned cache.
    /// A missed probe and a direct capture both join the next export batch.
    ///
    /// # Safety
    /// The cache and any handles returned by the callback belong to this
    /// device. The callback attempts exactly one Vulkan pipeline creation.
    pub unsafe fn create_cached_pipeline(
        &self,
        cache: Option<&PipelineCache>,
        lookup: PipelineCacheLookup,
        mut create: impl FnMut(vk::PipelineCache, vk::PipelineCreateFlags)
            -> Result<Vec<vk::Pipeline>, (Vec<vk::Pipeline>, vk::Result)>,
    ) -> Result<Vec<vk::Pipeline>, (Vec<vk::Pipeline>, vk::Result)> {
        let Some(cache) = cache else {
            return create(vk::PipelineCache::null(), vk::PipelineCreateFlags::empty());
        };
        {
            let state = cache.incremental.read();
            if state.is_none() {
                return create(cache.raw, vk::PipelineCreateFlags::empty());
            }
            if lookup == PipelineCacheLookup::Probe {
                match create(cache.raw, vk::PipelineCreateFlags::FAIL_ON_PIPELINE_COMPILE_REQUIRED) {
                    Err((partial, vk::Result::PIPELINE_COMPILE_REQUIRED)) => {
                        for pipeline in partial.into_iter().filter(|pipeline| *pipeline != vk::Pipeline::null()) {
                            unsafe { self.raw_device().destroy_pipeline(pipeline, None) };
                        }
                    }
                    other => return other,
                }
            }
        }
        let device = self.raw_device();
        let Ok(writable) = (unsafe { device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }) else {
            return create(vk::PipelineCache::null(), vk::PipelineCreateFlags::empty());
        };
        let result = create(writable, vk::PipelineCreateFlags::empty());
        if result.is_ok() {
            let state = cache.incremental.read();
            if let Some(state) = state.as_ref() {
                state.completed.lock().push((writable, RECIPE.get()));
                return result;
            }
        }
        unsafe { device.destroy_pipeline_cache(writable, None) };
        result
    }

    pub fn pipeline_cache_segment_pending(&self, cache: &PipelineCache) -> bool {
        cache.incremental.read().as_ref().is_some_and(|state| !state.completed.lock().is_empty())
    }

    /// Drain finished work into the live cache. If capture is requested, use an
    /// isolated batch so the size/read pair cannot race growth on NVIDIA.
    ///
    /// # Safety
    /// The cache was created on this device.
    pub unsafe fn take_pipeline_cache_segment(
        &self, cache: &PipelineCache, capture: bool,
    ) -> Result<Option<PipelineCacheSegment>, vk::Result> {
        let finished = {
            let state = cache.incremental.read();
            let Some(state) = state.as_ref() else { return Ok(None); };
            let mut completed = state.completed.lock();
            core::mem::take(&mut *completed)
        };
        if finished.is_empty() {
            return Ok(None);
        }
        let device = self.raw_device();
        finish_batch(finished, |finished| {
            let sources: Vec<_> = finished.iter().map(|(cache, _)| *cache).collect();
            if !capture {
                let _exclusive = cache.incremental.write();
                unsafe { device.merge_pipeline_caches(cache.raw, &sources) }?;
                return Ok(None);
            }
            let batch = unsafe { device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }?;
            let result = (|| {
                let empty = unsafe { device.get_pipeline_cache_data(batch) }?;
                unsafe { device.merge_pipeline_caches(batch, &sources) }?;
                let data = unsafe { device.get_pipeline_cache_data(batch) }?;
                if data == empty {
                    return Ok(None);
                }
                // New pipeline creations can use these entries in this process.
                // Only the small, completed batch is the merge source.
                let _exclusive = cache.incremental.write();
                unsafe { device.merge_pipeline_caches(cache.raw, &[batch]) }?;
                let mut recipes: Vec<_> = finished.iter().filter_map(|(_, key)| *key).collect();
                recipes.sort_unstable();
                recipes.dedup();
                Ok(Some(PipelineCacheSegment { data, recipes }))
            })();
            unsafe { device.destroy_pipeline_cache(batch, None) };
            result
        }, |source| unsafe { device.destroy_pipeline_cache(source, None) })
    }

    pub(super) fn destroy_pipeline_cache_segments(&self, cache: &mut PipelineCache) {
        if let Some(state) = cache.incremental.get_mut() {
            for (source, _) in state.completed.get_mut().drain(..) {
                unsafe { self.raw_device().destroy_pipeline_cache(source, None) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle as _;

    #[test]
    fn failed_batch_releases_every_completed_cache() {
        let mut released = Vec::new();
        for first in (1..=64).step_by(2) {
            let pair = [first, first + 1];
            let result = finish_batch(
                pair.into_iter().map(|raw| (vk::PipelineCache::from_raw(raw), None)).collect(),
                |_| Err::<(), _>(vk::Result::ERROR_OUT_OF_HOST_MEMORY),
                |cache| released.push(cache.as_raw()),
            );
            assert_eq!(result, Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY));
            assert_eq!(&released[released.len() - pair.len()..], &pair);
        }
        assert_eq!(released, (1..=64).collect::<Vec<_>>());
    }
}
