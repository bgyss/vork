//! Synchronous allocator callbacks used while Manifold owns a construction phase.
use std::ffi::c_void;
use vork_limits::host::{Budget, Error, Phase, Reservation};

pub(super) struct Workspace<'a> {
    pub charge: Reservation<'a>,
    pub error: Option<Error>,
    name: &'static str,
}
impl<'a> Workspace<'a> {
    pub fn new(room: &'a Budget, name: &'static str) -> Result<Self, Error> {
        Ok(Self {
            charge: Phase::default().reserve(room, name)?,
            name,
            error: None,
        })
    }
    pub fn context(&mut self) -> *mut c_void {
        (self as *mut Self).cast()
    }
}
pub(super) extern "C" fn acquire(context: *mut c_void, bytes: usize) -> bool {
    // The native call is synchronous and the kernel is built with MANIFOLD_PAR=-1.
    let owner = unsafe { &mut *context.cast::<Workspace<'_>>() };
    match owner.charge.acquire_bytes(owner.name, bytes) {
        Ok(()) => true,
        Err(error) => {
            owner.error = Some(error);
            false
        }
    }
}
pub(super) extern "C" fn release(context: *mut c_void, bytes: usize) {
    let owner = unsafe { &mut *context.cast::<Workspace<'_>>() };
    owner.charge.release_bytes(bytes);
}
