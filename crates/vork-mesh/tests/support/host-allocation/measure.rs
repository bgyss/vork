// Shared by isolated Linux builder tests. Resolve the hooks before taking
// the baseline so the dynamic loader's bookkeeping is outside the interval.
use std::{
    ffi::{c_char, c_void},
    process::Command,
};

#[link(name = "dl")]
unsafe extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub struct Heap {
    begin: unsafe extern "C" fn() -> usize,
    read: unsafe extern "C" fn(*mut usize, *mut usize),
}

impl Heap {
    pub fn baseline(&self) -> usize {
        unsafe { (self.begin)() }
    }

    pub fn read(&self) -> (usize, usize) {
        let (mut live, mut peak) = (0, 0);
        unsafe { (self.read)(&mut live, &mut peak) };
        (live, peak)
    }
}

pub fn isolated(name: &str, measure: impl FnOnce(Heap)) {
    if std::env::var_os("VORK_TEST_HEAP_CHILD").is_some() {
        unsafe {
            let begin = dlsym(std::ptr::null_mut(), c"vork_test_heap_begin".as_ptr());
            let read = dlsym(std::ptr::null_mut(), c"vork_test_heap_read".as_ptr());
            assert!(!begin.is_null() && !read.is_null());
            measure(Heap {
                begin: std::mem::transmute(begin),
                read: std::mem::transmute(read),
            });
        }
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let library = directory.path().join("count.so");
    let source = directory.path().join("count.c");
    std::fs::write(&source, include_bytes!("count.c")).unwrap();
    assert!(
        Command::new("cc")
            .args(["-O2", "-fPIC", "-shared", "-pthread", "-o"])
            .arg(&library)
            .arg(source)
            .status()
            .unwrap()
            .success()
    );
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("VORK_TEST_HEAP_CHILD", "1")
        .env("LD_PRELOAD", library)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

/// Exercises the recorder independently of Rust's allocator. The worker is
/// already running at the baseline and remains alive until after the read.
#[test]
fn native_worker_realloc_is_charged_by_live_delta() {
    use std::sync::atomic::{AtomicU32, Ordering};
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
    }
    let name = format!(
        "{}::native_worker_realloc_is_charged_by_live_delta",
        module_path!().split_once("::").unwrap().1
    );
    isolated(&name, |heap| {
        let step = AtomicU32::new(0);
        let wait = |n| {
            while step.load(Ordering::Acquire) != n {
                std::thread::yield_now();
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| unsafe {
                step.store(1, Ordering::Release);
                wait(2);
                let p = malloc(4096);
                assert!(!p.is_null());
                let p = realloc(p, 16384);
                assert!(!p.is_null());
                std::hint::black_box(p);
                step.store(3, Ordering::Release);
                wait(4);
                free(p);
                step.store(5, Ordering::Release);
                wait(6);
            });
            wait(1);
            let baseline = heap.baseline();
            step.store(2, Ordering::Release);
            wait(3);
            let allocated = heap.read();
            step.store(4, Ordering::Release);
            wait(5);
            let released = heap.read();
            step.store(6, Ordering::Release);
            assert_eq!(allocated, (baseline + 16384, baseline + 16384));
            assert_eq!(released, (baseline, baseline + 16384));
        });
    });
}
