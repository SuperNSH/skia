use std::{
    ffi::CStr,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use ash::{
    ext, khr,
    prelude::VkResult,
    vk::{self, Handle},
};
use nsh_platform_linux::gtk4::{self as gtk, gdk, glib, prelude::*};
use rustc_hash::{FxHashMap, FxHashSet};
use skia_safe::{
    Color4f, ColorType, Surface,
    gpu::{
        self, DirectContext, FlushInfo, PurgeResourceOptions, SurfaceOrigin, SyncCpu, backend_render_targets,
        ganesh::context_options::PersistentCacheHandle, vk as sk,
    },
};

use super::queue::Queue;
use crate::{
    interop::{BorrowedCache, SourceImageGuard},
    shader_cache,
    vulkan::Vk,
};

pub(crate) const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
pub(crate) const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub(crate) const DRM_FORMAT_MOD_LINEAR: u64 = 0;
pub(crate) const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

const MAX_PLANES: usize = 4;
const MAX_SLOTS: usize = 3;
const RESOURCE_CACHE_LIMIT: usize = 64 * 1024 * 1024;
const MIN_GTK_MAJOR: u32 = 4;
const MIN_GTK_MINOR: u32 = 14;

const REQUIRED_DEVICE_EXTENSIONS: [&CStr; 2] = [khr::external_memory_fd::NAME, ext::external_memory_dma_buf::NAME];
const OPTIONAL_DEVICE_EXTENSIONS: [&CStr; 2] = [ext::image_drm_format_modifier::NAME, ext::queue_family_foreign::NAME];
pub(crate) const VIEW_DEVICE_EXTENSIONS: [&CStr; 4] = [
    REQUIRED_DEVICE_EXTENSIONS[0],
    REQUIRED_DEVICE_EXTENSIONS[1],
    OPTIONAL_DEVICE_EXTENSIONS[0],
    OPTIONAL_DEVICE_EXTENSIONS[1],
];

const MEMORY_PLANE_ASPECTS: [vk::ImageAspectFlags; MAX_PLANES] = [
    vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
    vk::ImageAspectFlags::MEMORY_PLANE_1_EXT,
    vk::ImageAspectFlags::MEMORY_PLANE_2_EXT,
    vk::ImageAspectFlags::MEMORY_PLANE_3_EXT,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FormatSpec {
    pub(crate) fourcc: u32,
    pub(crate) vk_format: vk::Format,
    pub(crate) sk_format: sk::Format,
    pub(crate) color_type: ColorType,
}

const FORMAT_SPECS: [FormatSpec; 2] = [
    FormatSpec {
        fourcc: DRM_FORMAT_ABGR8888,
        vk_format: vk::Format::R8G8B8A8_UNORM,
        sk_format: sk::Format::R8G8B8A8_UNORM,
        color_type: ColorType::RGBA8888,
    },
    FormatSpec {
        fourcc: DRM_FORMAT_ARGB8888,
        vk_format: vk::Format::B8G8R8A8_UNORM,
        sk_format: sk::Format::B8G8R8A8_UNORM,
        color_type: ColorType::BGRA8888,
    },
];

fn image_usage() -> vk::ImageUsageFlags {
    vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST
}

fn required_format_features() -> vk::FormatFeatureFlags {
    vk::FormatFeatureFlags::COLOR_ATTACHMENT
        | vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND
        | vk::FormatFeatureFlags::TRANSFER_SRC
        | vk::FormatFeatureFlags::TRANSFER_DST
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VulkanModifier {
    pub(crate) modifier: u64,
    pub(crate) plane_count: u32,
    pub(crate) tiling_features: vk::FormatFeatureFlags,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FormatSupport {
    pub(crate) has_drm_format_modifier_ext: bool,
    pub(crate) drm_modifiers: Vec<VulkanModifier>,
    pub(crate) linear_features: vk::FormatFeatureFlags,
    pub(crate) linear_exportable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TilingChoice {
    DrmModifier { modifiers: Vec<u64> },
    Linear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChosenFormat {
    pub(crate) spec: FormatSpec,
    pub(crate) tiling: TilingChoice,
    pub(crate) modifier_plane_counts: Vec<(u64, u32)>,
}

pub(crate) fn can_try_dmabuf(
    gtk_major: u32,
    gtk_minor: u32,
    has_ext_memory_fd: bool,
    has_ext_memory_dma_buf: bool,
    display_formats: &[(u32, u64)],
) -> bool {
    (gtk_major > MIN_GTK_MAJOR || (gtk_major == MIN_GTK_MAJOR && gtk_minor >= MIN_GTK_MINOR))
        && has_ext_memory_fd
        && has_ext_memory_dma_buf
        && display_formats.iter().any(|(fourcc, modifier)| {
            *modifier != DRM_FORMAT_MOD_INVALID && FORMAT_SPECS.iter().any(|spec| spec.fourcc == *fourcc)
        })
}

pub(crate) fn negotiate_format(
    display_formats: &[(u32, u64)],
    mut vulkan_support: impl FnMut(FormatSpec) -> FormatSupport,
    mut is_modifier_exportable: impl FnMut(FormatSpec, u64) -> bool,
) -> Option<ChosenFormat> {
    let required = required_format_features();
    let mut cached = Vec::with_capacity(FORMAT_SPECS.len());
    for spec in FORMAT_SPECS {
        let offered: Vec<u64> = display_formats
            .iter()
            .filter_map(|&(fourcc, modifier)| {
                (fourcc == spec.fourcc && modifier != DRM_FORMAT_MOD_INVALID).then_some(modifier)
            })
            .collect();
        if offered.is_empty() {
            continue;
        }
        let support = vulkan_support(spec);
        cached.push((spec, offered, support));
    }

    for (spec, offered, support) in &cached {
        if !support.has_drm_format_modifier_ext {
            continue;
        }
        let mut modifiers = Vec::new();
        let mut plane_counts = Vec::new();
        for &modifier in offered {
            if modifier == DRM_FORMAT_MOD_LINEAR || modifiers.contains(&modifier) {
                continue;
            }
            let Some(vk_mod) = support.drm_modifiers.iter().find(|entry| entry.modifier == modifier) else {
                continue;
            };
            if !(1..=MAX_PLANES as u32).contains(&vk_mod.plane_count)
                || !vk_mod.tiling_features.contains(required)
                || !is_modifier_exportable(*spec, modifier)
            {
                continue;
            }
            modifiers.push(modifier);
            plane_counts.push((modifier, vk_mod.plane_count));
        }
        if !modifiers.is_empty() {
            return Some(ChosenFormat {
                spec: *spec,
                tiling: TilingChoice::DrmModifier { modifiers },
                modifier_plane_counts: plane_counts,
            });
        }
    }

    for (spec, offered, support) in &cached {
        if !offered.contains(&DRM_FORMAT_MOD_LINEAR) {
            continue;
        }
        if support.has_drm_format_modifier_ext
            && let Some(vk_mod) = support.drm_modifiers.iter().find(|entry| entry.modifier == DRM_FORMAT_MOD_LINEAR)
            && (1..=MAX_PLANES as u32).contains(&vk_mod.plane_count)
            && vk_mod.tiling_features.contains(required)
            && is_modifier_exportable(*spec, DRM_FORMAT_MOD_LINEAR)
        {
            return Some(ChosenFormat {
                spec: *spec,
                tiling: TilingChoice::DrmModifier { modifiers: vec![DRM_FORMAT_MOD_LINEAR] },
                modifier_plane_counts: vec![(DRM_FORMAT_MOD_LINEAR, vk_mod.plane_count)],
            });
        }
        if support.linear_exportable && support.linear_features.contains(required) {
            return Some(ChosenFormat { spec: *spec, tiling: TilingChoice::Linear, modifier_plane_counts: Vec::new() });
        }
    }

    None
}

fn external_queue_family(has_queue_family_foreign: bool) -> u32 {
    if has_queue_family_foreign { vk::QUEUE_FAMILY_FOREIGN_EXT } else { vk::QUEUE_FAMILY_EXTERNAL }
}

fn pick_memory_type(type_bits: u32, types: &[vk::MemoryType]) -> Option<u32> {
    let matches = |i: usize| 1u32.checked_shl(i as u32).is_some_and(|bit| (type_bits & bit) != 0);
    types
        .iter()
        .enumerate()
        .find(|(i, ty)| matches(*i) && ty.property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
        .or_else(|| types.iter().enumerate().find(|(i, _)| matches(*i)))
        .map(|(i, _)| i as u32)
}

fn plane_aspect_mask(is_modifier: bool, index: usize) -> Option<vk::ImageAspectFlags> {
    if is_modifier {
        MEMORY_PLANE_ASPECTS.get(index).copied()
    } else if index == 0 {
        Some(vk::ImageAspectFlags::COLOR)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlaneLayout {
    pub(crate) offset: u32,
    pub(crate) stride: u32,
}

fn convert_plane_layout(offset: vk::DeviceSize, row_pitch: vk::DeviceSize) -> Option<PlaneLayout> {
    Some(PlaneLayout { offset: u32::try_from(offset).ok()?, stride: u32::try_from(row_pitch).ok()? })
}

pub(crate) fn is_current_generation(frame_gen: u64, latest_gen: &AtomicU64) -> bool {
    frame_gen != 0 && latest_gen.load(Ordering::Acquire) == frame_gen
}

#[derive(Clone)]
pub(crate) struct Target {
    pub(crate) size: (u32, u32),
    pub(crate) scale: f32,
    pub(crate) generation: u64,
    pub(crate) latest_generation: Arc<AtomicU64>,
}

struct Probed {
    vk: Vk,
    chosen: ChosenFormat,
}

static PROBED: Mutex<Option<Probed>> = Mutex::new(None);
static WORK: OnceLock<Queue<Target>> = OnceLock::new();

fn work() -> &'static Queue<Target> {
    WORK.get_or_init(|| {
        std::thread::Builder::new().name("nsh-skia".into()).spawn(render_loop).expect("a thread");
        Queue::default()
    })
}

pub(crate) fn probe(display: &gdk::Display) -> bool {
    let major = gtk::major_version();
    let minor = gtk::minor_version();
    if major < MIN_GTK_MAJOR || (major == MIN_GTK_MAJOR && minor < MIN_GTK_MINOR) {
        return false;
    }
    let dmabuf_formats = display.dmabuf_formats();
    let mut display_formats = Vec::with_capacity(dmabuf_formats.n_formats());
    for i in 0..dmabuf_formats.n_formats() {
        let (fourcc, modifier) = dmabuf_formats.format(i);
        if modifier != DRM_FORMAT_MOD_INVALID {
            display_formats.push((fourcc, modifier));
        }
    }
    if !can_try_dmabuf(major, minor, true, true, &display_formats) {
        return false;
    }
    let choose = |instance: &ash::Instance, physical: vk::PhysicalDevice| {
        // SAFETY: a physical device of this live instance.
        let props = unsafe { instance.get_physical_device_properties(physical) };
        if props.api_version < vk::API_VERSION_1_1 {
            return None;
        }
        // SAFETY: a physical device of this live instance.
        let has_drm_modifier_ext =
            unsafe { instance.enumerate_device_extension_properties(physical) }.is_ok_and(|offered| {
                offered.iter().any(|ext| ext.extension_name_as_c_str() == Ok(ext::image_drm_format_modifier::NAME))
            });
        negotiate_format(
            &display_formats,
            |spec| query_format_support(instance, physical, spec, has_drm_modifier_ext),
            |spec, modifier| query_modifier_exportable(instance, physical, spec.vk_format, modifier),
        )
    };
    // why: getNativeDevice may have made the device first, and GPU images only hand off on one device.
    let reused = crate::vulkan::shared()
        .filter(|s| s.has_extensions(&[], &REQUIRED_DEVICE_EXTENSIONS))
        .and_then(|s| choose(&s.instance, s.physical).map(|chosen| (Vk::from_shared(s), chosen)));
    let made = reused.or_else(|| {
        let picked: Mutex<FxHashMap<(u64, u32), ChosenFormat>> = Mutex::new(FxHashMap::default());
        let vk = Vk::new_with_optional(
            &[],
            &REQUIRED_DEVICE_EXTENSIONS,
            &OPTIONAL_DEVICE_EXTENSIONS,
            |_entry, instance, physical, family| {
                choose(instance, physical)
                    .map(|chosen| {
                        picked.lock().unwrap_or_else(|e| e.into_inner()).insert((physical.as_raw(), family), chosen);
                    })
                    .is_some()
            },
        )?;
        let chosen = picked.lock().unwrap_or_else(|e| e.into_inner()).remove(&(vk.physical.as_raw(), vk.family))?;
        Some((vk, chosen))
    });
    let Some((vk, chosen)) = made else {
        log::info!("nsh-skia: DMA-BUF unavailable, using GLArea");
        return false;
    };
    let vk = crate::vulkan::register_view(vk, |_| false);
    *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Probed { vk, chosen });
    true
}

fn query_format_support(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    spec: FormatSpec,
    has_drm_format_modifier_ext: bool,
) -> FormatSupport {
    let mut format_props = vk::FormatProperties2::default();
    // SAFETY: plain Vulkan 1.1 query on a live instance and physical device.
    unsafe { instance.get_physical_device_format_properties2(physical, spec.vk_format, &mut format_props) };
    let drm_modifiers =
        if has_drm_format_modifier_ext { query_drm_modifiers(instance, physical, spec.vk_format) } else { Vec::new() };
    let linear_exportable = query_linear_exportable(instance, physical, spec.vk_format);
    FormatSupport {
        has_drm_format_modifier_ext,
        drm_modifiers,
        linear_features: format_props.format_properties.linear_tiling_features,
        linear_exportable,
    }
}

fn query_drm_modifiers(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
) -> Vec<VulkanModifier> {
    let count = {
        let mut count_list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut props = vk::FormatProperties2::default().push_next(&mut count_list);
        // SAFETY: plain Vulkan 1.1 query with `count_list` chained for the duration of the call.
        unsafe { instance.get_physical_device_format_properties2(physical, format, &mut props) };
        count_list.drm_format_modifier_count as usize
    };
    if count == 0 {
        return Vec::new();
    }
    let mut entries = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
    let written = {
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut entries);
        let mut props = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: `entries` and `list` remain valid for the duration of the call.
        unsafe { instance.get_physical_device_format_properties2(physical, format, &mut props) };
        list.drm_format_modifier_count as usize
    };
    let written = written.min(entries.len());
    entries[..written]
        .iter()
        .map(|entry| VulkanModifier {
            modifier: entry.drm_format_modifier,
            plane_count: entry.drm_format_modifier_plane_count,
            tiling_features: entry.drm_format_modifier_tiling_features,
        })
        .collect()
}

fn query_linear_exportable(instance: &ash::Instance, physical: vk::PhysicalDevice, format: vk::Format) -> bool {
    let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::LINEAR)
        .usage(image_usage())
        .push_next(&mut external_info);
    let mut external_props = vk::ExternalImageFormatProperties::default();
    let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
    // SAFETY: `external_info` and `external_props` outlive the query.
    let ok = unsafe { instance.get_physical_device_image_format_properties2(physical, &info, &mut props) }.is_ok();
    let extent = props.image_format_properties.max_extent;
    ok && extent.width > 0
        && extent.height > 0
        && external_props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
}

fn query_modifier_exportable(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    modifier: u64,
) -> bool {
    let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(image_usage())
        .push_next(&mut external_info)
        .push_next(&mut modifier_info);
    let mut external_props = vk::ExternalImageFormatProperties::default();
    let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
    // SAFETY: `external_info`, `modifier_info`, and `external_props` outlive the query.
    let ok = unsafe { instance.get_physical_device_image_format_properties2(physical, &info, &mut props) }.is_ok();
    let extent = props.image_format_properties.max_extent;
    ok && extent.width > 0
        && extent.height > 0
        && external_props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
}

pub(crate) fn show(id: u32, size: (u32, u32), scale: f32, generation: u64, latest_generation: Arc<AtomicU64>) {
    if id == 0 || size.0 == 0 || size.1 == 0 {
        forget(id);
        return;
    }
    work().show(id, Target { size, scale, generation, latest_generation });
}

pub(crate) fn redraw(id: u32) {
    if let Some(work) = WORK.get() {
        work.redraw(id);
    }
}

pub(crate) fn forget(id: u32) {
    if id != 0
        && let Some(work) = WORK.get()
    {
        work.forget(id);
    }
}

#[derive(Default)]
struct InboxState {
    released: Vec<(u32, u64)>,
    waiting: FxHashSet<u32>,
}

#[derive(Clone)]
struct SlotInbox {
    inner: Arc<Mutex<InboxState>>,
    wake: fn(u32),
}

impl SlotInbox {
    fn new(wake: fn(u32)) -> Self {
        Self { inner: Arc::new(Mutex::new(InboxState::default())), wake }
    }

    fn release(&self, canvas_id: u32, slot_id: u64) {
        let should_wake = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.released.push((canvas_id, slot_id));
            state.waiting.remove(&canvas_id)
        };
        if should_wake {
            (self.wake)(canvas_id);
        }
    }

    fn drain(&self) -> Vec<(u32, u64)> {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut state.released)
    }

    fn clear_waiting(&self, canvas_id: u32) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.waiting.remove(&canvas_id);
    }

    fn mark_waiting_if_no_release(&self, canvas_id: u32) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if state.released.iter().any(|&(owner, _)| owner == canvas_id) {
            return false;
        }
        state.waiting.insert(canvas_id);
        true
    }
}

struct ReleaseOnce<T> {
    inner: Mutex<Option<T>>,
}

impl<T> ReleaseOnce<T> {
    fn new(value: T) -> Arc<Self> {
        Arc::new(Self { inner: Mutex::new(Some(value)) })
    }

    fn release(&self) {
        let value = self.inner.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(value);
    }
}

struct SlotLease {
    slot_id: u64,
    canvas_id: u32,
    fd: Option<OwnedFd>,
    inbox: SlotInbox,
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.fd.take();
        self.inbox.release(self.canvas_id, self.slot_id);
    }
}

pub(crate) struct FrameReady {
    pub(crate) id: u32,
    pub(crate) generation: u64,
    size: (u32, u32),
    fourcc: u32,
    modifier: u64,
    planes: Vec<PlaneLayout>,
    lease: SlotLease,
}

pub(crate) fn build_texture(display: &gdk::Display, frame: FrameReady) -> Result<gdk::Texture, glib::Error> {
    let FrameReady { size, fourcc, modifier, planes, lease, .. } = frame;
    let Some(fd) = lease.fd.as_ref() else {
        return Err(glib::Error::new(gdk::DmabufError::CreationFailed, "Missing DMA-BUF file descriptor"));
    };
    let raw_fd = fd.as_raw_fd();
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(display)
        .set_width(size.0)
        .set_height(size.1)
        .set_fourcc(fourcc)
        .set_modifier(modifier)
        .set_premultiplied(true)
        .set_n_planes(planes.len() as u32);
    for (index, plane) in planes.iter().enumerate() {
        let plane_index = index as u32;
        // SAFETY: `lease.fd` stays open inside `ReleaseOnce` until GTK runs the release callback or errors out.
        builder = unsafe { builder.set_fd(plane_index, raw_fd) }
            .set_offset(plane_index, plane.offset)
            .set_stride(plane_index, plane.stride);
    }
    let once = ReleaseOnce::new(lease);
    let for_gtk = Arc::clone(&once);
    // why: gdk_dmabuf_texture_builder_build borrows plane fds until its release callback runs, and GTK may skip the callback on error.
    // SAFETY: `raw_fd` remains open inside `once` until GTK calls the release closure or `once.release()` runs on error.
    let result = unsafe {
        builder.build_with_release_func(move || {
            for_gtk.release();
        })
    };
    if result.is_err() {
        crate::vulkan::clear_shared();
        once.release();
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotState {
    Idle,
    InFlight,
}

struct SlotEntry<R> {
    slot_id: u64,
    state: SlotState,
    resource: R,
}

struct CanvasPool<R> {
    size: (u32, u32),
    slots: Vec<SlotEntry<R>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Acquire {
    Reuse(usize),
    Allocate,
    AllBusy,
}

struct SlotManager<R> {
    max_slots: usize,
    next_slot_id: u64,
    pools: FxHashMap<u32, CanvasPool<R>>,
    retired: Vec<SlotEntry<R>>,
}

impl<R> SlotManager<R> {
    fn new(max_slots: usize) -> Self {
        Self { max_slots, next_slot_id: 1, pools: FxHashMap::default(), retired: Vec::new() }
    }

    fn is_idle(&self) -> bool {
        self.pools.is_empty()
    }

    fn prepare_acquire(&mut self, canvas_id: u32, size: (u32, u32)) -> (Acquire, Vec<R>) {
        let mut to_destroy = Vec::new();
        let pool = self.pools.entry(canvas_id).or_insert_with(|| CanvasPool { size, slots: Vec::new() });
        if pool.size != size {
            for entry in pool.slots.drain(..) {
                match entry.state {
                    SlotState::Idle => to_destroy.push(entry.resource),
                    SlotState::InFlight => self.retired.push(entry),
                }
            }
            pool.size = size;
        }
        if let Some(index) = pool.slots.iter().position(|entry| entry.state == SlotState::Idle) {
            pool.slots[index].state = SlotState::InFlight;
            return (Acquire::Reuse(index), to_destroy);
        }
        if pool.slots.len() < self.max_slots {
            return (Acquire::Allocate, to_destroy);
        }
        (Acquire::AllBusy, to_destroy)
    }

    fn active_slot_mut(&mut self, canvas_id: u32, index: usize) -> Option<(u64, &mut R)> {
        let entry = self.pools.get_mut(&canvas_id)?.slots.get_mut(index)?;
        Some((entry.slot_id, &mut entry.resource))
    }

    fn insert_in_flight(&mut self, canvas_id: u32, size: (u32, u32), resource: R) -> (u64, &mut R) {
        let slot_id = self.next_slot_id;
        self.next_slot_id += 1;
        let pool = self.pools.entry(canvas_id).or_insert_with(|| CanvasPool { size, slots: Vec::new() });
        pool.slots.push(SlotEntry { slot_id, state: SlotState::InFlight, resource });
        let entry = pool.slots.last_mut().expect("inserted slot");
        (slot_id, &mut entry.resource)
    }

    fn abort_to_idle(&mut self, canvas_id: u32, slot_id: u64) -> Option<R> {
        if let Some(pool) = self.pools.get_mut(&canvas_id)
            && let Some(entry) = pool.slots.iter_mut().find(|entry| entry.slot_id == slot_id)
        {
            entry.state = SlotState::Idle;
            return None;
        }
        if let Some(pos) = self.retired.iter().position(|entry| entry.slot_id == slot_id) {
            return Some(self.retired.swap_remove(pos).resource);
        }
        None
    }

    fn forget(&mut self, canvas_id: u32) -> Vec<R> {
        let mut to_destroy = Vec::new();
        if let Some(pool) = self.pools.remove(&canvas_id) {
            for entry in pool.slots {
                match entry.state {
                    SlotState::Idle => to_destroy.push(entry.resource),
                    SlotState::InFlight => self.retired.push(entry),
                }
            }
        }
        to_destroy
    }

    fn drain_released(&mut self, released: &[(u32, u64)]) -> Vec<R> {
        let mut to_destroy = Vec::new();
        for &(canvas_id, slot_id) in released {
            if let Some(pool) = self.pools.get_mut(&canvas_id)
                && let Some(entry) = pool.slots.iter_mut().find(|entry| entry.slot_id == slot_id)
            {
                entry.state = SlotState::Idle;
                continue;
            }
            if let Some(pos) = self.retired.iter().position(|entry| entry.slot_id == slot_id) {
                to_destroy.push(self.retired.swap_remove(pos).resource);
            }
        }
        to_destroy
    }

    fn take_all(&mut self) -> Vec<R> {
        let mut resources = Vec::new();
        for (_, pool) in self.pools.drain() {
            for entry in pool.slots {
                resources.push(entry.resource);
            }
        }
        for entry in self.retired.drain(..) {
            resources.push(entry.resource);
        }
        resources
    }
}

struct GpuSlot {
    image: vk::Image,
    memory: vk::DeviceMemory,
    fence: vk::Fence,
    fd: OwnedFd,
    modifier: u64,
    planes: Vec<PlaneLayout>,
    surface: Option<(Surface, bool)>,
    guards: Vec<Arc<SourceImageGuard>>,
    exported: bool,
}

struct State {
    borrowed: BorrowedCache,
    context: DirectContext,
    _persistent_cache: Option<PersistentCacheHandle>,
    vk: Vk,
    external_memory_fd: khr::external_memory_fd::Device,
    drm_modifier: Option<ext::image_drm_format_modifier::Device>,
    chosen: ChosenFormat,
    modifier_plane_counts: FxHashMap<u64, u32>,
    external_family: u32,
}

impl State {
    fn create_slot(&self, size: (u32, u32)) -> VkResult<GpuSlot> {
        let device = &self.vk.device;
        let mut external_info =
            vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let (tiling, modifier_slice) = match &self.chosen.tiling {
            TilingChoice::DrmModifier { modifiers } => {
                (vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT, Some(modifiers.as_slice()))
            }
            TilingChoice::Linear => (vk::ImageTiling::LINEAR, None),
        };
        let mut modifier_list = modifier_slice
            .map(|modifiers| vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(modifiers));
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(self.chosen.spec.vk_format)
            .extent(vk::Extent3D { width: size.0, height: size.1, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(tiling)
            .usage(image_usage())
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external_info);
        if let Some(list) = modifier_list.as_mut() {
            info = info.push_next(list);
        }
        // SAFETY: `external_info` and `modifier_list` outlive the create call on the live device.
        let image = unsafe { device.create_image(&info, None)? };
        let mut memory = vk::DeviceMemory::null();
        let mut fence = vk::Fence::null();
        let created = (|| -> VkResult<GpuSlot> {
            // SAFETY: `image` belongs to this live device.
            let reqs = unsafe { device.get_image_memory_requirements(image) };
            // SAFETY: `physical` belongs to this live instance.
            let mem_props = unsafe { self.vk.instance.get_physical_device_memory_properties(self.vk.physical) };
            let count = (mem_props.memory_type_count as usize).min(mem_props.memory_types.len());
            let mem_type = pick_memory_type(reqs.memory_type_bits, &mem_props.memory_types[..count])
                .ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)?;
            let mut export_alloc =
                vk::ExportMemoryAllocateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let alloc_info = vk::MemoryAllocateInfo::default()
                .allocation_size(reqs.size)
                .memory_type_index(mem_type)
                .push_next(&mut export_alloc)
                .push_next(&mut dedicated);
            // SAFETY: `export_alloc` and `dedicated` outlive the allocate call; `image` is live.
            memory = unsafe { device.allocate_memory(&alloc_info, None)? };
            // SAFETY: `memory` was just allocated for `image` with its exact requirements.
            unsafe { device.bind_image_memory(image, memory, 0)? };
            let fd_info = vk::MemoryGetFdInfoKHR::default()
                .memory(memory)
                .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            // SAFETY: `memory` was allocated with `DMA_BUF_EXT` export enabled.
            let raw_fd = unsafe { self.external_memory_fd.get_memory_fd(&fd_info)? };
            // SAFETY: `vkGetMemoryFdKHR` transfers ownership of a newly created fd to the caller.
            let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
            let (modifier, planes) = self.query_planes(image, modifier_slice.is_some())?;
            let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
            // SAFETY: plain fence on the live device.
            fence = unsafe { device.create_fence(&fence_info, None)? };
            Ok(GpuSlot {
                image,
                memory,
                fence,
                fd,
                modifier,
                planes,
                surface: None,
                guards: Vec::new(),
                exported: false,
            })
        })();
        match created {
            Ok(slot) => Ok(slot),
            Err(err) => {
                // SAFETY: the slot was never submitted to a queue or handed to GTK.
                unsafe {
                    if fence != vk::Fence::null() {
                        device.destroy_fence(fence, None);
                    }
                    if memory != vk::DeviceMemory::null() {
                        device.free_memory(memory, None);
                    }
                    device.destroy_image(image, None);
                }
                Err(err)
            }
        }
    }

    fn query_planes(&self, image: vk::Image, is_modifier: bool) -> VkResult<(u64, Vec<PlaneLayout>)> {
        let device = &self.vk.device;
        let (modifier, plane_count) = if is_modifier {
            let drm_ext = self.drm_modifier.as_ref().ok_or(vk::Result::ERROR_EXTENSION_NOT_PRESENT)?;
            let mut props = vk::ImageDrmFormatModifierPropertiesEXT::default();
            // SAFETY: `image` was created with `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT`.
            unsafe { drm_ext.get_image_drm_format_modifier_properties(image, &mut props)? };
            let plane_count = self
                .modifier_plane_counts
                .get(&props.drm_format_modifier)
                .copied()
                .filter(|&count| (1..=MAX_PLANES as u32).contains(&count))
                .ok_or(vk::Result::ERROR_FORMAT_NOT_SUPPORTED)?;
            (props.drm_format_modifier, plane_count as usize)
        } else {
            (DRM_FORMAT_MOD_LINEAR, 1)
        };
        let mut planes = Vec::with_capacity(plane_count);
        for index in 0..plane_count {
            // why: VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT forbids VK_IMAGE_ASPECT_COLOR_BIT in vkGetImageSubresourceLayout.
            let aspect_mask = plane_aspect_mask(is_modifier, index).ok_or(vk::Result::ERROR_FORMAT_NOT_SUPPORTED)?;
            let subresource = vk::ImageSubresource { aspect_mask, mip_level: 0, array_layer: 0 };
            // SAFETY: `image` is live and `aspect_mask` matches its tiling mode.
            let layout = unsafe { device.get_image_subresource_layout(image, subresource) };
            let plane =
                convert_plane_layout(layout.offset, layout.row_pitch).ok_or(vk::Result::ERROR_FORMAT_NOT_SUPPORTED)?;
            planes.push(plane);
        }
        Ok((modifier, planes))
    }

    fn wrap_surface(&mut self, slot: &GpuSlot, size: (u32, u32), dif: bool) -> VkResult<Surface> {
        let sk_tiling = match self.chosen.tiling {
            TilingChoice::DrmModifier { .. } => sk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
            TilingChoice::Linear => sk::ImageTiling::LINEAR,
        };
        let (layout, queue_family) = if slot.exported {
            (sk::ImageLayout::GENERAL, self.external_family)
        } else {
            (sk::ImageLayout::UNDEFINED, self.vk.family)
        };
        // SAFETY: `slot.image` outlives the returned surface because `destroy_slot` drops `surface` first.
        let mut info = unsafe {
            sk::ImageInfo::new(
                slot.image.as_raw() as _,
                sk::Alloc::default(),
                sk_tiling,
                layout,
                self.chosen.spec.sk_format,
                1,
                queue_family,
                None,
                None,
                None,
            )
        };
        info.image_usage_flags = image_usage().as_raw();
        let target = backend_render_targets::make_vk((size.0 as i32, size.1 as i32), &info);
        let props = super::surface_props(dif);
        gpu::surfaces::wrap_backend_render_target(
            &mut self.context,
            &target,
            SurfaceOrigin::TopLeft,
            self.chosen.spec.color_type,
            None,
            props.as_ref(),
        )
        .ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)
    }

    fn destroy_slot(&self, mut slot: GpuSlot) {
        slot.surface = None;
        let device = &self.vk.device;
        // SAFETY: callers only destroy idle slots or retired slots after GTK ran their release callback (or after `device_wait_idle`).
        unsafe {
            device.destroy_fence(slot.fence, None);
            device.free_memory(slot.memory, None);
            device.destroy_image(slot.image, None);
        }
    }
}

enum DrawOutcome {
    Posted,
    Skipped,
    AllBusy,
}

struct Gpu {
    state: State,
    slots: SlotManager<GpuSlot>,
    inbox: SlotInbox,
    has_succeeded: bool,
}

impl Gpu {
    fn new(inbox: SlotInbox) -> Option<Self> {
        let Probed { vk, chosen } = PROBED.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let Some((mut context, persistent_cache)) = vk.context_cached() else {
            crate::vulkan::clear_shared_if(&vk);
            return None;
        };
        context.set_resource_cache_limit(RESOURCE_CACHE_LIMIT);
        let external_memory_fd = khr::external_memory_fd::Device::new(&vk.instance, &vk.device);
        let drm_modifier = vk
            .has_device_extension(ext::image_drm_format_modifier::NAME)
            .then(|| ext::image_drm_format_modifier::Device::new(&vk.instance, &vk.device));
        let external_family = external_queue_family(vk.has_device_extension(ext::queue_family_foreign::NAME));
        let modifier_plane_counts = chosen.modifier_plane_counts.iter().copied().collect();
        Some(Self {
            state: State {
                borrowed: BorrowedCache::on(vk.shared()),
                context,
                _persistent_cache: persistent_cache,
                vk,
                external_memory_fd,
                drm_modifier,
                chosen,
                modifier_plane_counts,
                external_family,
            },
            slots: SlotManager::new(MAX_SLOTS),
            inbox,
            has_succeeded: false,
        })
    }

    fn drain_released(&mut self) {
        let released = self.inbox.drain();
        for slot in self.slots.drain_released(&released) {
            self.state.destroy_slot(slot);
        }
    }

    fn forget(&mut self, id: u32) {
        self.inbox.clear_waiting(id);
        for slot in self.slots.forget(id) {
            self.state.destroy_slot(slot);
        }
    }

    fn draw(&mut self, id: u32, target: &Target) -> VkResult<DrawOutcome> {
        if target.size.0 == 0
            || target.size.1 == 0
            || !is_current_generation(target.generation, &target.latest_generation)
        {
            return Ok(DrawOutcome::Skipped);
        }
        let Some(frame) = super::frame(id) else {
            return Ok(DrawOutcome::Skipped);
        };
        let (acquire, retired) = self.slots.prepare_acquire(id, target.size);
        for slot in retired {
            self.state.destroy_slot(slot);
        }
        let slot_id = match acquire {
            Acquire::AllBusy => return Ok(DrawOutcome::AllBusy),
            Acquire::Reuse(index) => {
                let Some((slot_id, _)) = self.slots.active_slot_mut(id, index) else {
                    return Ok(DrawOutcome::Skipped);
                };
                slot_id
            }
            Acquire::Allocate => {
                self.inbox.clear_waiting(id);
                let created = self.state.create_slot(target.size)?;
                let (slot_id, _) = self.slots.insert_in_flight(id, target.size, created);
                slot_id
            }
        };
        let render_result = self.render_slot(id, slot_id, target, frame);
        match render_result {
            Ok(Some(ready)) => {
                self.has_succeeded = true;
                glib::MainContext::default().invoke(move || {
                    super::linux::on_frame_ready(ready);
                });
                Ok(DrawOutcome::Posted)
            }
            Ok(None) => {
                if let Some(slot) = self.slots.abort_to_idle(id, slot_id) {
                    self.state.destroy_slot(slot);
                }
                Ok(DrawOutcome::Skipped)
            }
            Err(err) => {
                {
                    let _queue_lock = self.state.vk.lock_queue();
                    // SAFETY: wait for any partially submitted GPU work before destroying the failed slot.
                    unsafe {
                        let _ = self.state.vk.device.device_wait_idle();
                    }
                }
                self.forget(id);
                Err(err)
            }
        }
    }

    fn render_slot(
        &mut self,
        id: u32,
        slot_id: u64,
        target: &Target,
        frame: super::Frame,
    ) -> VkResult<Option<FrameReady>> {
        let Some(index) =
            self.slots.pools.get(&id).and_then(|pool| pool.slots.iter().position(|entry| entry.slot_id == slot_id))
        else {
            return Ok(None);
        };
        let needs_wrap = {
            let entry = &self.slots.pools[&id].slots[index];
            entry.resource.surface.as_ref().is_none_or(|(_, dif)| *dif != frame.device_independent_fonts)
        };
        if needs_wrap {
            let entry = self.slots.pools.get_mut(&id).expect("pool").slots.get_mut(index).expect("slot");
            drop(entry.resource.surface.take());
            let wrapped = {
                let entry = &self.slots.pools[&id].slots[index];
                self.state.wrap_surface(&entry.resource, target.size, frame.device_independent_fonts)?
            };
            let entry = self.slots.pools.get_mut(&id).expect("pool").slots.get_mut(index).expect("slot");
            entry.resource.surface = Some((wrapped, frame.device_independent_fonts));
        }
        let (fd_clone, modifier, planes) = {
            let entry = self.slots.pools.get_mut(&id).expect("pool").slots.get_mut(index).expect("slot");
            let surface = &mut entry.resource.surface.as_mut().expect("surface").0;
            let guards = frame.gpu.as_ref().map(|g| g.guards()).unwrap_or_default();
            let canvas = surface.canvas();
            canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
            canvas.save();
            canvas.scale((target.scale, target.scale));
            if let Some(gpu_frame) = &frame.gpu {
                super::replay_gpu_frame(&mut self.state.context, &mut self.state.borrowed, canvas, gpu_frame);
            } else {
                self.state.borrowed.clear();
                canvas.draw_picture(&frame.picture, None, None);
            }
            canvas.restore();
            entry.resource.guards = guards;
            let export_state =
                sk::mutable_texture_states::new_vulkan(sk::ImageLayout::GENERAL, self.state.external_family);
            {
                let _queue_lock = self.state.vk.lock_queue();
                self.state
                    .context
                    .flush_surface_with_texture_state(surface, &FlushInfo::default(), Some(&export_state))
                    .map_err(|_| vk::Result::ERROR_DEVICE_LOST)?;
                if !self.state.context.submit(SyncCpu::No) {
                    return Err(vk::Result::ERROR_DEVICE_LOST);
                }
                shader_cache::flush_vk_pipeline_cache(&mut self.state.context);
                entry.resource.exported = true;
                // why: GTK 4.14 DmabufTextureBuilder lacks explicit sync-fd import, so the worker waits on the fence before posting the texture to GTK.
                // SAFETY: the slot is exclusively owned by the worker until its lease is handed to GTK.
                unsafe {
                    self.state.vk.device.reset_fences(&[entry.resource.fence])?;
                    self.state.vk.device.queue_submit(
                        self.state.vk.queue,
                        &[vk::SubmitInfo::default()],
                        entry.resource.fence,
                    )?;
                }
            }
            // SAFETY: the fence was submitted above while holding the queue lock; wait without blocking JS submits.
            unsafe {
                self.state.vk.device.wait_for_fences(&[entry.resource.fence], true, u64::MAX)?;
            }
            entry.resource.guards.clear();
            if !is_current_generation(target.generation, &target.latest_generation) {
                return Ok(None);
            }
            let fd_clone = entry.resource.fd.try_clone().map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
            (fd_clone, entry.resource.modifier, entry.resource.planes.clone())
        };
        Ok(Some(FrameReady {
            id,
            generation: target.generation,
            size: target.size,
            fourcc: self.state.chosen.spec.fourcc,
            modifier,
            planes,
            lease: SlotLease { slot_id, canvas_id: id, fd: Some(fd_clone), inbox: self.inbox.clone() },
        }))
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        {
            let _queue_lock = self.state.vk.lock_queue();
            // SAFETY: wait for the GPU before releasing Skia resources and destroying slot handles.
            unsafe {
                let _ = self.state.vk.device.device_wait_idle();
            }
        }
        for slot in self.slots.take_all() {
            self.state.destroy_slot(slot);
        }
        self.state.borrowed.clear();
        shader_cache::flush_vk_pipeline_cache(&mut self.state.context);
        self.state.context.release_resources_and_abandon();
        crate::vulkan::clear_shared_if(&self.state.vk);
    }
}

fn post_fallback() {
    glib::MainContext::default().invoke(super::linux::on_dmabuf_fallback);
}

fn render_loop() {
    let inbox = SlotInbox::new(redraw);
    let mut gpu: Option<Gpu> = None;
    loop {
        let (gone, job) = work().next();
        if let Some(gpu) = &mut gpu {
            gpu.drain_released();
            let had_gone = !gone.is_empty();
            for id in gone {
                gpu.forget(id);
            }
            if had_gone && gpu.slots.is_idle() {
                gpu.state.context.purge_unlocked_resources(PurgeResourceOptions::AllResources);
            }
        }
        let Some((id, target)) = job else {
            continue;
        };
        if !is_current_generation(target.generation, &target.latest_generation) {
            continue;
        }
        if gpu.is_none() {
            gpu = Gpu::new(inbox.clone());
        }
        let Some(gpu_ref) = &mut gpu else {
            log::warn!("nsh-skia: DMA-BUF Vulkan context unavailable, falling back to GLArea");
            post_fallback();
            return;
        };
        loop {
            gpu_ref.drain_released();
            match gpu_ref.draw(id, &target) {
                Ok(DrawOutcome::AllBusy) => {
                    if gpu_ref.inbox.mark_waiting_if_no_release(id) {
                        break;
                    }
                }
                Ok(DrawOutcome::Posted | DrawOutcome::Skipped) => break,
                Err(err) => {
                    log::warn!("nsh-skia: DMA-BUF render failed for canvas {id}: {err}");
                    if err == vk::Result::ERROR_DEVICE_LOST || !gpu_ref.has_succeeded {
                        drop(gpu.take());
                        post_fallback();
                        return;
                    }
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mod_props(modifier: u64, plane_count: u32, features: vk::FormatFeatureFlags) -> VulkanModifier {
        VulkanModifier { modifier, plane_count, tiling_features: features }
    }

    #[test]
    fn can_try_dmabuf_requires_gtk_4_14_extensions_and_supported_non_invalid_format() {
        let valid = [(DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR)];
        assert!(can_try_dmabuf(4, 14, true, true, &valid));
        assert!(can_try_dmabuf(4, 18, true, true, &valid));
        assert!(can_try_dmabuf(5, 0, true, true, &valid));
        assert!(!can_try_dmabuf(4, 13, true, true, &valid));
        assert!(!can_try_dmabuf(3, 24, true, true, &valid));
        assert!(!can_try_dmabuf(4, 14, false, true, &valid));
        assert!(!can_try_dmabuf(4, 14, true, false, &valid));
        assert!(!can_try_dmabuf(4, 14, true, true, &[]));
        assert!(!can_try_dmabuf(4, 14, true, true, &[(DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_INVALID)]));
        assert!(!can_try_dmabuf(4, 14, true, true, &[(0x1234_5678, DRM_FORMAT_MOD_LINEAR)]));
    }

    #[test]
    fn negotiate_format_prefers_non_linear_modifiers_and_filters_invalid() {
        let req = required_format_features();
        let tiled = 0x0100_0000_0000_0001;
        let display = [
            (DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_INVALID),
            (DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR),
            (DRM_FORMAT_ABGR8888, tiled),
        ];
        let chosen = negotiate_format(
            &display,
            |spec| FormatSupport {
                has_drm_format_modifier_ext: true,
                drm_modifiers: if spec.fourcc == DRM_FORMAT_ABGR8888 {
                    vec![mod_props(tiled, 2, req), mod_props(DRM_FORMAT_MOD_LINEAR, 1, req)]
                } else {
                    Vec::new()
                },
                linear_features: req,
                linear_exportable: true,
            },
            |_, modifier| modifier == tiled,
        )
        .expect("chosen format");
        assert_eq!(chosen.spec.fourcc, DRM_FORMAT_ABGR8888);
        assert_eq!(chosen.spec.color_type, ColorType::RGBA8888);
        assert_eq!(chosen.tiling, TilingChoice::DrmModifier { modifiers: vec![tiled] });
        assert_eq!(chosen.modifier_plane_counts, vec![(tiled, 2)]);
    }

    #[test]
    fn negotiate_format_prefers_argb_non_linear_over_abgr_linear() {
        let req = required_format_features();
        let tiled = 0x0200_0000_0000_0002;
        let display = [(DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR), (DRM_FORMAT_ARGB8888, tiled)];
        let chosen = negotiate_format(
            &display,
            |spec| FormatSupport {
                has_drm_format_modifier_ext: true,
                drm_modifiers: if spec.fourcc == DRM_FORMAT_ARGB8888 {
                    vec![mod_props(tiled, 1, req)]
                } else {
                    vec![mod_props(DRM_FORMAT_MOD_LINEAR, 1, req)]
                },
                linear_features: req,
                linear_exportable: true,
            },
            |_, _| true,
        )
        .expect("chosen format");
        assert_eq!(chosen.spec.fourcc, DRM_FORMAT_ARGB8888);
        assert_eq!(chosen.spec.color_type, ColorType::BGRA8888);
        assert_eq!(chosen.tiling, TilingChoice::DrmModifier { modifiers: vec![tiled] });
    }

    #[test]
    fn negotiate_format_falls_back_to_linear_when_modifier_ext_absent() {
        let req = required_format_features();
        let display = [(DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR)];
        let chosen = negotiate_format(
            &display,
            |_| FormatSupport {
                has_drm_format_modifier_ext: false,
                drm_modifiers: Vec::new(),
                linear_features: req,
                linear_exportable: true,
            },
            |_, _| panic!("must not query modifiers without extension"),
        )
        .expect("linear fallback");
        assert_eq!(chosen.spec.fourcc, DRM_FORMAT_ARGB8888);
        assert_eq!(chosen.tiling, TilingChoice::Linear);
        assert!(chosen.modifier_plane_counts.is_empty());
    }

    #[test]
    fn negotiate_format_rejects_unexportable_or_incomplete_formats_and_modifiers() {
        let req = required_format_features();
        let bad_planes = 0x10;
        let bad_features = 0x20;
        let display = [
            (DRM_FORMAT_ABGR8888, bad_planes),
            (DRM_FORMAT_ABGR8888, bad_features),
            (DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR),
        ];
        assert!(
            negotiate_format(
                &display,
                |_| FormatSupport {
                    has_drm_format_modifier_ext: true,
                    drm_modifiers: vec![
                        mod_props(bad_planes, 5, req),
                        mod_props(bad_features, 1, vk::FormatFeatureFlags::COLOR_ATTACHMENT),
                    ],
                    linear_features: req,
                    linear_exportable: false,
                },
                |_, _| true,
            )
            .is_none()
        );
        assert!(
            negotiate_format(
                &[(DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR)],
                |_| FormatSupport {
                    has_drm_format_modifier_ext: false,
                    drm_modifiers: Vec::new(),
                    linear_features: vk::FormatFeatureFlags::COLOR_ATTACHMENT,
                    linear_exportable: true,
                },
                |_, _| false,
            )
            .is_none()
        );
    }

    #[test]
    fn negotiate_format_uses_linear_modifier_when_ext_present_and_exportable() {
        let req = required_format_features();
        let display = [(DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR)];
        let chosen = negotiate_format(
            &display,
            |_| FormatSupport {
                has_drm_format_modifier_ext: true,
                drm_modifiers: vec![mod_props(DRM_FORMAT_MOD_LINEAR, 1, req)],
                linear_features: vk::FormatFeatureFlags::empty(),
                linear_exportable: false,
            },
            |_, modifier| modifier == DRM_FORMAT_MOD_LINEAR,
        )
        .expect("linear modifier");
        assert_eq!(chosen.tiling, TilingChoice::DrmModifier { modifiers: vec![DRM_FORMAT_MOD_LINEAR] });
        assert_eq!(chosen.modifier_plane_counts, vec![(DRM_FORMAT_MOD_LINEAR, 1)]);
    }

    #[test]
    fn slot_manager_caps_at_max_reuses_released_and_reports_all_busy() {
        let mut slots = SlotManager::new(2);
        let (a, d) = slots.prepare_acquire(1, (10, 10));
        assert_eq!(a, Acquire::Allocate);
        assert!(d.is_empty());
        let (s1, _) = slots.insert_in_flight(1, (10, 10), "s1");

        let (a, d) = slots.prepare_acquire(1, (10, 10));
        assert_eq!(a, Acquire::Allocate);
        assert!(d.is_empty());
        let (s2, _) = slots.insert_in_flight(1, (10, 10), "s2");

        assert_eq!(slots.prepare_acquire(1, (10, 10)), (Acquire::AllBusy, vec![]));

        assert!(slots.drain_released(&[(1, s1)]).is_empty());
        assert_eq!(slots.prepare_acquire(1, (10, 10)), (Acquire::Reuse(0), vec![]));
        assert_eq!(slots.active_slot_mut(1, 0).map(|(id, _)| id), Some(s1));
        assert_eq!(slots.prepare_acquire(1, (10, 10)), (Acquire::AllBusy, vec![]));
        assert_ne!(s1, s2);
    }

    #[test]
    fn slot_manager_retires_in_flight_on_resize_and_destroys_only_after_release() {
        let mut slots = SlotManager::new(3);
        let (s1, _) = slots.insert_in_flight(1, (10, 10), "old-inflight");
        let (s2, _) = slots.insert_in_flight(1, (10, 10), "old-idle");
        assert!(slots.drain_released(&[(1, s2)]).is_empty());

        let (acquire, destroyed) = slots.prepare_acquire(1, (20, 20));
        assert_eq!(acquire, Acquire::Allocate);
        assert_eq!(destroyed, vec!["old-idle"]);

        let (s3, _) = slots.insert_in_flight(1, (20, 20), "new-1");
        assert!(slots.drain_released(&[(1, s3)]).is_empty());
        assert_eq!(slots.drain_released(&[(1, s1)]), vec!["old-inflight"]);
    }

    #[test]
    fn slot_manager_forget_destroys_idle_immediately_and_defers_in_flight() {
        let mut slots = SlotManager::new(3);
        let (s1, _) = slots.insert_in_flight(7, (10, 10), "inflight");
        let (s2, _) = slots.insert_in_flight(7, (10, 10), "idle");
        assert!(slots.drain_released(&[(7, s2)]).is_empty());

        assert_eq!(slots.forget(7), vec!["idle"]);
        assert!(slots.is_idle());
        assert_eq!(slots.drain_released(&[(7, s1)]), vec!["inflight"]);
        assert!(slots.drain_released(&[(7, s1)]).is_empty());
    }

    #[test]
    fn slot_manager_abort_to_idle_reuses_active_and_destroys_retired() {
        let mut slots = SlotManager::new(2);
        let (s1, _) = slots.insert_in_flight(1, (8, 8), "active");
        assert_eq!(slots.abort_to_idle(1, s1), None);
        assert_eq!(slots.prepare_acquire(1, (8, 8)), (Acquire::Reuse(0), vec![]));
        let _ = slots.prepare_acquire(1, (16, 16));
        assert_eq!(slots.abort_to_idle(1, s1), Some("active"));
    }

    #[test]
    fn slot_inbox_wakes_waiter_once_and_prevents_lost_wakeup() {
        static WOKEN: AtomicU64 = AtomicU64::new(0);
        fn wake(id: u32) {
            WOKEN.store(id as u64, Ordering::SeqCst);
        }
        WOKEN.store(0, Ordering::SeqCst);
        let inbox = SlotInbox::new(wake);
        assert!(inbox.mark_waiting_if_no_release(9));
        inbox.release(9, 101);
        assert_eq!(WOKEN.load(Ordering::SeqCst), 9);

        WOKEN.store(0, Ordering::SeqCst);
        inbox.release(9, 102);
        assert_eq!(WOKEN.load(Ordering::SeqCst), 0);
        assert!(!inbox.mark_waiting_if_no_release(9));
        assert_eq!(inbox.drain(), vec![(9, 101), (9, 102)]);
        assert!(inbox.mark_waiting_if_no_release(9));
    }

    #[test]
    fn release_once_drops_inner_exactly_once_even_when_called_twice() {
        use std::sync::atomic::AtomicUsize;
        struct CountDrop(Arc<AtomicUsize>);
        impl Drop for CountDrop {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let drops = Arc::new(AtomicUsize::new(0));
        let once = ReleaseOnce::new(CountDrop(Arc::clone(&drops)));
        let callback = Arc::clone(&once);
        once.release();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        callback.release();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn generation_and_vulkan_helpers_handle_boundaries() {
        let generation = AtomicU64::new(3);
        assert!(!is_current_generation(0, &generation));
        assert!(!is_current_generation(2, &generation));
        assert!(is_current_generation(3, &generation));

        assert_eq!(external_queue_family(false), vk::QUEUE_FAMILY_EXTERNAL);
        assert_eq!(external_queue_family(true), vk::QUEUE_FAMILY_FOREIGN_EXT);

        let types = [
            vk::MemoryType { property_flags: vk::MemoryPropertyFlags::HOST_VISIBLE, heap_index: 0 },
            vk::MemoryType { property_flags: vk::MemoryPropertyFlags::DEVICE_LOCAL, heap_index: 1 },
        ];
        assert_eq!(pick_memory_type(0b11, &types), Some(1));
        assert_eq!(pick_memory_type(0b01, &types), Some(0));
        assert_eq!(pick_memory_type(0b100, &types), None);

        assert_eq!(plane_aspect_mask(false, 0), Some(vk::ImageAspectFlags::COLOR));
        assert_eq!(plane_aspect_mask(false, 1), None);
        assert_eq!(plane_aspect_mask(true, 0), Some(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT));
        assert_eq!(plane_aspect_mask(true, 3), Some(vk::ImageAspectFlags::MEMORY_PLANE_3_EXT));
        assert_eq!(plane_aspect_mask(true, 4), None);

        assert_eq!(convert_plane_layout(64, 256), Some(PlaneLayout { offset: 64, stride: 256 }));
        assert_eq!(convert_plane_layout(u64::from(u32::MAX) + 1, 256), None);
        assert_eq!(convert_plane_layout(0, u64::from(u32::MAX) + 1), None);
    }
}
