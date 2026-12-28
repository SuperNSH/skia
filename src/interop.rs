use std::{
    cell::{Cell, RefCell},
    mem::ManuallyDrop,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rustc_hash::FxHashMap;
use skia_safe::{
    AlphaType, ColorSpace, ColorType, Image, Paint,
    gpu::{
        self, BackendTexture, DirectContext, FlushInfo, Mipmapped, SurfaceOrigin, SyncCpu,
        ganesh::context_options::PersistentCacheHandle,
    },
};

#[cfg(test)]
thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(
            clippy::missing_const_for_thread_local,
            reason = "fires on const blocks: rust-clippy issue 13422"
        )
    )]
    static RASTER_CALLS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", target_os = "ios")))]
pub(crate) fn reset_raster_calls() {
    RASTER_CALLS.with(|c| c.set(0));
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", target_os = "ios")))]
pub(crate) fn raster_calls() -> usize {
    RASTER_CALLS.with(Cell::get)
}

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
    use std::sync::{Arc, MutexGuard};

    use objc2::runtime::ProtocolObject;
    use objc2_metal::MTLDevice;
    use skia_safe::{
        Image,
        gpu::{
            self, BackendTexture, DirectContext, Mipmapped, SurfaceOrigin, SyncCpu, backend_textures,
            ganesh::context_options::PersistentCacheHandle, mtl,
        },
    };

    use super::{Backend, Use};
    use crate::view::apple;

    pub(super) const BACKEND: Backend = Backend::Metal;
    pub(super) type Owner = Arc<apple::SharedMtlQueue>;
    type Api = wgpu::hal::api::Metal;

    pub(super) struct TextureData {
        info: mtl::TextureInfo,
        mipmapped: Mipmapped,
        raw: u64,
    }

    impl TextureData {
        pub(super) fn raw_handle(&self) -> u64 {
            self.raw
        }

        pub(super) fn backend_texture(&self, size: (i32, i32)) -> Option<BackendTexture> {
            // SAFETY: `self.info` retains the Metal texture and `SourceImageGuard` prevents Ganesh recycling.
            unsafe { Some(backend_textures::make_mtl(size, self.mipmapped, &self.info, "handoff")) }
        }
    }

    pub(super) fn lock_owner(owner: &Owner) -> MutexGuard<'_, ()> {
        owner.lock()
    }

    // why: MTLCommandQueue is thread-safe, so only Vulkan needs the lock around ordinary draws.
    pub(super) fn draw_lock(_owner: &Owner) -> Option<MutexGuard<'_, ()>> {
        None
    }

    pub(super) fn lost(_owner: &Owner) -> bool {
        false
    }

    pub(super) fn mark_lost(_owner: &Owner) {}

    pub(super) fn can_handoff(_owner: &Owner) -> bool {
        true
    }

    pub(super) fn open() -> Option<(DirectContext, Option<PersistentCacheHandle>, Owner)> {
        let device = apple::device()?;
        let shared = apple::shared_queue()?;
        let queue = shared.clone_queue();
        let (context, persistent_cache) = apple::context(device, &queue)?;
        Some((context, persistent_cache, shared))
    }

    pub(super) fn handoff(
        context: &mut DirectContext,
        owner: &Owner,
        image: &Image,
    ) -> Option<(TextureData, SurfaceOrigin)> {
        if image.width() <= 0 || image.height() <= 0 {
            return None;
        }
        let _guard = owner.lock();
        let _ = context.flush_image(image);
        let (backend, origin) = gpu::images::get_backend_texture_from_image(image, true)?;
        let info = backend_textures::get_mtl_texture_info(&backend)?;
        if info.texture().is_null() {
            return None;
        }
        if !context.submit(SyncCpu::No) {
            return None;
        }
        let raw = info.texture() as usize as u64;
        Some((TextureData { info, mipmapped: backend.mipmapped(), raw }, origin))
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
    use std::sync::Arc;

    use ash::vk::{self as ash_vk, Handle};
    use skia_safe::{
        Image,
        gpu::{
            self, BackendTexture, DirectContext, MutableTextureState, SurfaceOrigin, SyncCpu, backend_textures,
            ganesh::context_options::PersistentCacheHandle, vk,
        },
    };

    use super::{Backend, Use};
    use crate::vulkan::{Parts, QueueGuard, SharedVk, Vk};

    pub(super) const BACKEND: Backend = Backend::Vulkan;
    pub(super) type Owner = Arc<SharedVk>;
    type Api = wgpu::hal::api::Vulkan;

    pub(super) struct TextureData {
        info: vk::ImageInfo,
        raw: u64,
        owner: Arc<SharedVk>,
    }

    impl TextureData {
        pub(super) fn raw_handle(&self) -> u64 {
            self.raw
        }

        pub(super) fn owner(&self) -> &Arc<SharedVk> {
            &self.owner
        }

        pub(super) fn backend_texture(&self, size: (i32, i32)) -> Option<BackendTexture> {
            if self.owner.is_lost() {
                return None;
            }
            // SAFETY: `SourceImageGuard` keeps the JS `Image` alive until the view fence signals.
            unsafe { Some(backend_textures::make_vk(size, &self.info, "handoff")) }
        }
    }

    fn raw_image_handle(image: vk::Image) -> u64 {
        #[cfg(target_pointer_width = "64")]
        {
            image as usize as u64
        }
        #[cfg(not(target_pointer_width = "64"))]
        {
            image
        }
    }

    pub(super) fn lock_owner(owner: &Owner) -> QueueGuard<'_> {
        owner.lock_queue()
    }

    pub(super) fn draw_lock(owner: &Owner) -> Option<QueueGuard<'_>> {
        Some(owner.lock_queue())
    }

    pub(super) fn lost(owner: &Owner) -> bool {
        owner.is_lost()
    }

    pub(super) fn mark_lost(owner: &Owner) {
        owner.mark_lost();
    }

    pub(super) fn can_handoff(owner: &Owner) -> bool {
        #[cfg(target_os = "linux")]
        if crate::view::linux::draws_with_gl() {
            return false;
        }
        crate::vulkan::shared().is_some_and(|shared| Arc::ptr_eq(&shared, owner))
    }

    pub(super) fn open() -> Option<(DirectContext, Option<PersistentCacheHandle>, Owner)> {
        #[cfg(target_os = "android")]
        if crate::vulkan::shared().is_none() {
            let _ = crate::view::android::works();
        }
        #[cfg(windows)]
        if crate::vulkan::shared().is_none() {
            let _ = crate::view::windows::works();
        }
        let shared = crate::vulkan::shared().or_else(registered)?;
        let (context, persistent_cache) = shared.context_cached()?;
        crate::vulkan::keep(&shared);
        Some((context, persistent_cache, shared))
    }

    #[cfg(target_os = "linux")]
    fn registered() -> Option<Arc<SharedVk>> {
        let vk = Vk::new_with_optional(&[], &[], &crate::view::linux::VIEW_DEVICE_EXTENSIONS, |_, _, _, _| true)?;
        Some(crate::vulkan::register_shared(&vk))
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn registered() -> Option<Arc<SharedVk>> {
        #[cfg(target_os = "android")]
        let for_views = crate::view::android::device();
        #[cfg(windows)]
        let for_views = crate::view::windows::device();
        let vk = for_views.or_else(|| Vk::new(&[], &[]))?;
        Some(crate::vulkan::register_shared(&vk))
    }

    pub(super) fn handoff(
        context: &mut DirectContext,
        owner: &Owner,
        image: &Image,
    ) -> Option<(TextureData, SurfaceOrigin)> {
        if image.width() <= 0 || image.height() <= 0 {
            return None;
        }
        let _guard = owner.lock_queue();
        let _ = context.flush_image(image);
        let (backend, origin) = gpu::images::get_backend_texture_from_image(image, true)?;
        let raw_info = backend_textures::get_vk_image_info(&backend)?;
        let raw = raw_image_handle(*raw_info.image());
        if raw == 0
            || raw_info.format == vk::Format::UNDEFINED
            || raw_info.sample_count > 1
            || raw_info.level_count == 0
            || (raw_info.image_usage_flags & ash_vk::ImageUsageFlags::SAMPLED.as_raw()) == 0
        {
            return None;
        }
        let state = vk::mutable_texture_states::new_vulkan(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, owner.family);
        if !context.set_backend_texture_state(&backend, &state) {
            return None;
        }
        if !context.submit(SyncCpu::No) {
            return None;
        }
        // SAFETY: `SourceImageGuard` keeps the backing `VkImage` alive until the view fence signals.
        let mut info = unsafe {
            vk::ImageInfo::new(
                *raw_info.image(),
                vk::Alloc::default(),
                raw_info.tiling,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                raw_info.format,
                raw_info.level_count,
                owner.family,
                raw_info.ycbcr_conversion_info,
                raw_info.protected,
                raw_info.sharing_mode,
            )
        };
        info.image_usage_flags = raw_info.image_usage_flags;
        info.sample_count = raw_info.sample_count;
        Some((TextureData { info, raw, owner: owner.clone() }, origin))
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

#[derive(Default)]
struct RetireState {
    closed: bool,
    images: Vec<Image>,
}

struct Retire {
    state: Mutex<RetireState>,
    owner: native::Owner,
}

impl Retire {
    fn new(owner: native::Owner) -> Self {
        Self { state: Mutex::default(), owner }
    }

    // why: once the thread has ended, the last image destroys its context, which submits to and waits on the queue.
    fn release(&self, image: Image) {
        let _queue = native::draw_lock(&self.owner);
        drop(image);
    }

    fn push(&self, image: Image) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            drop(state);
            self.release(image);
        } else {
            state.images.push(image);
        }
    }

    fn drain(&self) {
        let images = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut state.images)
        };
        drop(images);
    }

    fn close_and_drain(&self) {
        let images = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            std::mem::take(&mut state.images)
        };
        drop(images);
    }

    #[cfg(all(test, target_os = "linux"))]
    fn len(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).images.len()
    }
}

pub(crate) struct SourceImageGuard {
    image: Option<Image>,
    owner_thread: std::thread::ThreadId,
    retire: Arc<Retire>,
}

impl Drop for SourceImageGuard {
    fn drop(&mut self) {
        if let Some(image) = self.image.take() {
            if std::thread::current().id() == self.owner_thread {
                self.retire.release(image);
            } else {
                self.retire.push(image);
            }
        }
    }
}

pub(crate) struct GpuImageHandoff {
    guard: Arc<SourceImageGuard>,
    unique_id: u32,
    size: (i32, i32),
    origin: SurfaceOrigin,
    color_type: ColorType,
    alpha_type: AlphaType,
    color_space: Option<ColorSpace>,
    texture: native::TextureData,
}

impl GpuImageHandoff {
    pub(crate) fn guard(&self) -> Arc<SourceImageGuard> {
        Arc::clone(&self.guard)
    }

    fn raw_handle(&self) -> u64 {
        self.texture.raw_handle()
    }

    fn backend_texture(&self) -> Option<BackendTexture> {
        self.texture.backend_texture(self.size)
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    pub(crate) fn owner(&self) -> &Arc<crate::vulkan::SharedVk> {
        self.texture.owner()
    }
}

struct BorrowedEntry {
    image: Image,
    last_used: u64,
}

#[cfg_attr(any(target_os = "macos", target_os = "ios"), derive(Default))]
pub(crate) struct BorrowedCache {
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    device: Arc<crate::vulkan::SharedVk>,
    entries: FxHashMap<(u32, u64), BorrowedEntry>,
    frame: u64,
}

impl BorrowedCache {
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    pub(crate) fn on(device: Arc<crate::vulkan::SharedVk>) -> Self {
        Self { device, entries: FxHashMap::default(), frame: 0 }
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }

    pub(crate) fn borrow(&mut self, context: &mut DirectContext, handoff: &GpuImageHandoff) -> Option<Image> {
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        if !Arc::ptr_eq(&self.device, handoff.owner()) {
            return None;
        }
        let key = (handoff.unique_id, handoff.raw_handle());
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.image.is_valid(Some(context.as_recorder())) {
                entry.last_used = self.frame;
                return Some(entry.image.clone());
            }
            self.entries.remove(&key);
        }
        let backend = handoff.backend_texture()?;
        let image = gpu::images::borrow_texture_from(
            context,
            &backend,
            handoff.origin,
            handoff.color_type,
            handoff.alpha_type,
            handoff.color_space.clone(),
        )?;
        self.entries.insert(key, BorrowedEntry { image: image.clone(), last_used: self.frame });
        Some(image)
    }

    pub(crate) fn prune(&mut self) {
        let current = self.frame;
        self.entries.retain(|_, entry| entry.last_used == current);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

struct Active {
    context: ManuallyDrop<DirectContext>,
    users: usize,
    retire: Arc<Retire>,
    _persistent_cache: Option<PersistentCacheHandle>,
    _owner: native::Owner,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.retire.close_and_drain();
        // why: Skia's context destructor submits to and waits on the queue, which Vulkan wants one thread at a time.
        let _queue = native::draw_lock(&self._owner);
        // SAFETY: `drop` runs once and nothing reads the context after it.
        unsafe { ManuallyDrop::drop(&mut self.context) };
    }
}

#[derive(Clone, Copy, Default)]
struct Waiting {
    users: usize,
    retry_at: Option<Instant>,
}

const REOPEN_PAUSE: Duration = Duration::from_millis(100);

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = RefCell::default();
    static WAITING: Cell<Waiting> = Cell::default();
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    static REFUSED_OPENS: Cell<usize> = const { Cell::new(0) };
}

fn open_active(users: usize) -> Option<Active> {
    #[cfg(all(test, target_os = "linux"))]
    if REFUSED_OPENS.get() > 0 {
        REFUSED_OPENS.set(REFUSED_OPENS.get() - 1);
        return None;
    }
    let (context, persistent_cache, owner) = native::open()?;
    Some(Active {
        context: ManuallyDrop::new(context),
        users,
        retire: Arc::new(Retire::new(owner.clone())),
        _persistent_cache: persistent_cache,
        _owner: owner,
    })
}

fn drop_lost(slot: &mut Option<Active>) {
    let Some(active) = slot.as_mut() else { return };
    if !native::lost(&active._owner) && !active.context.is_device_lost() {
        return;
    }
    native::mark_lost(&active._owner);
    let Some(mut old) = slot.take() else { return };
    {
        let _queue = native::draw_lock(&old._owner);
        old.context.release_resources_and_abandon();
    }
    WAITING.set(Waiting { users: old.users, retry_at: None });
}

// why: a driver that is still resetting refuses a new device for a moment.
fn reopen(slot: &mut Option<Active>) {
    let waiting = WAITING.get();
    if slot.is_some() || waiting.users == 0 || waiting.retry_at.is_some_and(|at| Instant::now() < at) {
        return;
    }
    *slot = open_active(waiting.users);
    WAITING.set(match slot {
        Some(_) => Waiting::default(),
        None => Waiting { retry_at: Some(Instant::now() + REOPEN_PAUSE), ..waiting },
    });
}

fn with_active<R>(f: impl FnOnce(&mut Option<Active>) -> R) -> R {
    ACTIVE.with_borrow_mut(|active| {
        drop_lost(active);
        reopen(active);
        f(active)
    })
}

pub(crate) fn locked<R>(f: impl FnOnce() -> R) -> R {
    let owner = with_active(|active| active.as_ref().map(|a| a._owner.clone()));
    let _guard = owner.as_ref().and_then(native::draw_lock);
    f()
}

pub fn activate() -> Option<Backend> {
    with_active(|active| {
        if active.is_none() {
            *active = Some(open_active(WAITING.get().users)?);
            WAITING.take();
        }
        active.as_mut()?.users += 1;
        Some(native::BACKEND)
    })
}

pub fn release() {
    ACTIVE.with_borrow_mut(|active| {
        let Some(active) = active else {
            let waiting = WAITING.get();
            WAITING.set(Waiting { users: waiting.users.saturating_sub(1), ..waiting });
            return;
        };
        active.retire.drain();
        active.users = active.users.saturating_sub(1);
        if active.users == 0 {
            let _guard = native::lock_owner(&active._owner);
            active.context.free_gpu_resources();
        }
    });
}

pub fn with_context<R>(f: impl FnOnce(&mut DirectContext) -> R) -> Option<R> {
    with_active(|active| {
        let active = active.as_mut().filter(|a| a.users > 0)?;
        active.retire.drain();
        let _guard = native::lock_owner(&active._owner);
        Some(f(&mut active.context))
    })
}

pub(crate) fn has_context() -> bool {
    ACTIVE.with_borrow(Option::is_some)
}

pub(crate) fn has_gpu_handoff() -> bool {
    with_active(|active| active.as_ref().is_some_and(|a| a.users > 0 && native::can_handoff(&a._owner)))
}

pub(crate) fn handoff_image(image: &Image) -> Option<GpuImageHandoff> {
    if !image.is_texture_backed() {
        return None;
    }
    with_active(|active| {
        let active = active.as_mut().filter(|a| a.users > 0 && native::can_handoff(&a._owner))?;
        active.retire.drain();
        if !image.is_valid(Some(active.context.as_recorder())) {
            return None;
        }
        let (texture, origin) = native::handoff(&mut active.context, &active._owner, image)?;
        let guard = Arc::new(SourceImageGuard {
            image: Some(image.clone()),
            owner_thread: std::thread::current().id(),
            retire: Arc::clone(&active.retire),
        });
        Some(GpuImageHandoff {
            guard,
            unique_id: image.unique_id(),
            size: (image.width(), image.height()),
            origin,
            color_type: image.color_type(),
            alpha_type: image.alpha_type(),
            color_space: image.color_space(),
            texture,
        })
    })
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn retired_len() -> usize {
    ACTIVE.with_borrow(|active| active.as_ref().map_or(0, |a| a.retire.len()))
}

pub(crate) fn check_async_work_completion() {
    with_active(|active| {
        if let Some(active) = active {
            active.retire.drain();
            let _guard = native::lock_owner(&active._owner);
            active.context.check_async_work_completion();
        }
    });
}

pub(crate) fn is_on_active_gpu(image: &Image) -> bool {
    image.is_texture_backed() && with_context(|context| image.is_valid(Some(context.as_recorder()))).unwrap_or(false)
}

pub fn raster(image: &Image) -> Option<Image> {
    #[cfg(test)]
    RASTER_CALLS.with(|c| c.set(c.get() + 1));
    if !image.is_texture_backed() {
        return Some(image.clone());
    }
    with_active(|active| {
        let Some(active) = active.as_mut() else {
            return image.make_raster_image(None, None);
        };
        active.retire.drain();
        let _guard = native::lock_owner(&active._owner);
        image.make_raster_image(Some(&mut *active.context), None)
    })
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

    #[cfg(target_os = "android")]
    struct HalLog;

    #[cfg(target_os = "android")]
    impl log::Log for HalLog {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target().starts_with("wgpu_hal")
        }

        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                eprintln!("{}", record.args());
            }
        }

        fn flush(&self) {}
    }

    fn wgpu_device() -> Result<(wgpu::Device, wgpu::Queue), String> {
        // why: wgpu says only in its debug log why it hides an adapter.
        #[cfg(target_os = "android")]
        if log::set_logger(&HalLog).is_ok() {
            log::set_max_level(log::LevelFilter::Debug);
        }
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if native::BACKEND == Backend::Metal { wgpu::Backends::METAL } else { wgpu::Backends::VULKAN };
        // why: wgpu hides drivers that report no conformance version, and x86_64 Android is the emulator's software Vulkan.
        if cfg!(all(target_os = "android", target_arch = "x86_64")) {
            desc.flags |= wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER;
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|error| error.to_string())?;
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            // SAFETY: wgpu's own adapter, only read.
            let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }.ok_or("not a Vulkan adapter")?;
            let instance = hal.shared_instance().raw_instance();
            // SAFETY: a device of this instance.
            if crate::vulkan::refused(&unsafe { instance.get_physical_device_properties(hal.raw_physical_device()) }) {
                return Err("its driver compiles no shader".into());
            }
        }
        let descriptor = wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
        pollster::block_on(adapter.request_device(&descriptor)).map_err(|error| error.to_string())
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
        #[cfg(all(target_os = "android", target_arch = "x86_64"))]
        {
            let sdk = std::process::Command::new("getprop").arg("ro.build.version.sdk").output().expect("getprop");
            let sdk: u32 = String::from_utf8_lossy(&sdk.stdout).trim().parse().expect("an API level");
            if sdk <= 30 {
                // why: libtest swallows eprintln! of a passing test, and a skip has to show in the CI log.
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("wgpu test skipped: the emulator's SwiftShader of API {sdk} dies under wgpu\n"),
                );
                return;
            }
        }
        let (device, queue) = match wgpu_device() {
            Ok(wgpu) => wgpu,
            Err(error) => {
                crate::no_gpu(&format!("no {} device: {error}", native::BACKEND.name()));
                return;
            }
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            // why: Skia's Vulkan borrow_texture_from rejects images without TRANSFER_SRC and COLOR_ATTACHMENT on Mesa 25.0.7 lvp.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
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

#[cfg(all(test, target_os = "linux"))]
mod handoff_tests {
    use std::sync::{Arc, mpsc};

    use ash::vk;
    use nsh_core::prelude::Instance;
    use skia_safe::{Color, Color4f, ImageInfo};

    use super::*;
    use crate::{
        canvas::{SkPictureRecorder, SkSurface},
        objects::{SkImage, SkImageFilter},
        scene::{Nodes, SkNode},
        value::Value,
        view,
        vulkan::{self, Vk},
    };

    struct SharedGuard(Vk);

    impl Drop for SharedGuard {
        fn drop(&mut self) {
            vulkan::clear_shared_if(&self.0);
        }
    }

    fn owner() -> Arc<vulkan::SharedVk> {
        ACTIVE.with_borrow(|a| Arc::clone(&a.as_ref().expect("a context")._owner))
    }

    fn on_js_thread(test: impl FnOnce() + Send + 'static) {
        let _shared = vulkan::shared_test();
        let Some(vk) = Vk::new(&[], &[]) else {
            crate::no_gpu("no Vulkan device");
            return;
        };
        drop(vk);
        std::thread::spawn(test).join().expect("the test thread");
    }

    fn red_surface() -> Instance<SkSurface> {
        let surface = Instance::new(SkSurface::make_offscreen(4, 4).unwrap());
        surface
            .with(|s| s.get_canvas())
            .draw(|c| {
                c.clear(Color::RED);
            })
            .unwrap();
        surface
    }

    fn red_gpu_image() -> Instance<SkImage> {
        let image = red_surface().with_mut(|s| s.make_image_snapshot(None, None)).unwrap();
        assert!(image.with(|i| i.0.is_texture_backed()));
        image
    }

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn first_pixel(surface: &SkSurface) -> [u8; 4] {
        surface.pixels().unwrap()[..4].try_into().unwrap()
    }

    #[test]
    fn a_gpu_image_drawn_off_the_gpu_is_read_back_first() {
        on_js_thread(|| {
            activate().unwrap();
            let red = red_gpu_image();
            let direct = SkSurface::make(4, 4).unwrap();
            red.with(|i| direct.get_canvas().draw_image(i, 0., 0., None)).unwrap();
            assert_eq!(first_pixel(&direct), RED, "drawImage onto a raster surface");

            let mut recorder = SkPictureRecorder::new();
            let recording = recorder.begin_recording(None);
            red.with(|i| recording.draw_image(i, 0., 0., None)).unwrap();
            let picture = recorder.finish_recording_as_picture().unwrap();
            let replayed = SkSurface::make(4, 4).unwrap();
            replayed
                .get_canvas()
                .draw(|c| {
                    c.draw_picture(&picture.0, None, None);
                })
                .unwrap();
            assert_eq!(first_pixel(&replayed), RED, "drawImage into a picture");

            let shader = red.with(|i| i.make_shader_options(0, 0, None, None, None)).unwrap();
            let filled = SkSurface::make(4, 4).unwrap();
            filled
                .get_canvas()
                .draw(|c| {
                    let mut paint = skia_safe::Paint::default();
                    paint.set_shader(shader.0.clone());
                    c.draw_paint(&paint);
                })
                .unwrap();
            assert_eq!(first_pixel(&filled), RED, "an image shader");

            let filter = red.with(|i| SkImageFilter::make_image(i, None, None, None, None)).unwrap();
            let filtered = SkSurface::make(4, 4).unwrap();
            filtered
                .get_canvas()
                .draw(|c| {
                    let mut paint = skia_safe::Paint::default();
                    paint.set_image_filter(filter.0.clone());
                    c.draw_paint(&paint);
                })
                .unwrap();
            assert_eq!(first_pixel(&filtered), RED, "an image filter");
            release();
        });
    }

    #[test]
    fn a_lost_device_gets_a_new_context() {
        on_js_thread(|| {
            activate().unwrap();
            let first = owner();
            first.mark_lost();
            let surface = red_surface();
            assert!(!Arc::ptr_eq(&first, &owner()), "the lost device is still in use");
            assert!(surface.with_mut(|s| s.make_image_snapshot(None, None)).unwrap().with(|i| i.0.is_texture_backed()));
            assert_eq!(surface.with(|s| s.pixels()).unwrap()[..4], RED);
            release();
        });
    }

    #[test]
    fn a_lost_device_stays_alive_for_what_was_made_on_it() {
        on_js_thread(|| {
            activate().unwrap();
            let kept = red_surface();
            let lost = Arc::downgrade(&owner());
            owner().mark_lost();
            let fresh = red_surface();
            assert!(lost.upgrade().is_some(), "the lost device was destroyed under a surface");
            drop(kept);
            assert_eq!(fresh.with(|s| s.pixels()).unwrap()[..4], RED);
            release();
        });
    }

    #[test]
    fn a_new_device_that_is_not_ready_is_asked_for_again() {
        on_js_thread(|| {
            activate().unwrap();
            activate().unwrap();
            activate().unwrap();
            owner().mark_lost();
            REFUSED_OPENS.set(1);
            assert!(with_context(|_| ()).is_none());
            release();
            std::thread::sleep(REOPEN_PAUSE);
            assert!(with_context(|_| ()).is_some(), "the users of the lost device were forgotten");
            release();
            assert!(with_context(|_| ()).is_some());
            release();
            assert!(with_context(|_| ()).is_none());
        });
    }

    #[test]
    fn an_image_of_another_device_is_not_borrowed() {
        on_js_thread(|| {
            activate().unwrap();
            let red = red_gpu_image();
            let handoff = red.with(|i| handoff_image(&i.0)).expect("a hand-off");
            let other = Vk::new(&[], &[]).expect("a second device");
            let (mut other_context, _other_cache) = other.shared().context_cached().expect("its context");
            assert!(BorrowedCache::on(other.shared()).borrow(&mut other_context, &handoff).is_none());
            let own = owner();
            let (mut own_context, _own_cache) = own.context_cached().expect("a context");
            assert!(BorrowedCache::on(Arc::clone(&own)).borrow(&mut own_context, &handoff).is_some());
            drop(handoff);
            release();
        });
    }

    fn while_another_thread_holds_the_queue(shared: Arc<vulkan::SharedVk>, act: impl FnOnce()) {
        let (locked_tx, locked_rx) = mpsc::channel();
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = released.clone();
        let render = std::thread::spawn(move || {
            let guard = shared.lock_queue();
            locked_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(guard);
        });
        locked_rx.recv().unwrap();
        act();
        assert!(released.load(std::sync::atomic::Ordering::SeqCst), "the queue was used while another thread held it");
        render.join().unwrap();
    }

    #[test]
    fn surface_pixels_waits_for_the_queue_lock() {
        on_js_thread(|| {
            activate().unwrap();
            let surface = red_surface();
            while_another_thread_holds_the_queue(owner(), || {
                assert_eq!(surface.with(|s| s.pixels()).unwrap()[..4], RED);
            });
            release();
        });
    }

    #[test]
    fn a_thread_that_ends_destroys_its_context_under_the_queue_lock() {
        on_js_thread(|| {
            let (shared_tx, shared_rx) = mpsc::channel();
            let (end_tx, end_rx) = mpsc::channel();
            let js = std::thread::spawn(move || {
                activate().unwrap();
                drop(red_surface());
                shared_tx.send(owner()).unwrap();
                end_rx.recv().unwrap();
            });
            while_another_thread_holds_the_queue(shared_rx.recv().unwrap(), move || {
                end_tx.send(()).unwrap();
                js.join().expect("the thread ends");
            });
        });
    }

    #[test]
    fn an_image_that_outlives_its_thread_is_dropped_under_the_queue_lock() {
        on_js_thread(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                activate().unwrap();
                let handoff = red_gpu_image().with(|i| handoff_image(&i.0)).expect("a hand-off");
                tx.send((owner(), handoff)).unwrap();
            })
            .join()
            .expect("the thread ends");
            let (shared, handoff) = rx.recv().unwrap();
            while_another_thread_holds_the_queue(shared, move || drop(handoff));
        });
    }

    #[test]
    fn a_thread_that_read_a_frame_back_destroys_that_context_under_the_queue_lock() {
        on_js_thread(|| {
            activate().unwrap();
            let node = SkNode::new("Image".into()).unwrap();
            node.set("image".into(), Value::Image(red_gpu_image())).unwrap();
            for (key, value) in [("x", 0.), ("y", 0.), ("width", 4.), ("height", 4.)] {
                node.set(key.into(), Value::Number(value)).unwrap();
            }
            let root = SkNode::new("Group".into()).unwrap();
            root.set_children(Nodes(vec![node.rc()]));
            let id = u32::MAX - 31;
            root.present(id, 4., 4.).unwrap();
            let frame = view::frame(id).expect("a frame");
            assert!(frame.gpu.is_some(), "the frame hands the image off");
            let (read_tx, read_rx) = mpsc::channel();
            let (end_tx, end_rx) = mpsc::channel();
            let reader = std::thread::spawn(move || {
                view::gl_picture(&frame, (4, 4), 1.0);
                read_tx.send(()).unwrap();
                end_rx.recv().unwrap();
            });
            read_rx.recv().unwrap();
            while_another_thread_holds_the_queue(owner(), move || {
                end_tx.send(()).unwrap();
                reader.join().expect("the reader ends");
            });
            view::SkiaHost::release(id);
            release();
        });
    }

    #[test]
    fn the_context_device_is_the_one_views_use() {
        on_js_thread(|| {
            activate().unwrap();
            let shared = vulkan::shared().expect("the context's device is registered for views");
            assert!(Arc::ptr_eq(&shared, &owner()));
            assert!(has_gpu_handoff());
            release();
        });
    }

    #[test]
    fn a_frame_with_gpu_images_is_still_drawn_on_the_gl_fallback() {
        on_js_thread(|| {
            let vk = Vk::new(&[], &[]).unwrap();
            vulkan::register_shared(&vk);
            activate().unwrap();
            let red = red_gpu_image();
            let node = SkNode::new("Image".into()).unwrap();
            node.set("image".into(), Value::Image(red)).unwrap();
            for (key, value) in [("x", 0.), ("y", 0.), ("width", 4.), ("height", 4.)] {
                node.set(key.into(), Value::Number(value)).unwrap();
            }
            let root = SkNode::new("Group".into()).unwrap();
            root.set_children(Nodes(vec![node.rc()]));
            let id = u32::MAX - 30;
            root.present(id, 4., 4.).unwrap();
            let frame = view::frame(id).expect("a frame");
            assert!(frame.gpu.is_some(), "the frame hands the image off");
            let picture = view::gl_picture(&frame, (4, 4), 1.0);
            let drawn = SkSurface::make(4, 4).unwrap();
            drawn
                .get_canvas()
                .draw(|c| {
                    c.draw_picture(&picture, None, None);
                })
                .unwrap();
            assert_eq!(first_pixel(&drawn), RED);
            let (_, _, bytes) = view::pixels(&Default::default(), id, 4., 4., 1.).expect("the in-memory view");
            assert_eq!(bytes[..4], RED, "the in-memory view");
            view::SkiaHost::release(id);
            release();
        });
    }

    fn read_target(context: &mut DirectContext, surface: &mut skia_safe::Surface) -> Vec<u8> {
        let info = ImageInfo::new((4, 4), ColorType::RGBA8888, AlphaType::Unpremul, None);
        let mut out = vec![0u8; 4 * 4 * 4];
        assert!(surface.read_pixels(&info, &mut out, 16, (0, 0)));
        context.flush_and_submit().expect("flush and submit");
        out
    }

    fn make_rect(x: f64, y: f64, w: f64, h: f64, color: &str) -> SkNode {
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("x".into(), Value::Number(x)).unwrap();
        rect.set("y".into(), Value::Number(y)).unwrap();
        rect.set("width".into(), Value::Number(w)).unwrap();
        rect.set("height".into(), Value::Number(h)).unwrap();
        rect.set("color".into(), Value::Text(color.into())).unwrap();
        rect
    }

    fn value_rect(x: f64, y: f64, w: f64, h: f64) -> Value {
        Value::Fields(Box::new([
            ("x".into(), Value::Number(x)),
            ("y".into(), Value::Number(y)),
            ("width".into(), Value::Number(w)),
            ("height".into(), Value::Number(h)),
        ]))
    }

    fn value_xform(scos: f64, ssin: f64, tx: f64, ty: f64) -> Value {
        Value::Fields(Box::new([
            ("scos".into(), Value::Number(scos)),
            ("ssin".into(), Value::Number(ssin)),
            ("tx".into(), Value::Number(tx)),
            ("ty".into(), Value::Number(ty)),
        ]))
    }

    #[test]
    fn vulkan_shared_context_hands_off_gpu_images_without_raster_and_keeps_guards_until_fence() {
        let _shared = vulkan::shared_test();
        let Some(vk) = Vk::new(&[], &[]) else {
            crate::no_gpu("no Vulkan device");
            return;
        };
        vulkan::register_shared(&vk);
        let shared = vk.shared();
        let _shared_guard = SharedGuard(vk);

        let (to_view_tx, to_view_rx) = mpsc::channel();
        let (to_js_tx, to_js_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        let js_thread = std::thread::spawn(move || {
            assert_eq!(activate(), Some(Backend::Vulkan));
            assert!(has_gpu_handoff());

            let surface = SkSurface::make_offscreen(4, 4).unwrap();
            surface
                .get_canvas()
                .draw(|c| {
                    c.clear(Color::RED);
                })
                .unwrap();
            let red = surface.make_image_snapshot(None, None).unwrap();
            let red_id = red.with(|i| i.0.unique_id());
            assert!(red.with(|i| i.0.is_texture_backed()));

            let image_node = SkNode::new("Image".into()).unwrap();
            image_node.set("image".into(), Value::Image(red.clone())).unwrap();
            image_node.set("x".into(), Value::Number(0.)).unwrap();
            image_node.set("y".into(), Value::Number(0.)).unwrap();
            image_node.set("width".into(), Value::Number(4.)).unwrap();
            image_node.set("height".into(), Value::Number(4.)).unwrap();
            let image_root = SkNode::new("Group".into()).unwrap();
            image_root.set_children(Nodes(vec![image_node.rc()]));

            let gpu_group = SkNode::new("Group".into()).unwrap();
            gpu_group.set_children(Nodes(vec![
                image_node.rc(),
                make_rect(0., 0., 1., 1., "red").rc(),
                make_rect(1., 0., 1., 1., "red").rc(),
                make_rect(2., 0., 1., 1., "red").rc(),
            ]));
            let static_group = SkNode::new("Group".into()).unwrap();
            static_group.set_children(Nodes((0..4).map(|i| make_rect(i as f64, 0., 1., 1., "red").rc()).collect()));
            let cache_root = SkNode::new("Group".into()).unwrap();
            cache_root.set_children(Nodes(vec![gpu_group.rc(), static_group.rc()]));
            for _ in 0..4 {
                assert_eq!(cache_root.present(u32::MAX - 20, 4., 4.), Ok(None));
            }
            assert!(!gpu_group.has_subtree_picture());
            assert!(static_group.has_subtree_picture());

            let shader_node = SkNode::new("ImageShader".into()).unwrap();
            shader_node.set("image".into(), Value::Image(red.clone())).unwrap();
            let shader_rect = SkNode::new("Rect".into()).unwrap();
            shader_rect.set("width".into(), Value::Number(4.)).unwrap();
            shader_rect.set("height".into(), Value::Number(4.)).unwrap();
            shader_rect.set_children(Nodes(vec![shader_node.rc()]));
            let shader_root = SkNode::new("Group".into()).unwrap();
            shader_root.set_children(Nodes(vec![shader_rect.rc()]));

            let atlas_node = SkNode::new("Atlas".into()).unwrap();
            atlas_node.set("image".into(), Value::Image(red.clone())).unwrap();
            atlas_node.set("sprites".into(), Value::List(Box::new([value_rect(0., 0., 4., 4.)]))).unwrap();
            atlas_node.set("transforms".into(), Value::List(Box::new([value_xform(1., 0., 0., 0.)]))).unwrap();
            let atlas_root = SkNode::new("Group".into()).unwrap();
            atlas_root.set_children(Nodes(vec![atlas_node.rc()]));

            let id = u32::MAX - 21;
            reset_raster_calls();
            assert_eq!(image_root.present(id, 4., 4.), Ok(None));
            assert_eq!(raster_calls(), 0);
            let image_frame = view::frame(id).expect("image frame");
            let image_guards: Vec<_> = image_frame
                .gpu
                .as_ref()
                .expect("gpu image frame")
                .guards()
                .into_iter()
                .map(|g| Arc::downgrade(&g))
                .collect();
            assert_eq!(image_guards.len(), 1);

            reset_raster_calls();
            assert_eq!(shader_root.present(id, 4., 4.), Ok(None));
            assert_eq!(raster_calls(), 0);
            let shader_frame = view::frame(id).expect("shader frame");
            assert!(shader_frame.gpu.is_some());

            reset_raster_calls();
            assert_eq!(atlas_root.present(id, 4., 4.), Ok(None));
            assert_eq!(raster_calls(), 0);
            let atlas_frame = view::frame(id).expect("atlas frame");
            assert!(atlas_frame.gpu.is_some());

            let blue_surface = SkSurface::make_offscreen(4, 4).unwrap();
            blue_surface
                .get_canvas()
                .draw(|c| {
                    c.clear(Color::BLUE);
                })
                .unwrap();
            let output = Instance::new(SkImage(red.with(|i| i.0.clone())));
            blue_surface.make_image_snapshot(None, Some(output.clone())).unwrap();
            assert_ne!(output.with(|i| i.0.unique_id()), red_id);
            image_node.set("image".into(), Value::Image(output)).unwrap();
            reset_raster_calls();
            assert_eq!(image_root.present(id, 4., 4.), Ok(None));
            assert_eq!(raster_calls(), 0);
            let blue_frame = view::frame(id).expect("updated output frame");
            assert!(blue_frame.gpu.is_some());

            drop(surface);
            drop(blue_surface);
            drop(red);
            release();
            to_view_tx.send(vec![image_frame, shader_frame, atlas_frame, blue_frame]).unwrap();

            assert!(image_guards.iter().all(|w| w.upgrade().is_some()));
            to_js_rx.recv().unwrap();
            assert!(retired_len() >= 1);
            check_async_work_completion();
            assert_eq!(retired_len(), 0);
            assert!(image_guards.iter().all(|w| w.upgrade().is_none()));

            let fallback_surface = SkSurface::make(4, 4).unwrap();
            fallback_surface
                .get_canvas()
                .draw(|c| {
                    c.clear(Color::RED);
                })
                .unwrap();
            let fallback_img = fallback_surface.make_image_snapshot(None, None).unwrap();
            let gpu_img = Instance::new(SkImage(fallback_img.with(|i| i.0.clone())));
            activate();
            let gpu_img = Instance::new(gpu_img.with(|i| i.make_texture_image()));
            assert!(gpu_img.with(|i| i.0.is_texture_backed()));
            image_node.set("image".into(), Value::Image(gpu_img)).unwrap();
            done_rx.recv().unwrap();
            assert!(!has_gpu_handoff());
            reset_raster_calls();
            assert_eq!(image_root.present(id, 4., 4.), Ok(None));
            assert!(raster_calls() > 0);
            let fallback_frame = view::frame(id).expect("fallback frame");
            assert!(fallback_frame.gpu.is_none());
            to_view_tx.send(vec![fallback_frame]).unwrap();
            to_js_rx.recv().unwrap();
            release();
            view::SkiaHost::release(id);
            view::SkiaHost::release(u32::MAX - 20);
        });

        let mut frames = to_view_rx.recv().unwrap();
        let blue_frame = frames.pop().unwrap();
        let atlas_frame = frames.pop().unwrap();
        let shader_frame = frames.pop().unwrap();
        let image_frame = frames.pop().unwrap();
        let (mut view_ctx, _view_cache) = shared.context_cached().expect("view context");
        let mut borrowed = BorrowedCache::on(Arc::clone(&shared));
        let info = ImageInfo::new((4, 4), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut target = gpu::surfaces::render_target(
            &mut view_ctx,
            gpu::Budgeted::Yes,
            &info,
            None,
            SurfaceOrigin::TopLeft,
            None,
            false,
            None,
        )
        .expect("view surface");
        // SAFETY: plain fence created on the live shared Vulkan device.
        let fence = unsafe { shared.device.create_fence(&vk::FenceCreateInfo::default(), None).unwrap() };
        let expected_red = [255, 0, 0, 255].repeat(16);
        let expected_blue = [0, 0, 255, 255].repeat(16);

        for frame in [&image_frame, &shader_frame, &atlas_frame] {
            let gpu_frame = frame.gpu.as_ref().unwrap();
            let held = gpu_frame.guards();
            let canvas = target.canvas();
            canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
            view::replay_gpu_frame(&mut view_ctx, &mut borrowed, canvas, gpu_frame);
            {
                let _queue_lock = shared.lock_queue();
                view_ctx.flush_and_submit_surface(&mut target, None).unwrap();
                // SAFETY: empty batch signals `fence` after the queued draw completes.
                unsafe {
                    shared.device.reset_fences(&[fence]).unwrap();
                    shared.device.queue_submit(shared.queue, &[vk::SubmitInfo::default()], fence).unwrap();
                }
            }
            // SAFETY: waits for the submitted draw before dropping `held`.
            unsafe { shared.device.wait_for_fences(&[fence], true, u64::MAX).unwrap() };
            assert_eq!(read_target(&mut view_ctx, &mut target), expected_red);
            drop(held);
        }

        let gpu_frame = blue_frame.gpu.as_ref().unwrap();
        let held = gpu_frame.guards();
        let canvas = target.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        view::replay_gpu_frame(&mut view_ctx, &mut borrowed, canvas, gpu_frame);
        view_ctx.flush_submit_and_sync_cpu().unwrap();
        assert_eq!(read_target(&mut view_ctx, &mut target), expected_blue);
        drop(held);
        drop(image_frame);
        drop(shader_frame);
        drop(atlas_frame);
        drop(blue_frame);
        to_js_tx.send(()).unwrap();

        vulkan::clear_shared_if(&_shared_guard.0);
        done_tx.send(()).unwrap();

        let fallback_frame = to_view_rx.recv().unwrap().pop().unwrap();
        borrowed.clear();
        let canvas = target.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        canvas.draw_picture(&fallback_frame.picture, None, None);
        view_ctx.flush_submit_and_sync_cpu().unwrap();
        assert_eq!(read_target(&mut view_ctx, &mut target), expected_red);
        to_js_tx.send(()).unwrap();

        borrowed.clear();
        // SAFETY: all GPU work referencing `fence` completed before destruction.
        unsafe { shared.device.destroy_fence(fence, None) };
        drop(target);
        {
            let _queue_lock = shared.lock_queue();
            drop(view_ctx);
        }
        js_thread.join().unwrap();
    }
}

#[cfg(all(test, any(target_os = "android", windows)))]
mod view_device_tests {
    use ash::khr;

    use super::*;

    #[test]
    fn the_device_made_for_js_has_what_views_need() {
        #[cfg(target_os = "android")]
        let (for_views, surface) = (crate::view::android::device(), khr::android_surface::NAME);
        #[cfg(windows)]
        let (for_views, surface) = (crate::view::windows::device(), khr::win32_surface::NAME);
        if for_views.is_none() {
            crate::no_gpu("no Vulkan device that can present");
            return;
        }
        let shared = native::registered().expect("a device");
        assert!(shared.has_extensions(&[khr::surface::NAME, surface], &[khr::swapchain::NAME]));
    }
}
