use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use ash::{khr, prelude::VkResult, vk};
use nsh::{
    ComponentContext, Components, NativeComponent,
    jni::{
        JNIEnv,
        objects::{GlobalRef, JFloatArray, JObject, JValue},
        sys::jobject,
    },
    proxy::{self, Proxy},
};
use nsh_core::{JsonValue, prelude::*};
use rustc_hash::FxHashSet;

use super::{
    queue::Queue,
    vulkan::{self, Target, Window},
};

const MATCH_PARENT: i32 = -1;
const MIN_VOTE_SDK: i32 = 31;
// why: SurfaceFlinger weighs frame-rate votes by display share; 16 px or less held a Pixel 8 at 20 Hz.
const PATCH_SIZE: i32 = 128;
const PIXEL_FORMAT_TRANSLUCENT: i32 = -3;
const FRAME_RATE_COMPATIBILITY_DEFAULT: i32 = 0;
const VIEW_VISIBLE: i32 = 0;
const ANIMATING_INTERVAL: Duration = Duration::from_millis(25);
const IDLE_AFTER: Duration = Duration::from_millis(500);

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut nsh::jni::sys::JNIEnv, surface: jobject) -> *mut c_void;
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
}

const LISTENERS: [&str; 3] = [
    "android.view.TextureView$SurfaceTextureListener",
    "android.view.View$OnLayoutChangeListener",
    "android.view.View$OnAttachStateChangeListener",
];

thread_local! {
    static CANVASES: RefCell<HashMap<u64, Weak<RefCell<State>>>> = RefCell::default();
    static PATCHES: RefCell<Vec<Patch>> = RefCell::default();
}

#[derive(Default)]
struct Timing {
    active: bool,
    last_present: Option<Instant>,
    last_animating: Option<Instant>,
    update_pending: bool,
}

impl Timing {
    fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.last_present = None;
            self.last_animating = None;
            self.update_pending = false;
        }
    }

    fn record_present(&mut self, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        let animating = self.last_present.is_some_and(|last| now.saturating_duration_since(last) <= ANIMATING_INTERVAL);
        self.last_present = Some(now);
        if !animating {
            return false;
        }
        self.last_animating = Some(now);
        if self.update_pending {
            return false;
        }
        self.update_pending = true;
        true
    }

    fn poll_vote(&mut self, now: Instant) -> Option<Duration> {
        let remaining = self
            .active
            .then_some(self.last_animating)
            .flatten()
            .and_then(|last| IDLE_AFTER.checked_sub(now.saturating_duration_since(last)))
            .filter(|remaining| !remaining.is_zero());
        self.update_pending = remaining.is_some();
        remaining
    }
}

struct FrameRateState {
    timing: Mutex<Timing>,
    context: ComponentContext,
    handler: GlobalRef,
    runnable: GlobalRef,
}

struct Patch {
    root: GlobalRef,
    layer: GlobalRef,
    surface: GlobalRef,
    frame_rate: f32,
    voters: FxHashSet<u64>,
}

pub(crate) struct NativeWindow {
    ptr: NonNull<c_void>,
    vote: Option<Arc<FrameRateState>>,
}

impl PartialEq for NativeWindow {
    fn eq(&self, other: &Self) -> bool {
        self.ptr == other.ptr
    }
}

// SAFETY: an ANativeWindow is reference counted and may be used from any thread.
unsafe impl Send for NativeWindow {}

impl Clone for NativeWindow {
    fn clone(&self) -> Self {
        // SAFETY: a window we hold a reference to.
        unsafe { ANativeWindow_acquire(self.ptr.as_ptr()) };
        Self { ptr: self.ptr, vote: self.vote.clone() }
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        // SAFETY: the reference this value holds.
        unsafe { ANativeWindow_release(self.ptr.as_ptr()) };
    }
}

impl Window for NativeWindow {
    const EXTENSION: &'static std::ffi::CStr = khr::android_surface::NAME;
    fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR> {
        let info = vk::AndroidSurfaceCreateInfoKHR::default().window(self.ptr.as_ptr().cast());
        // SAFETY: a live window; the surface takes a reference of its own.
        unsafe { khr::android_surface::Instance::new(entry, instance).create_android_surface(&info, None) }
    }
    fn on_presented(&self) {
        let Some(vote) = &self.vote else { return };
        let post = vote.timing.lock().unwrap_or_else(|e| e.into_inner()).record_present(Instant::now());
        if !post {
            return;
        }
        let posted = vote.context.with_env(|env| {
            env.call_method(
                vote.handler.as_obj(),
                "post",
                "(Ljava/lang/Runnable;)Z",
                &[JValue::Object(vote.runnable.as_obj())],
            )?
            .z()
        });
        if !matches!(posted, Ok(true)) {
            if let Err(e) = posted {
                log::warn!("nsh-skia: {e}");
            }
            vote.timing.lock().unwrap_or_else(|e| e.into_inner()).update_pending = false;
        }
    }
}

fn work() -> &'static Queue<Target<NativeWindow>> {
    static WORK: OnceLock<Queue<Target<NativeWindow>>> = OnceLock::new();
    WORK.get_or_init(|| {
        std::thread::Builder::new()
            .name("nsh-skia".into())
            .spawn(|| vulkan::render_loop::<vulkan::Gpu<NativeWindow>>(work()))
            .expect("a thread");
        Queue::default()
    })
}

pub(crate) fn redraw(id: u32) {
    work().redraw(id);
}

pub(crate) fn device() -> Option<crate::vulkan::Vk> {
    vulkan::vk::<NativeWindow>()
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
    key: u64,
    id: u32,
    scale: f32,
    view: GlobalRef,
    texture: Option<Texture>,
    shown: Option<(u32, (u32, u32))>,
    vote: Option<Arc<FrameRateState>>,
}

impl State {
    fn hide(&mut self) {
        if let Some((id, _)) = self.shown.take() {
            work().forget(id);
        }
    }

    fn set_vote_active(&self, active: bool) {
        if let Some(vote) = &self.vote {
            vote.timing.lock().unwrap_or_else(|e| e.into_inner()).set_active(active);
        }
    }

    fn deactivate_vote(&self, env: &mut JNIEnv<'_>) {
        if let Some(vote) = &self.vote {
            vote.timing.lock().unwrap_or_else(|e| e.into_inner()).set_active(false);
            remove_callbacks(env, vote.handler.as_obj(), vote.runnable.as_obj());
            withdraw(env, self.key, None);
        }
    }

    fn release(&mut self, env: &mut JNIEnv<'_>) {
        self.hide();
        self.deactivate_vote(env);
        if let Some(texture) = self.texture.take() {
            release_object(env, texture.surface.as_obj());
        }
    }
}

struct CanvasComponent {
    container: GlobalRef,
    state: Rc<RefCell<State>>,
    key: u64,
    listener: Option<Proxy>,
    vote_runnable: Option<Proxy>,
}

fn clear_exception(env: &mut JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn release_object(env: &mut JNIEnv<'_>, obj: &JObject<'_>) {
    let _ = env.call_method(obj, "release", "()V", &[]);
    clear_exception(env);
}

fn close_transaction(env: &mut JNIEnv<'_>, tx: &JObject<'_>) {
    let _ = env.call_method(tx, "close", "()V", &[]);
    clear_exception(env);
}

fn sdk_int(env: &mut JNIEnv<'_>) -> i32 {
    static SDK: OnceLock<i32> = OnceLock::new();
    *SDK.get_or_init(|| {
        let sdk = env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I").and_then(|v| v.i());
        match sdk {
            Ok(sdk) => sdk,
            Err(e) => {
                clear_exception(env);
                log::warn!("nsh-skia: {e}");
                0
            }
        }
    })
}

fn remove_callbacks(env: &mut JNIEnv<'_>, handler: &JObject<'_>, runnable: &JObject<'_>) {
    let _ = env.call_method(handler, "removeCallbacks", "(Ljava/lang/Runnable;)V", &[JValue::Object(runnable)]);
    clear_exception(env);
}

fn post_delayed(env: &mut JNIEnv<'_>, handler: &JObject<'_>, runnable: &JObject<'_>, delay: Duration) -> bool {
    let millis = delay.as_nanos().div_ceil(1_000_000) as i64;
    match env
        .call_method(
            handler,
            "postDelayed",
            "(Ljava/lang/Runnable;J)Z",
            &[JValue::Object(runnable), JValue::Long(millis)],
        )
        .and_then(|v| v.z())
    {
        Ok(posted) => posted,
        Err(e) => {
            clear_exception(env);
            log::warn!("nsh-skia: {e}");
            false
        }
    }
}

fn has_preference(env: &mut JNIEnv<'_>, root: &JObject<'_>) -> nsh::jni::errors::Result<bool> {
    let params = env.call_method(root, "getLayoutParams", "()Landroid/view/ViewGroup$LayoutParams;", &[])?.l()?;
    if params.is_null() || !env.is_instance_of(&params, "android/view/WindowManager$LayoutParams")? {
        return Ok(false);
    }
    let rate = env.get_field(&params, "preferredRefreshRate", "F")?.f()?;
    let mode = env.get_field(&params, "preferredDisplayModeId", "I")?.i()?;
    Ok(rate != 0.0 || mode != 0)
}

fn find_root<'local>(
    env: &mut JNIEnv<'local>,
    view: &JObject<'_>,
) -> nsh::jni::errors::Result<Option<JObject<'local>>> {
    if !env.call_method(view, "isAttachedToWindow", "()Z", &[])?.z()? {
        return Ok(None);
    }
    if env.call_method(view, "getWindowVisibility", "()I", &[])?.i()? != VIEW_VISIBLE {
        return Ok(None);
    }
    let root = env.call_method(view, "getRootView", "()Landroid/view/View;", &[])?.l()?;
    if root.is_null() || has_preference(env, &root)? {
        return Ok(None);
    }
    Ok(Some(root))
}

fn max_refresh_rate(env: &mut JNIEnv<'_>, view: &JObject<'_>) -> nsh::jni::errors::Result<f32> {
    let display = env.call_method(view, "getDisplay", "()Landroid/view/Display;", &[])?.l()?;
    if display.is_null() {
        return Ok(0.0);
    }
    let mode = env.call_method(&display, "getMode", "()Landroid/view/Display$Mode;", &[])?.l()?;
    if mode.is_null() {
        return Ok(0.0);
    }
    let mut max_rate = env.call_method(&mode, "getRefreshRate", "()F", &[])?.f()?;
    let alts = env.call_method(&mode, "getAlternativeRefreshRates", "()[F", &[])?.l()?;
    if !alts.is_null() {
        let alts = JFloatArray::from(alts);
        let len = env.get_array_length(&alts)?.max(0) as usize;
        if len > 0 {
            let mut rates = vec![0.0_f32; len];
            env.get_float_array_region(&alts, 0, &mut rates)?;
            for rate in rates {
                max_rate = max_rate.max(rate);
            }
        }
    }
    Ok(max_rate)
}

fn apply_initial_patch(
    env: &mut JNIEnv<'_>,
    surface: &JObject<'_>,
    layer: &JObject<'_>,
    tx: &JObject<'_>,
    frame_rate: f32,
) -> nsh::jni::errors::Result<bool> {
    let null = JObject::null();
    let canvas = env
        .call_method(
            surface,
            "lockCanvas",
            "(Landroid/graphics/Rect;)Landroid/graphics/Canvas;",
            &[JValue::Object(&null)],
        )?
        .l()?;
    if canvas.is_null() {
        return Ok(false);
    }
    let cleared = env
        .get_static_field("android/graphics/PorterDuff$Mode", "CLEAR", "Landroid/graphics/PorterDuff$Mode;")
        .and_then(|v| v.l())
        .and_then(|clear| {
            env.call_method(
                &canvas,
                "drawColor",
                "(ILandroid/graphics/PorterDuff$Mode;)V",
                &[JValue::Int(0), JValue::Object(&clear)],
            )
            .map(drop)
        });
    if cleared.is_err() {
        clear_exception(env);
    }
    let unlocked = env
        .call_method(surface, "unlockCanvasAndPost", "(Landroid/graphics/Canvas;)V", &[JValue::Object(&canvas)])
        .map(drop);
    cleared?;
    unlocked?;
    env.call_method(
        tx,
        "setVisibility",
        "(Landroid/view/SurfaceControl;Z)Landroid/view/SurfaceControl$Transaction;",
        &[JValue::Object(layer), JValue::Bool(1)],
    )?;
    env.call_method(
        tx,
        "setFrameRate",
        "(Landroid/view/SurfaceControl;FI)Landroid/view/SurfaceControl$Transaction;",
        &[JValue::Object(layer), JValue::Float(frame_rate), JValue::Int(FRAME_RATE_COMPATIBILITY_DEFAULT)],
    )?;
    env.call_method(tx, "apply", "()V", &[])?;
    Ok(true)
}

fn set_patch_frame_rate(env: &mut JNIEnv<'_>, layer: &JObject<'_>, frame_rate: f32) -> nsh::jni::errors::Result<()> {
    let tx = env.new_object("android/view/SurfaceControl$Transaction", "()V", &[])?;
    let applied = env
        .call_method(
            &tx,
            "setFrameRate",
            "(Landroid/view/SurfaceControl;FI)Landroid/view/SurfaceControl$Transaction;",
            &[JValue::Object(layer), JValue::Float(frame_rate), JValue::Int(FRAME_RATE_COMPATIBILITY_DEFAULT)],
        )
        .and_then(|_| env.call_method(&tx, "apply", "()V", &[]))
        .map(drop);
    if applied.is_err() {
        clear_exception(env);
    }
    close_transaction(env, &tx);
    applied
}

impl Patch {
    fn create(
        env: &mut JNIEnv<'_>,
        view: &JObject<'_>,
        root: &JObject<'_>,
        frame_rate: f32,
    ) -> nsh::jni::errors::Result<Option<Self>> {
        let attached =
            env.call_method(view, "getRootSurfaceControl", "()Landroid/view/AttachedSurfaceControl;", &[])?.l()?;
        if attached.is_null() {
            return Ok(None);
        }
        let builder = env.new_object("android/view/SurfaceControl$Builder", "()V", &[])?;
        let name = env.new_string("SkiaFrameRateVote")?;
        let builder = env
            .call_method(
                &builder,
                "setName",
                "(Ljava/lang/String;)Landroid/view/SurfaceControl$Builder;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        let builder = env
            .call_method(
                &builder,
                "setBufferSize",
                "(II)Landroid/view/SurfaceControl$Builder;",
                &[JValue::Int(PATCH_SIZE), JValue::Int(PATCH_SIZE)],
            )?
            .l()?;
        let builder = env
            .call_method(
                &builder,
                "setFormat",
                "(I)Landroid/view/SurfaceControl$Builder;",
                &[JValue::Int(PIXEL_FORMAT_TRANSLUCENT)],
            )?
            .l()?;
        let layer = env.call_method(&builder, "build", "()Landroid/view/SurfaceControl;", &[])?.l()?;
        let surface =
            match env.new_object("android/view/Surface", "(Landroid/view/SurfaceControl;)V", &[JValue::Object(&layer)])
            {
                Ok(surface) => surface,
                Err(e) => {
                    clear_exception(env);
                    release_object(env, &layer);
                    return Err(e);
                }
            };
        let refs = env
            .new_global_ref(root)
            .and_then(|root| Ok((root, env.new_global_ref(&layer)?, env.new_global_ref(&surface)?)));
        let (root_ref, layer_ref, surface_ref) = match refs {
            Ok(refs) => refs,
            Err(e) => {
                clear_exception(env);
                release_object(env, &surface);
                release_object(env, &layer);
                return Err(e);
            }
        };
        let tx = match env
            .call_method(
                &attached,
                "buildReparentTransaction",
                "(Landroid/view/SurfaceControl;)Landroid/view/SurfaceControl$Transaction;",
                &[JValue::Object(&layer)],
            )
            .and_then(|v| v.l())
        {
            Ok(tx) if !tx.is_null() => tx,
            Ok(_) => {
                release_object(env, &surface);
                release_object(env, &layer);
                return Ok(None);
            }
            Err(e) => {
                clear_exception(env);
                release_object(env, &surface);
                release_object(env, &layer);
                return Err(e);
            }
        };
        let applied = apply_initial_patch(env, &surface, &layer, &tx, frame_rate);
        if applied.is_err() {
            clear_exception(env);
        }
        close_transaction(env, &tx);
        match applied {
            Ok(true) => Ok(Some(Self {
                root: root_ref,
                layer: layer_ref,
                surface: surface_ref,
                frame_rate,
                voters: FxHashSet::default(),
            })),
            Ok(false) => {
                release_object(env, &surface);
                release_object(env, &layer);
                Ok(None)
            }
            Err(e) => {
                release_object(env, &surface);
                release_object(env, &layer);
                Err(e)
            }
        }
    }

    fn release(self, env: &mut JNIEnv<'_>) {
        if let Ok(tx) = env.new_object("android/view/SurfaceControl$Transaction", "()V", &[]) {
            let null = JObject::null();
            let reparented = env.call_method(
                &tx,
                "reparent",
                "(Landroid/view/SurfaceControl;Landroid/view/SurfaceControl;)Landroid/view/SurfaceControl$Transaction;",
                &[JValue::Object(self.layer.as_obj()), JValue::Object(&null)],
            );
            if reparented.is_ok() {
                let _ = env.call_method(&tx, "apply", "()V", &[]);
            }
            clear_exception(env);
            close_transaction(env, &tx);
        } else {
            clear_exception(env);
        }
        release_object(env, self.surface.as_obj());
        release_object(env, self.layer.as_obj());
    }
}

fn withdraw(env: &mut JNIEnv<'_>, key: u64, keep: Option<&JObject<'_>>) {
    let mut empty = Vec::new();
    PATCHES.with_borrow_mut(|patches| {
        let mut i = 0;
        while i < patches.len() {
            let same = keep.is_some_and(|root| env.is_same_object(patches[i].root.as_obj(), root).unwrap_or(false));
            if !same && patches[i].voters.remove(&key) && patches[i].voters.is_empty() {
                empty.push(patches.swap_remove(i));
                continue;
            }
            i += 1;
        }
    });
    for patch in empty {
        patch.release(env);
    }
}

fn vote_on_root(
    env: &mut JNIEnv<'_>,
    view: &JObject<'_>,
    root: &JObject<'_>,
    key: u64,
    frame_rate: f32,
) -> nsh::jni::errors::Result<()> {
    let existing = PATCHES.with_borrow_mut(|patches| {
        let patch = patches.iter_mut().find(|p| env.is_same_object(p.root.as_obj(), root).unwrap_or(false))?;
        patch.voters.insert(key);
        Some((patch.layer.clone(), patch.frame_rate))
    });
    if let Some((layer, old_rate)) = existing {
        if frame_rate != old_rate {
            set_patch_frame_rate(env, layer.as_obj(), frame_rate)?;
            PATCHES.with_borrow_mut(|patches| {
                if let Some(patch) =
                    patches.iter_mut().find(|p| env.is_same_object(p.root.as_obj(), root).unwrap_or(false))
                {
                    patch.frame_rate = frame_rate;
                }
            });
        }
        return Ok(());
    }
    let Some(mut patch) = Patch::create(env, view, root, frame_rate)? else { return Ok(()) };
    patch.voters.insert(key);
    let duplicate = PATCHES.with_borrow_mut(|patches| {
        if let Some(existing) = patches.iter_mut().find(|p| env.is_same_object(p.root.as_obj(), root).unwrap_or(false))
        {
            existing.voters.insert(key);
            Some(patch)
        } else {
            patches.push(patch);
            None
        }
    });
    if let Some(duplicate) = duplicate {
        duplicate.release(env);
    }
    Ok(())
}

fn update_vote(env: &mut JNIEnv<'_>, key: u64) {
    let Some(state) = CANVASES.with_borrow(|c| c.get(&key).and_then(Weak::upgrade)) else {
        withdraw(env, key, None);
        return;
    };
    let (alive, view, vote) = {
        let Ok(state) = state.try_borrow() else { return };
        (state.alive, state.view.clone(), state.vote.clone())
    };
    let (true, Some(vote)) = (alive, vote) else {
        withdraw(env, key, None);
        return;
    };
    remove_callbacks(env, vote.handler.as_obj(), vote.runnable.as_obj());
    let delay = vote.timing.lock().unwrap_or_else(|e| e.into_inner()).poll_vote(Instant::now());
    let Some(delay) = delay else {
        withdraw(env, key, None);
        return;
    };
    let applied = (|| -> nsh::jni::errors::Result<()> {
        let Some(root) = find_root(env, view.as_obj())? else {
            withdraw(env, key, None);
            return Ok(());
        };
        let rate = max_refresh_rate(env, view.as_obj())?;
        if !rate.is_finite() || rate <= 0.0 {
            withdraw(env, key, None);
            return Ok(());
        }
        withdraw(env, key, Some(&root));
        vote_on_root(env, view.as_obj(), &root, key, rate)
    })();
    if let Err(e) = applied {
        clear_exception(env);
        log::warn!("nsh-skia: {e}");
    }
    if !post_delayed(env, vote.handler.as_obj(), vote.runnable.as_obj(), delay) {
        vote.timing.lock().unwrap_or_else(|e| e.into_inner()).update_pending = false;
    }
}

fn create_vote(
    env: &mut JNIEnv<'_>,
    context: &ComponentContext,
    key: u64,
) -> nsh::jni::errors::Result<(Arc<FrameRateState>, Proxy)> {
    let looper = env.call_static_method("android/os/Looper", "getMainLooper", "()Landroid/os/Looper;", &[])?.l()?;
    let handler = env.new_object("android/os/Handler", "(Landroid/os/Looper;)V", &[JValue::Object(&looper)])?;
    let runnable = proxy::implement(env, &["java.lang.Runnable"], move |env, _, _| {
        update_vote(env, key);
        Ok(None)
    })?;
    let state = Arc::new(FrameRateState {
        timing: Mutex::new(Timing::default()),
        context: context.clone(),
        handler: env.new_global_ref(handler)?,
        runnable: env.new_global_ref(runnable.as_obj())?,
    });
    Ok((state, runnable))
}

fn density(env: &mut JNIEnv<'_>, context: &JObject<'_>) -> nsh::jni::errors::Result<f32> {
    let resources = env.call_method(context, "getResources", "()Landroid/content/res/Resources;", &[])?.l()?;
    let metrics = env.call_method(&resources, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;", &[])?.l()?;
    env.get_field(&metrics, "density", "F")?.f()
}

impl CanvasComponent {
    fn new(context: ComponentContext) -> nsh::jni::errors::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let android_context = context.android_context().clone();
        context.with_env(|env| {
            let context_obj = JValue::Object(android_context.as_obj());
            let layout =
                env.new_object("android/widget/FrameLayout", "(Landroid/content/Context;)V", &[context_obj])?;
            let view = env.new_object("android/view/TextureView", "(Landroid/content/Context;)V", &[context_obj])?;
            env.call_method(&view, "setOpaque", "(Z)V", &[JValue::Bool(0)])?;
            env.call_method(
                &layout,
                "addView",
                "(Landroid/view/View;II)V",
                &[JValue::Object(&view), JValue::Int(MATCH_PARENT), JValue::Int(MATCH_PARENT)],
            )?;
            let scale = density(env, android_context.as_obj()).unwrap_or(1.0);
            let listener = proxy::implement(env, &LISTENERS, move |env, method, _| on_event(env, key, method))?;
            let texture_listener = JValue::Object(listener.as_obj());
            env.call_method(
                &view,
                "setSurfaceTextureListener",
                "(Landroid/view/TextureView$SurfaceTextureListener;)V",
                &[texture_listener],
            )?;
            env.call_method(
                &view,
                "addOnLayoutChangeListener",
                "(Landroid/view/View$OnLayoutChangeListener;)V",
                &[texture_listener],
            )?;
            env.call_method(
                &view,
                "addOnAttachStateChangeListener",
                "(Landroid/view/View$OnAttachStateChangeListener;)V",
                &[texture_listener],
            )?;
            let (vote, vote_runnable) = if sdk_int(env) >= MIN_VOTE_SDK {
                match create_vote(env, &context, key) {
                    Ok((vote, runnable)) => (Some(vote), Some(runnable)),
                    Err(e) => {
                        clear_exception(env);
                        log::warn!("nsh-skia: {e}");
                        (None, None)
                    }
                }
            } else {
                (None, None)
            };
            let state = Rc::new(RefCell::new(State {
                alive: true,
                key,
                id: 0,
                scale,
                view: env.new_global_ref(view)?,
                texture: None,
                shown: None,
                vote,
            }));
            CANVASES.with_borrow_mut(|c| c.insert(key, Rc::downgrade(&state)));
            Ok(Self { container: env.new_global_ref(layout)?, state, key, listener: Some(listener), vote_runnable })
        })
    }
}

fn boolean_true(env: &mut JNIEnv<'_>) -> nsh::jni::errors::Result<GlobalRef> {
    let value = env.get_static_field("java/lang/Boolean", "TRUE", "Ljava/lang/Boolean;")?.l()?;
    env.new_global_ref(value)
}

fn on_event(env: &mut JNIEnv<'_>, key: u64, method: &str) -> nsh::jni::errors::Result<Option<GlobalRef>> {
    // why: onSurfaceTextureDestroyed returns a boolean, and a null answer throws in Java.
    let answer = if method == "onSurfaceTextureDestroyed" { Some(boolean_true(env)?) } else { None };
    if method == "onSurfaceTextureUpdated" {
        return Ok(answer);
    }
    let Some(state) = CANVASES.with_borrow(|c| c.get(&key).and_then(Weak::upgrade)) else { return Ok(answer) };
    let followed = {
        let Ok(mut state) = state.try_borrow_mut() else { return Ok(answer) };
        if !state.alive {
            return Ok(answer);
        }
        match method {
            "onSurfaceTextureDestroyed" => {
                state.release(env);
                Ok(())
            }
            "onViewDetachedFromWindow" => {
                state.deactivate_vote(env);
                Ok(())
            }
            "onViewAttachedToWindow" => {
                if state.texture.is_some() {
                    state.set_vote_active(true);
                }
                Ok(())
            }
            _ => follow(env, &mut state),
        }
    };
    if let Err(e) = followed {
        clear_exception(env);
        log::warn!("nsh-skia: {e}");
    }
    if method == "onViewAttachedToWindow" {
        update_vote(env, key);
    }
    Ok(answer)
}

fn follow(env: &mut JNIEnv<'_>, state: &mut State) -> nsh::jni::errors::Result<()> {
    if state.id == 0 {
        state.hide();
        return Ok(());
    }
    let view = state.view.clone();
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
            window: NativeWindow { ptr: window, vote: state.vote.clone() },
        });
        state.set_vote_active(true);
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
    fn set_prop(&mut self, env: &mut JNIEnv<'_>, name: &str, value: Option<&JsonValue>) {
        if name == "canvas" {
            let mut state = self.state.borrow_mut();
            state.id = value.and_then(JsonValue::as_u64).unwrap_or(0) as u32;
            if state.shown.is_some_and(|(id, _)| id != state.id) {
                state.hide();
            }
            if let Err(e) = follow(env, &mut state) {
                clear_exception(env);
                log::warn!("nsh-skia: {e}");
            }
        }
    }
    fn destroy(&mut self, env: &mut JNIEnv<'_>) {
        let mut state = self.state.borrow_mut();
        state.alive = false;
        if let Some(vote) = &state.vote {
            remove_callbacks(env, vote.handler.as_obj(), vote.runnable.as_obj());
        }
        if let Some(listener) = self.listener.take() {
            let view = state.view.as_obj();
            let null = JObject::null();
            let none = JValue::Object(&null);
            let _ = env.call_method(
                view,
                "setSurfaceTextureListener",
                "(Landroid/view/TextureView$SurfaceTextureListener;)V",
                &[none],
            );
            let listener = JValue::Object(listener.as_obj());
            let _ = env.call_method(
                view,
                "removeOnLayoutChangeListener",
                "(Landroid/view/View$OnLayoutChangeListener;)V",
                &[listener],
            );
            let _ = env.call_method(
                view,
                "removeOnAttachStateChangeListener",
                "(Landroid/view/View$OnAttachStateChangeListener;)V",
                &[listener],
            );
            clear_exception(env);
        }
        drop(self.vote_runnable.take());
        CANVASES.with_borrow_mut(|c| c.remove(&self.key));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animating_present_requests_one_pending_vote() {
        let start = Instant::now();
        let mut timing = Timing::default();
        timing.set_active(true);
        assert!(!timing.record_present(start));
        assert!(timing.record_present(start + Duration::from_millis(16)));
        assert!(!timing.record_present(start + Duration::from_millis(32)));
        assert_eq!(timing.last_present, Some(start + Duration::from_millis(32)));
        assert_eq!(timing.last_animating, Some(start + Duration::from_millis(32)));
        assert!(timing.update_pending);
    }

    #[test]
    fn slow_or_inactive_present_does_not_vote() {
        let start = Instant::now();
        let mut timing = Timing::default();
        assert!(!timing.record_present(start));
        assert!(!timing.record_present(start + Duration::from_millis(16)));
        timing.set_active(true);
        assert!(!timing.record_present(start));
        assert!(!timing.record_present(start + ANIMATING_INTERVAL + Duration::from_millis(1)));
        assert_eq!(timing.last_animating, None);
        assert!(!timing.update_pending);
        assert!(timing.record_present(start + ANIMATING_INTERVAL + Duration::from_millis(1) + ANIMATING_INTERVAL));
    }

    #[test]
    fn poll_vote_schedules_idle_cutoff_then_clears() {
        let start = Instant::now();
        let mut timing = Timing::default();
        timing.set_active(true);
        assert!(!timing.record_present(start));
        assert!(timing.record_present(start + Duration::from_millis(16)));
        let animating_at = start + Duration::from_millis(16);
        assert_eq!(timing.poll_vote(animating_at + Duration::from_millis(100)), Some(Duration::from_millis(400)));
        assert!(timing.update_pending);
        assert_eq!(timing.poll_vote(animating_at + IDLE_AFTER), None);
        assert!(!timing.update_pending);
    }

    #[test]
    fn deactivating_resets_timing() {
        let start = Instant::now();
        let mut timing = Timing::default();
        timing.set_active(true);
        assert!(!timing.record_present(start));
        assert!(timing.record_present(start + Duration::from_millis(16)));
        timing.set_active(false);
        assert!(!timing.active);
        assert_eq!(timing.last_present, None);
        assert_eq!(timing.last_animating, None);
        assert!(!timing.update_pending);
        assert_eq!(timing.poll_vote(start + Duration::from_millis(16)), None);
        timing.set_active(true);
        assert!(!timing.record_present(start + Duration::from_millis(24)));
    }
}
