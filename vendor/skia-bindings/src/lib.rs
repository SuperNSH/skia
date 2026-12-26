#![allow(non_upper_case_globals)]
#![allow(non_camel_case_types)]
#![allow(non_snake_case)]
#![allow(clippy::all)]
// why: rust-bindgen#1651 triggers deref_nullptr in generated layout tests.
#![allow(unknown_lints)]
#![allow(deref_nullptr)]
// why: GrVkBackendContext contains u128 fields on macOS.
#![allow(improper_ctypes)]
#![allow(dead_code)]
#![allow(unsafe_op_in_unsafe_fn)]

#[cfg(feature = "gpu")]
compile_error!(
    "feature `gpu` has been renamed to `ganesh`; replace `gpu` with `ganesh`. The `vulkan` and `metal` features require either `ganesh` or `graphite`."
);

#[cfg(all(
    any(feature = "vulkan", feature = "metal"),
    not(any(feature = "ganesh", feature = "graphite"))
))]
compile_error!(
    "the `vulkan` and `metal` features require at least one rendering engine: `ganesh` or `graphite`"
);

// why: clang 18 changes std::__1/std::__2 mangling; pairs with ITEM_RENAMES in skia_bindgen.rs.
type std___1_string_view = std_string_view;
type std___2_string_view = std_string_view;
type std___1_string = std_string;
type std___2_string = std_string;

include!(concat!(env!("OUT_DIR"), "/skia/bindings.rs"));

mod defaults;
#[allow(unused_imports)]
pub use defaults::*;

mod impls;

#[cfg(feature = "textlayout")]
pub mod icu;

#[allow(unused_imports)]
#[doc(hidden)]
#[cfg(feature = "use-system-jpeg-turbo")]
use mozjpeg_sys;

#[cfg(feature = "ganesh")]
#[repr(C)]
pub struct RustPersistentCacheParam {
    pub data: *mut core::ffi::c_void,
    pub drop: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    pub load: Option<unsafe extern "C" fn(*mut core::ffi::c_void, *const SkData) -> *mut SkData>,
    pub store: Option<
        unsafe extern "C" fn(
            *mut core::ffi::c_void,
            *const SkData,
            *const SkData,
            *const core::ffi::c_char,
            usize,
        ),
    >,
}

#[cfg(feature = "ganesh")]
unsafe extern "C" {
    pub fn C_RustPersistentCache_New(
        param: *const RustPersistentCacheParam,
    ) -> *mut GrContextOptions_PersistentCache;
    pub fn C_RustPersistentCache_Delete(cache: *mut GrContextOptions_PersistentCache);
}
