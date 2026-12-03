use vork_slang::progress::{self, State};

#[test]
fn progress_state_can_be_constructed_downstream() {
    let state = State { total: 1, ..Default::default() };
    assert_eq!(state.total, 1);
}

#[test]
fn progress_snapshot_tracks_nested_install_stages() {
    progress::enable("Setup");
    progress::phase("Setup", 3);
    progress::completed(1);
    assert_eq!(progress::install_stage(Some("outer")), None);
    let previous = progress::install_stage(Some("inner"));
    assert_eq!(previous, Some("outer"));
    let (state, done, stage) = progress::snapshot_with_install_stage();
    assert_eq!((state.phase, state.total, done, stage), ("Setup", 3, 1, Some("inner")));
    assert_eq!(progress::install_stage(previous), Some("inner"));
    assert_eq!(progress::snapshot_with_install_stage().2, Some("outer"));
    assert_eq!(progress::install_stage(None), Some("outer"));
    assert_eq!(progress::snapshot_with_install_stage().2, None);
}
