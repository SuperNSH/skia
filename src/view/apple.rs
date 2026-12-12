use std::sync::{OnceLock, atomic::Ordering};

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

pub(crate) fn prepare(layer: &CAMetalLayer) {
    layer.setDevice(device());
    layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    // why: Ganesh copies the drawable for backdrop filters and dst-reading blends; framebufferOnly forbids it.
    layer.setFramebufferOnly(false);
    layer.setOpaque(false);
    // SAFETY: a constant of CoreGraphics.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    layer.setColorspace(srgb.as_deref());
}

fn render_loop() {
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
        let picture = super::picture(id)?;
        let drawable = layer.nextDrawable()?;
        let texture = drawable.texture();
        let size =
            (objc2_metal::MTLTexture::width(&*texture) as i32, objc2_metal::MTLTexture::height(&*texture) as i32);
        // SAFETY: the texture lives until the command buffer presenting it is done.
        let info = unsafe { mtl::TextureInfo::new(Retained::as_ptr(&texture) as mtl::Handle) };
        let target = backend_render_targets::make_mtl(size, &info);
        let mut surface = gpu::surfaces::wrap_backend_render_target(
            &mut self.context,
            &target,
            SurfaceOrigin::TopLeft,
            ColorType::BGRA8888,
            None,
            None,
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
