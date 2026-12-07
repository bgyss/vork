//! Admission estimates for refining a soft-body contact surface.

/// Fixed budget for both the original vertices and refinement leaves.
pub const CONTACT_SAMPLING_BYTES: usize = 256 << 20;

/// One split adds a leaf and at most one midpoint and B-tree entry. The
/// estimate accounts for both face vectors, the stack, point capacity and
/// edge-map overhead, allowing for vector doubling.
const CONTACT_SAMPLING_BYTES_PER_LEAF: usize = 384;
const CONTACT_SAMPLING_BYTES_PER_SOURCE_POINT: usize = 48;

/// Number of refinement leaves that fit beside the existing points.
pub fn contact_sampling_leaf_limit(source_points: usize) -> usize {
    CONTACT_SAMPLING_BYTES
        .saturating_sub(source_points.saturating_mul(CONTACT_SAMPLING_BYTES_PER_SOURCE_POINT))
        / CONTACT_SAMPLING_BYTES_PER_LEAF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_sampling_leaf_limit_preserves_admission_boundary() {
        assert_eq!(contact_sampling_leaf_limit(3), 699_050);
        assert_eq!(contact_sampling_leaf_limit(1024), 698_922);
    }
}
