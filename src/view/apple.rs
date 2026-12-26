use std::{
    cell::Cell,
    sync::{Arc, Mutex, OnceLock, atomic::Ordering},
};

use objc2::{
    AnyThread, DefinedClass, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, AnyProtocol, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandBufferDescriptor, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice,
    MTLDrawable, MTLPixelFormat,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use skia_safe::{
    Color4f, ColorType,
    gpu::{
        self, DirectContext, FlushInfo, SurfaceOrigin, SyncCpu, backend_render_targets, direct_contexts,
        ganesh::context_options::PersistentCacheHandle, mtl,
    },
    surfaces,
};

use super::queue::Queue;
use crate::shader_cache;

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
) -> Option<(DirectContext, Option<PersistentCacheHandle>)> {
    let mut options = gpu::ContextOptions::default();
    let namespace = shader_cache::CacheNamespace::metal(device);
    let persistent_cache = shader_cache::attach(&mut options, &namespace);
    // SAFETY: live objects, which Skia retains.
    let backend = unsafe {
        mtl::BackendContext::new(std::ptr::from_ref(device) as mtl::Handle, std::ptr::from_ref(queue) as mtl::Handle)
    };
    let context = direct_contexts::make_metal(&backend, Some(&options))?;
    Some((context, persistent_cache))
}

struct Drawable(Retained<ProtocolObject<dyn MTLDrawable>>);
// SAFETY: MTLDrawable is retained/released atomically and only passed to presentDrawable: when committing.
unsafe impl Send for Drawable {}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CbEvent {
    Create(usize),
    Present(usize),
    Commit(usize),
}

#[cfg(test)]
#[derive(Default, Clone)]
struct Counters {
    created: usize,
    committed: usize,
    presented: usize,
    fallbacks: usize,
    events: Vec<CbEvent>,
}

#[derive(Default)]
struct ProxyState {
    pending_drawable: Mutex<Option<Drawable>>,
    #[cfg(test)]
    next_id: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    counters: Mutex<Counters>,
}

impl ProxyState {
    fn arm(&self, drawable: Retained<ProtocolObject<dyn MTLDrawable>>) {
        *self.pending_drawable.lock().unwrap_or_else(|e| e.into_inner()) = Some(Drawable(drawable));
    }

    fn take_drawable(&self) -> Option<Drawable> {
        self.pending_drawable.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    #[cfg(test)]
    fn next_cb_id(&self) -> usize {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut counters = self.counters.lock().unwrap_or_else(|e| e.into_inner());
        counters.created += 1;
        counters.events.push(CbEvent::Create(id));
        id
    }

    #[cfg(test)]
    fn record_present(&self, id: usize) {
        let mut counters = self.counters.lock().unwrap_or_else(|e| e.into_inner());
        counters.presented += 1;
        counters.events.push(CbEvent::Present(id));
    }

    #[cfg(test)]
    fn record_commit(&self, id: usize) {
        let mut counters = self.counters.lock().unwrap_or_else(|e| e.into_inner());
        counters.committed += 1;
        counters.events.push(CbEvent::Commit(id));
    }

    #[cfg(test)]
    fn record_fallback(&self) {
        self.counters.lock().unwrap_or_else(|e| e.into_inner()).fallbacks += 1;
    }

    #[cfg(test)]
    fn clear_counters(&self) {
        *self.counters.lock().unwrap_or_else(|e| e.into_inner()) = Counters::default();
    }

    #[cfg(test)]
    fn snapshot(&self) -> Counters {
        self.counters.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct ProxyCommandBufferIvars {
    real: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    state: Arc<ProxyState>,
    #[cfg(test)]
    id: usize,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and ProxyCommandBuffer does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = ProxyCommandBufferIvars]
    struct ProxyCommandBuffer;

    unsafe impl NSObjectProtocol for ProxyCommandBuffer {}

    impl ProxyCommandBuffer {
        #[unsafe(method(commit))]
        fn commit(&self) {
            let drawable = self.ivars().state.take_drawable();
            if let Some(drawable) = &drawable {
                self.ivars().real.presentDrawable(&drawable.0);
                #[cfg(test)]
                self.ivars().state.record_present(self.ivars().id);
            }
            #[cfg(test)]
            self.ivars().state.record_commit(self.ivars().id);
            self.ivars().real.commit();
            drop(drawable);
        }

        #[unsafe(method_id(forwardingTargetForSelector:))]
        fn forwarding_target_for_selector(&self, _sel: Sel) -> Option<Retained<AnyObject>> {
            let target: &AnyObject = (*self.ivars().real).as_ref();
            Some(target.retain())
        }

        #[unsafe(method(respondsToSelector:))]
        fn responds_to_selector(&self, sel: Sel) -> bool {
            // SAFETY: NSObject's respondsToSelector: takes a Sel and returns BOOL.
            let super_responds: bool = unsafe { msg_send![super(self), respondsToSelector: sel] };
            super_responds || self.ivars().real.respondsToSelector(sel)
        }

        #[unsafe(method(conformsToProtocol:))]
        fn conforms_to_protocol(&self, protocol: Option<&AnyProtocol>) -> bool {
            protocol.is_some_and(|protocol| {
                // SAFETY: NSObject's conformsToProtocol: takes a Protocol* and returns BOOL.
                let super_conforms: bool = unsafe { msg_send![super(self), conformsToProtocol: protocol] };
                super_conforms || self.ivars().real.conformsToProtocol(protocol)
            })
        }
    }
);

impl ProxyCommandBuffer {
    fn new(real: Retained<ProtocolObject<dyn MTLCommandBuffer>>, state: Arc<ProxyState>) -> Retained<Self> {
        #[cfg(test)]
        let id = state.next_cb_id();
        let this = Self::alloc().set_ivars(ProxyCommandBufferIvars {
            real,
            state,
            #[cfg(test)]
            id,
        });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

struct ProxyQueueIvars {
    real: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    state: Arc<ProxyState>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and ProxyQueue does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = ProxyQueueIvars]
    struct ProxyQueue;

    unsafe impl NSObjectProtocol for ProxyQueue {}

    impl ProxyQueue {
        #[unsafe(method_id(commandBuffer))]
        fn command_buffer(&self) -> Option<Retained<ProxyCommandBuffer>> {
            self.ivars().real.commandBuffer().map(|real| self.wrap(real))
        }

        #[unsafe(method_id(commandBufferWithUnretainedReferences))]
        fn command_buffer_with_unretained_references(&self) -> Option<Retained<ProxyCommandBuffer>> {
            self.ivars().real.commandBufferWithUnretainedReferences().map(|real| self.wrap(real))
        }

        #[unsafe(method_id(commandBufferWithDescriptor:))]
        fn command_buffer_with_descriptor(
            &self,
            descriptor: &MTLCommandBufferDescriptor,
        ) -> Option<Retained<ProxyCommandBuffer>> {
            self.ivars().real.commandBufferWithDescriptor(descriptor).map(|real| self.wrap(real))
        }

        #[unsafe(method_id(forwardingTargetForSelector:))]
        fn forwarding_target_for_selector(&self, _sel: Sel) -> Option<Retained<AnyObject>> {
            let target: &AnyObject = (*self.ivars().real).as_ref();
            Some(target.retain())
        }

        #[unsafe(method(respondsToSelector:))]
        fn responds_to_selector(&self, sel: Sel) -> bool {
            if sel == sel!(commandBufferWithDescriptor:) {
                self.ivars().real.respondsToSelector(sel)
            } else {
                // SAFETY: NSObject's respondsToSelector: takes a Sel and returns BOOL.
                let super_responds: bool = unsafe { msg_send![super(self), respondsToSelector: sel] };
                super_responds || self.ivars().real.respondsToSelector(sel)
            }
        }

        #[unsafe(method(conformsToProtocol:))]
        fn conforms_to_protocol(&self, protocol: Option<&AnyProtocol>) -> bool {
            protocol.is_some_and(|protocol| {
                // SAFETY: NSObject's conformsToProtocol: takes a Protocol* and returns BOOL.
                let super_conforms: bool = unsafe { msg_send![super(self), conformsToProtocol: protocol] };
                super_conforms || self.ivars().real.conformsToProtocol(protocol)
            })
        }
    }
);

impl ProxyQueue {
    fn new(real: Retained<ProtocolObject<dyn MTLCommandQueue>>, state: Arc<ProxyState>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ProxyQueueIvars { real, state });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn wrap(&self, real: Retained<ProtocolObject<dyn MTLCommandBuffer>>) -> Retained<ProxyCommandBuffer> {
        ProxyCommandBuffer::new(real, Arc::clone(&self.ivars().state))
    }

    fn as_command_queue(&self) -> &ProtocolObject<dyn MTLCommandQueue> {
        let ptr = std::ptr::from_ref(self).cast::<ProtocolObject<dyn MTLCommandQueue>>();
        // SAFETY: ProxyQueue forwards MTLCommandQueue selectors and protocol queries to the underlying queue.
        unsafe { &*ptr }
    }
}

// why: Skia's prebuilt public Metal API hides the internal MTLCommandBuffer, so the proxy attaches presentDrawable: before commit to present in one command buffer.
struct Gpu {
    real_queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    _proxy_queue: Retained<ProxyQueue>,
    state: Arc<ProxyState>,
    context: DirectContext,
    _persistent_cache: Option<PersistentCacheHandle>,
}

impl Gpu {
    fn new() -> Option<Self> {
        let device = device()?;
        let real_queue = device.newCommandQueue()?;
        let state = Arc::new(ProxyState::default());
        let proxy_queue = ProxyQueue::new(real_queue.clone(), Arc::clone(&state));
        let (context, persistent_cache) =
            objc2::rc::autoreleasepool(|_| context(device, proxy_queue.as_command_queue()))?;
        Some(Self { real_queue, _proxy_queue: proxy_queue, state, context, _persistent_cache: persistent_cache })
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
        self.context
            .flush_surface_with_access(&mut surface, surfaces::BackendSurfaceAccess::Present, &FlushInfo::default())
            .ok()?;
        drop(surface);
        self.submit_and_present(&drawable, |context| context.submit(SyncCpu::No))?;
        super::FRAMES.fetch_add(1, Ordering::Relaxed);
        Some(())
    }

    fn submit_and_present(
        &mut self,
        drawable: &ProtocolObject<dyn CAMetalDrawable>,
        submit: impl FnOnce(&mut DirectContext) -> bool,
    ) -> Option<()> {
        let mtl_drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(drawable);
        self.state.arm(mtl_drawable.retain());
        let submitted = submit(&mut self.context);
        let unconsumed = self.state.take_drawable();
        if !submitted {
            return None;
        }
        if let Some(drawable) = unconsumed {
            let commands = self.real_queue.commandBuffer()?;
            commands.presentDrawable(&drawable.0);
            commands.commit();
            #[cfg(test)]
            self.state.record_fallback();
        }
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

    #[test]
    fn a_draw_presents_in_a_single_command_buffer() {
        let layer = CAMetalLayer::new();
        prepare(&layer);
        layer.setDrawableSize(CGSize::new(4.0, 4.0));
        let mut gpu = Gpu::new().expect("a Metal device");
        let picture = crate::canvas::record(skia_safe::Rect::from_wh(4., 4.), |c| {
            c.clear(skia_safe::Color::RED);
            Ok(())
        })
        .unwrap();
        let id = u32::MAX - 6;
        super::super::show(id, picture, false);
        gpu.state.clear_counters();
        assert_eq!(objc2::rc::autoreleasepool(|_| gpu.draw(id, &layer, 1.0)), Some(()));
        let counters = gpu.state.snapshot();
        assert_eq!((counters.created, counters.committed, counters.presented, counters.fallbacks), (1, 1, 1, 0));
        let Some(CbEvent::Create(cb_id)) = counters.events.first().copied() else {
            panic!("expected Create event first, got {:?}", counters.events);
        };
        assert_eq!(counters.events, vec![CbEvent::Create(cb_id), CbEvent::Present(cb_id), CbEvent::Commit(cb_id)]);
        assert!(gpu.state.take_drawable().is_none());
        forget(id);
    }

    #[test]
    fn a_present_falls_back_when_submit_commits_no_command_buffer() {
        let layer = CAMetalLayer::new();
        prepare(&layer);
        layer.setDrawableSize(CGSize::new(4.0, 4.0));
        let mut gpu = Gpu::new().expect("a Metal device");
        objc2::rc::autoreleasepool(|_| {
            let drawable = layer.nextDrawable().expect("a drawable");
            gpu.state.clear_counters();
            assert_eq!(gpu.submit_and_present(&drawable, |context| context.submit(SyncCpu::No)), Some(()));
            let counters = gpu.state.snapshot();
            assert_eq!((counters.created, counters.committed, counters.presented, counters.fallbacks), (0, 0, 0, 1));
            assert!(counters.events.is_empty());
            assert!(gpu.state.take_drawable().is_none());
        });
    }
}
