//! The post-setup render check follows actual driver lookups. Authored shader
//! inputs and scene-specific links are allowed to compile on first use.
use std::io::Write as _;
use std::{collections::{HashMap, HashSet}, sync::{LazyLock, Mutex}};

pub(crate) fn enabled() -> bool {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| std::env::var_os("VORK_CHECK_FIXED_STAGES").is_some());
    *ENABLED
}

static SCENE_MODULES: LazyLock<Mutex<HashMap<wgpu::Device, HashSet<wgpu::ShaderModule>>>> =
    LazyLock::new(Mutex::default);

pub(crate) fn scene_dependent(device: &wgpu::Device, module: &wgpu::ShaderModule) {
    if enabled() {
        SCENE_MODULES.lock().unwrap().entry(device.clone()).or_default().insert(module.clone());
    }
}

pub(crate) fn forget(device: &wgpu::Device) {
    if enabled() { SCENE_MODULES.lock().unwrap().remove(device); }
}

pub(crate) fn pipeline<'a, T>(
    device: &wgpu::Device,
    label: Option<&str>,
    modules: impl IntoIterator<Item = &'a wgpu::ShaderModule>,
    create: impl FnOnce() -> T,
) -> T {
    static TRACE_CACHE: LazyLock<bool> = LazyLock::new(|| std::env::var_os("VORK_TRACE_DRIVER_CACHE").is_some());
    if !enabled() && !*TRACE_CACHE { return create(); }
    let fixed = enabled() && !SCENE_MODULES.lock().unwrap().get(device)
        .is_some_and(|scene_modules| modules.into_iter().any(|module| scene_modules.contains(module)));
    if !fixed && !*TRACE_CACHE {
        return create();
    }
    let (result, hit) = wgpu::hal::pipeline_cache_probe::observe(create);
    let status = match hit {
        Some(true) => "hit",
        Some(false) => "miss",
        None => "unsupported",
    };
    let label = label.unwrap_or("unnamed pipeline");
    if fixed { let _ = writeln!(std::io::stderr(), "vork fixed stage {status}: {label}"); }
    if *TRACE_CACHE { let _ = writeln!(std::io::stderr(), "vork driver pipeline {status}: {label}"); }
    result
}
