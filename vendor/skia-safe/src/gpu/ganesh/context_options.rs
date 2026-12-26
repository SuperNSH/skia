use std::{
    borrow::Cow,
    ffi::c_void,
    fmt,
    os::raw,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

use skia_bindings::{self as sb, GrContextOptions};

use crate::{Data, gpu::DriverBugWorkarounds, prelude::*};

pub use skia_bindings::GrContextOptions_Enable as Enable;
variant_name!(Enable::Yes);

pub use skia_bindings::GrContextOptions_ShaderCacheStrategy as ShaderCacheStrategy;
variant_name!(ShaderCacheStrategy::BackendSource);

pub trait PersistentCache: Send + Sync + 'static {
    fn load(&self, key: &Data) -> Option<Data>;
    fn store(&self, key: &Data, data: &Data, description: &str);
}

pub struct PersistentCacheHandle(ptr::NonNull<sb::GrContextOptions_PersistentCache>);

// SAFETY: PersistentCache requires Send + Sync + 'static, and C++ forwards calls without retaining Rust references across drop.
unsafe impl Send for PersistentCacheHandle {}
// SAFETY: PersistentCache requires Send + Sync + 'static, and C++ forwards calls without retaining Rust references across drop.
unsafe impl Sync for PersistentCacheHandle {}

impl fmt::Debug for PersistentCacheHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PersistentCacheHandle")
            .field(&self.0)
            .finish()
    }
}

impl Drop for PersistentCacheHandle {
    fn drop(&mut self) {
        // SAFETY: self.0 was returned by C_RustPersistentCache_New and is uniquely owned by this handle.
        unsafe { sb::C_RustPersistentCache_Delete(self.0.as_ptr()) }
    }
}

impl PersistentCacheHandle {
    pub fn new<C: PersistentCache>(cache: C) -> Self {
        Self::from_boxed(Box::new(cache))
    }

    pub fn from_boxed(cache: Box<dyn PersistentCache>) -> Self {
        let param = sb::RustPersistentCacheParam {
            data: Box::into_raw(Box::new(cache)).cast(),
            drop: Some(drop_cache),
            load: Some(load_cache),
            store: Some(store_cache),
        };
        // SAFETY: param holds valid callbacks and ownership of the outer Box passes to C++.
        let ptr = unsafe { sb::C_RustPersistentCache_New(&param) };
        Self(ptr::NonNull::new(ptr).expect("C_RustPersistentCache_New returned null"))
    }

    pub fn as_ptr(&self) -> *mut sb::GrContextOptions_PersistentCache {
        self.0.as_ptr()
    }
}

unsafe extern "C" fn drop_cache(data: *mut c_void) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !data.is_null() {
            // SAFETY: data was produced by Box::into_raw(Box::new(cache)) in from_boxed and is dropped once by ~RustPersistentCache.
            drop(unsafe { Box::from_raw(data.cast::<Box<dyn PersistentCache>>()) });
        }
    }));
}

unsafe extern "C" fn load_cache(data: *mut c_void, key: *const sb::SkData) -> *mut sb::SkData {
    catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() || key.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: data stays alive until ~RustPersistentCache runs and key is borrowed for this call.
        let cache = unsafe { &*data.cast::<Box<dyn PersistentCache>>() };
        let Some(key) = Data::from_unshared_ptr(key.cast_mut()) else {
            return ptr::null_mut();
        };
        cache
            .load(&key)
            .map(IntoPtr::into_ptr)
            .unwrap_or(ptr::null_mut())
    }))
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn store_cache(
    data: *mut c_void,
    key: *const sb::SkData,
    value: *const sb::SkData,
    desc: *const raw::c_char,
    desc_len: usize,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() || key.is_null() || value.is_null() {
            return;
        }
        // SAFETY: data stays alive until ~RustPersistentCache runs; key, value, and desc are borrowed for this call.
        let cache = unsafe { &*data.cast::<Box<dyn PersistentCache>>() };
        let Some(key) = Data::from_unshared_ptr(key.cast_mut()) else {
            return;
        };
        let Some(value) = Data::from_unshared_ptr(value.cast_mut()) else {
            return;
        };
        let description = if desc.is_null() || desc_len == 0 {
            Cow::Borrowed("")
        } else {
            // SAFETY: C++ passes a valid byte buffer of length desc_len for the duration of this call.
            String::from_utf8_lossy(unsafe { slice::from_raw_parts(desc.cast::<u8>(), desc_len) })
        };
        cache.store(&key, &value, &description);
    }));
}

#[repr(C)]
#[derive(Debug)]
pub struct ContextOptions {
    context_delete_context: sb::GrDirectContextDestroyedContext,
    context_delete_proc: sb::GrDirectContextDestroyedProc,
    executor: *mut sb::SkExecutor,
    // why: GrContextOptions stores a non-owning raw pointer, so the PersistentCacheHandle must outlive every DirectContext built from it.
    persistent_cache: *mut sb::GrContextOptions_PersistentCache,
    shader_error_handler: *mut sb::GrContextOptions_ShaderErrorHandler,
    pub minimum_staging_buffer_size: usize,
    pub glyph_cache_texture_maximum_bytes: usize,
    pub skip_gl_error_checks: Enable,
    pub allow_multiple_glyph_cache_textures: Enable,
    pub use_draw_instead_of_clear: Enable,
    pub reduce_ops_task_splitting: Enable,
    pub shader_cache_strategy: ShaderCacheStrategy,
    pub max_texture_size_override: raw::c_int,
    pub buffer_map_threshold: raw::c_int,
    pub runtime_program_cache_size: raw::c_int,
    pub internal_multisample_count: raw::c_int,
    pub max_cached_vulkan_secondary_command_buffers: raw::c_int,
    pub min_distance_field_font_size: f32,
    pub glyphs_as_paths_font_size: f32,
    pub driver_bug_workarounds: DriverBugWorkarounds,
    pub do_manual_mipmapping: bool,
    pub disable_coverage_counting_paths: bool,
    pub disable_distance_field_paths: bool,
    pub allow_path_mask_caching: bool,
    pub disable_gpu_yuv_conversion: bool,
    pub avoid_stencil_buffers: bool,
    pub sharpen_mipmapped_textures: bool,
    pub prefer_external_images_over_es3: bool,
    pub disable_driver_correctness_workarounds: bool,
    pub suppress_mipmap_support: bool,
    pub disable_tessellation_path_renderer: bool,
    pub enable_experimental_hardware_tessellation: bool,
    pub support_bilerp_from_glyph_atlas: bool,
    pub reduced_shader_variations: bool,
    pub allow_msaa_on_new_intel: bool,
    pub allow_msaa_on_imagination: bool,
    pub always_use_text_storage_when_available: bool,
    pub suppress_prints: bool,
}
unsafe_send_sync!(ContextOptions);

impl Default for ContextOptions {
    fn default() -> Self {
        Self::construct(|ptr| unsafe { sb::C_GrContextOptions_Construct(ptr) })
    }
}

impl ContextOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_persistent_cache(&mut self, cache: Option<&PersistentCacheHandle>) -> &mut Self {
        self.persistent_cache = cache.map_or(ptr::null_mut(), PersistentCacheHandle::as_ptr);
        self
    }
}

native_transmutable!(GrContextOptions, ContextOptions);
