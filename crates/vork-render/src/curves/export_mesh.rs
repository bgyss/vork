//! Offline triangle representation of the same cubic controls used by the renderer.
use super::*;
use glam::Vec4;

pub(crate) const EXPORT_UV_SETS: u8 = 0b11;

// CPU layout of ExportFrame in native/curves/export_frame.slang. The generated
// thread entry receives a pointer to its uniform parameter block.
#[repr(C)]
struct ExportFrame {
    diff: [f32; 3],
    chord: [f32; 3],
    incoming: [f32; 3],
    outgoing: [f32; 3],
    endpoint: u32,
    joint: u32,
    tangent: [f32; 3],
    axis: [f32; 3],
}

unsafe extern "C" {
    fn vork_export_curve_frame_Thread(
        varying: *mut std::ffi::c_void,
        parameters: *const *mut ExportFrame,
        globals: *mut std::ffi::c_void,
    );
}

impl ExportFrame {
    fn evaluate(
        diff: Vec3,
        chord: Vec3,
        handles: Option<(Vec3, Vec3)>,
        joint: bool,
    ) -> (Vec3, Vec3) {
        let (incoming, outgoing) = handles.unwrap_or_default();
        let mut frame = Self {
            diff: diff.to_array(),
            chord: chord.to_array(),
            incoming: incoming.to_array(),
            outgoing: outgoing.to_array(),
            endpoint: u32::from(handles.is_some()),
            joint: u32::from(joint),
            tangent: [0.; 3],
            axis: [0.; 3],
        };
        // The entry uses only its uniform pointer, with no varying input or globals.
        unsafe {
            vork_export_curve_frame_Thread(
                std::ptr::null_mut(),
                &(&mut frame as *mut _),
                std::ptr::null_mut(),
            )
        };
        (frame.tangent.into(), frame.axis.into())
    }
}

pub(crate) fn export_mesh(
    scene: &Scene,
    name: &str,
    buffers: &crate::buffers::SceneBuffers,
    preflight: impl FnOnce(u64, u64) -> Result<()>,
) -> Result<geometry::Geometry> {
    // Match the ring sampling in curve_raster.slang.
    const STEPS: u32 = 8;
    const SIDES: u32 = 8;
    const RING: u32 = SIDES + 1;
    let source = &scene.geometry[name];
    let curves = crate::buffers::curve_geometry(source, buffers)?;
    let strands = curves.controls.len() - 3 * curves.segments.len();
    let mut caps = 0;
    let mut offset = 0;
    for strand in curves.source.chunk_by(|a, b| a[1] == b[1]) {
        let first = curves.segments[offset] as usize;
        offset += strand.len();
        let last = curves.segments[offset - 1] as usize + 3;
        caps += u64::from(curves.controls[first][3] > 0.);
        caps += u64::from(curves.controls[last][3] > 0.);
    }
    let spans = curves.segments.len() as u64;
    let vertex_capacity =
        (spans * u64::from(STEPS) + strands as u64) * u64::from(RING) + caps * u64::from(RING + 1);
    let index_capacity = spans * u64::from(STEPS * SIDES * 6) + caps * u64::from(SIDES * 3);
    preflight(vertex_capacity, index_capacity)?;
    let count = buffers.data[&source.attributes["POSITION"]].count();
    let (colors, stride) = crate::buffers::curve_attribute_rows(scene, name, buffers, &[], count)?;
    let color = |key: u32| Vec4::from_array(colors[key as usize * (stride as usize / 4)]);
    let mut vertices = Vec::with_capacity(vertex_capacity as usize);
    let mut indices = Vec::with_capacity(index_capacity as usize);
    let mut segment_offset = 0;
    for strand in curves.source.chunk_by(|a, b| a[1] == b[1]) {
        let mut previous_ring = None;
        for (span, &[key, strand_id]) in strand.iter().enumerate() {
            let first = curves.segments[segment_offset + span] as usize;
            let [a, b, c, d] =
                std::array::from_fn(|i| Vec4::from_array(curves.controls[first + i]));
            // Internal keys use the last ring emitted by the preceding span.
            for step in u32::from(span != 0)..=STEPS {
                let t = step as f32 / STEPS as f32;
                let middle = b.lerp(c, t);
                let u = a.lerp(b, t).lerp(middle, t);
                let v = middle.lerp(c.lerp(d, t), t);
                let sample = u.lerp(v, t);
                let center = sample.truncate();
                let start_cap = span == 0 && step == 0;
                let strand_end = span + 1 == strand.len();
                let end_cap = strand_end && step == STEPS;
                let handles = if start_cap {
                    Some((Vec3::ZERO, (b - a).truncate()))
                } else if step == STEPS {
                    let end = d.truncate();
                    let incoming = if c.truncate() == end {
                        (d - a).truncate()
                    } else {
                        (d - c).truncate()
                    };
                    let following = if strand_end {
                        end
                    } else {
                        let handle = Vec4::from_array(curves.controls[first + 4]).truncate();
                        if handle == end {
                            Vec4::from_array(curves.controls[first + 6]).truncate()
                        } else {
                            handle
                        }
                    };
                    Some((incoming, following - end))
                } else {
                    None
                };
                let (tangent, axis) = ExportFrame::evaluate(
                    (v - u).truncate(),
                    (d - a).truncate(),
                    handles,
                    step == STEPS && !strand_end,
                );
                let binormal = tangent.cross(axis);
                let along = (span as f32 + t) / strand.len() as f32;
                let color = color(key).lerp(color(key + 1), t).to_array();
                let ring_start = vertices.len() as u32;
                for lane in 0..=SIDES {
                    let angle = (lane % SIDES) as f32 * std::f32::consts::TAU / SIDES as f32;
                    let (sine, cosine) = angle.sin_cos();
                    let normal = cosine * axis + sine * binormal;
                    let mut vertex = Vertex::zeroed();
                    vertex.POSITION = (center + sample.w * normal).to_array();
                    vertex.NORMAL = normal.to_array();
                    vertex.COLOR_0 = color;
                    vertex.TEXCOORD_0 = [lane as f32 / SIDES as f32, along];
                    vertex.TEXCOORD_1 = [strand_id as f32, 0.];
                    vertices.push(vertex);
                }
                if (start_cap || end_cap) && sample.w > 0. {
                    let hub = vertices.len() as u32;
                    let mut vertex = vertices[ring_start as usize];
                    vertex.NORMAL = if start_cap { -tangent } else { tangent }.to_array();
                    vertices.push(Vertex {
                        POSITION: center.to_array(),
                        ..vertex
                    });
                    for lane in 0..=SIDES {
                        vertex.POSITION = vertices[(ring_start + lane) as usize].POSITION;
                        vertex.TEXCOORD_0[0] = lane as f32 / SIDES as f32;
                        vertices.push(vertex);
                    }
                    for lane in 1..=SIDES {
                        let (left, right) = (hub + lane, hub + lane + 1);
                        indices.extend_from_slice(&if start_cap {
                            [hub, right, left]
                        } else {
                            [hub, left, right]
                        });
                    }
                }
                if let Some(previous) = previous_ring.replace(ring_start) {
                    for lane in 0..SIDES {
                        let (lo, hi) = (previous + lane, ring_start + lane);
                        indices.extend_from_slice(&[lo, lo + 1, hi, lo + 1, hi + 1, hi]);
                    }
                }
            }
        }
        segment_offset += strand.len();
    }
    debug_assert_eq!(vertices.len() as u64, vertex_capacity);
    debug_assert_eq!(indices.len() as u64, index_capacity);
    Ok(geometry::Geometry::new(vertices, indices, EXPORT_UV_SETS))
}
