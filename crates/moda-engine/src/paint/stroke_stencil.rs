//! Per-sample coverage of a stroke's original triangles. Reference zero is
//! supported by both direct passes and retained render bundles.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(crate) enum StrokeStencil {
    #[default]
    Disabled,
    Paint,
    Reset,
}

impl StrokeStencil {
    pub(crate) fn variants(blend: crate::seams::BlendMode, stroke: bool)
        -> impl Iterator<Item = (crate::seams::BlendMode, Self)> {
        [
            (blend, Self::Disabled),
            (blend, Self::Paint),
            (crate::seams::BlendMode::Normal, Self::Reset),
        ].into_iter().take(if stroke { 3 } else { 1 })
    }

    pub(crate) fn state(self) -> wgpu::StencilState {
        use wgpu::{CompareFunction, StencilFaceState, StencilOperation, StencilState};
        let (compare, pass_op) = match self {
            Self::Disabled => return StencilState::default(),
            Self::Paint => (CompareFunction::Equal, StencilOperation::Invert),
            Self::Reset => (CompareFunction::NotEqual, StencilOperation::Zero),
        };
        let face = StencilFaceState {
            compare, pass_op,
            fail_op: StencilOperation::Keep,
            depth_fail_op: StencilOperation::Keep,
        };
        StencilState { front: face, back: face, read_mask: 1, write_mask: 1 }
    }

    pub(crate) const CLEAR: wgpu::Operations<u32> = wgpu::Operations {
        load: wgpu::LoadOp::Clear(0),
        store: wgpu::StoreOp::Discard,
    };
}

/// First-hit depth or stencil gives the last authored triangle precedence at
/// an overlap. Reverse only the triangle order, preserving the provoking
/// vertex of every closed-seam UV triangle.
pub(crate) fn append_reversed_triangles(out: &mut Vec<f32>, stream: &[f32]) {
    let (triangles, tail) = stream.as_chunks::<6>();
    debug_assert!(tail.is_empty());
    for triangle in triangles.iter().rev() {
        out.extend_from_slice(triangle);
    }
}
