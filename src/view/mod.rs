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
use rustc_hash::{FxHashMap, FxHashSet};
use skia_safe::{AlphaType, ColorType, ImageInfo, Picture, Surface};

pub(crate) struct Frame {
    pub(crate) picture: Picture,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(crate) reads_target: bool,
    pub(crate) device_independent_fonts: bool,
}

#[derive(Default)]
struct Frames {
    pictures: FxHashMap<u32, (Picture, bool)>,
    device_independent_fonts: FxHashSet<u32>,
}

static PICTURES: Mutex<Option<Frames>> = Mutex::new(None);

pub(crate) fn surface_props(device_independent_fonts: bool) -> Option<skia_safe::SurfaceProps> {
    device_independent_fonts.then(|| {
        skia_safe::SurfaceProps::new(
            skia_safe::SurfacePropsFlags::USE_DEVICE_INDEPENDENT_FONTS,
            skia_safe::PixelGeometry::Unknown,
        )
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) struct Pending(Mutex<Option<FxHashSet<u32>>>);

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
    let frames = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    let frames = frames.as_ref()?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let (picture, reads_target) = frames.pictures.get(&id)?.clone();
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let (picture, _) = frames.pictures.get(&id)?.clone();
    Some(Frame {
        picture,
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        reads_target,
        device_independent_fonts: frames.device_independent_fonts.contains(&id),
    })
}

pub(crate) fn show(id: u32, picture: Picture, reads_target: bool) {
    PICTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .pictures
        .insert(id, (picture, reads_target));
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
        if let Some(frames) = PICTURES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            frames.pictures.remove(&id);
            frames.device_independent_fonts.remove(&id);
        }
    }
    pub fn set_device_independent_fonts(id: u32, enabled: bool) {
        let mut frames = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
        if enabled {
            frames.get_or_insert_default().device_independent_fonts.insert(id);
        } else if let Some(frames) = frames.as_mut() {
            frames.device_independent_fonts.remove(&id);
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

fn pixels(
    held: &RefCell<Option<(Surface, bool)>>,
    id: u32,
    w: f32,
    h: f32,
    scale: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    let frame = frame(id)?;
    let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut held = held.borrow_mut();
    if held
        .as_ref()
        .is_none_or(|(s, dif)| (s.width(), s.height()) != (pw, ph) || *dif != frame.device_independent_fonts)
    {
        *held = None;
        let info = ImageInfo::new((pw, ph), ColorType::RGBA8888, AlphaType::Premul, None);
        let props = surface_props(frame.device_independent_fonts);
        *held = Some((skia_safe::surfaces::raster(&info, None, props.as_ref())?, frame.device_independent_fonts));
    }
    let (surface, _) = held.as_mut()?;
    let canvas = surface.canvas();
    canvas.clear(skia_safe::Color::TRANSPARENT);
    canvas.save();
    canvas.scale((scale, scale)).draw_picture(&frame.picture, None, None);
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
        PICTURES.lock().unwrap().get_or_insert_default().pictures.insert(id, (picture, false));
    }

    #[test]
    fn surface_props_sets_device_independent_fonts_flag() {
        assert!(surface_props(false).is_none());
        let props = surface_props(true).expect("surface props");
        assert!(props.is_use_device_independent_fonts());
        assert_eq!(props.pixel_geometry(), skia_safe::PixelGeometry::Unknown);
    }

    #[test]
    fn device_independent_fonts_tracks_per_canvas_and_clears_on_release() {
        let (a, b) = (u32::MAX - 2, u32::MAX - 3);
        let rect = skia_safe::Rect::from_wh(2., 2.);
        let empty = crate::canvas::record(rect, |_| Ok(())).unwrap();
        SkiaHost::set_device_independent_fonts(a, true);
        put(a, empty.clone());
        put(b, empty.clone());
        assert!(frame(a).unwrap().device_independent_fonts);
        assert!(!frame(b).unwrap().device_independent_fonts);
        SkiaHost::set_device_independent_fonts(a, false);
        assert!(!frame(a).unwrap().device_independent_fonts);
        SkiaHost::set_device_independent_fonts(a, true);
        SkiaHost::release(a);
        assert!(frame(a).is_none());
        put(a, empty);
        assert!(!frame(a).unwrap().device_independent_fonts);
        SkiaHost::release(a);
        SkiaHost::release(b);
    }

    #[test]
    fn an_image_frame_recreates_its_surface_when_device_independent_fonts_changes() {
        let id = u32::MAX - 4;
        let rect = skia_safe::Rect::from_wh(2., 2.);
        let empty = crate::canvas::record(rect, |_| Ok(())).unwrap();
        let held = RefCell::new(None);
        put(id, empty);
        SkiaHost::set_device_independent_fonts(id, false);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((false, false))
        );
        SkiaHost::set_device_independent_fonts(id, true);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((true, true))
        );
        SkiaHost::set_device_independent_fonts(id, false);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((false, false))
        );
        SkiaHost::release(id);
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
        assert_eq!(held.borrow().as_ref().map(|(s, _)| (s.width(), s.height())), Some((2, 2)));
    }
}
