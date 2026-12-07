//! A capture's header cannot make the reader hold memory its payload does not
//! contain. This process refuses allocations past a small cap, standing in for
//! a machine without the memory a corrupt header asks for.
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

const CAP: usize = 64 << 20;
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Capped;
unsafe impl GlobalAlloc for Capped {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if LIVE.fetch_add(layout.size(), Ordering::SeqCst) + layout.size() > CAP {
            LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::SeqCst);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let grown = size.saturating_sub(layout.size());
        if LIVE.fetch_add(grown, Ordering::SeqCst) + grown > CAP {
            LIVE.fetch_sub(grown, Ordering::SeqCst);
            return std::ptr::null_mut();
        }
        let out = unsafe { System.realloc(ptr, layout, size) };
        if out.is_null() {
            LIVE.fetch_sub(grown, Ordering::SeqCst);
        } else {
            LIVE.fetch_sub(layout.size().saturating_sub(size), Ordering::SeqCst);
        }
        out
    }
}

#[global_allocator]
static ALLOCATOR: Capped = Capped;

// Ten million degree-3 splats declare about 2.4 GB of attributes.
const DECLARED: u32 = 10_000_000;

fn ply_header() -> Vec<u8> {
    let mut header = format!("ply\nformat binary_little_endian 1.0\nelement vertex {DECLARED}\n");
    let names = ["x","y","z","scale_0","scale_1","scale_2","opacity","rot_0","rot_1","rot_2","rot_3","f_dc_0","f_dc_1","f_dc_2"]
        .map(str::to_owned).into_iter().chain((0..45).map(|i| format!("f_rest_{i}")));
    for name in names { header.push_str(&format!("property float {name}\n")); }
    header.push_str("end_header\n");
    header.into_bytes()
}

#[test]
fn a_truncated_capture_is_reported_as_truncated_without_holding_its_declared_size() {
    // Two whole points follow a header that declares ten million.
    let mut ply = ply_header();
    for _ in 0..2 {
        for value in [0f32, 0., 0., 0., 0., 0., 0., 1., 0., 0., 0.].into_iter().chain([0.; 48]) {
            ply.extend_from_slice(&value.to_le_bytes());
        }
    }
    let error = vork_splat::read_ply(Cursor::new(ply), u64::MAX).unwrap_err();
    assert!(format!("{error:#}").contains("truncated"), "{error:#}");

    let mut spz = b"NGSP".to_vec();
    spz.extend(3u32.to_le_bytes());
    spz.extend(DECLARED.to_le_bytes());
    spz.extend([3, 12, 0, 0]);
    spz.extend([0; 9]); // one position
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&spz).unwrap();
    let error = vork_splat::read_spz(Cursor::new(gzip.finish().unwrap()), u64::MAX).unwrap_err();
    assert!(format!("{error:#}").contains("truncated"), "{error:#}");
}
