use std::cell::RefCell;

use skia_safe::{
    AlphaType, ColorType, Image, Paint,
    gpu::{
        self, BackendTexture, DirectContext, FlushInfo, Mipmapped, SurfaceOrigin, SyncCpu,
        ganesh::context_options::PersistentCacheHandle,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Metal,
    Vulkan,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Metal => "metal",
            Backend::Vulkan => "vulkan",
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod native {
    use objc2::{rc::Retained, runtime::ProtocolObject};
    use objc2_metal::{MTLCommandQueue, MTLDevice};
    use skia_safe::gpu::{
        BackendTexture, DirectContext, Mipmapped, backend_textures, ganesh::context_options::PersistentCacheHandle, mtl,
    };

    use super::{Backend, Use};
    use crate::view::apple;

    pub(super) const BACKEND: Backend = Backend::Metal;
    pub(super) type Owner = Retained<ProtocolObject<dyn MTLCommandQueue>>;
    type Api = wgpu::hal::api::Metal;

    pub(super) fn open() -> Option<(DirectContext, Option<PersistentCacheHandle>, Owner)> {
        let device = apple::device()?;
        let queue = device.newCommandQueue()?;
        let (context, persistent_cache) = apple::context(device, &queue)?;
        Some((context, persistent_cache, queue))
    }

    pub(super) fn wgpu_context(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(DirectContext, Option<PersistentCacheHandle>)> {
        // SAFETY: wgpu's own device and queue, which Skia retains.
        let (device, queue) = unsafe { (device.as_hal::<Api>()?, queue.as_hal::<Api>()?) };
        let raw: &ProtocolObject<dyn MTLDevice> = device.raw_device();
        apple::context(raw, queue.as_raw())
    }

    pub(super) fn backend_texture(texture: &wgpu::Texture, _: Use) -> Option<BackendTexture> {
        // SAFETY: the texture outlives what Skia makes of it, which retains the Metal texture.
        unsafe {
            let hal = texture.as_hal::<Api>()?;
            let info = mtl::TextureInfo::new(std::ptr::from_ref(hal.raw_handle()) as mtl::Handle);
            let size = (texture.width() as i32, texture.height() as i32);
            Some(backend_textures::make_mtl(size, Mipmapped::No, &info, "wgpu"))
        }
    }

    pub(super) fn handed_back(_: Use) -> Option<skia_safe::gpu::MutableTextureState> {
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
mod native {
    use ash::vk::{self as ash_vk, Handle};
    use skia_safe::gpu::{
        BackendTexture, DirectContext, MutableTextureState, backend_textures,
        ganesh::context_options::PersistentCacheHandle, vk,
    };

    use super::{Backend, Use};
    use crate::vulkan::{Parts, Vk};

    pub(super) const BACKEND: Backend = Backend::Vulkan;
    pub(super) type Owner = Vk;
    type Api = wgpu::hal::api::Vulkan;

    pub(super) fn open() -> Option<(DirectContext, Option<PersistentCacheHandle>, Owner)> {
        let vk = Vk::new(&[], &[])?;
        let (context, persistent_cache) = vk.context_cached()?;
        Some((context, persistent_cache, vk))
    }

    pub(super) fn wgpu_context(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(DirectContext, Option<PersistentCacheHandle>)> {
        let _ = queue;
        // why: Skia submits to wgpu's raw queue without wgpu's lock; callers serialize (`GpuContext::new`).
        // SAFETY: wgpu's own device, which outlives the context (`GpuContext` holds both, context first).
        let hal = unsafe { device.as_hal::<Api>()? };
        let shared = hal.shared_instance();
        let parts = Parts {
            entry: shared.entry(),
            instance: shared.raw_instance(),
            physical: hal.raw_physical_device(),
            device: hal.raw_device(),
            queue: hal.raw_queue(),
            family: hal.queue_family_index(),
        };
        parts.context(&[], &[])
    }

    fn format(format: wgpu::TextureFormat) -> Option<vk::Format> {
        use wgpu::TextureFormat as F;
        Some(match format {
            F::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
            F::Rgba8UnormSrgb => vk::Format::R8G8B8A8_SRGB,
            F::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
            F::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
            F::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
            _ => return None,
        })
    }

    fn usage(usage: wgpu::TextureUsages) -> u32 {
        use wgpu::TextureUsages as U;
        let pairs = [
            (U::COPY_SRC, ash_vk::ImageUsageFlags::TRANSFER_SRC),
            (U::COPY_DST, ash_vk::ImageUsageFlags::TRANSFER_DST),
            (U::TEXTURE_BINDING, ash_vk::ImageUsageFlags::SAMPLED),
            (U::STORAGE_BINDING, ash_vk::ImageUsageFlags::STORAGE),
            (U::RENDER_ATTACHMENT, ash_vk::ImageUsageFlags::COLOR_ATTACHMENT),
        ];
        pairs.into_iter().filter(|(w, _)| usage.contains(*w)).fold(0, |all, (_, v)| all | v.as_raw())
    }

    fn layout(of: Use) -> vk::ImageLayout {
        match of {
            Use::Read => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            Use::Draw => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        }
    }

    pub(super) fn backend_texture(texture: &wgpu::Texture, of: Use) -> Option<BackendTexture> {
        let format = format(texture.format())?;
        // SAFETY: the image outlives what Skia makes of it; it is not destroyed by hand.
        unsafe {
            let image = texture.as_hal::<Api>()?.raw_handle();
            let mut info = vk::ImageInfo::new(
                image.as_raw() as _,
                vk::Alloc::default(),
                vk::ImageTiling::OPTIMAL,
                layout(of),
                format,
                texture.mip_level_count(),
                None,
                None,
                None,
                None,
            );
            info.image_usage_flags = usage(texture.usage());
            let size = (texture.width() as i32, texture.height() as i32);
            Some(backend_textures::make_vk(size, &info, "wgpu"))
        }
    }

    pub(super) fn handed_back(of: Use) -> Option<MutableTextureState> {
        Some(vk::mutable_texture_states::new_vulkan(layout(of), vk::QUEUE_FAMILY_IGNORED))
    }
}

#[derive(Clone, Copy)]
enum Use {
    Read,
    Draw,
}

struct Active {
    context: DirectContext,
    users: usize,
    _persistent_cache: Option<PersistentCacheHandle>,
    _owner: native::Owner,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = RefCell::default();
}

pub fn activate() -> Option<Backend> {
    ACTIVE.with_borrow_mut(|active| {
        if active.is_none() {
            let (context, persistent_cache, owner) = native::open()?;
            *active = Some(Active { context, users: 0, _persistent_cache: persistent_cache, _owner: owner });
        }
        active.as_mut()?.users += 1;
        Some(native::BACKEND)
    })
}

pub fn release() {
    ACTIVE.with_borrow_mut(|active| {
        let Some(active) = active else { return };
        active.users = active.users.saturating_sub(1);
        if active.users == 0 {
            active.context.free_gpu_resources();
        }
    });
}

pub fn with_context<R>(f: impl FnOnce(&mut DirectContext) -> R) -> Option<R> {
    ACTIVE.with_borrow_mut(|active| active.as_mut().filter(|a| a.users > 0).map(|a| f(&mut a.context)))
}

pub(crate) fn has_context() -> bool {
    ACTIVE.with_borrow(Option::is_some)
}

pub(crate) fn check_async_work_completion() {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active {
            active.context.check_async_work_completion();
        }
    });
}

pub(crate) fn is_on_active_gpu(image: &Image) -> bool {
    image.is_texture_backed() && with_context(|context| image.is_valid(Some(context.as_recorder()))).unwrap_or(false)
}

pub fn raster(image: &Image) -> Option<Image> {
    if !image.is_texture_backed() {
        return Some(image.clone());
    }
    ACTIVE.with_borrow_mut(|active| image.make_raster_image(active.as_mut().map(|a| &mut a.context), None))
}

pub struct GpuContext {
    context: DirectContext,
    _persistent_cache: Option<PersistentCacheHandle>,
    _queue: wgpu::Queue,
    _device: wgpu::Device,
}

impl GpuContext {
    // why: on Vulkan Skia submits to wgpu's VkQueue; keep submits and presents off other threads while flushing.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let (context, persistent_cache) = native::wgpu_context(device, queue)?;
        Some(Self { context, _persistent_cache: persistent_cache, _queue: queue.clone(), _device: device.clone() })
    }

    pub fn context(&mut self) -> &mut DirectContext {
        &mut self.context
    }
}

fn borrowed(
    context: &mut DirectContext,
    texture: &BackendTexture,
    color: ColorType,
    alpha: AlphaType,
) -> Option<Image> {
    gpu::images::borrow_texture_from(context, texture, SurfaceOrigin::TopLeft, color, alpha, None)
}

pub fn borrow_wgpu_texture(
    context: &mut DirectContext,
    texture: &wgpu::Texture,
    color_type: ColorType,
    alpha_type: AlphaType,
) -> Option<Image> {
    let backend = native::backend_texture(texture, Use::Read)?;
    borrowed(context, &backend, color_type, alpha_type)
}

pub fn export_image_to_wgpu_texture(
    context: &mut DirectContext,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &Image,
) -> Option<wgpu::Texture> {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("nsh-skia"),
        size: wgpu::Extent3d { width: image.width() as u32, height: image.height() as u32, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    // why: wgpu-core's init_tracker clears uninitialized textures on copy/sample, which would wipe Skia's draw.
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    queue.submit([encoder.finish()]);
    let backend = native::backend_texture(&texture, Use::Draw)?;
    let mut surface = gpu::surfaces::wrap_backend_texture(
        context,
        &backend,
        SurfaceOrigin::TopLeft,
        None,
        ColorType::RGBA8888,
        None,
        None,
    )?;
    let mut paint = Paint::default();
    paint.set_blend_mode(skia_safe::BlendMode::Src);
    surface.canvas().draw_image(image, (0, 0), Some(&paint));
    let state = native::handed_back(Use::Draw);
    context.flush_surface_with_texture_state(&mut surface, &FlushInfo::default(), state.as_ref()).ok()?;
    drop(surface);
    // why: Skia and wgpu share the same queue, so GPU execution order is preserved without stalling the CPU.
    context.submit(SyncCpu::No).then_some(texture)
}

pub(crate) fn texture_image(image: &Image) -> Option<Image> {
    with_context(|context| image.new_texture_image(context, Mipmapped::No)).flatten()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use skia_safe::Color;

    use super::*;
    use crate::{canvas::SkSurface, objects::SkImage};

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn red_surface() -> SkSurface {
        let surface = SkSurface::make_offscreen(4, 4).unwrap();
        surface
            .get_canvas()
            .draw(|c| {
                c.clear(Color::RED);
            })
            .unwrap();
        surface
    }

    fn on_gpu(surface: &SkSurface) -> bool {
        surface.make_image_snapshot(None, None).unwrap().with(|i| i.0.is_texture_backed())
    }

    #[test]
    fn an_offscreen_surface_is_on_the_gpu_while_a_device_is_active() {
        assert!(!on_gpu(&red_surface()));
        assert_eq!(activate(), Some(Backend::Metal));
        let surface = red_surface();
        surface.flush();
        assert!(on_gpu(&surface));
        assert_eq!(surface.pixels().unwrap(), RED.repeat(16));
        assert!(!on_gpu(&SkSurface::make(4, 4).unwrap()));
        release();
        assert!(!on_gpu(&red_surface()));
    }

    #[test]
    fn a_texture_image_is_on_the_gpu_and_reads_back_the_same() {
        let image = red_surface().make_image_snapshot(None, None).unwrap().with(|i| SkImage(i.0.clone()));
        assert!(!image.make_texture_image().0.is_texture_backed());
        activate();
        let texture = image.make_texture_image();
        assert!(texture.0.is_texture_backed());
        assert_eq!(texture.pixels().unwrap(), RED.repeat(16));
        release();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod wgpu_tests {
    use super::*;
    use crate::objects::read_pixels;

    fn wgpu_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if native::BACKEND == Backend::Metal { wgpu::Backends::METAL } else { wgpu::Backends::VULKAN };
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
    }

    fn read_back(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(4) },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        data.chunks(256).flat_map(|row| row[..16].to_vec()).collect()
    }

    #[test]
    fn a_wgpu_texture_becomes_a_skia_image_and_a_skia_image_a_wgpu_texture() {
        let Some((device, queue)) = wgpu_device() else {
            eprintln!("no {} adapter: skipped", native::BACKEND.name());
            return;
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let pixels = [10u8, 200, 30, 255].repeat(16);
        queue.write_texture(
            texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(4) },
            texture.size(),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let state = wgpu::TextureUses::RESOURCE;
        encoder.transition_resources(
            std::iter::empty(),
            [wgpu::TextureTransition { texture: &texture, selector: None, state }].into_iter(),
        );
        queue.submit([encoder.finish()]);
        let mut gpu = GpuContext::new(&device, &queue).unwrap();
        let image = borrow_wgpu_texture(gpu.context(), &texture, ColorType::RGBA8888, AlphaType::Unpremul).unwrap();
        assert!(image.is_texture_backed());
        let copied = image.make_raster_image(Some(gpu.context()), None).unwrap();
        assert_eq!(read_pixels(&copied).unwrap(), pixels);
        let exported = export_image_to_wgpu_texture(gpu.context(), &device, &queue, &image).unwrap();
        assert_eq!(read_back(&device, &queue, &exported), pixels);
    }
}
