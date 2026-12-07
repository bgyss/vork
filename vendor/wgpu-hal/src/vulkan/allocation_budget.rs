//! Admission for physical allocations made by gpu-allocator. Its public API
//! combines suballocation and block growth, so the allocator's private ash
//! dispatch table checks vkAllocateMemory when it actually needs a block.

use ash::vk;
use core::cell::Cell;
use gpu_allocator::{
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator},
    AllocationError,
};

#[derive(Clone, Copy)]
pub(super) struct Admission {
    device: vk::Device,
    allocate: vk::PFN_vkAllocateMemory,
    pub remaining_by_type: [u64; vk::MAX_MEMORY_TYPES],
    refusal: Option<Refusal>,
}

#[derive(Clone, Copy)]
pub(super) struct Refusal {
    pub memory_types: u32,
    pub size: u64,
    pub available: u64,
}

std::thread_local! {
    static ADMISSION: Cell<Option<Admission>> = const { Cell::new(None) };
}

pub(super) fn allocator_device(raw: &ash::Device) -> ash::Device {
    let mut functions = raw.fp_v1_0().clone();
    functions.allocate_memory = allocate_memory;
    ash::Device::from_parts_1_3(
        raw.handle(),
        functions,
        raw.fp_v1_1().clone(),
        raw.fp_v1_2().clone(),
        raw.fp_v1_3().clone(),
    )
}

pub(super) fn try_preferred<T>(
    desc: &mut AllocationCreateDesc<'_>,
    mut allocate: impl FnMut(&AllocationCreateDesc<'_>) -> (Result<T, AllocationError>, Option<Refusal>),
) -> (Result<T, AllocationError>, Option<Refusal>) {
    let attempt = allocate(desc);
    if desc.allocation_scheme != AllocationScheme::GpuAllocatorManaged
        && matches!(attempt.0, Err(AllocationError::OutOfMemory))
    {
        // An optional dedicated allocation can fail at either the admission
        // hook or the driver. Managed placement can reuse an existing block.
        desc.allocation_scheme = AllocationScheme::GpuAllocatorManaged;
        return allocate(desc);
    }
    attempt
}

impl Admission {
    pub fn new(raw: &ash::Device, remaining_by_type: [u64; vk::MAX_MEMORY_TYPES]) -> Self {
        Self {
            device: raw.handle(),
            allocate: raw.fp_v1_0().allocate_memory,
            remaining_by_type,
            refusal: None,
        }
    }

    pub fn run(
        self,
        allocator: &mut Allocator,
        desc: &AllocationCreateDesc<'_>,
    ) -> (
        Result<Allocation, gpu_allocator::AllocationError>,
        Option<Refusal>,
    ) {
        // gpu-allocator creates blocks synchronously on the calling thread.
        // All other driver calls use the original dispatch table.
        struct ClearAdmission;
        impl Drop for ClearAdmission {
            fn drop(&mut self) {
                ADMISSION.set(None);
            }
        }

        assert!(ADMISSION.get().is_none(), "nested Vulkan block admission");
        ADMISSION.set(Some(self));
        let _clear = ClearAdmission;
        let result = allocator.allocate(desc);
        (
            result,
            ADMISSION.get().and_then(|admission| admission.refusal),
        )
    }
}

unsafe extern "system" fn allocate_memory(
    device: vk::Device,
    info: *const vk::MemoryAllocateInfo<'_>,
    callbacks: *const vk::AllocationCallbacks<'_>,
    memory: *mut vk::DeviceMemory,
) -> vk::Result {
    let Some(mut admission) = ADMISSION.get() else {
        return vk::Result::ERROR_UNKNOWN;
    };
    if device != admission.device {
        return vk::Result::ERROR_UNKNOWN;
    }

    // This is invoked through ash with the same valid arguments the driver
    // would receive. Forward them unchanged once the allocation is admitted.
    let info_ref = unsafe { &*info };
    let size = info_ref.allocation_size;
    let free = admission.remaining_by_type[info_ref.memory_type_index as usize];
    if size > free {
        let memory_type = 1 << info_ref.memory_type_index;
        let previous_types = admission.refusal.map_or(0, |refusal| refusal.memory_types);
        admission.refusal = Some(Refusal {
            memory_types: previous_types | memory_type,
            size,
            available: free,
        });
        ADMISSION.set(Some(admission));
        return vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
    }
    unsafe { (admission.allocate)(device, info, callbacks, memory) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_oom_retries_managed_placement_without_an_admission_refusal() {
        let dedicated = AllocationScheme::DedicatedImage(vk::Image::null());
        let mut desc = AllocationCreateDesc {
            name: "material texture",
            requirements: vk::MemoryRequirements {
                size: 172 << 20,
                alignment: 4096,
                memory_type_bits: 0b101,
            },
            location: gpu_allocator::MemoryLocation::GpuOnly,
            linear: false,
            allocation_scheme: dedicated,
        };
        let mut attempts = [dedicated, AllocationScheme::GpuAllocatorManaged].into_iter();
        let (allocation, refusal) = try_preferred(&mut desc, |desc| {
            assert_eq!(Some(desc.allocation_scheme), attempts.next());
            assert_eq!(desc.requirements.memory_type_bits, 0b101);
            if desc.allocation_scheme == dedicated {
                (Err(AllocationError::OutOfMemory), None)
            } else {
                (Ok(()), None)
            }
        });
        assert!(allocation.is_ok() && refusal.is_none());
        assert!(attempts.next().is_none());
    }
}
