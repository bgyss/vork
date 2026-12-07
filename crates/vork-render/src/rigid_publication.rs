//! Rigid presentation reads the committed tick pair without modifying solver pages.
use crate::buffers::{AttributeBinding, ProgramBuffers};
use std::{collections::BTreeMap, fmt::Write};
use vork_scene::v2::{Input, Material, Scene};

pub(crate) struct Group {
    pub centre: String,
    pub rotation: String,
    /// World rotation vector of the advance ending at each committed tick.
    pub turn: String,
    work_counts: String,
    pub status: String,
    pub interval_columns: [String; 5],
    initial_overlap: String,
    pub colliders: Vec<(std::ops::Range<u32>, String)>,
}

impl Group {
    pub fn receipt(&self) -> [(&String, u32); 3] {
        // Sweeps and budget-spending sweeps for the current tick, then hard failure.
        use vork_scene::libraries::rigid_receipt as layout;
        [(&self.work_counts, layout::SWEEPS as u32), (&self.work_counts, layout::EXHAUSTED_SWEEPS as u32), (&self.status, layout::FAIL_TICK as u32)]
    }

    pub fn stage_take_receipt(
        &self,
        mut stage: impl FnMut(&str, u32) -> anyhow::Result<usize>,
    ) -> anyhow::Result<TakeReceipt<usize>> {
        use vork_scene::libraries::rigid_receipt as layout;
        Ok(TakeReceipt {
            sweeps: stage(&self.work_counts, layout::SWEEPS as u32)?,
            exhausted: stage(&self.work_counts, layout::EXHAUSTED_SWEEPS as u32)?,
            fail_tick: stage(&self.status, layout::FAIL_TICK as u32)?,
            fail_body: stage(&self.status, layout::FAIL_BODY as u32)?,
            fail_code: stage(&self.status, layout::FAIL_CODE as u32)?,
            required: stage(&self.status, layout::FAIL_REQUIRED as u32)?,
            initial_overlap: [stage(&self.initial_overlap, 0)?, stage(&self.initial_overlap, 1)?, stage(&self.initial_overlap, 2)?],
        })
    }
}

/// The same fields identify the staging byte offsets and the decoded words.
#[derive(Debug)]
pub(crate) struct TakeReceipt<T> {
    pub sweeps: T,
    pub exhausted: T,
    pub fail_tick: T,
    pub fail_body: T,
    pub fail_code: T,
    pub required: T,
    pub initial_overlap: [T; 3],
}

impl TakeReceipt<usize> {
    pub fn decode(&self, mapped: &[u8]) -> TakeReceipt<u32> {
        let word = |offset| u32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        TakeReceipt {
            sweeps: word(self.sweeps),
            exhausted: word(self.exhausted),
            fail_tick: word(self.fail_tick),
            fail_body: word(self.fail_body),
            fail_code: word(self.fail_code),
            required: word(self.required),
            initial_overlap: self.initial_overlap.map(word),
        }
    }
}

fn buffer(material: &Material, alias: &str) -> Option<String> {
    material
        .buffer_inputs()
        .find(|(name, _)| *name == alias)
        .map(|(_, buffer)| buffer.clone())
}

/// Follow the existing publisher and integrator bindings. Scenes can name
/// their buffers and solver groups independently.
pub(crate) fn groups(scene: &Scene) -> BTreeMap<String, Group> {
    let programs = |unit| {
        scene
            .compute_materials()
            .filter(move |(_, _, program)| program.bundled_compute.as_deref() == Some(unit))
    };
    let Some(sim) = &scene.simulation else {
        return BTreeMap::new();
    };
    programs("sim/rigid_publish_instances")
        .filter_map(|(_, material, _)| {
            let translation = buffer(material, "instance_translation")?;
            let position = buffer(material, "position")?;
            let advance = programs("sim/rigid_advance_pose")
                .find(|(_, m, _)| buffer(m, "position").as_ref() == Some(&position))?
                .1;
            let advance_buffer = buffer(advance, "advance")?;
            let clock = programs("sim/rigid_clock")
                .find(|(_, m, _)| {
                    matches!(m.inputs.get("operation"), Some(Input::Number(1.)))
                        && buffer(m, "advance").as_ref() == Some(&advance_buffer)
                })?
                .1;
            let status = buffer(clock, "ccd_status")?;
            let work_counts = buffer(clock, "work_counts")?;
            let prepare = programs("sim/rigid_prepare_contacts")
                .chain(programs("sim/rigid_prepare_contacts_world"))
                .find(|(_, material, _)| buffer(material, "work_counts").as_ref() == Some(&work_counts))?.1;
            let mut colliders = Vec::new();
            for (_, material, program) in programs("sim/rigid_sample_collider")
                .filter(|(_, material, _)| buffer(material, "ccd_status").as_ref() == Some(&status))
            {
                let (Some(Input::Number(body)), Some(Input::Geometry(first)), Some(dispatch)) =
                    (material.inputs.get("body"), material.inputs.get("collider"), program.dispatch)
                else { continue; };
                let start = *body as u32;
                let Some(end) = start.checked_add(dispatch.threads()[0]) else { continue; };
                // A primitive batch has one handle per lane in zero-padded input
                // order. A fixed mesh shares its first handle across all rows.
                let mut additional = material.inputs.iter().filter_map(|(key, input)| {
                    match input {
                        Input::Geometry(target) if key.starts_with("collider_") => Some(target),
                        _ => None,
                    }
                }).peekable();
                if additional.peek().is_none() {
                    colliders.push((start..end, first.geometry.clone()));
                } else {
                    let targets = std::iter::once(first).chain(additional);
                    colliders.extend((start..end).zip(targets).map(|(row, target)| {
                        (row..row + 1, target.geometry.clone())
                    }));
                }
            }
            let group = Group {
                initial_overlap: buffer(prepare, "initial_overlap")?,
                colliders,
                centre: buffer(material, "instance_position")?,
                rotation: buffer(material, "instance_rotation")?,
                turn: buffer(material, "instance_turn")?,
                work_counts,
                status,
                interval_columns: [
                    buffer(clock, "parent")?,
                    buffer(clock, "local_sweeps")?,
                    buffer(clock, "local_uncertified")?,
                    buffer(clock, "limit_a")?,
                    buffer(clock, "limit_b")?,
                ],
            };
            // The renderer can restore these columns at any committed tick.
            let states = [
                &translation,
                &group.rotation,
                &group.centre,
                &group.turn,
                &group.work_counts,
                &group.status,
            ];
            (sim.steps.contains(&material.program)
                && states.into_iter().all(|name| sim.state.contains(name)))
            .then_some((translation, group))
        })
        .collect()
}

pub(crate) struct Upper {
    copies: Vec<(usize, u64, u64, u64)>,
    receipts: Vec<(usize, u64, u64)>,
    pub words: u64,
    pub archive: BTreeMap<usize, ArchivePose>,
}

#[derive(Clone, Copy)]
pub(crate) struct ArchivePose {
    pub weight: u64,
    pub rows: u32,
}

#[derive(Clone)]
pub(crate) struct Pose {
    pub centre: AttributeBinding,
    weight: u64,
    receipt: Option<u64>,
    next_centre: u64,
    turn: u64,
}

impl Upper {
    pub fn new() -> Self {
        Self {
            copies: Vec::new(),
            receipts: Vec::new(),
            words: 1,
            archive: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, group: &Group, buffers: &ProgramBuffers) -> Option<Pose> {
        let centre = buffers.bindings.get(&group.centre)?;
        let turn = buffers.bindings.get(&group.turn)?;
        if centre.width != 3 || turn.width != 3 || centre.count != turn.count {
            return None;
        }
        let [sweeps, exhausted, status] = group.receipt().map(|(name, row)| {
            let binding = buffers.bindings.get(name)?;
            let span = binding
                .spans
                .iter()
                .find(|s| row >= s.first && row - s.first < s.count)?;
            Some((
                span.page as usize,
                u64::from(span.offset + row - span.first) * 4,
            ))
        });
        let receipt = self.words;
        for (page, offset) in [sweeps?, exhausted?, status?] {
            self.copies.push((page, offset, self.words * 4, 4));
            self.receipts.push((page, offset, 4));
            self.words += 1;
        }
        let mut add = |binding: &AttributeBinding| {
            let start = self.words;
            let width = u64::from(binding.width);
            for span in &binding.spans {
                self.copies.push((
                    span.page as usize,
                    u64::from(span.offset) * 4,
                    (start + u64::from(span.first) * width) * 4,
                    u64::from(span.count) * width * 4,
                ));
            }
            self.words += u64::from(binding.count) * width;
            start
        };
        Some(Pose {
            centre: centre.clone(),
            weight: 0,
            receipt: Some(receipt),
            next_centre: add(centre),
            turn: add(turn),
        })
    }

    pub fn add_archive(&mut self, node: usize, centre: &AttributeBinding) -> Pose {
        let weight = self.words;
        let next_centre = weight + 1;
        let turn = next_centre + u64::from(centre.count) * 3;
        self.words = turn + u64::from(centre.count) * 3;
        self.archive.insert(node, ArchivePose { weight, rows: centre.count });
        Pose {
            centre: centre.clone(),
            weight,
            receipt: None,
            next_centre,
            turn,
        }
    }

    pub fn receipt_ranges(&self) -> impl Iterator<Item = (usize, u64, u64)> + '_ {
        self.receipts.iter().copied()
    }

    pub fn has_live(&self) -> bool {
        !self.copies.is_empty()
    }

    pub fn capture(
        &self,
        pages: &[wgpu::Buffer],
        encoder: &mut wgpu::CommandEncoder,
        upper: &wgpu::Buffer,
    ) {
        for &(page, offset, dest, size) in &self.copies {
            encoder.copy_buffer_to_buffer(&pages[page], offset, upper, dest, size);
        }
    }
}

impl Pose {
    pub fn shader(&self, code: &mut String, draw: usize) -> std::fmt::Result {
        writeln!(code, "fn rigid_centre_{draw}(word:u32)->f32 {{")?;
        for span in &self.centre.spans {
            let first = u64::from(span.first) * 3;
            let end = first + u64::from(span.count) * 3;
            writeln!(
                code,
                "if(word >= {first}u && word < {end}u) {{return bitcast<f32>(current_{}[{}u+word-{first}u]);}}",
                span.page, span.offset
            )?;
        }
        writeln!(code, "return 0.;}}")?;
        let Self {
            weight,
            receipt,
            next_centre,
            turn,
            ..
        } = self;
        let certification = receipt.map_or_else(String::new, |receipt| format!(
            " || rigid_upper[{receipt}u] != 1u || rigid_upper[{receipt}u+1u] != 0u || rigid_upper[{receipt}u+2u] != 0xffffffffu"
        ));
        writeln!(code, "
fn rigid_pose_{draw}(i:u32, t:vec3<f32>, q:vec4<f32>)->RigidPose {{
    let weight=bitcast<f32>(rigid_upper[{weight}u]);
    // Only a certified advance follows the path represented by the endpoints.
    if(weight <= 0.{certification}) {{
        return RigidPose(t,q,true);
    }}
    let c=i*3u;
    let centre=vec3(rigid_centre_{draw}(c),rigid_centre_{draw}(c+1u),rigid_centre_{draw}(c+2u));
    let p={next_centre}u+c;
    let next=bitcast<vec3<f32>>(vec3(rigid_upper[p],rigid_upper[p+1u],rigid_upper[p+2u]));
    let r={turn}u+c;
    let turn=bitcast<vec3<f32>>(vec3(rigid_upper[r],rigid_upper[r+1u],rigid_upper[r+2u]));
    let rotation=rigid_turn(q,turn,weight);
    let pivot=rigid_rotate(vec4(-q.xyz,q.w),centre-t);
    let origin=mix(centre,next,weight)-rigid_rotate(rotation,pivot);
    // Live and take poses pass the same checks as the held placement.
    let valid=finite3(centre) && finite3(next) && finite3(turn) && finite3(origin) && finite4(rotation);
    return RigidPose(origin,rotation,valid);
}}")
    }
}

pub(crate) const SHADER: &str = r#"
struct RigidPose { origin:vec3<f32>, rotation:vec4<f32>, valid:bool }
fn rigid_rotate(q:vec4<f32>, v:vec3<f32>)->vec3<f32> {
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
// The solver's integrator (sim/rigid advance_pose) over a fraction of the
// advance. The endpoints alone fix a rotation only up to whole and half
// turns, so a spin past half a turn per tick needs the rotation vector.
fn rigid_turn(q:vec4<f32>, turn:vec3<f32>, weight:f32)->vec4<f32> {
    let angle=length(turn);
    let half=0.5*weight*angle;
    let axis=turn*select(0.5*weight,sin(half)/angle,half>1e-5);
    let cosine=cos(half);
    return normalize(vec4(cosine*q.xyz+q.w*axis+cross(axis,q.xyz),cosine*q.w-dot(axis,q.xyz)));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    /// A body turning about z through its local pivot (0, 1, 0) from (2, 1)
    /// with its centre moving from (2, 2) to (4, 2) over one tick.
    #[test]
    fn shutter_pose_follows_the_advance_turn_and_holds_uncertified_advances() -> Result<()> {
        let renderer = crate::Renderer::new()?;
        let device = &renderer.device;
        let pose = Pose {
            centre: AttributeBinding {
                count: 1,
                width: 3,
                spans: vec![crate::buffers::AttributeSpan {
                    page: 0,
                    offset: 0,
                    first: 0,
                    count: 1,
                }],
            },
            weight: 0,
            receipt: Some(1),
            next_centre: 4,
            turn: 7,
        };
        let mut source = String::from(SHADER);
        source.push_str(crate::compute::FINITE_WGSL);
        source.push_str(
            "
@group(0) @binding(0) var<storage,read> current_0:array<u32>;
@group(0) @binding(1) var<storage,read> rigid_upper:array<u32>;
@group(0) @binding(2) var<storage,read_write> output:array<f32>;
",
        );
        pose.shader(&mut source, 0)?;
        source.push_str(
            "
@compute @workgroup_size(1) fn main() {
    let pose=rigid_pose_0(0u,vec3(2.,1.,0.),vec4(0.,0.,0.,1.));
    output[0]=pose.origin.x;
    output[1]=pose.origin.y;
    output[2]=pose.rotation.z;
    output[3]=pose.rotation.w;
    output[4]=select(0.,1.,pose.valid);
}
",
        );
        let pipeline = crate::compute::pipeline_layout(
            &renderer,
            &source,
            "rigid shutter test",
            &[Some(true), Some(true), Some(false)],
            "main",
        );
        let centre = crate::init(
            device,
            "left centre",
            bytemuck::cast_slice(&[2f32, 2., 0.]),
            wgpu::BufferUsages::STORAGE,
        );
        use std::f32::consts::{FRAC_1_SQRT_2, PI};
        let held = [2., 1., 0., 1., 1.];
        // Halfway through a quarter turn, three quarters of a turn (the
        // shorter arc between its endpoints runs backwards) and two and a
        // half turns. A nonfinite upper centre or turn is refused.
        for (sweeps, flags, status, x, turn, expected) in [
            (1, 0, u32::MAX, 4., PI / 2., [3. + FRAC_1_SQRT_2, 2. - FRAC_1_SQRT_2, (PI / 8.).sin(), (PI / 8.).cos(), 1.]),
            (1, 0, u32::MAX, 4., 1.5 * PI, [3. + FRAC_1_SQRT_2, 2. + FRAC_1_SQRT_2, (0.375 * PI).sin(), (0.375 * PI).cos(), 1.]),
            (1, 0, u32::MAX, 4., 5. * PI, [4., 2., -FRAC_1_SQRT_2, -FRAC_1_SQRT_2, 1.]),
            (2, 0, u32::MAX, 4., PI / 2., held),
            (1, 1, u32::MAX, 4., PI / 2., held),
            (1, 0, 9, 4., PI / 2., held),
            (1, 0, u32::MAX, f32::NAN, PI / 2., [f32::NAN, f32::NAN, (PI / 8.).sin(), (PI / 8.).cos(), 0.]),
            (1, 0, u32::MAX, 4., f32::INFINITY, [f32::NAN, f32::NAN, f32::NAN, f32::NAN, 0.]),
        ] {
            let mut words = vec![0.5f32.to_bits(), sweeps, flags, status];
            words.extend([x, 2., 0., 0., 0., turn].map(f32::to_bits));
            let upper = crate::init(device, "right pose", bytemuck::cast_slice(&words), wgpu::BufferUsages::STORAGE);
            let output = crate::init(
                device,
                "shutter pose",
                &[0; 20],
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            );
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shutter pose readback"),
                size: 20,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[&centre, &upper, &output]
                    .into_iter()
                    .enumerate()
                    .map(|(index, buffer)| wgpu::BindGroupEntry {
                        binding: index as u32,
                        resource: buffer.as_entire_binding(),
                    })
                    .collect::<Vec<_>>(),
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, 20);
            let (send, receive) = std::sync::mpsc::channel();
            encoder.map_buffer_on_submit(&staging, wgpu::MapMode::Read, .., move |result| {
                let _ = send.send(result);
            });
            renderer.wait(Some(renderer.queue.submit([encoder.finish()])))?;
            receive.recv()??;
            let mapped = staging.get_mapped_range(..);
            let actual = bytemuck::cast_slice::<u8, f32>(&mapped);
            // A refused pose is only checked for its flag.
            let compared = if expected[4] == 0. { &actual[4..] } else { actual };
            for (actual, expected) in compared.iter().zip(&expected[5 - compared.len()..]) {
                assert!((actual - expected).abs() < 1e-5, "turn {turn}, x {x}: {actual} vs {expected}");
            }
        }
        Ok(())
    }
}
