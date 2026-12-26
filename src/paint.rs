use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use nsh_core::prelude::*;
use skia_safe::{BlendMode, Blender, Data, Paint, RuntimeEffect, runtime_effect::ChildPtr};

use crate::{
    args::{ColorArg, enums},
    objects::{SkColorFilter, SkImageFilter, SkMaskFilter, SkPathEffect, SkShader, inner},
    path::done,
};

#[class]
pub struct SkPaint(pub(crate) Paint, Rc<Cell<u64>>);

impl From<Paint> for SkPaint {
    fn from(paint: Paint) -> Self {
        Self(paint, Rc::new(Cell::new(1)))
    }
}

impl SkPaint {
    pub(crate) fn gen_token(&self) -> (u64, Weak<Cell<u64>>) {
        (self.1.get(), Rc::downgrade(&self.1))
    }
    fn bump(&self) {
        self.1.set(self.1.get().wrapping_add(1));
    }
    #[cfg(test)]
    pub(crate) fn gen_strong_count(&self) -> usize {
        Rc::strong_count(&self.1)
    }
}

pub(crate) fn new_paint() -> Paint {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint
}

const PLUS_DARKER: &str = "vec4 main(vec4 src, vec4 dst) {
    float outAlpha = min(1.0, src.a + dst.a);
    vec3 c = max(vec3(0.0), outAlpha - ((dst.a - dst.rgb) + (src.a - src.rgb)));
    return vec4(c, outAlpha);
}";

// why: react-native-skia's plusDarker is none of Skia's built-in blend modes.
pub(crate) fn set_plus_darker(paint: &mut Paint) {
    fn made() -> Option<Blender> {
        RuntimeEffect::make_for_blender(PLUS_DARKER, None).ok()?.make_blender(Data::new_empty(), None::<&[ChildPtr]>)
    }
    thread_local!(static BLENDER: Option<Blender> = made());
    paint.set_blender(BLENDER.with(Clone::clone));
}

#[class]
impl SkPaint {
    pub fn new() -> Self {
        Self::from(new_paint())
    }
    pub fn copy(&self) -> SkPaint {
        Self::from(self.0.clone())
    }
    pub fn reset(&mut self) {
        self.0 = Paint::default();
        self.bump();
    }
    pub fn assign(this: Instance<Self>, paint: Instance<SkPaint>) {
        if !this.ptr_eq(&paint) {
            let other = paint.with(|p| p.0.clone());
            this.with_mut(|p| {
                p.0 = other;
                p.bump();
            });
        }
    }
    pub fn get_color(&self) -> Vec<f32> {
        let c = self.0.color4f();
        vec![c.r, c.g, c.b, c.a]
    }
    pub fn get_alphaf(&self) -> f32 {
        self.0.alpha_f()
    }
    pub fn get_stroke_cap(&self) -> i32 {
        self.0.stroke_cap() as i32
    }
    pub fn get_stroke_join(&self) -> i32 {
        self.0.stroke_join() as i32
    }
    pub fn get_stroke_miter(&self) -> f32 {
        self.0.stroke_miter()
    }
    pub fn get_stroke_width(&self) -> f32 {
        self.0.stroke_width()
    }
    pub fn set_color(&mut self, color: ColorArg) {
        self.0.set_color4f(color.0, None);
        self.bump();
    }
    pub fn set_alphaf(&mut self, alpha: f32) {
        self.0.set_alpha_f(alpha);
        self.bump();
    }
    pub fn set_anti_alias(&mut self, on: bool) {
        self.0.set_anti_alias(on);
        self.bump();
    }
    pub fn set_dither(&mut self, on: bool) {
        self.0.set_dither(on);
        self.bump();
    }
    pub fn set_blend_mode(&mut self, mode: i32) -> Result<(), String> {
        match mode {
            1001 => set_plus_darker(&mut self.0),
            1002 => done(self.0.set_blend_mode(BlendMode::Plus)),
            _ => done(self.0.set_blend_mode(enums::blend(mode)?)),
        }
        self.bump();
        Ok(())
    }
    pub fn set_style(&mut self, style: i32) -> Result<(), String> {
        self.0.set_style(enums::paint_style(style)?);
        self.bump();
        Ok(())
    }
    pub fn set_stroke_cap(&mut self, cap: i32) -> Result<(), String> {
        self.0.set_stroke_cap(enums::cap(cap)?);
        self.bump();
        Ok(())
    }
    pub fn set_stroke_join(&mut self, join: i32) -> Result<(), String> {
        self.0.set_stroke_join(enums::join(join)?);
        self.bump();
        Ok(())
    }
    pub fn set_stroke_miter(&mut self, limit: f32) {
        self.0.set_stroke_miter(limit);
        self.bump();
    }
    pub fn set_stroke_width(&mut self, width: f32) {
        self.0.set_stroke_width(width);
        self.bump();
    }
    pub fn set_shader(&mut self, shader: Option<Instance<SkShader>>) {
        self.0.set_shader(inner(&shader, |s| &s.0));
        self.bump();
    }
    pub fn set_color_filter(&mut self, filter: Option<Instance<SkColorFilter>>) {
        self.0.set_color_filter(inner(&filter, |s| &s.0));
        self.bump();
    }
    pub fn set_image_filter(&mut self, filter: Option<Instance<SkImageFilter>>) {
        self.0.set_image_filter(inner(&filter, |s| &s.0));
        self.bump();
    }
    pub fn set_mask_filter(&mut self, filter: Option<Instance<SkMaskFilter>>) {
        self.0.set_mask_filter(inner(&filter, |s| &s.0));
        self.bump();
    }
    pub fn set_path_effect(&mut self, effect: Option<Instance<SkPathEffect>>) {
        self.0.set_path_effect(inner(&effect, |s| &s.0));
        self.bump();
    }
}
