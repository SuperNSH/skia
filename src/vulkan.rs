use std::ffi::{CStr, c_char};

use ash::vk::{self, Handle};
use skia_safe::gpu::{DirectContext, direct_contexts, vk as sk};

pub(crate) struct Vk {
    pub(crate) entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) family: u32,
    instance_extensions: Vec<&'static CStr>,
    device_extensions: Vec<&'static CStr>,
}

fn names(list: &[&'static CStr]) -> Vec<*const c_char> {
    list.iter().map(|n| n.as_ptr()).collect()
}

fn pick(instance: &ash::Instance, device_extensions: &[&'static CStr]) -> Option<(vk::PhysicalDevice, u32)> {
    // SAFETY: plain queries of a live instance.
    let devices = unsafe { instance.enumerate_physical_devices() }.ok()?;
    devices.into_iter().find_map(|physical| {
        // SAFETY: a device of this instance.
        let offered = unsafe { instance.enumerate_device_extension_properties(physical) }.ok()?;
        let has = |name: &CStr| offered.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        if !device_extensions.iter().all(|n| has(n)) {
            return None;
        }
        // SAFETY: a device of this instance.
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let family = families.iter().position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))?;
        Some((physical, family as u32))
    })
}

impl Vk {
    pub(crate) fn new(instance_extensions: &[&'static CStr], device_extensions: &[&'static CStr]) -> Option<Self> {
        // SAFETY: loads the system's Vulkan loader, which stays loaded while `entry` lives.
        let entry = unsafe { ash::Entry::load() }.ok()?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let wanted = names(instance_extensions);
        let info = vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&wanted);
        // SAFETY: the info and the names it points to outlive the call.
        let instance = unsafe { entry.create_instance(&info, None) }.ok()?;
        let made = pick(&instance, device_extensions).and_then(|(physical, family)| {
            let priorities = [1.0];
            let queues =
                [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let wanted = names(device_extensions);
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&wanted);
            // SAFETY: a device of this instance, with what it offers.
            let device = unsafe { instance.create_device(physical, &info, None) }.ok()?;
            // SAFETY: the one queue asked for above.
            let queue = unsafe { device.get_device_queue(family, 0) };
            Some((physical, device, queue, family))
        });
        let Some((physical, device, queue, family)) = made else {
            // SAFETY: nothing was made of the instance.
            unsafe { instance.destroy_instance(None) };
            return None;
        };
        Some(Self {
            entry,
            instance,
            physical,
            device,
            queue,
            family,
            instance_extensions: instance_extensions.to_vec(),
            device_extensions: device_extensions.to_vec(),
        })
    }

    pub(crate) fn context(&self) -> Option<DirectContext> {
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
    pub(crate) fn context(&self, instance_extensions: &[&str], device_extensions: &[&str]) -> Option<DirectContext> {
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
        direct_contexts::make_vulkan(&backend, None)
    }
}

impl Drop for Vk {
    fn drop(&mut self) {
        // SAFETY: the last owner of both; nothing made of them is left.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}
