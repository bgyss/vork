use super::seed_column_placement;

#[test]
fn unequal_columns_fill_two_bindings() {
    assert_eq!(seed_column_placement(&[2048, 2048, 1024, 1024], 3072).unwrap(),
        [(0, 0), (1, 0), (0, 2048), (1, 2048)]);
    assert_eq!(seed_column_placement(&[3, 3, 2, 2], 5).unwrap(),
        [(0, 0), (1, 0), (0, 3), (1, 3)]);
}

#[test]
fn growth_splits_a_seed_page() {
    assert_eq!(seed_column_placement(&[1; 3], 6).unwrap(), [(0, 0), (0, 1), (0, 2)]);
    assert_eq!(seed_column_placement(&[3; 3], 6).unwrap(), [(0, 0), (0, 3), (1, 0)]);
    assert!(seed_column_placement(&[7], 6).is_err());
}
