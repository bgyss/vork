use core::num::NonZeroU32;
use core::sync::atomic::{AtomicU32, Ordering};

static LIMIT_MIB: AtomicU32 = AtomicU32::new(0);

/// Configure once on the CLI thread before creating any devices.
pub fn set_limit(mib: NonZeroU32) {
    LIMIT_MIB.store(mib.get(), Ordering::Relaxed);
}

/// The worker allowance in bytes, when explicitly configured.
pub fn limit() -> Option<u64> {
    NonZeroU32::new(LIMIT_MIB.load(Ordering::Relaxed)).map(|mib| u64::from(mib.get()) << 20)
}

/// Remaining capacity after live allocations, bounded by native headroom.
pub fn headroom(limit: u64, used: u64, native: u64) -> u64 {
    native.min(limit.saturating_sub(used))
}
