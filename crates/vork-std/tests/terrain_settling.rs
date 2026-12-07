//! A long cliff drains onto a narrow apron with an open downstream edge.
use vork_std::terrain::evaluate;

#[test]
fn one_storm_cannot_build_a_sediment_spire_above_the_cliff() -> anyhow::Result<()> {
    let spacing = 0.26;
    let height: Vec<Vec<f64>> = (0..81)
        .map(|r| {
            (0..121)
                .map(|c| {
                    let x = (c as f64 - 60.) * spacing;
                    let z = (r as f64 - 40.) * spacing;
                    24. + 16. * ((x - 2. * (z / 3.).sin()) / 4.).tanh() + 0.13 * z
                })
                .collect()
        })
        .collect();
    let input = serde_json::json!({"name":"bank","spacing":spacing,"height":height,
        "erode":{"steps":40,"rain":0.41}});
    let fragment: serde_json::Value = serde_json::from_str(&evaluate(&input.to_string())?)?;
    let soil: Vec<f64> =
        serde_json::from_value(fragment["buffers"]["bank_mesh__SOIL"]["data"].clone())?;
    let peak = soil.into_iter().fold(0., f64::max);
    assert!(
        peak < 16.,
        "a 32 m cliff produced a {peak} m deep loose pile"
    );
    Ok(())
}
