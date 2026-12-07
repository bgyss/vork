//! The decoder worker owns the CVPixelBuffer until conversion returns. The
//! returned private RGBA texture can outlive both the worker and the decoder.
use crate::{footage::Video, footage_device::Native};
use anyhow::{Context, Result};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLDevice as _, MTLPixelFormat, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage};
use std::{
    ffi::{CString, c_char, c_void},
    ptr::NonNull,
};
use wgpu::hal::api::Metal;

unsafe extern "C" {
    fn vork_decode_open(input_fd: i32, parameters: *const c_void, w: i32, h: i32) -> *mut c_void;
    fn vork_decode_pixels(decoder: *mut c_void, matrix: i32) -> *mut c_void;
    fn vork_conversion_open(device: *mut c_void, shader: *const c_char) -> *mut c_void;
    fn vork_conversion_close(conversion: *mut c_void);
    fn vork_conversion_frame(
        conversion: *mut c_void,
        pixels: *mut c_void,
        matrix: i32,
        output: *mut c_void,
    ) -> bool;
}
pub(super) struct Session {
    native: Native,
    conversion: NonNull<c_void>,
    device: wgpu::Device,
    size: [u32; 2],
}
// All native state is exclusively accessed by the reader worker after open.
unsafe impl Send for Session {}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe { vork_conversion_close(self.conversion.as_ptr()) }
    }
}
impl Session {
    pub(super) fn open(gpu: &wgpu::Device, _queue: &wgpu::Queue, video: &Video) -> Result<Self> {
        let [w, h] = video.size;
        use std::os::fd::{AsFd, AsRawFd};
        let input_fd = video.revision.as_fd().as_raw_fd();
        let shader = CString::new(include_str!(concat!(env!("OUT_DIR"), "/nv12.metal")))?;
        let hal = unsafe { gpu.as_hal::<Metal>() }.context("VideoToolbox canvas requires Metal")?;
        let streams = video.revision.streams()?;
        let native = Native(
            NonNull::new(unsafe { vork_decode_open(input_fd, streams.video_parameters(), w as i32, h as i32) })
                .context("VideoToolbox unavailable")?, crate::gpu_memory::session_loss(gpu),
        );
        let raw = Retained::as_ptr(hal.raw_device()) as *mut c_void;
        let conversion = NonNull::new(unsafe { vork_conversion_open(raw, shader.as_ptr()) })
            .context("Metal conversion unavailable")?;
        Ok(Self {
            native,
            conversion,
            device: gpu.clone(),
            size: video.size,
        })
    }
    pub(super) fn decoder(&self) -> *mut c_void {
        self.native.0.as_ptr()
    }
    pub(super) fn convert(&mut self, matrix: i32) -> Result<wgpu::Texture> {
        let [width, height] = self.size;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        unsafe {
            let pixels = NonNull::new(vork_decode_pixels(self.decoder(), matrix))
                .context("unsupported VideoToolbox frame")?;
            let device = self.device.as_hal::<Metal>().context("decoded frames require Metal")?;
            let raw = convert_frame(&device, width, height, |output| {
                anyhow::ensure!(
                    vork_conversion_frame(
                        self.conversion.as_ptr(),
                        pixels.as_ptr(),
                        matrix,
                        std::ptr::from_ref(output).cast_mut().cast(),
                    ),
                    "Metal frame conversion failed"
                );
                Ok(())
            })?;
            drop(device);
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let hal = wgpu::hal::metal::Device::texture_from_raw(
                raw,
                format,
                objc2_metal::MTLTextureType::Type2D,
                1,
                1,
                extent.into(),
            );
            Ok(self.device.create_texture_from_hal::<Metal>(
                hal,
                &wgpu::TextureDescriptor {
                    label: Some("decoded canvas frame"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                },
            ))
        }
    }
}

fn convert_frame(
    device: &wgpu::hal::metal::Device,
    width: u32,
    height: u32,
    encode: impl FnOnce(&ProtocolObject<dyn MTLTexture>) -> Result<()>,
) -> Result<Retained<ProtocolObject<dyn MTLTexture>>> {
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::RGBA8Unorm, width as usize, height as usize, false,
        )
    };
    descriptor.setStorageMode(MTLStorageMode::Private);
    descriptor.setUsage(MTLTextureUsage::ShaderWrite);

    let admission = device.admit_memory(Some("decoded canvas frame"), || {
        device.raw_device().heapTextureSizeAndAlignWithDescriptor(&descriptor).size as u64
    })?;
    let texture = device.raw_device().newTextureWithDescriptor(&descriptor)
        .context("Metal frame texture allocation failed")?;
    drop(admission);
    encode(&texture)?;
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{num::NonZeroU32, sync::mpsc, time::Duration};

    #[test]
    #[ignore = "requires a Metal device"]
    fn footage_encoding_leaves_worker_allocation_lock_free() -> Result<()> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (gpu, _) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let device = unsafe { gpu.as_hal::<Metal>() }.context("Metal device required")?;
        crate::set_gpu_memory_budget(NonZeroU32::new(64).unwrap());

        std::thread::scope(|scope| {
            convert_frame(&device, 64, 64, |_| {
                let device = &*device;
                let (send, receive) = mpsc::channel();
                scope.spawn(move || {
                    let result = device.admit_memory(Some("concurrent allocation witness"), || 0);
                    let _ = send.send(result.is_ok());
                });
                anyhow::ensure!(
                    receive.recv_timeout(Duration::from_secs(3)).unwrap_or(false),
                    "worker allocation lock held during footage encoding"
                );
                Ok(())
            })
        })?;
        Ok(())
    }
}
