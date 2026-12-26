use std::cell::Cell;

use nsh_core::{element::JsError, prelude::*};

use crate::{args::RectArg, canvas::SkCanvas, errors, objects::Assets};

#[cfg(all(feature = "skottie", target_os = "linux"))]
use skia_safe::skottie::Animation;

#[cfg(not(all(feature = "skottie", target_os = "linux")))]
pub enum Animation {}

#[cfg(all(feature = "skottie", target_os = "linux"))]
fn animation(json: &str, assets: Option<Assets>) -> Option<Animation> {
    let fonts = crate::objects::font_mgr();
    let resources = crate::objects::Resources { assets: assets.unwrap_or_default(), fonts: fonts.clone() };
    skia_safe::skottie::Builder::new().set_font_manager(fonts).set_resource_provider(resources).make(json)
}

#[cfg(not(all(feature = "skottie", target_os = "linux")))]
fn animation(_: &str, _: Option<Assets>) -> Option<Animation> {
    None
}

#[cfg(not(all(feature = "skottie", target_os = "linux")))]
impl Animation {
    fn duration(&self) -> f32 {
        match *self {}
    }
    fn fps(&self) -> f32 {
        match *self {}
    }
    fn version(&self) -> String {
        match *self {}
    }
    fn size(&self) -> skia_safe::Size {
        match *self {}
    }
    fn seek_frame(&self, _: f64) {
        match *self {}
    }
    fn render(&self, _: &skia_safe::Canvas, _: Option<skia_safe::Rect>) {
        match *self {}
    }
}

const SUPPORTED: bool = cfg!(all(feature = "skottie", target_os = "linux"));

#[class]
pub struct SkSkottie {
    animation: Animation,
    last_frame: Cell<Option<u64>>,
}

fn frame_key(frame: f64) -> Option<u64> {
    (!frame.is_nan()).then_some(frame.to_bits())
}

fn seek_if_needed(last_frame: &Cell<Option<u64>>, frame: f64, seek: impl FnOnce(f64)) {
    let key = frame_key(frame);
    if key.is_some() && last_frame.get() == key {
        return;
    }
    seek(frame);
    last_frame.set(key);
}

impl SkSkottie {
    pub(crate) fn draw(&self, canvas: &skia_safe::Canvas, frame: f64) {
        seek_if_needed(&self.last_frame, frame, |f| self.animation.seek_frame(f));
        self.animation.render(canvas, None);
    }
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct SizeOut {
    pub width: f32,
    pub height: f32,
}

#[class]
impl SkSkottie {
    pub fn make(json: String, assets: Option<Assets>) -> Result<SkSkottie, JsError> {
        if !SUPPORTED {
            return Err(errors::internal(
                "Skottie.Make: this build has no Skottie (rust-skia publishes it for Linux, with the `skottie` feature)",
            ));
        }
        animation(&json, assets)
            .map(|animation| SkSkottie { animation, last_frame: Cell::new(None) })
            .ok_or_else(|| errors::validation("Skottie.Make: the JSON is not a Lottie animation Skottie can read"))
    }
    pub fn duration(&self) -> f32 {
        self.animation.duration()
    }
    pub fn fps(&self) -> f32 {
        self.animation.fps()
    }
    pub fn version(&self) -> String {
        self.animation.version().to_string()
    }
    pub fn size(&self) -> SizeOut {
        let size = self.animation.size();
        SizeOut { width: size.width, height: size.height }
    }
    pub fn seek_frame(&self, frame: f64) {
        self.animation.seek_frame(frame);
        self.last_frame.set(frame_key(frame));
    }
    pub fn render(&self, canvas: &SkCanvas, dst_rect: Option<RectArg>) -> Result<(), String> {
        canvas.draw(|c| self.animation.render(c, dst_rect.map(|r| r.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_if_needed_skips_identical_frames_and_never_caches_nan() {
        let last = Cell::new(None);
        let mut calls = Vec::new();
        let mut draw = |frame: f64| seek_if_needed(&last, frame, |f| calls.push(f));

        draw(1.0);
        draw(1.0);
        draw(2.0);
        draw(f64::NAN);
        draw(f64::NAN);
        last.set(frame_key(3.0));
        draw(3.0);
        draw(4.0);
        last.set(frame_key(f64::NAN));
        assert_eq!(last.get(), None);
        draw(4.0);

        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0], 1.0);
        assert_eq!(calls[1], 2.0);
        assert!(calls[2].is_nan());
        assert!(calls[3].is_nan());
        assert_eq!(calls[4], 4.0);
        assert_eq!(calls[5], 4.0);
        assert_eq!(last.get(), frame_key(4.0));
    }
}
