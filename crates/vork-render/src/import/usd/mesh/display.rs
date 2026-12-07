use super::*;

const FIELDS: [&CStr; 2] = [c"primvars:displayColor", c"primvars:displayOpacity"];

pub(super) fn owners(scene: &Scene, prim: usize) -> [Option<usize>; 2] {
    FIELDS.map(|field| primvar_owner(scene, prim, field))
}

pub(super) fn has_uniform(stage: &Stage, owners: [Option<usize>; 2]) -> bool {
    owners.into_iter().zip(FIELDS).any(|(owner, field)| {
        owner.is_some_and(|id| stage.interpolation(id, field).as_deref() == Some("uniform"))
    })
}

#[derive(Default)]
pub(super) struct Display {
    color: Option<Channel<3>>,
    opacity: Option<Channel<1>>,
    invalid: [bool; 2],
}

impl Display {
    pub(super) fn read(stage: &Stage, owners: [Option<usize>; 2], losses: &mut Vec<MeshLoss>) -> Self {
        let mut channel_owner = |i: usize| {
            let owner = owners[i]?;
            let field: &CStr = FIELDS[i];
            let interpolation = stage.interpolation(owner, field)?;
            if !matches!(interpolation.as_str(), "constant" | "uniform") {
                losses.push(display_loss(
                    field,
                    format!(
                        "Using the default display value. {interpolation} interpolation is unsupported on unbound faces. Bind a material or author constant or uniform values."
                    ),
                ));
                return None;
            }
            if stage
                .time_samples(owner, Some(field))
                .is_ok_and(|times| times.len() > 1)
            {
                losses.push(display_loss(
                    field,
                    "Using the stage-start display value. Animate a bound material for changing display values.",
                ));
            }
            Some(owner)
        };
        let [color_owner, opacity_owner] = [channel_owner(0), channel_owner(1)];
        let mut read_error = |i| {
            losses.push(display_loss(
                FIELDS[i],
                "Using the default display value. Author finite, valid display primvar values and indices.",
            ));
        };
        let color = color_owner
            .and_then(|owner| {
                let values = stage.float3_array(owner, FIELDS[0]);
                values.and_then(|values| channel(
                    stage, owner, FIELDS[0], values, c"primvars:displayColor:indices",
                ))
                .inspect_err(|_| read_error(0))
                .ok()
                .flatten()
            });
        let opacity = opacity_owner
            .and_then(|owner| {
                let values = stage.float_array(owner, FIELDS[1]);
                values.and_then(|values| channel(
                    stage, owner, FIELDS[1], values, c"primvars:displayOpacity:indices",
                ))
                .inspect_err(|_| read_error(1))
                .ok()
                .flatten()
            });
        Self {
            color,
            opacity,
            invalid: [false; 2],
        }
    }

    pub(super) fn sample(&mut self, face: usize) -> Option<[f32; 4]> {
        let color = self.color.as_ref().and_then(|channel| {
            channel
                .sample(face, 0, 0)
                .inspect_err(|_| self.invalid[0] = true)
                .ok()
        });
        let opacity = self.opacity.as_ref().and_then(|channel| {
            channel
                .sample(face, 0, 0)
                .inspect_err(|_| self.invalid[1] = true)
                .ok()
        });
        if color.is_none() && opacity.is_none() {
            return None;
        }
        let [r, g, b] = color.unwrap_or([1.; 3]);
        Some([r, g, b, opacity.map_or(1., |a| a[0].clamp(0., 1.))])
    }

    pub(super) fn record_invalid(&self, losses: &mut Vec<MeshLoss>) {
        for (invalid, field) in self.invalid.into_iter().zip(FIELDS) {
            if invalid {
                losses.push(display_loss(
                    field,
                    "Using the default display value on affected faces. Correct the value count or indices.",
                ));
            }
        }
    }
}


fn display_loss(field: &'static CStr, reason: impl Into<Cow<'static, str>>) -> MeshLoss {
    MeshLoss {
        code: "usd_visible_content",
        field: field.to_str().expect("display primvar name is ASCII"),
        reason: reason.into(),
    }
}
