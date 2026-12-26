use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char, c_void},
    rc::Rc,
    sync::{OnceLock, atomic::Ordering},
};

use nsh_core::{JsonValue, prelude::*};
use nsh_platform_linux::{
    ComponentContext, Components, NativeComponent,
    gtk4::{self as gtk, glib, prelude::*},
};
use rustc_hash::FxHashMap;
use skia_safe::{
    Color4f, ColorType, Surface,
    gpu::{self, DirectContext, SurfaceOrigin, backend_render_targets, direct_contexts, gl},
};

thread_local! {
    static AREAS: RefCell<FxHashMap<u32, gtk::GLArea>> = RefCell::default();
}

static PENDING: super::Pending = super::Pending::new();

pub(crate) fn redraw(id: u32) {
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

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

type GetProc = unsafe extern "C" fn(*const c_char) -> *const c_void;
type GetIntegerv = unsafe extern "C" fn(u32, *mut i32);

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
const GL_RESOURCE_CACHE_LIMIT: usize = 64 * 1024 * 1024;

type Framebuffer = (u32, (i32, i32), bool);

struct Gl {
    surface: Option<(Framebuffer, Surface)>,
    context: DirectContext,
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
        #[cfg(debug_assertions)]
        let options = gpu::ContextOptions::default();
        #[cfg(not(debug_assertions))]
        let options = {
            let mut options = gpu::ContextOptions::default();
            options.skip_gl_error_checks = gpu::ganesh::context_options::Enable::Yes;
            options
        };
        *state =
            direct_contexts::make_gl(gl::Interface::new_load_with_cstr(load_cstr)?, &options).map(|mut context| {
                context.set_resource_cache_limit(GL_RESOURCE_CACHE_LIMIT);
                Gl { surface: None, context }
            });
        if state.is_none() {
            eprintln!("nsh-skia: Skia made no GL context: canvases draw nothing");
        }
    }
    let Gl { surface, context } = state.as_mut()?;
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
        canvas.draw_picture(&frame.picture, None, None);
        canvas.restore();
        super::FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    context.flush_and_submit().ok()?;
    Some(())
}

struct CanvasComponent {
    area: gtk::GLArea,
    id: Rc<Cell<u32>>,
}

impl CanvasComponent {
    fn new() -> Self {
        let area =
            gtk::GLArea::builder().hexpand(true).vexpand(true).auto_render(false).has_stencil_buffer(true).build();
        let id = Rc::new(Cell::new(0));
        let gl: Rc<RefCell<Option<Gl>>> = Rc::default();
        let (shown, drawn) = (id.clone(), gl.clone());
        area.connect_render(move |area, _| {
            draw(area, &mut drawn.borrow_mut(), shown.get());
            glib::Propagation::Stop
        });
        area.connect_unrealize(move |area| {
            area.make_current();
            if let Some(Gl { surface, mut context }) = gl.take() {
                drop(surface);
                context.release_resources_and_abandon();
            }
        });
        area.connect_realize(|area| {
            if let Some(error) = area.error() {
                eprintln!("nsh-skia: no GL: {error}");
            }
        });
        Self { area, id }
    }
}

impl NativeComponent for CanvasComponent {
    fn widget(&self) -> gtk::Widget {
        self.area.clone().upcast()
    }
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "canvas" {
            let id = value.and_then(JsonValue::as_u64).unwrap_or(0) as u32;
            let old = self.id.replace(id);
            if old == id {
                return;
            }
            AREAS.with_borrow_mut(|a| {
                a.remove(&old);
                if id != 0 {
                    a.insert(id, self.area.clone());
                }
            });
            self.area.queue_render();
        }
    }
}

impl Drop for CanvasComponent {
    fn drop(&mut self) {
        AREAS.with_borrow_mut(|a| a.remove(&self.id.get()));
    }
}

#[native_components(linux)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|_: ComponentContext| -> Box<dyn NativeComponent> { Box::new(CanvasComponent::new()) }),
    );
}
