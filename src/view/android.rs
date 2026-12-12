use std::{cell::RefCell, ffi::c_void, ptr::NonNull, rc::Rc, sync::OnceLock};

use ash::{khr, prelude::VkResult, vk};
use nsh::{
    ComponentContext, Components, NativeComponent,
    jni::{
        JNIEnv,
        objects::{GlobalRef, JObject, JValue},
        sys::jobject,
    },
};
use nsh_core::{JsonValue, prelude::*};

use super::{
    queue::Queue,
    vulkan::{self, Target, Window},
};

const MATCH_PARENT: i32 = -1;

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut nsh::jni::sys::JNIEnv, surface: jobject) -> *mut c_void;
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
    fn AChoreographer_getInstance() -> *mut c_void;
    fn AChoreographer_postFrameCallback(
        choreographer: *mut c_void,
        callback: unsafe extern "C" fn(i64, *mut c_void),
        data: *mut c_void,
    );
}

#[derive(PartialEq)]
pub(crate) struct NativeWindow(NonNull<c_void>);

// SAFETY: an ANativeWindow is reference counted and may be used from any thread.
unsafe impl Send for NativeWindow {}

impl Clone for NativeWindow {
    fn clone(&self) -> Self {
        // SAFETY: a window we hold a reference to.
        unsafe { ANativeWindow_acquire(self.0.as_ptr()) };
        Self(self.0)
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        // SAFETY: the reference this value holds.
        unsafe { ANativeWindow_release(self.0.as_ptr()) };
    }
}

impl Window for NativeWindow {
    const EXTENSION: &'static std::ffi::CStr = khr::android_surface::NAME;
    fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR> {
        let info = vk::AndroidSurfaceCreateInfoKHR::default().window(self.0.as_ptr().cast());
        // SAFETY: a live window; the surface takes a reference of its own.
        unsafe { khr::android_surface::Instance::new(entry, instance).create_android_surface(&info, None) }
    }
}

fn work() -> &'static Queue<Target<NativeWindow>> {
    static WORK: OnceLock<Queue<Target<NativeWindow>>> = OnceLock::new();
    WORK.get_or_init(|| {
        std::thread::Builder::new().name("nsh-skia".into()).spawn(|| vulkan::render_loop(work())).expect("a thread");
        Queue::default()
    })
}

pub(crate) fn redraw(id: u32) {
    work().redraw(id);
}

pub(crate) fn works() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(vulkan::works::<NativeWindow>)
}

struct Texture {
    texture: GlobalRef,
    surface: GlobalRef,
    window: NativeWindow,
}

struct State {
    alive: bool,
    id: u32,
    scale: f32,
    android_context: GlobalRef,
    container: GlobalRef,
    view: Option<GlobalRef>,
    texture: Option<Texture>,
    shown: Option<(u32, (u32, u32))>,
}

impl State {
    fn hide(&mut self) {
        if let Some((id, _)) = self.shown.take() {
            work().forget(id);
        }
    }

    fn release(&mut self, env: &mut JNIEnv<'_>) {
        self.hide();
        if let Some(texture) = self.texture.take() {
            let _ = env.call_method(texture.surface.as_obj(), "release", "()V", &[]);
            clear_exception(env);
        }
    }
}

struct CanvasComponent {
    container: GlobalRef,
    state: Rc<RefCell<State>>,
}

fn clear_exception(env: &mut JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn density(env: &mut JNIEnv<'_>, context: &JObject<'_>) -> nsh::jni::errors::Result<f32> {
    let resources = env.call_method(context, "getResources", "()Landroid/content/res/Resources;", &[])?.l()?;
    let metrics = env.call_method(&resources, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;", &[])?.l()?;
    env.get_field(&metrics, "density", "F")?.f()
}

impl CanvasComponent {
    fn new(context: ComponentContext) -> nsh::jni::errors::Result<Self> {
        let android_context = context.android_context().clone();
        let (container, scale) = context.with_env(|env| {
            let layout = env.new_object(
                "android/widget/FrameLayout",
                "(Landroid/content/Context;)V",
                &[JValue::Object(android_context.as_obj())],
            )?;
            let scale = density(env, android_context.as_obj()).unwrap_or(1.0);
            Ok((env.new_global_ref(layout)?, scale))
        })?;
        let state = Rc::new(RefCell::new(State {
            alive: true,
            id: 0,
            scale,
            android_context,
            container: container.clone(),
            view: None,
            texture: None,
            shown: None,
        }));
        // SAFETY: on the UI thread, whose looper the choreographer runs on; the callback owns the `Rc` it is given.
        unsafe {
            let choreographer = AChoreographer_getInstance();
            if choreographer.is_null() {
                log::error!("nsh-skia: no choreographer on this thread: canvases draw nothing");
            } else {
                AChoreographer_postFrameCallback(choreographer, on_frame, Rc::into_raw(state.clone()) as *mut c_void);
            }
        }
        Ok(Self { container, state })
    }
}

unsafe extern "C" fn on_frame(_: i64, data: *mut c_void) {
    // SAFETY: the `Rc` given up when this callback was posted.
    let state = unsafe { Rc::from_raw(data as *const RefCell<State>) };
    if !state.borrow().alive {
        return;
    }
    let followed = nsh::with_env(|env| {
        let mut state = state.borrow_mut();
        if let Err(e) = follow(env, &mut state) {
            clear_exception(env);
            log::warn!("nsh-skia: {e}");
        }
        Ok(())
    });
    if let Err(e) = followed {
        log::warn!("nsh-skia: {e}");
    }
    // SAFETY: still on the UI thread; the `Rc` goes to the next frame's callback.
    unsafe {
        let choreographer = AChoreographer_getInstance();
        if !choreographer.is_null() {
            AChoreographer_postFrameCallback(choreographer, on_frame, Rc::into_raw(state) as *mut c_void);
        }
    }
}

fn texture_view(env: &mut JNIEnv<'_>, state: &mut State) -> nsh::jni::errors::Result<GlobalRef> {
    if let Some(view) = &state.view {
        return Ok(view.clone());
    }
    let view = env.new_object(
        "android/view/TextureView",
        "(Landroid/content/Context;)V",
        &[JValue::Object(state.android_context.as_obj())],
    )?;
    env.call_method(&view, "setOpaque", "(Z)V", &[JValue::Bool(0)])?;
    env.call_method(
        state.container.as_obj(),
        "addView",
        "(Landroid/view/View;II)V",
        &[JValue::Object(&view), JValue::Int(MATCH_PARENT), JValue::Int(MATCH_PARENT)],
    )?;
    let view = env.new_global_ref(view)?;
    state.view = Some(view.clone());
    Ok(view)
}

fn follow(env: &mut JNIEnv<'_>, state: &mut State) -> nsh::jni::errors::Result<()> {
    if state.id == 0 {
        state.hide();
        return Ok(());
    }
    let view = texture_view(env, state)?;
    let texture =
        env.call_method(view.as_obj(), "getSurfaceTexture", "()Landroid/graphics/SurfaceTexture;", &[])?.l()?;
    if texture.is_null() {
        state.release(env);
        return Ok(());
    }
    let known = match &state.texture {
        Some(t) => env.is_same_object(t.texture.as_obj(), &texture)?,
        None => false,
    };
    if !known {
        state.release(env);
        let surface = env.new_object(
            "android/view/Surface",
            "(Landroid/graphics/SurfaceTexture;)V",
            &[JValue::Object(&texture)],
        )?;
        // SAFETY: a live Surface; the window comes with a reference, which `NativeWindow` releases.
        let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
        let Some(window) = NonNull::new(window) else { return Ok(()) };
        state.texture = Some(Texture {
            texture: env.new_global_ref(texture)?,
            surface: env.new_global_ref(surface)?,
            window: NativeWindow(window),
        });
    }
    let side = |env: &mut JNIEnv<'_>, name| -> nsh::jni::errors::Result<u32> {
        Ok(env.call_method(view.as_obj(), name, "()I", &[])?.i()?.max(1) as u32)
    };
    let size = (side(env, "getWidth")?, side(env, "getHeight")?);
    let Some(texture) = &state.texture else { return Ok(()) };
    if state.shown != Some((state.id, size)) || !known {
        work().show(state.id, Target { window: texture.window.clone(), size, scale: state.scale });
        state.shown = Some((state.id, size));
    }
    Ok(())
}

impl NativeComponent for CanvasComponent {
    fn view(&self) -> &GlobalRef {
        &self.container
    }
    fn set_prop(&mut self, _: &mut JNIEnv<'_>, name: &str, value: Option<&JsonValue>) {
        if name == "canvas" {
            let mut state = self.state.borrow_mut();
            state.id = value.and_then(JsonValue::as_u64).unwrap_or(0) as u32;
            if state.shown.is_some_and(|(id, _)| id != state.id) {
                state.hide();
            }
        }
    }
    fn destroy(&mut self, env: &mut JNIEnv<'_>) {
        let mut state = self.state.borrow_mut();
        state.alive = false;
        state.release(env);
    }
}

#[native_components(android)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(CanvasComponent::new(context).unwrap_or_else(|e| panic!("skia.canvas: no view: {e}")))
        }),
    );
}
