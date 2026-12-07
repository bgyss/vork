//! Indexed triangulation of a planar face with holes.
use super::native;
use anyhow::{ensure, Context};
use std::ffi::c_void;
use vork_limits::host::{Array, Budget, Error, Phase};

extern "C" {
    fn vork_triangulate_in(
        ctx: *mut c_void,
        acquire: extern "C" fn(*mut c_void, usize) -> bool,
        release: extern "C" fn(*mut c_void, usize),
        output_ctx: *mut c_void,
        output: extern "C" fn(*mut c_void, usize) -> *mut i32,
        rings: *const *const [f64; 2],
        sizes: *const usize,
        count: usize,
    ) -> i32;
}

// Native retains none of the pointers after this synchronous call.
struct Output<'a> {
    room: &'a Budget,
    error: Option<Error>,
    triangles: Option<Array<'a, [i32; 3]>>,
}
extern "C" fn output(ctx: *mut c_void, faces: usize) -> *mut i32 {
    let workspace = unsafe { &mut *ctx.cast::<Output<'_>>() };
    match workspace
        .room
        .array("planar inset triangles", faces, |_| [0; 3])
    {
        Ok(array) => workspace.triangles.insert(array).as_mut_ptr().cast(),
        Err(error) => {
            workspace.error = Some(error);
            std::ptr::null_mut()
        }
    }
}

pub fn triangulate<'a>(
    rings: &[Vec<[f64; 2]>],
    budget: &'a Budget,
) -> anyhow::Result<Array<'a, [i32; 3]>> {
    let count = rings
        .iter()
        .try_fold(0usize, |n, r| n.checked_add(r.len()))
        .context("too many contour vertices")?;
    ensure!(
        count <= i32::MAX as usize / 3
            && rings
                .iter()
                .all(|r| r.len() >= 3 && r.iter().flatten().all(|v| v.is_finite())),
        "planar face needs finite closed rings of at least three vertices"
    );
    let mut phase = Phase::default();
    let pointers = phase.array(rings.len())?;
    let sizes = phase.array(rings.len())?;
    let mut reservation = phase.reserve(budget, "planar contour views")?;
    let pointers = reservation.fill(pointers, |i| rings[i].as_ptr())?;
    let sizes = reservation.fill(sizes, |i| rings[i].len())?;
    let mut workspace = native::Workspace::new(budget, "native planar triangulation")?;
    let mut result = Output {
        room: budget,
        error: None,
        triangles: None,
    };
    let status = unsafe {
        vork_triangulate_in(
            workspace.context(),
            native::acquire,
            native::release,
            (&mut result as *mut Output<'_>).cast(),
            output,
            pointers.as_ptr(),
            sizes.as_ptr(),
            rings.len(),
        )
    };
    debug_assert_eq!(workspace.charge.bytes(), 0);
    if let Some(error) = workspace.error.or(result.error) {
        return Err(error.into());
    }
    ensure!(
        status != 1,
        "native planar allocation failed after admission"
    );
    ensure!(status == 0, "native planar triangulation failed");
    let faces = result.triangles.context("missing planar triangulation")?;
    ensure!(
        faces
            .iter()
            .flatten()
            .all(|&i| i >= 0 && (i as usize) < count),
        "invalid planar triangulation index"
    );
    Ok(faces)
}
