use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char, c_void},
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use nsh_core::{JsonValue, prelude::*};
use nsh_platform_linux::{
    ComponentContext, Components, NativeComponent,
    gtk4::{self as gtk, gdk, glib, prelude::*, subclass::prelude::ObjectSubclassIsExt},
};
use rustc_hash::FxHashMap;
use skia_safe::{
    Color4f, ColorType, Surface,
    gpu::{
        self, DirectContext, SurfaceOrigin, backend_render_targets, direct_contexts,
        ganesh::context_options::PersistentCacheHandle, gl,
    },
};

use super::linux_dmabuf as dmabuf;
use crate::shader_cache;

pub(crate) use super::linux_dmabuf::VIEW_DEVICE_EXTENSIONS;

static GL_VIEWS: AtomicBool = AtomicBool::new(false);

pub(crate) fn draws_with_gl() -> bool {
    GL_VIEWS.load(Ordering::Acquire)
}

mod imp {
    use std::cell::{Cell, RefCell};

    use nsh_platform_linux::gtk4::{self as gtk, gdk, glib, graphene, prelude::*, subclass::prelude::*};

    type ResizeCallback = Box<dyn Fn(i32, i32)>;

    #[derive(Default)]
    pub(super) struct DmabufSurface {
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        pub(super) on_resize: RefCell<Option<ResizeCallback>>,
        pub(super) last_size: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DmabufSurface {
        const NAME: &'static str = "NshSkiaDmabufSurface";
        type Type = super::DmabufSurface;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for DmabufSurface {}

    impl WidgetImpl for DmabufSurface {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if self.last_size.replace((width, height)) != (width, height)
                && let Some(on_resize) = self.on_resize.borrow().as_ref()
            {
                on_resize(width, height);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let width = self.obj().width();
            let height = self.obj().height();
            if width <= 0 || height <= 0 {
                return;
            }
            if let Some(texture) = self.texture.borrow().as_ref() {
                snapshot.append_texture(texture, &graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
            }
        }
    }
}

glib::wrapper! {
    struct DmabufSurface(ObjectSubclass<imp::DmabufSurface>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DmabufSurface {
    fn new(on_resize: impl Fn(i32, i32) + 'static) -> Self {
        let surface: Self = glib::Object::new();
        surface.set_can_target(false);
        surface.set_hexpand(true);
        surface.set_vexpand(true);
        *surface.imp().on_resize.borrow_mut() = Some(Box::new(on_resize));
        surface
    }

    fn set_texture(&self, texture: Option<&gdk::Texture>) {
        *self.imp().texture.borrow_mut() = texture.cloned();
        self.queue_draw();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BackendMode {
    Unknown,
    Dmabuf,
    Gl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Pending,
    Dmabuf,
    Gl,
}

type ShownKey = (u32, (u32, u32), u32);

struct ViewInner {
    overlay: gtk::Overlay,
    id: Cell<u32>,
    generation: Arc<AtomicU64>,
    size: Cell<(i32, i32)>,
    last_shown: Cell<Option<ShownKey>>,
    mode: Cell<ViewMode>,
    dmabuf_surface: RefCell<Option<DmabufSurface>>,
    gl_area: RefCell<Option<gtk::GLArea>>,
}

thread_local! {
    static BACKEND: Cell<BackendMode> = const { Cell::new(BackendMode::Unknown) };
    static AREAS: RefCell<FxHashMap<u32, gtk::GLArea>> = RefCell::default();
    static DMABUF_VIEWS: RefCell<FxHashMap<u32, Rc<ViewInner>>> = RefCell::default();
}

static PENDING: super::Pending = super::Pending::new();
static DMABUF_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn redraw(id: u32) {
    if DMABUF_ACTIVE.load(Ordering::Acquire) {
        dmabuf::redraw(id);
        return;
    }
    if !PENDING.mark(id) {
        return;
    }
    glib::idle_add_full(glib::Priority::DEFAULT, || {
        let ids = PENDING.take();
        AREAS.with_borrow(|a| {
            for id in ids {
                if let Some(area) = a.get(&id) {
                    area.queue_render();
                }
            }
        });
        glib::ControlFlow::Break
    });
}

pub(crate) fn forget(id: u32) {
    dmabuf::forget(id);
}

pub(crate) fn on_frame_ready(frame: dmabuf::FrameReady) {
    if BACKEND.get() != BackendMode::Dmabuf {
        return;
    }
    let Some(inner) = DMABUF_VIEWS.with_borrow(|views| views.get(&frame.id).cloned()) else {
        return;
    };
    if inner.mode.get() != ViewMode::Dmabuf
        || inner.id.get() != frame.id
        || !inner.overlay.is_mapped()
        || !dmabuf::is_current_generation(frame.generation, &inner.generation)
    {
        return;
    }
    let display = inner.overlay.display();
    match dmabuf::build_texture(&display, frame) {
        Ok(texture) => {
            if let Some(surface) = inner.dmabuf_surface.borrow().as_ref() {
                surface.set_texture(Some(&texture));
                super::FRAMES.fetch_add(1, Ordering::Relaxed);
            }
        }
        Err(err) => {
            log::warn!("nsh-skia: DMA-BUF texture build failed ({err}), falling back to GLArea");
            on_dmabuf_fallback();
        }
    }
}

pub(crate) fn on_dmabuf_fallback() {
    if BACKEND.get() == BackendMode::Gl {
        return;
    }
    DMABUF_ACTIVE.store(false, Ordering::Release);
    GL_VIEWS.store(true, Ordering::Release);
    BACKEND.set(BackendMode::Gl);
    let views: Vec<Rc<ViewInner>> = DMABUF_VIEWS.with_borrow_mut(|views| views.drain().map(|(_, v)| v).collect());
    for view in views {
        attach_gl(&view);
    }
}

fn hide_dmabuf(inner: &Rc<ViewInner>) {
    if let Some((prev_id, _, _)) = inner.last_shown.take() {
        inner.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(surface) = inner.dmabuf_surface.borrow().as_ref() {
            surface.set_texture(None);
        }
        dmabuf::forget(prev_id);
    }
}

fn sync_dmabuf(inner: &Rc<ViewInner>) {
    if BACKEND.get() == BackendMode::Gl {
        attach_gl(inner);
        return;
    }
    if inner.mode.get() != ViewMode::Dmabuf {
        return;
    }
    let id = inner.id.get();
    let (w, h) = inner.size.get();
    let scale = inner.overlay.scale_factor();
    if id == 0 || !inner.overlay.is_mapped() || w <= 0 || h <= 0 || scale <= 0 {
        hide_dmabuf(inner);
        return;
    }
    let (Some(pw), Some(ph)) = ((w as u32).checked_mul(scale as u32), (h as u32).checked_mul(scale as u32)) else {
        hide_dmabuf(inner);
        return;
    };
    let scale_f32 = scale as f32;
    let key = (id, (pw, ph), scale_f32.to_bits());
    if inner.last_shown.get() == Some(key) {
        return;
    }
    let generation = inner.generation.fetch_add(1, Ordering::AcqRel) + 1;
    inner.last_shown.set(Some(key));
    dmabuf::show(id, (pw, ph), scale_f32, generation, Arc::clone(&inner.generation));
}

fn make_gl_area(id: Rc<Cell<u32>>) -> gtk::GLArea {
    let area = gtk::GLArea::builder().hexpand(true).vexpand(true).auto_render(false).has_stencil_buffer(true).build();
    let gl: Rc<RefCell<Option<Gl>>> = Rc::default();
    let (shown, drawn) = (id, gl.clone());
    area.connect_render(move |area, _| {
        draw(area, &mut drawn.borrow_mut(), shown.get());
        glib::Propagation::Stop
    });
    area.connect_unrealize(move |area| {
        area.make_current();
        if let Some(mut state) = gl.take() {
            drop(state.surface.take());
            state.context.release_resources_and_abandon();
        }
    });
    area.connect_realize(|area| {
        if let Some(error) = area.error() {
            eprintln!("nsh-skia: no GL: {error}");
        }
    });
    area
}

fn attach_dmabuf(inner: &Rc<ViewInner>) {
    if inner.mode.get() == ViewMode::Dmabuf {
        sync_dmabuf(inner);
        return;
    }
    let weak = Rc::downgrade(inner);
    let surface = DmabufSurface::new(move |w, h| {
        if let Some(inner) = weak.upgrade() {
            inner.size.set((w, h));
            sync_dmabuf(&inner);
        }
    });
    inner.size.set((inner.overlay.width(), inner.overlay.height()));
    inner.overlay.set_child(Some(&surface));
    *inner.dmabuf_surface.borrow_mut() = Some(surface);
    inner.mode.set(ViewMode::Dmabuf);
    let id = inner.id.get();
    if id != 0 {
        DMABUF_VIEWS.with_borrow_mut(|views| {
            views.insert(id, Rc::clone(inner));
        });
    }
    sync_dmabuf(inner);
}

fn attach_gl(inner: &Rc<ViewInner>) {
    if inner.mode.get() == ViewMode::Gl {
        return;
    }
    inner.generation.fetch_add(1, Ordering::AcqRel);
    let prev_shown = inner.last_shown.take();
    if let Some(surface) = inner.dmabuf_surface.borrow_mut().take() {
        surface.set_texture(None);
    }
    let id = inner.id.get();
    if let Some((prev_id, _, _)) = prev_shown {
        dmabuf::forget(prev_id);
    } else if id != 0 {
        dmabuf::forget(id);
    }
    DMABUF_VIEWS.with_borrow_mut(|views| {
        if views.get(&id).is_some_and(|existing| Rc::ptr_eq(existing, inner)) {
            views.remove(&id);
        }
    });
    let area_id = Rc::new(Cell::new(id));
    let area = make_gl_area(area_id);
    inner.overlay.set_child(Some(&area));
    if id != 0 {
        AREAS.with_borrow_mut(|areas| {
            areas.insert(id, area.clone());
        });
        area.queue_render();
    }
    *inner.gl_area.borrow_mut() = Some(area);
    inner.mode.set(ViewMode::Gl);
}

fn ensure_backend(inner: &Rc<ViewInner>) {
    match BACKEND.get() {
        BackendMode::Unknown => {
            let display = inner.overlay.display();
            if dmabuf::probe(&display) {
                DMABUF_ACTIVE.store(true, Ordering::Release);
                BACKEND.set(BackendMode::Dmabuf);
                attach_dmabuf(inner);
            } else {
                DMABUF_ACTIVE.store(false, Ordering::Release);
                GL_VIEWS.store(true, Ordering::Release);
                BACKEND.set(BackendMode::Gl);
                attach_gl(inner);
            }
        }
        BackendMode::Dmabuf => attach_dmabuf(inner),
        BackendMode::Gl => attach_gl(inner),
    }
}

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

type GetProc = unsafe extern "C" fn(*const c_char) -> *const c_void;
type GetIntegerv = unsafe extern "C" fn(u32, *mut i32);
type GetString = unsafe extern "C" fn(u32) -> *const u8;

fn loaders() -> &'static [GetProc] {
    static LOADERS: OnceLock<Vec<GetProc>> = OnceLock::new();
    LOADERS.get_or_init(|| {
        [(c"libEGL.so.1", c"eglGetProcAddress"), (c"libGL.so.1", c"glXGetProcAddressARB")]
            .into_iter()
            .filter_map(|(lib, get)| {
                // SAFETY: dlsym gives null or the loader, which has this type.
                unsafe {
                    let lib = dlopen(lib.as_ptr(), 1);
                    if lib.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, Option<GetProc>>(dlsym(lib, get.as_ptr()))
                }
            })
            .collect()
    })
}

fn load_cstr(name: &CStr) -> *const c_void {
    // SAFETY: loaders accept a NUL-terminated C string.
    let mut found = loaders().iter().map(|get| unsafe { get(name.as_ptr()) });
    found.find(|f| !f.is_null()).unwrap_or(std::ptr::null())
}

fn gl_int(name: u32) -> Option<i32> {
    static GET: OnceLock<Option<GetIntegerv>> = OnceLock::new();
    // SAFETY: load_cstr gives null or glGetIntegerv, which has this type.
    let get = GET.get_or_init(|| unsafe { std::mem::transmute(load_cstr(c"glGetIntegerv")) }).as_ref()?;
    let mut v = 0;
    // SAFETY: a context is current.
    unsafe { get(name, &mut v) };
    Some(v)
}

const GL_DRAW_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_VENDOR: u32 = 0x1F00;
const GL_RENDERER: u32 = 0x1F01;
const GL_VERSION: u32 = 0x1F02;
const GL_RESOURCE_CACHE_LIMIT: usize = 64 * 1024 * 1024;

type Framebuffer = (u32, (i32, i32), bool);

struct Gl {
    surface: Option<(Framebuffer, Surface)>,
    context: DirectContext,
    _persistent_cache: Option<PersistentCacheHandle>,
}

fn gl_string(name: u32) -> String {
    static GET: OnceLock<Option<GetString>> = OnceLock::new();
    // SAFETY: load_cstr gives null or glGetString, which has this type.
    let Some(get) = GET.get_or_init(|| unsafe { std::mem::transmute(load_cstr(c"glGetString")) }).as_ref() else {
        return String::new();
    };
    // SAFETY: a context is current.
    let ptr = unsafe { get(name) };
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: glGetString returns a NUL-terminated static string owned by the driver.
    unsafe { CStr::from_ptr(ptr.cast()) }.to_string_lossy().into_owned()
}

fn draw(area: &gtk::GLArea, state: &mut Option<Gl>, id: u32) -> Option<()> {
    let scale = area.scale_factor();
    let (w, h) = (area.width() * scale, area.height() * scale);
    if w <= 0 || h <= 0 {
        return None;
    }
    let frame = super::frame(id);
    let dif = frame.as_ref().is_some_and(|f| f.device_independent_fonts);
    if state.is_none() {
        let mut options = gpu::ContextOptions::default();
        #[cfg(not(debug_assertions))]
        {
            options.skip_gl_error_checks = gpu::ganesh::context_options::Enable::Yes;
        }
        let interface = gl::Interface::new_load_with_cstr(load_cstr)?;
        let namespace =
            shader_cache::CacheNamespace::gl(&gl_string(GL_VENDOR), &gl_string(GL_RENDERER), &gl_string(GL_VERSION));
        let persistent_cache = shader_cache::attach(&mut options, &namespace);
        *state = direct_contexts::make_gl(interface, &options).map(|mut context| {
            context.set_resource_cache_limit(GL_RESOURCE_CACHE_LIMIT);
            Gl { surface: None, context, _persistent_cache: persistent_cache }
        });
        if state.is_none() {
            eprintln!("nsh-skia: Skia made no GL context: canvases draw nothing");
        }
    }
    let Gl { surface, context, .. } = state.as_mut()?;
    // why: GTK4 draws its own widgets with this GL context, so the GL state Skia remembers is stale each frame.
    context.reset(None);
    let key = (gl_int(GL_DRAW_FRAMEBUFFER_BINDING)? as u32, (w, h), dif);
    if surface.as_ref().is_none_or(|(made, _)| *made != key) {
        *surface = None;
        let info = gl::FramebufferInfo { fboid: key.0, format: gl::Format::RGBA8.into(), ..Default::default() };
        let target = backend_render_targets::make_gl(key.1, 0, 8, info);
        let props = super::surface_props(dif);
        let made = gpu::surfaces::wrap_backend_render_target(
            context,
            &target,
            SurfaceOrigin::BottomLeft,
            ColorType::RGBA8888,
            None,
            props.as_ref(),
        )?;
        *surface = Some((key, made));
    }
    let canvas = surface.as_mut()?.1.canvas();
    canvas.clear(Color4f::new(0.0, 0.0, 0.0, 0.0));
    if let Some(frame) = frame {
        canvas.save();
        canvas.scale((scale as f32, scale as f32));
        canvas.draw_picture(&super::gl_picture(&frame, (w, h), scale as f32), None, None);
        canvas.restore();
        super::FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    context.flush_and_submit().ok()?;
    Some(())
}

struct CanvasComponent {
    inner: Rc<ViewInner>,
}

impl CanvasComponent {
    fn new() -> Self {
        let overlay = gtk::Overlay::builder().hexpand(true).vexpand(true).build();
        let inner = Rc::new(ViewInner {
            overlay: overlay.clone(),
            id: Cell::new(0),
            generation: Arc::new(AtomicU64::new(0)),
            size: Cell::new((0, 0)),
            last_shown: Cell::new(None),
            mode: Cell::new(ViewMode::Pending),
            dmabuf_surface: RefCell::new(None),
            gl_area: RefCell::new(None),
        });
        let realize_inner = Rc::downgrade(&inner);
        overlay.connect_realize(move |_| {
            if let Some(inner) = realize_inner.upgrade() {
                ensure_backend(&inner);
            }
        });
        let map_inner = Rc::downgrade(&inner);
        overlay.connect_map(move |_| {
            if let Some(inner) = map_inner.upgrade() {
                ensure_backend(&inner);
                sync_dmabuf(&inner);
            }
        });
        let unmap_inner = Rc::downgrade(&inner);
        overlay.connect_unmap(move |_| {
            if let Some(inner) = unmap_inner.upgrade() {
                hide_dmabuf(&inner);
            }
        });
        let unrealize_inner = Rc::downgrade(&inner);
        overlay.connect_unrealize(move |_| {
            if let Some(inner) = unrealize_inner.upgrade() {
                hide_dmabuf(&inner);
            }
        });
        let scale_inner = Rc::downgrade(&inner);
        overlay.connect_scale_factor_notify(move |_| {
            if let Some(inner) = scale_inner.upgrade() {
                sync_dmabuf(&inner);
            }
        });
        Self { inner }
    }
}

impl NativeComponent for CanvasComponent {
    fn widget(&self) -> gtk::Widget {
        self.inner.overlay.clone().upcast()
    }
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name != "canvas" {
            return;
        }
        let id = value.and_then(JsonValue::as_u64).unwrap_or(0) as u32;
        let old = self.inner.id.replace(id);
        if old == id {
            return;
        }
        if BACKEND.get() == BackendMode::Gl && self.inner.mode.get() != ViewMode::Gl {
            attach_gl(&self.inner);
            return;
        }
        match self.inner.mode.get() {
            ViewMode::Pending => {}
            ViewMode::Dmabuf => {
                DMABUF_VIEWS.with_borrow_mut(|views| {
                    if views.get(&old).is_some_and(|existing| Rc::ptr_eq(existing, &self.inner)) {
                        views.remove(&old);
                    }
                    if id != 0 {
                        views.insert(id, Rc::clone(&self.inner));
                    }
                });
                hide_dmabuf(&self.inner);
                sync_dmabuf(&self.inner);
            }
            ViewMode::Gl => {
                let area = self.inner.gl_area.borrow().clone();
                if let Some(area) = area {
                    AREAS.with_borrow_mut(|areas| {
                        if areas.get(&old) == Some(&area) {
                            areas.remove(&old);
                        }
                        if id != 0 {
                            areas.insert(id, area.clone());
                        }
                    });
                    area.queue_render();
                }
            }
        }
    }
}

impl Drop for CanvasComponent {
    fn drop(&mut self) {
        let id = self.inner.id.get();
        self.inner.generation.fetch_add(1, Ordering::AcqRel);
        let had_shown = self.inner.last_shown.take().is_some();
        if let Some(surface) = self.inner.dmabuf_surface.borrow_mut().take() {
            surface.set_texture(None);
        }
        let removed_dmabuf = DMABUF_VIEWS.with_borrow_mut(|views| {
            if views.get(&id).is_some_and(|existing| Rc::ptr_eq(existing, &self.inner)) {
                views.remove(&id);
                true
            } else {
                false
            }
        });
        if removed_dmabuf || had_shown {
            dmabuf::forget(id);
        }
        if let Some(area) = self.inner.gl_area.borrow_mut().take() {
            AREAS.with_borrow_mut(|areas| {
                if areas.get(&id) == Some(&area) {
                    areas.remove(&id);
                }
            });
        }
    }
}

#[native_components(linux)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|_: ComponentContext| -> Box<dyn NativeComponent> { Box::new(CanvasComponent::new()) }),
    );
}
