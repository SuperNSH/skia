use std::{
    cell::Cell,
    sync::{OnceLock, atomic::Ordering},
};

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_metal::{MTLCommandBuffer, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLPixelFormat};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use skia_safe::{
    Color4f, ColorType,
    gpu::{self, DirectContext, SurfaceOrigin, backend_render_targets, direct_contexts, mtl},
};

use super::queue::Queue;

#[derive(Clone)]
struct Layer(Retained<CAMetalLayer>, f64);
// SAFETY: CAMetalLayer's drawables may be taken on another thread than the main one.
unsafe impl Send for Layer {}

fn work() -> &'static Queue<Layer> {
    static WORK: OnceLock<Queue<Layer>> = OnceLock::new();
    WORK.get_or_init(|| {
        std::thread::Builder::new().name("nsh-skia".into()).spawn(render_loop).expect("a thread");
        Queue::default()
    })
}

pub(crate) fn redraw(id: u32) {
    work().redraw(id);
}

pub(crate) fn show(id: u32, layer: Retained<CAMetalLayer>, size: CGSize, scale: f64) {
    layer.setContentsScale(scale);
    layer.setDrawableSize(CGSize::new((size.width * scale).round(), (size.height * scale).round()));
    work().show(id, Layer(layer, scale));
}

pub(crate) fn forget(id: u32) {
    work().forget(id);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShownAction {
    Skip,
    Forget(u32),
    Show,
}

#[derive(Default)]
pub(crate) struct ShownCache(Cell<Option<(u32, u64, u64, u64)>>);

impl ShownCache {
    pub(crate) fn update(&self, next: Option<(u32, f64, f64, f64)>) -> ShownAction {
        let Some((id, width, height, scale)) = next else {
            return self.forget().map_or(ShownAction::Skip, ShownAction::Forget);
        };
        let key = (id, width.to_bits(), height.to_bits(), scale.to_bits());
        if self.0.get() == Some(key) {
            return ShownAction::Skip;
        }
        self.0.set(Some(key));
        ShownAction::Show
    }

    pub(crate) fn forget(&self) -> Option<u32> {
        self.0.take().map(|(id, _, _, _)| id)
    }
}

pub(crate) fn prepare(layer: &CAMetalLayer) {
    layer.setDevice(device());
    layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    layer.setFramebufferOnly(true);
    layer.setOpaque(false);
    // SAFETY: a constant of CoreGraphics.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    layer.setColorspace(srgb.as_deref());
}

fn render_loop() {
    // SAFETY: sets the QoS class of the calling thread only.
    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
    let mut gpu = None;
    loop {
        let (_, Some((id, Layer(layer, scale)))) = work().next() else { continue };
        if gpu.is_none() {
            gpu = Gpu::new();
        }
        match &mut gpu {
            Some(gpu) => objc2::rc::autoreleasepool(|_| gpu.draw(id, &layer, scale)),
            None => {
                eprintln!("nsh-skia: no Metal device: canvases draw nothing");
                return;
            }
        };
    }
}

pub(crate) fn device() -> Option<&'static ProtocolObject<dyn MTLDevice>> {
    static DEVICE: OnceLock<Option<Retained<ProtocolObject<dyn MTLDevice>>>> = OnceLock::new();
    DEVICE.get_or_init(|| MTLCreateSystemDefaultDevice()).as_deref()
}

pub(crate) fn context(
    device: &ProtocolObject<dyn MTLDevice>,
    queue: &ProtocolObject<dyn MTLCommandQueue>,
) -> Option<DirectContext> {
    // SAFETY: live objects, which Skia retains.
    let backend = unsafe {
        mtl::BackendContext::new(std::ptr::from_ref(device) as mtl::Handle, std::ptr::from_ref(queue) as mtl::Handle)
    };
    direct_contexts::make_metal(&backend, None)
}

struct Gpu {
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    context: DirectContext,
}

impl Gpu {
    fn new() -> Option<Self> {
        let device = device()?;
        let queue = device.newCommandQueue()?;
        Some(Self { context: context(device, &queue)?, queue })
    }

    fn draw(&mut self, id: u32, layer: &CAMetalLayer, scale: f64) -> Option<()> {
        let super::Frame { picture, reads_target, device_independent_fonts } = super::frame(id)?;
        if layer.framebufferOnly() == reads_target {
            // why: Ganesh copies the drawable for backdrop filters and dst-reading blends; framebufferOnly forbids it.
            layer.setFramebufferOnly(!reads_target);
        }
        let drawable = layer.nextDrawable()?;
        let texture = drawable.texture();
        let size =
            (objc2_metal::MTLTexture::width(&*texture) as i32, objc2_metal::MTLTexture::height(&*texture) as i32);
        // SAFETY: the texture lives until the command buffer presenting it is done.
        let info = unsafe { mtl::TextureInfo::new(Retained::as_ptr(&texture) as mtl::Handle) };
        let target = backend_render_targets::make_mtl(size, &info);
        let props = super::surface_props(device_independent_fonts);
        let mut surface = gpu::surfaces::wrap_backend_render_target(
            &mut self.context,
            &target,
            SurfaceOrigin::TopLeft,
            ColorType::BGRA8888,
            None,
            props.as_ref(),
        )?;
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
        canvas.scale((scale as f32, scale as f32));
        canvas.draw_picture(&picture, None, None);
        self.context.flush_and_submit().ok()?;
        drop(surface);
        let commands = self.queue.commandBuffer()?;
        commands.presentDrawable(ProtocolObject::from_ref(&*drawable));
        commands.commit();
        super::FRAMES.fetch_add(1, Ordering::Relaxed);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_cache_skips_unchanged_and_forgets_only_when_previously_shown() {
        let cache = ShownCache::default();
        assert_eq!(cache.update(None), ShownAction::Skip);
        assert_eq!(cache.forget(), None);
        assert_eq!(cache.update(Some((1, 100.0, 50.0, 2.0))), ShownAction::Show);
        assert_eq!(cache.update(Some((1, 100.0, 50.0, 2.0))), ShownAction::Skip);
        assert_eq!(cache.update(Some((1, 100.5, 50.0, 2.0))), ShownAction::Show);
        assert_eq!(cache.update(Some((1, 100.5, 51.0, 2.0))), ShownAction::Show);
        assert_eq!(cache.update(Some((1, 100.5, 51.0, 3.0))), ShownAction::Show);
        assert_eq!(cache.update(Some((2, 100.5, 51.0, 3.0))), ShownAction::Show);
        assert_eq!(cache.update(None), ShownAction::Forget(2));
        assert_eq!(cache.update(None), ShownAction::Skip);
        assert_eq!(cache.update(Some((2, 100.5, 51.0, 3.0))), ShownAction::Show);
        assert_eq!(cache.forget(), Some(2));
        assert_eq!(cache.forget(), None);
        assert_eq!(cache.update(None), ShownAction::Skip);
    }

    #[test]
    fn a_layer_is_framebuffer_only_unless_its_picture_reads_it() {
        let layer = CAMetalLayer::new();
        prepare(&layer);
        assert!(layer.framebufferOnly());
        layer.setDrawableSize(CGSize::new(4.0, 4.0));
        let mut gpu = Gpu::new().expect("a Metal device");
        let picture = crate::canvas::record(skia_safe::Rect::from_wh(4., 4.), |c| {
            c.clear(skia_safe::Color::RED);
            Ok(())
        })
        .unwrap();
        let id = u32::MAX - 1;
        for reads in [false, true, false] {
            super::super::show(id, picture.clone(), reads);
            assert_eq!(objc2::rc::autoreleasepool(|_| gpu.draw(id, &layer, 1.0)), Some(()));
            assert_eq!(layer.framebufferOnly(), !reads);
        }
        forget(id);
    }

    #[test]
    fn a_metal_surface_uses_device_independent_fonts_when_requested() {
        let layer = CAMetalLayer::new();
        prepare(&layer);
        layer.setDrawableSize(CGSize::new(4.0, 4.0));
        let mut gpu = Gpu::new().expect("a Metal device");
        objc2::rc::autoreleasepool(|_| {
            let drawable = layer.nextDrawable().expect("a drawable");
            let texture = drawable.texture();
            let size =
                (objc2_metal::MTLTexture::width(&*texture) as i32, objc2_metal::MTLTexture::height(&*texture) as i32);
            // SAFETY: the texture lives for the duration of this scope.
            let info = unsafe { mtl::TextureInfo::new(Retained::as_ptr(&texture) as mtl::Handle) };
            let target = backend_render_targets::make_mtl(size, &info);
            for enabled in [false, true] {
                let props = super::super::surface_props(enabled);
                let surface = gpu::surfaces::wrap_backend_render_target(
                    &mut gpu.context,
                    &target,
                    SurfaceOrigin::TopLeft,
                    ColorType::BGRA8888,
                    None,
                    props.as_ref(),
                )
                .expect("a surface");
                assert_eq!(surface.props().is_use_device_independent_fonts(), enabled);
            }
        });
    }
}
