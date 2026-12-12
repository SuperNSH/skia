use nsh_core::{element::JsError, prelude::*};

use crate::{args::RectArg, canvas::SkCanvas, errors};

#[cfg(all(feature = "skottie", target_os = "linux"))]
use skia_safe::skottie::Animation;

#[cfg(not(all(feature = "skottie", target_os = "linux")))]
pub enum Animation {}

#[cfg(not(all(feature = "skottie", target_os = "linux")))]
impl Animation {
    fn from_str(_: &str) -> Option<Self> {
        None
    }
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
pub struct SkSkottie(Animation);

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct SizeOut {
    pub width: f32,
    pub height: f32,
}

#[class]
impl SkSkottie {
    pub fn make(json: String) -> Result<SkSkottie, JsError> {
        if !SUPPORTED {
            return Err(errors::internal(
                "Skottie.Make: this build has no Skottie (rust-skia publishes it for Linux, with the `skottie` feature)",
            ));
        }
        Animation::from_str(&json)
            .map(SkSkottie)
            .ok_or_else(|| errors::validation("Skottie.Make: the JSON is not a Lottie animation Skottie can read"))
    }
    pub fn duration(&self) -> f32 {
        self.0.duration()
    }
    pub fn fps(&self) -> f32 {
        self.0.fps()
    }
    pub fn version(&self) -> String {
        self.0.version().to_string()
    }
    pub fn size(&self) -> SizeOut {
        let size = self.0.size();
        SizeOut { width: size.width, height: size.height }
    }
    pub fn seek_frame(&self, frame: f64) {
        self.0.seek_frame(frame);
    }
    pub fn render(&self, canvas: &SkCanvas, dst_rect: Option<RectArg>) -> Result<(), String> {
        canvas.draw(|c| self.0.render(c, dst_rect.map(|r| r.0)))
    }
}
