//! Working-set limits for the displayed-picture index.

/// Number of picture facts held in the decoder read-ahead queue.
pub const PICTURE_READ_AHEAD: usize = 256;

/// Scan at most two queuefuls to diagnose an incomplete indexed prefix.
pub const INCOMPLETE_SCAN_LIMIT: i32 = 2 * PICTURE_READ_AHEAD as i32;

/// Records per in-memory picture index page. Older pages spill to disk.
pub const PICTURE_INDEX_PAGE_RECORDS: usize = 4096;
