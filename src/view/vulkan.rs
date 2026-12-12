use std::{collections::HashMap, ffi::CStr, sync::atomic::Ordering};

use ash::{
    khr,
    prelude::VkResult,
    vk::{self, Handle},
};
use skia_safe::{
    Color4f, ColorType,
    gpu::{self, DirectContext, FlushInfo, SurfaceOrigin, SyncCpu, backend_render_targets, vk as sk},
    surfaces,
};

use super::queue::Queue;
use crate::vulkan::Vk;

pub(crate) trait Window: Clone + PartialEq + Send + 'static {
    const EXTENSION: &'static CStr;
    fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR>;
}

#[derive(Clone)]
pub(crate) struct Target<W> {
    pub(crate) window: W,
    pub(crate) size: (u32, u32),
    pub(crate) scale: f32,
}

pub(crate) fn vk<W: Window>() -> Option<Vk> {
    Vk::new(&[khr::surface::NAME, W::EXTENSION], &[khr::swapchain::NAME])
}

struct Chain<W> {
    window: W,
    surface: vk::SurfaceKHR,
    swapchain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    format: (sk::Format, ColorType),
    usage: vk::ImageUsageFlags,
    extent: (u32, u32),
    wanted: (u32, u32),
}

struct Gpu<W> {
    context: DirectContext,
    surfaces: khr::surface::Instance,
    swapchains: khr::swapchain::Device,
    fence: vk::Fence,
    chains: HashMap<u32, Chain<W>>,
    vk: Vk,
}

const FORMATS: [(vk::Format, sk::Format, ColorType); 2] = [
    (vk::Format::B8G8R8A8_UNORM, sk::Format::B8G8R8A8_UNORM, ColorType::BGRA8888),
    (vk::Format::R8G8B8A8_UNORM, sk::Format::R8G8B8A8_UNORM, ColorType::RGBA8888),
];

const ALPHAS: [vk::CompositeAlphaFlagsKHR; 4] = [
    vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
    vk::CompositeAlphaFlagsKHR::INHERIT,
    vk::CompositeAlphaFlagsKHR::OPAQUE,
    vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
];

impl<W: Window> Gpu<W> {
    fn new() -> Option<Self> {
        let vk = vk::<W>()?;
        let context = vk.context()?;
        let surfaces = khr::surface::Instance::new(&vk.entry, &vk.instance);
        let swapchains = khr::swapchain::Device::new(&vk.instance, &vk.device);
        // SAFETY: a plain fence of the live device.
        let fence = unsafe { vk.device.create_fence(&vk::FenceCreateInfo::default(), None) }.ok()?;
        Some(Self { context, surfaces, swapchains, fence, chains: HashMap::new(), vk })
    }

    fn drop_chain(&mut self, id: u32) {
        let Some(chain) = self.chains.remove(&id) else { return };
        // SAFETY: the GPU is idle, so nothing uses the swapchain or its surface.
        unsafe {
            let _ = self.vk.device.queue_wait_idle(self.vk.queue);
            self.swapchains.destroy_swapchain(chain.swapchain, None);
            self.surfaces.destroy_surface(chain.surface, None);
        }
    }

    fn make_chain(&self, window: W, wanted: (u32, u32)) -> VkResult<Chain<W>> {
        let surface = window.surface(&self.vk.entry, &self.vk.instance)?;
        let mut chain = Chain {
            window,
            surface,
            swapchain: vk::SwapchainKHR::null(),
            images: Vec::new(),
            format: (sk::Format::UNDEFINED, ColorType::Unknown),
            usage: vk::ImageUsageFlags::empty(),
            extent: (0, 0),
            wanted,
        };
        // SAFETY: the surface was just made of this instance.
        let supported =
            unsafe { self.surfaces.get_physical_device_surface_support(self.vk.physical, self.vk.family, surface) };
        match supported
            .and_then(|ok| if ok { self.resize(&mut chain) } else { Err(vk::Result::ERROR_SURFACE_LOST_KHR) })
        {
            Ok(()) => Ok(chain),
            Err(e) => {
                // SAFETY: nothing uses the surface yet.
                unsafe { self.surfaces.destroy_surface(surface, None) };
                Err(e)
            }
        }
    }

    fn resize(&self, chain: &mut Chain<W>) -> VkResult<()> {
        let (physical, surface) = (self.vk.physical, chain.surface);
        // SAFETY: plain queries of a live surface.
        let (caps, offered) = unsafe {
            (
                self.surfaces.get_physical_device_surface_capabilities(physical, surface)?,
                self.surfaces.get_physical_device_surface_formats(physical, surface)?,
            )
        };
        let (format, space) = FORMATS
            .iter()
            .find_map(|(f, sk, color)| {
                offered.iter().find(|o| o.format == *f).map(|o| ((*f, *sk, *color), o.color_space))
            })
            .ok_or(vk::Result::ERROR_FORMAT_NOT_SUPPORTED)?;
        let extent = if caps.current_extent.width == u32::MAX {
            vk::Extent2D {
                width: chain.wanted.0.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: chain.wanted.1.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        } else {
            caps.current_extent
        };
        if extent.width == 0 || extent.height == 0 {
            return Err(vk::Result::NOT_READY);
        }
        let mut count = caps.min_image_count + 1;
        if caps.max_image_count > 0 {
            count = count.min(caps.max_image_count);
        }
        let usage = (vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST)
            & caps.supported_usage_flags;
        let alpha = ALPHAS.into_iter().find(|a| caps.supported_composite_alpha.contains(*a)).unwrap_or(ALPHAS[2]);
        let transform = if caps.supported_transforms.contains(vk::SurfaceTransformFlagsKHR::IDENTITY) {
            vk::SurfaceTransformFlagsKHR::IDENTITY
        } else {
            caps.current_transform
        };
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(count)
            .image_format(format.0)
            .image_color_space(space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(usage | vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true)
            .old_swapchain(chain.swapchain);
        // SAFETY: the info names the live surface and the swapchain it replaces.
        let swapchain = unsafe { self.swapchains.create_swapchain(&info, None)? };
        if chain.swapchain != vk::SwapchainKHR::null() {
            // SAFETY: the GPU is idle, so nothing uses the old swapchain.
            unsafe {
                let _ = self.vk.device.queue_wait_idle(self.vk.queue);
                self.swapchains.destroy_swapchain(chain.swapchain, None);
            }
        }
        chain.swapchain = swapchain;
        // SAFETY: the swapchain just made.
        chain.images = unsafe { self.swapchains.get_swapchain_images(swapchain)? };
        chain.format = (format.1, format.2);
        chain.usage = usage | vk::ImageUsageFlags::COLOR_ATTACHMENT;
        chain.extent = (extent.width, extent.height);
        Ok(())
    }

    fn acquire(&self, chain: &Chain<W>) -> VkResult<u32> {
        let device = &self.vk.device;
        // SAFETY: the live swapchain and fence; the fence is waited on and reset before its next use.
        unsafe {
            let (index, _) =
                self.swapchains.acquire_next_image(chain.swapchain, u64::MAX, vk::Semaphore::null(), self.fence)?;
            device.wait_for_fences(&[self.fence], true, u64::MAX)?;
            device.reset_fences(&[self.fence])?;
            Ok(index)
        }
    }

    fn draw(&mut self, id: u32, target: &Target<W>) -> VkResult<()> {
        if self.chains.get(&id).is_some_and(|c| c.window != target.window) {
            self.drop_chain(id);
        }
        if !self.chains.contains_key(&id) {
            let chain = self.make_chain(target.window.clone(), target.size)?;
            self.chains.insert(id, chain);
        }
        let mut chain = self.chains.remove(&id).ok_or(vk::Result::ERROR_SURFACE_LOST_KHR)?;
        let drawn = self.present(id, &mut chain, target);
        self.chains.insert(id, chain);
        drawn.map(|()| {
            super::FRAMES.fetch_add(1, Ordering::Relaxed);
        })
    }

    fn present(&mut self, id: u32, chain: &mut Chain<W>, target: &Target<W>) -> VkResult<()> {
        if chain.wanted != target.size {
            chain.wanted = target.size;
            self.resize(chain)?;
        }
        let index = match self.acquire(chain) {
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.resize(chain)?;
                self.acquire(chain)?
            }
            other => other?,
        };
        let image = chain.images[index as usize];
        // SAFETY: the swapchain's image lives while the swapchain does, past this frame.
        let mut info = unsafe {
            sk::ImageInfo::new(
                image.as_raw() as _,
                sk::Alloc::default(),
                sk::ImageTiling::OPTIMAL,
                sk::ImageLayout::UNDEFINED,
                chain.format.0,
                1,
                self.vk.family,
                None,
                None,
                None,
            )
        };
        info.image_usage_flags = chain.usage.as_raw();
        let size = (chain.extent.0 as i32, chain.extent.1 as i32);
        let rendered = backend_render_targets::make_vk(size, &info);
        let mut surface = gpu::surfaces::wrap_backend_render_target(
            &mut self.context,
            &rendered,
            SurfaceOrigin::TopLeft,
            chain.format.1,
            None,
            None,
        )
        .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        if let Some(picture) = super::picture(id) {
            canvas.scale((target.scale, target.scale));
            canvas.draw_picture(&picture, None, None);
        }
        let flushed = self.context.flush_surface_with_access(
            &mut surface,
            surfaces::BackendSurfaceAccess::Present,
            &FlushInfo::default(),
        );
        drop(surface);
        if flushed.is_err() || !self.context.submit(SyncCpu::Yes) {
            return Err(vk::Result::ERROR_DEVICE_LOST);
        }
        let (swapchains, indices) = ([chain.swapchain], [index]);
        let info = vk::PresentInfoKHR::default().swapchains(&swapchains).image_indices(&indices);
        // SAFETY: the image was acquired above and Skia's work on it is done (`SyncCpu::Yes`).
        unsafe { self.swapchains.queue_present(self.vk.queue, &info) }.map(drop)
    }
}

impl<W> Drop for Gpu<W> {
    fn drop(&mut self) {
        // SAFETY: the GPU is idle, so nothing uses what is destroyed here.
        unsafe {
            let _ = self.vk.device.device_wait_idle();
            for (_, chain) in self.chains.drain() {
                self.swapchains.destroy_swapchain(chain.swapchain, None);
                self.surfaces.destroy_surface(chain.surface, None);
            }
            self.vk.device.destroy_fence(self.fence, None);
        }
    }
}

pub(crate) fn works<W: Window>() -> bool {
    vk::<W>().is_some_and(|vk| vk.context().is_some())
}

pub(crate) fn render_loop<W: Window>(work: &'static Queue<Target<W>>) {
    let mut gpu: Option<Gpu<W>> = None;
    loop {
        let (gone, job) = work.next();
        if let Some(gpu) = &mut gpu {
            gone.into_iter().for_each(|id| gpu.drop_chain(id));
        }
        let Some((id, target)) = job else { continue };
        if gpu.is_none() {
            gpu = Gpu::new();
        }
        let Some(gpu) = &mut gpu else {
            log::error!("nsh-skia: no Vulkan device: canvases draw nothing");
            return;
        };
        if let Err(e) = gpu.draw(id, &target) {
            if e != vk::Result::NOT_READY {
                log::warn!("nsh-skia: canvas {id} not drawn: {e}");
            }
            gpu.drop_chain(id);
        }
    }
}
