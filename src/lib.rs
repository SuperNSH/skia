#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
mod adreno;
#[cfg(not(target_arch = "wasm32"))]
mod animated;
#[cfg(not(target_arch = "wasm32"))]
mod args;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod bench;
#[cfg(not(target_arch = "wasm32"))]
mod canvas;
#[cfg(not(target_arch = "wasm32"))]
mod errors;
#[cfg(not(target_arch = "wasm32"))]
mod gpu;
#[cfg(not(target_arch = "wasm32"))]
pub mod interop;
#[cfg(not(target_arch = "wasm32"))]
mod objects;
#[cfg(not(target_arch = "wasm32"))]
mod paint;
#[cfg(not(target_arch = "wasm32"))]
mod paragraph;
#[cfg(not(target_arch = "wasm32"))]
mod path;
#[cfg(not(target_arch = "wasm32"))]
mod prop;
#[cfg(not(target_arch = "wasm32"))]
mod scene;
#[cfg(not(target_arch = "wasm32"))]
mod shader_cache;
#[cfg(not(target_arch = "wasm32"))]
mod shapes;
#[cfg(not(target_arch = "wasm32"))]
mod skottie;
#[cfg(not(target_arch = "wasm32"))]
mod value;
#[cfg(not(target_arch = "wasm32"))]
mod video;
#[cfg(not(target_arch = "wasm32"))]
mod view;
#[cfg(any(target_os = "linux", target_os = "android", windows))]
mod vulkan;

#[cfg(test)]
pub(crate) fn no_gpu(what: &str) {
    #[cfg(target_os = "android")]
    if vulkan::any_refused() {
        eprintln!("{what}: skipped, the Vulkan driver of this device is refused because it compiles no shader");
        return;
    }
    assert!(std::env::var_os("NSH_SKIA_REQUIRE_GPU").is_none(), "{what}, and NSH_SKIA_REQUIRE_GPU is set");
    eprintln!("{what}: skipped");
}

use nsh_core::{platform::Os, prelude::*};

#[cfg(target_os = "android")]
pub use view::android::*;
#[cfg(target_os = "ios")]
pub use view::ios::*;
#[cfg(target_os = "linux")]
pub use view::linux::*;
#[cfg(target_os = "macos")]
pub use view::macos::*;
#[cfg(windows)]
pub use view::windows::*;

#[native_module("nsh-skia/native")]
fn native(registry: &mut Registry) {
    register(registry);
    registry.assets_for(&[Os::Web], include!(concat!(env!("OUT_DIR"), "/nsh_npm_assets.rs")));
}

#[cfg(target_arch = "wasm32")]
fn register(_registry: &mut Registry) {}

#[cfg(not(target_arch = "wasm32"))]
fn register(registry: &mut Registry) {
    registry
        .class::<animated::SkAnimatedImage>()
        .class::<canvas::SkCanvas>()
        .class::<canvas::SkPictureRecorder>()
        .class::<canvas::SkSurface>()
        .class::<gpu::SkNativeDevice>()
        .class::<objects::SkColorFilter>()
        .class::<objects::SkData>()
        .class::<objects::SkFont>()
        .class::<objects::SkFontMgr>()
        .class::<objects::SkImage>()
        .class::<objects::SkImageFilter>()
        .class::<objects::SkMaskFilter>()
        .class::<objects::SkMatrix>()
        .class::<objects::SkPathEffect>()
        .class::<objects::SkPicture>()
        .class::<objects::SkRuntimeEffect>()
        .class::<objects::SkRuntimeShaderBuilder>()
        .class::<objects::SkShader>()
        .class::<objects::SkSvg>()
        .class::<objects::SkTextBlob>()
        .class::<objects::SkTypeface>()
        .class::<objects::SkVertices>()
        .class::<paint::SkPaint>()
        .class::<paragraph::SkParagraph>()
        .class::<paragraph::SkParagraphBuilder>()
        .class::<paragraph::SkTypefaceFontProvider>()
        .class::<path::SkContourMeasure>()
        .class::<path::SkContourMeasureIter>()
        .class::<path::SkPath>()
        .class::<path::SkPathBuilder>()
        .class::<scene::SkNode>()
        .class::<shapes::SkShapeBlob>()
        .class::<skottie::SkSkottie>()
        .class::<video::SkVideo>()
        .module::<view::SkiaHost>()
        .register::<view::SkiaImage>();
}
