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
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{element::ImageSrc, geometry::Size, prelude::*};
use skia_safe::Picture;

static PICTURES: Mutex<Option<HashMap<u32, Picture>>> = Mutex::new(None);

pub(crate) fn picture(id: u32) -> Option<Picture> {
    PICTURES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&id).cloned()
}

pub(crate) fn show(id: u32, picture: Picture) {
    PICTURES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id, picture);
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
    let src = move || {
        props.frame.get();
        let (w, h, scale) = (props.width.get() as f32, props.height.get() as f32, props.scale.get() as f32);
        let (pw, ph, pixels) = pixels(props.canvas.get(), w, h, scale).unwrap_or((1, 1, vec![0; 4]));
        ImageSrc::rgba(pw, ph, Pixels(Arc::new(pixels))).size(Size::new(px(w), px(h)))
    };
    image(src)
}

fn pixels(id: u32, w: f32, h: f32, scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    let picture = picture(id)?;
    let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut surface = crate::canvas::raster(pw, ph).ok()?;
    surface.canvas().scale((scale, scale)).draw_picture(&picture, None, None);
    let pixels = crate::objects::read_pixels(&surface.image_snapshot()).ok()?;
    Some((pw as u32, ph as u32, pixels))
}

struct Pixels(Arc<Vec<u8>>);

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
