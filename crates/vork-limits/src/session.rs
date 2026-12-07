//! Bounds of the session supervisor's read-ahead: requests a client writes
//! while another request runs.

/// Host bytes the supervisor may hold in requests read ahead of the one in
/// progress: its read buffer, each queued request's line and parsed ids, the
/// queue's slots, a partial line, and what admitting a line passes through.
/// At the budget it stops reading stdin, so a client that keeps writing waits
/// on the pipe. A request that does not fit is read whole once it is next.
pub const READ_AHEAD_BYTES: usize = 64 << 20;
/// The supervisor's fixed read buffer: wire bytes one poll reads from stdin.
pub const READ_CHUNK_BYTES: usize = 64 << 10;
