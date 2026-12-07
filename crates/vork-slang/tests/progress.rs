use vork_slang::progress::{self, Phase, State};

#[test]
fn progress_state_can_be_constructed_downstream() {
    let state = State { total: 1, ..Default::default() };
    assert_eq!(state.total, 1);
}

#[test]
fn progress_snapshot_tracks_nested_install_stages() {
    progress::enable(Phase::Setup("starting"));
    let phase = Phase::Setup("warming");
    progress::phase(phase, 3);
    progress::completed(1);
    assert_eq!(progress::install_stage(Some("outer")), None);
    let previous = progress::install_stage(Some("inner"));
    assert_eq!(previous, Some("outer"));
    let (state, done, stage) = progress::snapshot_with_install_stage();
    assert_eq!((state.phase, state.total, done, stage), (phase, 3, 1, Some("inner")));
    assert_eq!(phase.to_string(), "Setup: warming");
    assert_eq!(progress::install_stage(previous), Some("inner"));
    assert_eq!(progress::snapshot_with_install_stage().2, Some("outer"));
    assert_eq!(progress::install_stage(None), Some("outer"));
    assert_eq!(progress::snapshot_with_install_stage().2, None);

    let replay = progress::simulation(0.0, 2.0).unwrap();
    replay.at(1.25);
    let (snapshot, completed) = progress::snapshot();
    assert_eq!((snapshot.simulation, completed), (Some((1.25, 2.0)), 1));
    drop(replay);
    assert_eq!(progress::snapshot().0.simulation, None);
}

#[test]
fn majorants_print_three_significant_figures() {
    for (value, text) in [(1.8e8, "1.80e8"), (473684.2, "474000"), (380.0003, "380"), (16.00001, "16.0"),
        (0.1248027, "0.125"), (0.0004, "4.00e-4"), (0., "0")] {
        assert_eq!(progress::significant(value), text);
    }
}
