//! Limits for the background CLI update notice.

use std::time::Duration;

/// Time between registry requests, including failed attempts.
pub const REFRESH_SECONDS: u64 = 24 * 60 * 60;
/// Maximum bytes of registry metadata or cached notice data to read.
pub const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
/// Maximum bytes in a release version before parsing it as semver.
pub const MAX_VERSION_BYTES: usize = 128;
/// Maximum Unicode scalar values to retain and display in a release reason.
pub const MAX_REASON_CHARS: usize = 240;
/// Deadline for the entire registry request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
/// Update checks contact the configured registry endpoint directly.
pub const MAX_REDIRECTS: u32 = 0;
