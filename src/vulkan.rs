use std::{
    cell::RefCell,
    ffi::{CStr, c_char},
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use ash::vk::{self, Handle};
use skia_safe::gpu::{
    DirectContext, direct_contexts,
    ganesh::context_options::{ContextOptions, PersistentCacheHandle},
    vk as sk,
};

use crate::shader_cache;

pub(crate) struct SharedVk {
    pub(crate) entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) family: u32,
    queue_lock: Mutex<()>,
    lost: AtomicBool,
    instance_extensions: Vec<&'static CStr>,
    device_extensions: Vec<&'static CStr>,
}

pub(crate) struct Vk {
    inner: Arc<SharedVk>,
}

impl Deref for Vk {
    type Target = SharedVk;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

static SHARED: Mutex<Option<Arc<SharedVk>>> = Mutex::new(None);

static REFUSED: AtomicBool = AtomicBool::new(false);

const QUALCOMM: u32 = 0x5143;
const ADRENO_5XX: u32 = 5;
const LAST_UNTRUSTED_ADRENO_5XX_DRIVER: u32 = 0x8014_b000;

// why: the Adreno 5xx Vulkan driver 512.331 loads a ROM's newer shader compiler and then never returns from creating any pipeline (seen on an Adreno 540 with LineageOS 22.2).
fn compiles_no_shader(vendor: u32, device: u32, driver: u32) -> bool {
    vendor == QUALCOMM && device >> 24 == ADRENO_5XX && driver <= LAST_UNTRUSTED_ADRENO_5XX_DRIVER
}

pub(crate) fn refused(properties: &vk::PhysicalDeviceProperties) -> bool {
    let refused = compiles_no_shader(properties.vendor_id, properties.device_id, properties.driver_version);
    if refused && !REFUSED.swap(true, Ordering::Relaxed) {
        log::warn!("nsh-skia: this Adreno Vulkan driver cannot be trusted to compile shaders: drawing on the CPU");
    }
    refused
}

#[cfg(test)]
pub(crate) fn any_refused() -> bool {
    REFUSED.load(Ordering::Relaxed)
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) struct SharedTest(#[allow(dead_code)] MutexGuard<'static, ()>);

#[cfg(all(test, target_os = "linux"))]
impl Drop for SharedTest {
    fn drop(&mut self) {
        clear_shared();
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn shared_test() -> SharedTest {
    static LOCK: Mutex<()> = Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_shared();
    SharedTest(guard)
}

static KEPT: Mutex<Vec<Arc<SharedVk>>> = Mutex::new(Vec::new());

pub(crate) fn register_shared(vk: &Vk) -> Arc<SharedVk> {
    let mut slot = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(held) = slot.as_ref().filter(|held| !held.is_lost()) {
        return Arc::clone(held);
    }
    *slot = Some(vk.shared());
    vk.shared()
}

pub(crate) fn register_view(vk: Vk, suits: impl Fn(&SharedVk) -> bool) -> Vk {
    let mut slot = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(held) = slot.as_ref().filter(|held| !held.is_lost() && suits(held)) {
        return Vk::from_shared(Arc::clone(held));
    }
    *slot = Some(vk.shared());
    vk
}

pub(crate) fn keep(device: &Arc<SharedVk>) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if !kept.iter().any(|held| Arc::ptr_eq(held, device)) {
        kept.push(Arc::clone(device));
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn clear_shared_if(vk: &Vk) {
    let mut slot = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|existing| Arc::ptr_eq(existing, &vk.inner)) {
        *slot = None;
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn clear_shared() {
    *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn shared() -> Option<Arc<SharedVk>> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|held| !held.is_lost())
}

thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(
            clippy::missing_const_for_thread_local,
            reason = "fires on const blocks: rust-clippy issue 13422"
        )
    )]
    static HELD: RefCell<Vec<*const SharedVk>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct QueueGuard<'a> {
    held: Option<(*const SharedVk, MutexGuard<'a, ()>)>,
}

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        if let Some((key, _)) = &self.held {
            HELD.with_borrow_mut(|held| held.retain(|k| k != key));
        }
    }
}

fn names(list: &[&'static CStr]) -> Vec<*const c_char> {
    list.iter().map(|n| n.as_ptr()).collect()
}

fn device_rank(kind: vk::PhysicalDeviceType) -> u8 {
    match kind {
        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        vk::PhysicalDeviceType::OTHER => 2,
        vk::PhysicalDeviceType::VIRTUAL_GPU => 3,
        vk::PhysicalDeviceType::CPU => 4,
        _ => 5,
    }
}

fn pick_best<T: Copy>(
    candidates: impl IntoIterator<Item = (vk::PhysicalDeviceType, T)>,
    can_present: impl Fn(T) -> bool,
) -> Option<T> {
    candidates
        .into_iter()
        .filter(|(_, item)| can_present(*item))
        .min_by_key(|(kind, _)| device_rank(*kind))
        .map(|(_, item)| item)
}

fn pick(
    entry: &ash::Entry,
    instance: &ash::Instance,
    device_extensions: &[&'static CStr],
    can_present: impl Fn(&ash::Entry, &ash::Instance, vk::PhysicalDevice, u32) -> bool,
) -> Option<(vk::PhysicalDevice, u32)> {
    // SAFETY: plain queries of a live instance.
    let devices = unsafe { instance.enumerate_physical_devices() }.ok()?;
    let candidates = devices.into_iter().flat_map(|physical| {
        // SAFETY: a device of this instance.
        let properties = unsafe { instance.get_physical_device_properties(physical) };
        if refused(&properties) {
            return Vec::new();
        }
        // SAFETY: a device of this instance.
        let Ok(offered) = (unsafe { instance.enumerate_device_extension_properties(physical) }) else {
            return Vec::new();
        };
        let has = |name: &CStr| offered.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        if !device_extensions.iter().all(|n| has(n)) {
            return Vec::new();
        }
        // SAFETY: a device of this instance.
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let graphics: Vec<u32> = families
            .into_iter()
            .enumerate()
            .filter(|(_, f)| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .map(|(i, _)| i as u32)
            .collect();
        if graphics.is_empty() {
            return Vec::new();
        }
        graphics.into_iter().map(|family| (properties.device_type, (physical, family))).collect()
    });
    pick_best(candidates, |(physical, family)| can_present(entry, instance, physical, family))
}

impl Vk {
    #[cfg(any(target_os = "android", windows, test))]
    pub(crate) fn new(instance_extensions: &[&'static CStr], device_extensions: &[&'static CStr]) -> Option<Self> {
        Self::new_with(instance_extensions, device_extensions, |_, _, _, _| true)
    }

    #[cfg(any(target_os = "android", windows, test))]
    pub(crate) fn new_with(
        instance_extensions: &[&'static CStr],
        device_extensions: &[&'static CStr],
        can_present: impl Fn(&ash::Entry, &ash::Instance, vk::PhysicalDevice, u32) -> bool,
    ) -> Option<Self> {
        Self::create(instance_extensions, device_extensions, &[], can_present)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn new_with_optional(
        instance_extensions: &[&'static CStr],
        device_extensions: &[&'static CStr],
        optional_device_extensions: &[&'static CStr],
        can_present: impl Fn(&ash::Entry, &ash::Instance, vk::PhysicalDevice, u32) -> bool,
    ) -> Option<Self> {
        Self::create(instance_extensions, device_extensions, optional_device_extensions, can_present)
    }

    pub(crate) fn shared(&self) -> Arc<SharedVk> {
        Arc::clone(&self.inner)
    }

    pub(crate) fn from_shared(inner: Arc<SharedVk>) -> Self {
        Self { inner }
    }

    fn create(
        instance_extensions: &[&'static CStr],
        device_extensions: &[&'static CStr],
        optional_device_extensions: &[&'static CStr],
        can_present: impl Fn(&ash::Entry, &ash::Instance, vk::PhysicalDevice, u32) -> bool,
    ) -> Option<Self> {
        // SAFETY: loads the system's Vulkan loader, which stays loaded while `entry` lives.
        let entry = unsafe { ash::Entry::load() }.ok()?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let wanted = names(instance_extensions);
        let info = vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&wanted);
        // SAFETY: the info and the names it points to outlive the call.
        let instance = unsafe { entry.create_instance(&info, None) }.ok()?;
        let made = pick(&entry, &instance, device_extensions, can_present).and_then(|(physical, family)| {
            let mut enabled = device_extensions.to_vec();
            if !optional_device_extensions.is_empty() {
                // SAFETY: a device of this instance.
                if let Ok(offered) = unsafe { instance.enumerate_device_extension_properties(physical) } {
                    for ext in optional_device_extensions {
                        if offered.iter().any(|e| e.extension_name_as_c_str() == Ok(*ext)) {
                            enabled.push(*ext);
                        }
                    }
                }
            }
            let priorities = [1.0];
            let queues =
                [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let wanted = names(&enabled);
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&wanted);
            // SAFETY: a device of this instance, with what it offers.
            let device = unsafe { instance.create_device(physical, &info, None) }.ok()?;
            // SAFETY: the one queue asked for above.
            let queue = unsafe { device.get_device_queue(family, 0) };
            Some((physical, device, queue, family, enabled))
        });
        let Some((physical, device, queue, family, enabled_device_extensions)) = made else {
            // SAFETY: nothing was made of the instance.
            unsafe { instance.destroy_instance(None) };
            return None;
        };
        Some(Self {
            inner: Arc::new(SharedVk {
                entry,
                instance,
                physical,
                device,
                queue,
                family,
                queue_lock: Mutex::new(()),
                lost: Default::default(),
                instance_extensions: instance_extensions.to_vec(),
                device_extensions: enabled_device_extensions,
            }),
        })
    }
}

impl SharedVk {
    #[cfg(target_os = "linux")]
    pub(crate) fn has_device_extension(&self, name: &CStr) -> bool {
        self.device_extensions.contains(&name)
    }

    pub(crate) fn mark_lost(&self) {
        self.lost.store(true, Ordering::Release);
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub(crate) fn has_extensions(&self, instance: &[&CStr], device: &[&CStr]) -> bool {
        instance.iter().all(|n| self.instance_extensions.contains(n))
            && device.iter().all(|n| self.device_extensions.contains(n))
    }

    pub(crate) fn lock_queue(&self) -> QueueGuard<'_> {
        let key: *const SharedVk = self;
        if HELD.with_borrow(|held| held.contains(&key)) {
            return QueueGuard { held: None };
        }
        let guard = self.queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        HELD.with_borrow_mut(|held| held.push(key));
        QueueGuard { held: Some((key, guard)) }
    }

    pub(crate) fn context_cached(&self) -> Option<(DirectContext, Option<PersistentCacheHandle>)> {
        let text = |list: &[&'static CStr]| list.iter().filter_map(|n| n.to_str().ok()).collect::<Vec<_>>();
        let parts = Parts {
            entry: &self.entry,
            instance: &self.instance,
            physical: self.physical,
            device: &self.device,
            queue: self.queue,
            family: self.family,
        };
        parts.context(&text(&self.instance_extensions), &text(&self.device_extensions))
    }
}

pub(crate) struct Parts<'a> {
    pub(crate) entry: &'a ash::Entry,
    pub(crate) instance: &'a ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) device: &'a ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) family: u32,
}

impl Parts<'_> {
    pub(crate) fn context(
        &self,
        instance_extensions: &[&str],
        device_extensions: &[&str],
    ) -> Option<(DirectContext, Option<PersistentCacheHandle>)> {
        // SAFETY: a device of this instance.
        if refused(&unsafe { self.instance.get_physical_device_properties(self.physical) }) {
            return None;
        }
        let mut options = ContextOptions::default();
        let namespace = shader_cache::CacheNamespace::vulkan(self.instance, self.physical);
        let persistent_cache = shader_cache::attach(&mut options, &namespace);
        let context = self.make_context(instance_extensions, device_extensions, Some(&options))?;
        Some((context, persistent_cache))
    }

    fn make_context(
        &self,
        instance_extensions: &[&str],
        device_extensions: &[&str],
        options: Option<&ContextOptions>,
    ) -> Option<DirectContext> {
        let get_proc = |of: sk::GetProcOf| -> sk::GetProcResult {
            // SAFETY: Skia asks for functions by name, of the instance and device below.
            let found = unsafe {
                match of {
                    sk::GetProcOf::Instance(instance, name) => {
                        (self.entry.static_fn().get_instance_proc_addr)(vk::Instance::from_raw(instance as u64), name)
                    }
                    sk::GetProcOf::Device(device, name) => {
                        (self.instance.fp_v1_0().get_device_proc_addr)(vk::Device::from_raw(device as u64), name)
                    }
                }
            };
            found.map_or(std::ptr::null(), |f| f as sk::GetProcResult)
        };
        let backend = sk::BackendContext::new_builder(
            self.instance.handle().as_raw() as _,
            self.physical.as_raw() as _,
            self.device.handle().as_raw() as _,
            (self.queue.as_raw() as _, self.family as usize),
            &get_proc,
            Some(sk::Version::new(1, 1, 0)),
        )
        .with_extensions(instance_extensions, device_extensions);
        // SAFETY: the handles outlive the context: its owners drop it before the device.
        let backend = unsafe { backend.build() };
        direct_contexts::make_vulkan(&backend, options)
    }
}

impl Drop for SharedVk {
    fn drop(&mut self) {
        // SAFETY: the last owner of both. A device whose objects the app can hold is in `KEPT` and never gets here; every
        // other owner drops its Skia context before its reference to the device.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_rank_orders_discrete_before_integrated_other_virtual_and_cpu() {
        let ordered = [
            vk::PhysicalDeviceType::DISCRETE_GPU,
            vk::PhysicalDeviceType::INTEGRATED_GPU,
            vk::PhysicalDeviceType::OTHER,
            vk::PhysicalDeviceType::VIRTUAL_GPU,
            vk::PhysicalDeviceType::CPU,
            vk::PhysicalDeviceType::from_raw(99),
        ];
        let ranks: Vec<u8> = ordered.into_iter().map(device_rank).collect();
        assert_eq!(ranks, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn only_adreno_5xx_drivers_up_to_512_331_are_refused() {
        assert!(compiles_no_shader(0x5143, 0x0504_0001, 0x8014_b000));
        assert!(compiles_no_shader(0x5143, 0x0500_0000, 0x8008_0000));
        assert!(compiles_no_shader(0x5143, 0x05ff_ffff, 0x0040_1000));
        assert!(!compiles_no_shader(0x5143, 0x0504_0001, 0x8014_b001));
        assert!(!compiles_no_shader(0x5143, 0x0504_0001, 0x801f_6000));
        assert!(!compiles_no_shader(0x5143, 0x0403_0002, 0x8014_b000));
        assert!(!compiles_no_shader(0x5143, 0x0601_0001, 0x8014_b000));
        assert!(!compiles_no_shader(0x13b5, 0x0504_0001, 0x8014_b000));
    }

    #[test]
    fn pick_best_prefers_highest_rank_that_can_present_and_preserves_ties() {
        let candidates = [
            (vk::PhysicalDeviceType::CPU, "cpu"),
            (vk::PhysicalDeviceType::VIRTUAL_GPU, "virtual"),
            (vk::PhysicalDeviceType::OTHER, "other"),
            (vk::PhysicalDeviceType::INTEGRATED_GPU, "igpu-1"),
            (vk::PhysicalDeviceType::INTEGRATED_GPU, "igpu-2"),
            (vk::PhysicalDeviceType::DISCRETE_GPU, "dgpu"),
        ];
        assert_eq!(pick_best(candidates, |_| true), Some("dgpu"));
        assert_eq!(pick_best(candidates, |name| name != "dgpu"), Some("igpu-1"));
        assert_eq!(pick_best(candidates, |name| !matches!(name, "dgpu" | "igpu-1" | "igpu-2")), Some("other"));
        assert_eq!(pick_best(candidates, |name| matches!(name, "virtual" | "cpu")), Some("virtual"));
        assert_eq!(pick_best(candidates, |name| name == "cpu"), Some("cpu"));
        assert_eq!(pick_best(candidates, |_| false), None);
        assert_eq!(pick_best::<&str>([], |_| true), None);
    }
}
