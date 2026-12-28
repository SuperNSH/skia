use std::{
    ffi::CStr,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use ash::{
    khr,
    prelude::VkResult,
    vk::{self, Handle},
};
use rustc_hash::FxHashMap;
use skia_safe::{
    Color4f, ColorType, Surface,
    gpu::{
        self, DirectContext, FlushInfo, SurfaceOrigin, SyncCpu, backend_render_targets,
        ganesh::context_options::PersistentCacheHandle, vk as sk,
    },
    surfaces,
};

use super::queue::Queue;
use crate::{
    interop::{BorrowedCache, SourceImageGuard},
    vulkan::{SharedVk, Vk},
};

pub(crate) trait Window: Clone + PartialEq + Send + 'static {
    const EXTENSION: &'static CStr;
    fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR>;
    fn can_present(
        _entry: &ash::Entry,
        _instance: &ash::Instance,
        _physical: vk::PhysicalDevice,
        _family: u32,
    ) -> bool {
        true
    }
    fn on_presented(&self) {}
    #[cfg(test)]
    fn device_lost(&self, _device: vk::Device) -> bool {
        false
    }
    #[cfg(test)]
    fn presented_as(&self, result: VkResult<bool>) -> VkResult<bool> {
        result
    }
}

#[derive(Clone)]
pub(crate) struct Target<W> {
    pub(crate) window: W,
    pub(crate) size: (u32, u32),
    pub(crate) scale: f32,
}

static PROBED: Mutex<Option<Vk>> = Mutex::new(None);

pub(crate) trait Backend: Sized {
    type Target: Clone + Send + 'static;
    fn open() -> Option<Self>;
    fn draw(&mut self, id: u32, target: &Self::Target) -> VkResult<()>;
    fn drop_chain(&mut self, id: u32);
    fn device(&self) -> &Vk;
    fn lose(self);
}

const STALE_RETRIES: u32 = 3;

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(100 << attempt.min(5))
}

fn open<B: Backend>(losses: u32) -> Option<B> {
    if losses == 0 {
        return B::open();
    }
    // why: a driver that is still resetting refuses a new device for a moment.
    std::thread::sleep(backoff(losses - 1));
    (0..5).find_map(|attempt| {
        B::open().or_else(|| {
            std::thread::sleep(backoff(attempt));
            None
        })
    })
}

pub(crate) fn render_loop<B: Backend>(work: &'static Queue<B::Target>) {
    let mut gpu: Option<B> = None;
    let mut losses = 0;
    let mut stale = FxHashMap::<u32, u32>::default();
    loop {
        let (gone, job) = work.next();
        for id in gone {
            stale.remove(&id);
            if let Some(gpu) = &mut gpu {
                gpu.drop_chain(id);
            }
        }
        let Some((id, target)) = job else { continue };
        if gpu.as_ref().is_some_and(|active| active.device().is_lost()) {
            log::warn!("nsh-skia: the GPU device was lost: making a new one");
            if let Some(lost) = gpu.take() {
                lost.lose();
            }
            losses += 1;
            work.redraw_all();
        }
        if gpu.is_none() {
            gpu = open(losses);
        }
        let Some(active) = &mut gpu else {
            log::error!("nsh-skia: no Vulkan device: canvas {id} draws nothing");
            continue;
        };
        match active.draw(id, &target) {
            Ok(()) => {
                losses = 0;
                stale.remove(&id);
            }
            Err(e) if e == vk::Result::ERROR_DEVICE_LOST || active.device().is_lost() => {
                log::warn!("nsh-skia: the GPU device was lost: making a new one");
                if let Some(lost) = gpu.take() {
                    lost.lose();
                }
                losses += 1;
                work.redraw_all();
            }
            Err(vk::Result::NOT_READY) => {}
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) if stale.get(&id).is_none_or(|n| *n < STALE_RETRIES) => {
                *stale.entry(id).or_default() += 1;
                work.redraw(id);
            }
            Err(e) => {
                log::warn!("nsh-skia: canvas {id} not drawn: {e}");
                stale.remove(&id);
                active.drop_chain(id);
            }
        }
    }
}

pub(crate) fn vk<W: Window>() -> Option<Vk> {
    Vk::new_with(&[khr::surface::NAME, W::EXTENSION], &[khr::swapchain::NAME], W::can_present)
}

struct Chain<W> {
    window: W,
    surface: vk::SurfaceKHR,
    swapchain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    image_available: [vk::Semaphore; 2],
    in_flight: [vk::Fence; 2],
    held_guards: [Vec<Arc<SourceImageGuard>>; 2],
    slot: usize,
    render_finished: Vec<vk::Semaphore>,
    canvases: Vec<Option<Surface>>,
    formats: Option<Vec<vk::SurfaceFormatKHR>>,
    format: (sk::Format, ColorType),
    usage: vk::ImageUsageFlags,
    extent: (u32, u32),
    wanted: (u32, u32),
    matches_transform: bool,
    device_independent_fonts: bool,
}

struct State {
    borrowed: BorrowedCache,
    context: DirectContext,
    _persistent_cache: Option<PersistentCacheHandle>,
    surfaces: khr::surface::Instance,
    swapchains: khr::swapchain::Device,
    vk: Vk,
}

pub(crate) struct Gpu<W> {
    state: State,
    chains: FxHashMap<u32, Chain<W>>,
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

impl<W: Window> Backend for Gpu<W> {
    type Target = Target<W>;

    fn open() -> Option<Self> {
        let suits = |held: &SharedVk| held.has_extensions(&[khr::surface::NAME, W::EXTENSION], &[khr::swapchain::NAME]);
        let vk = crate::vulkan::shared()
            .filter(|held| suits(held))
            .map(Vk::from_shared)
            .or_else(|| PROBED.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|vk| !vk.is_lost()))
            .or_else(vk::<W>)?;
        let vk = crate::vulkan::register_view(vk, suits);
        let (context, persistent_cache) = vk.context_cached()?;
        let surfaces = khr::surface::Instance::new(&vk.entry, &vk.instance);
        let swapchains = khr::swapchain::Device::new(&vk.instance, &vk.device);
        Some(Self {
            state: State {
                borrowed: BorrowedCache::on(vk.shared()),
                context,
                _persistent_cache: persistent_cache,
                surfaces,
                swapchains,
                vk,
            },
            chains: FxHashMap::default(),
        })
    }

    fn drop_chain(&mut self, id: u32) {
        let Some(chain) = self.chains.remove(&id) else { return };
        let _queue_lock = self.state.vk.lock_queue();
        // SAFETY: the device is idle, so nothing uses the chain.
        unsafe {
            let _ = self.state.vk.device.device_wait_idle();
            self.state.destroy(chain);
        }
    }

    fn draw(&mut self, id: u32, target: &Target<W>) -> VkResult<()> {
        if self.chains.get(&id).is_some_and(|c| c.window != target.window) {
            self.drop_chain(id);
        }
        let chain = match self.chains.entry(id) {
            std::collections::hash_map::Entry::Occupied(found) => found.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(self.state.make_chain(target.window.clone(), target.size)?)
            }
        };
        self.state.present(id, chain, target).map(|()| {
            super::FRAMES.fetch_add(1, Ordering::Relaxed);
            target.window.on_presented();
        })
    }

    fn device(&self) -> &Vk {
        &self.state.vk
    }

    fn lose(mut self) {
        self.state.vk.mark_lost();
        self.state.vk.abandon(&mut self.state.context);
    }
}

impl State {
    fn semaphore(&self) -> VkResult<vk::Semaphore> {
        // SAFETY: a plain semaphore of the live device.
        unsafe { self.vk.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }
    }

    fn make_chain<W: Window>(&self, window: W, wanted: (u32, u32)) -> VkResult<Chain<W>> {
        let surface = window.surface(&self.vk.entry, &self.vk.instance)?;
        let signaled = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
        let mut chain = Chain {
            window,
            surface,
            swapchain: vk::SwapchainKHR::null(),
            images: Vec::new(),
            image_available: [vk::Semaphore::null(); 2],
            in_flight: [vk::Fence::null(); 2],
            held_guards: [Vec::new(), Vec::new()],
            slot: 0,
            render_finished: Vec::new(),
            canvases: Vec::new(),
            formats: None,
            format: (sk::Format::UNDEFINED, ColorType::Unknown),
            usage: vk::ImageUsageFlags::empty(),
            extent: (0, 0),
            wanted,
            matches_transform: true,
            device_independent_fonts: false,
        };
        // SAFETY: the surface was just made of this instance.
        let supported =
            unsafe { self.surfaces.get_physical_device_surface_support(self.vk.physical, self.vk.family, surface) };
        let made =
            supported.and_then(|ok| if ok { Ok(()) } else { Err(vk::Result::ERROR_SURFACE_LOST_KHR) }).and_then(|()| {
                for i in 0..2 {
                    chain.image_available[i] = self.semaphore()?;
                    // SAFETY: a plain fence of the live device.
                    chain.in_flight[i] = unsafe { self.vk.device.create_fence(&signaled, None)? };
                }
                self.resize(&mut chain)
            });
        match made {
            Ok(()) => Ok(chain),
            Err(e) => {
                // SAFETY: nothing was submitted with the chain yet; null handles are ignored.
                unsafe { self.destroy(chain) };
                Err(e)
            }
        }
    }

    fn resize<W>(&self, chain: &mut Chain<W>) -> VkResult<()> {
        let (physical, surface) = (self.vk.physical, chain.surface);
        // SAFETY: plain queries of a live surface.
        let caps = unsafe { self.surfaces.get_physical_device_surface_capabilities(physical, surface)? };
        let offered = match &chain.formats {
            Some(offered) => offered,
            None => {
                // SAFETY: plain queries of a live surface.
                let list = unsafe { self.surfaces.get_physical_device_surface_formats(physical, surface)? };
                chain.formats.insert(list)
            }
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
        // why: fences cover queue submits, not presents, and a present still waiting on a semaphore needs it alive.
        // SAFETY: the device is idle, so nothing uses the old swapchain, its semaphores or Skia's surfaces of it.
        unsafe {
            let _queue_lock = self.vk.lock_queue();
            let _ = self.vk.device.device_wait_idle();
            chain.canvases.clear();
            if chain.swapchain != vk::SwapchainKHR::null() {
                self.swapchains.destroy_swapchain(chain.swapchain, None);
            }
            chain.render_finished.drain(..).for_each(|s| self.vk.device.destroy_semaphore(s, None));
        }
        chain.swapchain = swapchain;
        // SAFETY: the swapchain just made.
        chain.images = unsafe { self.swapchains.get_swapchain_images(swapchain)? };
        chain.canvases = chain.images.iter().map(|_| None).collect();
        for _ in 0..chain.images.len() {
            let semaphore = self.semaphore()?;
            chain.render_finished.push(semaphore);
        }
        chain.format = (format.1, format.2);
        chain.usage = usage | vk::ImageUsageFlags::COLOR_ATTACHMENT;
        chain.extent = (extent.width, extent.height);
        chain.matches_transform = transform == caps.current_transform;
        Ok(())
    }

    fn acquire<W>(&self, chain: &Chain<W>) -> VkResult<(u32, bool)> {
        let available = chain.image_available[chain.slot];
        // SAFETY: the live swapchain; the slot's last submission is done (`in_flight`), so its semaphore is free.
        unsafe { self.swapchains.acquire_next_image(chain.swapchain, u64::MAX, available, vk::Fence::null()) }
    }

    fn present<W: Window>(&mut self, id: u32, chain: &mut Chain<W>, target: &Target<W>) -> VkResult<()> {
        #[cfg(test)]
        if target.window.device_lost(self.vk.device.handle()) {
            return Err(vk::Result::ERROR_DEVICE_LOST);
        }
        let frame = super::frame(id);
        let dif = frame.as_ref().is_some_and(|f| f.device_independent_fonts);
        if chain.wanted != target.size {
            chain.wanted = target.size;
            self.resize(chain)?;
            chain.device_independent_fonts = dif;
        } else if chain.device_independent_fonts != dif {
            // SAFETY: both chain fences are signaled, so no GPU work still uses the surfaces being dropped.
            unsafe { self.vk.device.wait_for_fences(&chain.in_flight, true, u64::MAX)? };
            for s in &mut chain.canvases {
                *s = None;
            }
            chain.device_independent_fonts = dif;
        }
        let in_flight = chain.in_flight[chain.slot];
        // SAFETY: a fence of the chain, signaled when the slot's last frame finished.
        unsafe { self.vk.device.wait_for_fences(&[in_flight], true, u64::MAX)? };
        chain.held_guards[chain.slot].clear();
        let (index, acquire_suboptimal) = match self.acquire(chain) {
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.resize(chain)?;
                (self.acquire(chain)?.0, false)
            }
            Ok((index, suboptimal)) => (index, suboptimal && chain.matches_transform),
            Err(e) => return Err(e),
        };
        let image = *chain.images.get(index as usize).ok_or(vk::Result::ERROR_OUT_OF_DATE_KHR)?;
        let held = chain.canvases.get_mut(index as usize).ok_or(vk::Result::ERROR_OUT_OF_DATE_KHR)?;
        if held.is_none() {
            *held = Some(self.wrap(image, chain.format, chain.usage, chain.extent, dif)?);
        }
        let surface = held.as_mut().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
        let (available, finished) = (chain.image_available[chain.slot], chain.render_finished[index as usize]);
        // SAFETY: the chain's semaphores, which live until the device is idle.
        let (wait, mut signal) = unsafe {
            (
                gpu::backend_semaphores::make_vk(available.as_raw() as _),
                [gpu::backend_semaphores::make_vk(finished.as_raw() as _)],
            )
        };
        if !surface.wait(&[wait], false) {
            return Err(vk::Result::ERROR_INITIALIZATION_FAILED);
        }
        let frame_guards = frame.as_ref().and_then(|f| f.gpu.as_ref()).map(|g| g.guards()).unwrap_or_default();
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        if let Some(frame) = frame {
            canvas.save();
            canvas.scale((target.scale, target.scale));
            if let Some(gpu_frame) = &frame.gpu {
                super::replay_gpu_frame(&mut self.context, &mut self.borrowed, canvas, gpu_frame);
            } else {
                self.borrowed.clear();
                canvas.draw_picture(&frame.picture, None, None);
            }
            canvas.restore();
        } else {
            self.borrowed.clear();
        }
        chain.held_guards[chain.slot] = frame_guards;
        let mut flush = FlushInfo::default();
        // SAFETY: `signal` outlives the flush.
        unsafe { flush.set_signal_semaphores(&mut signal) };
        let present_result = {
            let _queue_lock = self.vk.lock_queue();
            let flushed =
                self.context.flush_surface_with_access(surface, surfaces::BackendSurfaceAccess::Present, &flush);
            if flushed.is_err() || !self.context.submit(SyncCpu::No) {
                return Err(if self.context.is_device_lost() {
                    vk::Result::ERROR_DEVICE_LOST
                } else {
                    vk::Result::ERROR_UNKNOWN
                });
            }
            if self.context.has_new_vk_pipeline_cache_data() {
                self.context.store_vk_pipeline_cache_data_with_max_size(crate::shader_cache::MAX_ENTRY_BYTES);
            }
            let device = &self.vk.device;
            // SAFETY: the fence was waited on above; an empty batch signals it once the queue's earlier work is done.
            unsafe {
                device.reset_fences(&[in_flight])?;
                device.queue_submit(self.vk.queue, &[vk::SubmitInfo::default()], in_flight)?;
            }
            chain.slot = (chain.slot + 1) % 2;
            let (swapchains, indices, waits) = ([chain.swapchain], [index], [finished]);
            let info =
                vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&swapchains).image_indices(&indices);
            // SAFETY: the image was acquired above; presenting waits for Skia's work through `finished`.
            unsafe { self.swapchains.queue_present(self.vk.queue, &info) }
        };
        #[cfg(test)]
        let present_result = target.window.presented_as(present_result);
        match present_result {
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.resize(chain)?;
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR)
            }
            Ok(present_suboptimal) => {
                if acquire_suboptimal || (present_suboptimal && chain.matches_transform) {
                    self.resize(chain)?;
                }
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn wrap(
        &mut self,
        image: vk::Image,
        format: (sk::Format, ColorType),
        usage: vk::ImageUsageFlags,
        extent: (u32, u32),
        device_independent_fonts: bool,
    ) -> VkResult<Surface> {
        // SAFETY: the swapchain's image lives while the swapchain does, and the chain drops its surface first.
        let mut info = unsafe {
            sk::ImageInfo::new(
                image.as_raw() as _,
                sk::Alloc::default(),
                sk::ImageTiling::OPTIMAL,
                sk::ImageLayout::UNDEFINED,
                format.0,
                1,
                self.vk.family,
                None,
                None,
                None,
            )
        };
        info.image_usage_flags = usage.as_raw();
        let rendered = backend_render_targets::make_vk((extent.0 as i32, extent.1 as i32), &info);
        let props = super::surface_props(device_independent_fonts);
        gpu::surfaces::wrap_backend_render_target(
            &mut self.context,
            &rendered,
            SurfaceOrigin::TopLeft,
            format.1,
            None,
            props.as_ref(),
        )
        .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)
    }

    unsafe fn destroy<W>(&self, mut chain: Chain<W>) {
        chain.canvases.clear();
        for guards in &mut chain.held_guards {
            guards.clear();
        }
        let device = &self.vk.device;
        // SAFETY: the caller's.
        unsafe {
            chain.image_available.iter().chain(&chain.render_finished).for_each(|s| device.destroy_semaphore(*s, None));
            chain.in_flight.iter().for_each(|f| device.destroy_fence(*f, None));
            self.swapchains.destroy_swapchain(chain.swapchain, None);
            self.surfaces.destroy_surface(chain.surface, None);
        }
    }
}

impl<W> Drop for Gpu<W> {
    fn drop(&mut self) {
        {
            let _queue_lock = self.state.vk.lock_queue();
            // SAFETY: the device is idle, so nothing uses what is destroyed here.
            unsafe {
                let _ = self.state.vk.device.device_wait_idle();
                for (_, chain) in std::mem::take(&mut self.chains) {
                    self.state.destroy(chain);
                }
            }
        }
        self.state.borrowed.clear();
        if !self.state.vk.is_lost() && self.state.context.has_new_vk_pipeline_cache_data() {
            self.state.context.store_vk_pipeline_cache_data_with_max_size(crate::shader_cache::MAX_ENTRY_BYTES);
        }
        self.state.vk.abandon(&mut self.state.context);
    }
}

#[cfg_attr(all(test, target_os = "linux"), allow(dead_code))]
pub(crate) fn works<W: Window>() -> bool {
    let vk = vk::<W>();
    let ok = vk.is_some();
    if let Some(vk) = &vk {
        crate::vulkan::register_shared(vk);
    }
    *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = vk;
    ok
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{
        sync::atomic::{AtomicBool, AtomicU32},
        time::Instant,
    };

    use super::*;

    #[derive(Default)]
    struct Probe {
        presented: AtomicU32,
        lose: AtomicBool,
        lost: Mutex<Option<vk::Device>>,
        stale: AtomicBool,
    }

    #[derive(Clone, Default)]
    struct Headless(Arc<Probe>);

    impl PartialEq for Headless {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }

    impl Window for Headless {
        const EXTENSION: &'static CStr = ash::ext::headless_surface::NAME;

        fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR> {
            let made = ash::ext::headless_surface::Instance::new(entry, instance);
            // SAFETY: the instance was made with the headless surface extension.
            unsafe { made.create_headless_surface(&vk::HeadlessSurfaceCreateInfoEXT::default(), None) }
        }

        fn on_presented(&self) {
            self.0.presented.fetch_add(1, Ordering::SeqCst);
        }

        fn device_lost(&self, device: vk::Device) -> bool {
            let mut lost = self.0.lost.lock().unwrap_or_else(|e| e.into_inner());
            if self.0.lose.swap(false, Ordering::SeqCst) {
                *lost = Some(device);
            }
            *lost == Some(device)
        }

        fn presented_as(&self, result: VkResult<bool>) -> VkResult<bool> {
            if self.0.stale.swap(false, Ordering::SeqCst) { Err(vk::Result::ERROR_OUT_OF_DATE_KHR) } else { result }
        }
    }

    fn presented(window: &Headless, at_least: u32) -> bool {
        let start = Instant::now();
        while window.0.presented.load(Ordering::SeqCst) < at_least {
            if start.elapsed() > Duration::from_secs(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    fn shown(id: u32) -> Option<(&'static Queue<Target<Headless>>, Headless)> {
        if vk::<Headless>().is_none() {
            crate::no_gpu("no Vulkan device with a headless surface");
            return None;
        }
        let work: &'static Queue<Target<Headless>> = Box::leak(Box::default());
        std::thread::spawn(move || render_loop::<Gpu<Headless>>(work));
        let window = Headless::default();
        work.show(id, Target { window: window.clone(), size: (8, 8), scale: 1.0 });
        assert!(presented(&window, 1), "the canvas was never presented");
        Some((work, window))
    }

    #[test]
    fn a_canvas_is_drawn_again_after_the_device_is_lost() {
        let _shared = crate::vulkan::shared_test();
        let id = u32::MAX - 20;
        let Some((work, window)) = shown(id) else { return };
        window.0.lose.store(true, Ordering::SeqCst);
        work.redraw(id);
        assert!(presented(&window, 2), "a lost device was never replaced");
        work.forget(id);
    }

    #[test]
    fn a_view_leaves_a_device_that_was_marked_lost_elsewhere() {
        let _shared = crate::vulkan::shared_test();
        let id = u32::MAX - 22;
        let Some((work, window)) = shown(id) else { return };
        crate::vulkan::shared().expect("the view's device").mark_lost();
        work.redraw(id);
        assert!(presented(&window, 2), "the canvas was not drawn again");
        assert!(crate::vulkan::shared().is_some(), "the view stayed on the lost device");
        work.forget(id);
    }

    #[test]
    fn a_view_takes_the_shared_slot_from_a_device_that_cannot_present() {
        let _shared = crate::vulkan::shared_test();
        let (Some(plain), Some(_)) = (Vk::new(&[], &[]), vk::<Headless>()) else {
            crate::no_gpu("no Vulkan device with a headless surface");
            return;
        };
        crate::vulkan::register_shared(&plain);
        let view = Gpu::<Headless>::open().expect("a view");
        let shared = crate::vulkan::shared().expect("a shared device");
        assert!(Arc::ptr_eq(&shared, &view.device().shared()), "JS would hand images over to another device");
    }

    #[test]
    fn an_out_of_date_swapchain_still_shows_the_frame() {
        let _shared = crate::vulkan::shared_test();
        let id = u32::MAX - 21;
        let Some((work, window)) = shown(id) else { return };
        window.0.stale.store(true, Ordering::SeqCst);
        work.redraw(id);
        assert!(presented(&window, 2), "the frame was dropped with the old swapchain");
        work.forget(id);
    }
}
