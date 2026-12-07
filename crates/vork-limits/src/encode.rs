//! Codec and muxer limits for video output.

/// Upper endpoint of libx264's constant rate factor range.
pub const MAX_SOFTWARE_CRF: u8 = 51;
/// FFmpeg uses a signed 32-bit frame count for the keyframe interval.
pub const MAX_GOP_FRAMES: u32 = i32::MAX as u32;
/// CMTimeScale and the FFmpeg track timescale are signed 32-bit integers.
pub const MAX_RATE_NUMERATOR: i64 = i32::MAX as i64;
/// Largest duration FFmpeg's MOV muxer preserves instead of rewriting.
pub const MAX_FFMPEG_RATE_DENOMINATOR: i64 = i32::MAX as i64 - 1;
/// Largest native CMTime frame duration this encoder admits.
pub const MAX_NATIVE_RATE_DENOMINATOR: i64 = i32::MAX as i64;
/// FFmpeg's rational approximation bound when explicit durations are unavailable.
pub const FFMPEG_LEGACY_RATE_COMPONENT_LIMIT: u128 = 1_001_000;
/// H.264 demuxer clock in ticks per second.
pub const FFMPEG_H264_DEMUXER_HZ: u128 = 1_200_000;
/// Movie/edit clock of MOV/MP4 muxers without configurable timescale.
pub const FFMPEG_LEGACY_MOVIE_HZ: u128 = 1_000;
/// Retained tail of an FFmpeg child's stderr.
pub const FFMPEG_STDERR_BYTES: usize = 16 * 1024;
