#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) mod apple;
#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", windows))]
mod queue;
#[cfg(any(target_os = "android", windows))]
mod vulkan;
#[cfg(windows)]
pub(crate) mod windows;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{element::ImageSrc, geometry::Size, prelude::*};
use rustc_hash::FxHashMap;
use skia_safe::{AlphaType, ColorType, ImageInfo, Picture, Surface};

#[derive(Clone)]
pub(crate) struct Frame {
    pub(crate) picture: Picture,
    #[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
    pub(crate) reads_target: bool,
}

static PICTURES: Mutex<Option<FxHashMap<u32, Frame>>> = Mutex::new(None);

#[cfg(any(target_os = "linux", test))]
pub(crate) struct Pending(Mutex<Option<rustc_hash::FxHashSet<u32>>>);

#[cfg(any(target_os = "linux", test))]
impl Pending {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(None))
    }
    pub(crate) fn mark(&self, id: u32) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id)
    }
    pub(crate) fn clear(&self, id: u32) {
        if let Some(ids) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            ids.remove(&id);
        }
    }
}

pub(crate) fn frame(id: u32) -> Option<Frame> {
    PICTURES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&id).cloned()
}

pub(crate) fn picture(id: u32) -> Option<Picture> {
    frame(id).map(|f| f.picture)
}

pub(crate) fn show(id: u32, picture: Picture, reads_target: bool) {
    let frame = Frame { picture, reads_target };
    PICTURES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id, frame);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    apple::redraw(id);
    #[cfg(target_os = "linux")]
    linux::redraw(id);
    #[cfg(target_os = "android")]
    android::redraw(id);
    #[cfg(windows)]
    windows::redraw(id);
}

#[module]
pub struct SkiaHost;

#[module]
impl SkiaHost {
    pub fn allocate() -> u32 {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
    pub fn release(id: u32) {
        if let Some(p) = PICTURES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            p.remove(&id);
        }
    }
    pub fn has_gpu_view() -> bool {
        #[cfg(target_os = "android")]
        return android::works();
        #[cfg(windows)]
        return windows::works();
        #[cfg(not(any(target_os = "android", windows)))]
        cfg!(any(target_os = "macos", target_os = "ios", target_os = "linux"))
    }
    pub fn frames() -> u32 {
        FRAMES.load(Ordering::Relaxed)
    }
}

pub(crate) static FRAMES: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, PartialEq, Props)]
pub struct SkiaImageProps {
    pub canvas: Prop<u32>,
    pub frame: Prop<u32>,
    pub width: Prop<f64>,
    pub height: Prop<f64>,
    pub scale: Prop<f64>,
}

#[component]
pub fn SkiaImage(props: SkiaImageProps) -> impl IntoElement {
    let held = Rc::new(RefCell::new(None));
    let src = move || {
        props.frame.get();
        let (w, h, scale) = (props.width.get() as f32, props.height.get() as f32, props.scale.get() as f32);
        let (pw, ph, pixels) = pixels(&held, props.canvas.get(), w, h, scale).unwrap_or((1, 1, vec![0; 4]));
        ImageSrc::rgba(pw, ph, Pixels(Arc::new(pixels))).size(Size::new(px(w), px(h)))
    };
    image(src)
}

fn pixels(held: &RefCell<Option<Surface>>, id: u32, w: f32, h: f32, scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    let picture = picture(id)?;
    let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut held = held.borrow_mut();
    if held.as_ref().is_none_or(|s| (s.width(), s.height()) != (pw, ph)) {
        *held = Some(crate::canvas::raster(pw, ph).ok()?);
    }
    let surface = held.as_mut()?;
    let canvas = surface.canvas();
    canvas.clear(skia_safe::Color::TRANSPARENT);
    canvas.save();
    canvas.scale((scale, scale)).draw_picture(&picture, None, None);
    canvas.restore();
    let info = ImageInfo::new((pw, ph), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let row = pw as usize * 4;
    let mut out = vec![0; row * ph as usize];
    surface.read_pixels(&info, &mut out, row, (0, 0)).then_some((pw as u32, ph as u32, out))
}

struct Pixels(Arc<Vec<u8>>);

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(id: u32, picture: Picture) {
        PICTURES.lock().unwrap().get_or_insert_default().insert(id, Frame { picture, reads_target: false });
    }

    #[test]
    fn a_canvas_is_pending_once_until_its_redraw_runs() {
        let pending = Pending::new();
        assert!(pending.mark(1));
        assert!(!pending.mark(1));
        assert!(pending.mark(2));
        pending.clear(1);
        assert!(pending.mark(1));
    }

    #[test]
    fn an_image_frame_drawn_again_at_its_size_starts_clear() {
        let rect = skia_safe::Rect::from_wh(2., 2.);
        let red = crate::canvas::record(rect, |c| {
            c.clear(skia_safe::Color::RED);
            Ok(())
        })
        .unwrap();
        let empty = crate::canvas::record(rect, |_| Ok(())).unwrap();
        let held = RefCell::new(None);
        put(u32::MAX, red);
        assert_eq!(pixels(&held, u32::MAX, 2., 2., 1.).unwrap().2, [255, 0, 0, 255].repeat(4));
        put(u32::MAX, empty);
        assert_eq!(pixels(&held, u32::MAX, 2., 2., 1.).unwrap().2, [0; 16]);
        assert_eq!(held.borrow().as_ref().map(|s: &Surface| (s.width(), s.height())), Some((2, 2)));
    }
}
