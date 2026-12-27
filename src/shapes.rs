use std::cell::RefCell;

use nsh_core::{element::JsError, prelude::*};
use skia_safe::{BlendMode, Canvas, Color4f, Paint, Point, RRect, Rect, canvas::SaveLayerRec};

use crate::{
    args::{ColorArg, RRectArg, RectArg},
    errors,
};

#[derive(Clone, Copy)]
enum Shape {
    Rect(Rect),
    RRect(RRect),
    Circle(Point, f32),
}

impl Shape {
    fn move_to(&mut self, x: f32, y: f32) {
        match self {
            Shape::Rect(r) => *r = Rect::from_xywh(x, y, r.width(), r.height()),
            Shape::RRect(r) => {
                let bounds = *r.bounds();
                r.offset((x - bounds.left, y - bounds.top));
            }
            Shape::Circle(center, _) => *center = Point::new(x, y),
        }
    }
}

#[class]
pub struct SkShapeBlob(RefCell<Vec<(Shape, Color4f)>>);

impl SkShapeBlob {
    fn add(&self, shape: Shape, color: Color4f) -> usize {
        let mut shapes = self.0.borrow_mut();
        shapes.push((shape, color));
        shapes.len() - 1
    }

    fn change(&self, index: usize, f: impl FnOnce(&mut (Shape, Color4f))) -> Result<(), JsError> {
        match self.0.borrow_mut().get_mut(index) {
            Some(entry) => {
                f(entry);
                Ok(())
            }
            None => Err(errors::validation(format!("ShapeBlob: there is no shape {index}"))),
        }
    }

    // why: the paint's color, shader, style, path effect and mask filter are ignored, as in react-native-skia.
    pub(crate) fn draw(&self, canvas: &Canvas, paint: Option<&Paint>) {
        let alpha = paint.map_or(1.0, Paint::alpha_f);
        let blend = paint.map_or(BlendMode::SrcOver, |p| p.blend_mode_or(BlendMode::SrcOver));
        let image_filter = paint.and_then(Paint::image_filter);
        let mut fill = Paint::default();
        fill.set_anti_alias(true);
        fill.set_color_filter(paint.and_then(Paint::color_filter));
        let layer = match image_filter {
            Some(filter) => {
                let mut layer = Paint::default();
                layer.set_image_filter(filter).set_blend_mode(blend);
                Some(canvas.save_layer(&SaveLayerRec::default().paint(&layer)))
            }
            None => {
                fill.set_blend_mode(blend);
                None
            }
        };
        for (shape, color) in self.0.borrow().iter() {
            fill.set_color4f(Color4f::new(color.r, color.g, color.b, color.a * alpha), None);
            match shape {
                Shape::Rect(r) => canvas.draw_rect(r, &fill),
                Shape::RRect(r) => canvas.draw_rrect(r, &fill),
                Shape::Circle(center, radius) => canvas.draw_circle(*center, *radius, &fill),
            };
        }
        if let Some(count) = layer {
            canvas.restore_to_count(count);
        }
    }
}

#[class]
impl SkShapeBlob {
    pub fn new() -> Self {
        Self(RefCell::default())
    }
    pub fn add_rect(&self, rect: RectArg, color: ColorArg) -> usize {
        self.add(Shape::Rect(rect.0), color.0)
    }
    pub fn add_r_rect(&self, rrect: RRectArg, color: ColorArg) -> usize {
        self.add(Shape::RRect(rrect.0), color.0)
    }
    pub fn add_circle(&self, cx: f32, cy: f32, r: f32, color: ColorArg) -> usize {
        self.add(Shape::Circle(Point::new(cx, cy), r), color.0)
    }
    pub fn set_position(&self, index: usize, x: f32, y: f32) -> Result<(), JsError> {
        self.change(index, |(shape, _)| shape.move_to(x, y))
    }
    pub fn set_color(&self, index: usize, color: ColorArg) -> Result<(), JsError> {
        self.change(index, |(_, held)| *held = color.0)
    }
    #[getter]
    pub fn count(&self) -> usize {
        self.0.borrow().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(blob: &SkShapeBlob, paint: Option<&Paint>, x: i32, y: i32) -> [u8; 4] {
        let mut surface = crate::canvas::raster(8, 8).unwrap();
        blob.draw(surface.canvas(), paint);
        let image = crate::objects::read_pixels(&surface.image_snapshot()).unwrap();
        let at = (y * 8 + x) as usize * 4;
        image[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn shapes_are_drawn_moved_and_recolored() {
        let red = Color4f::new(1., 0., 0., 1.);
        let blue = Color4f::new(0., 0., 1., 1.);
        let blob = SkShapeBlob::new();
        let rect = blob.add_rect(RectArg(Rect::from_xywh(0., 0., 2., 2.)), ColorArg(red));
        let rounded = RRect::new_rect_xy(Rect::from_xywh(4., 4., 4., 4.), 1., 1.);
        let rrect = blob.add_r_rect(RRectArg(rounded), ColorArg(red));
        let circle = blob.add_circle(2., 6., 2., ColorArg(red));
        assert_eq!((rect, rrect, circle, blob.count()), (0, 1, 2, 3));
        assert_eq!(pixel(&blob, None, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&blob, None, 6, 6), [255, 0, 0, 255]);
        assert_eq!(pixel(&blob, None, 2, 6), [255, 0, 0, 255]);

        blob.set_position(rect, 6., 0.).unwrap();
        blob.set_color(rect, ColorArg(blue)).unwrap();
        assert_eq!(pixel(&blob, None, 1, 1), [0, 0, 0, 0]);
        assert_eq!(pixel(&blob, None, 7, 1), [0, 0, 255, 255]);
        blob.set_position(rrect, 0., 0.).unwrap();
        assert_eq!(pixel(&blob, None, 2, 2), [255, 0, 0, 255]);
        assert!(blob.set_position(3, 0., 0.).is_err());
        assert!(blob.set_color(3, ColorArg(red)).is_err());
    }

    #[test]
    fn the_paint_gives_its_opacity_and_not_its_color() {
        let blob = SkShapeBlob::new();
        blob.add_rect(RectArg(Rect::from_xywh(0., 0., 8., 8.)), ColorArg(Color4f::new(1., 0., 0., 1.)));
        let mut paint = Paint::new(Color4f::new(0., 1., 0., 1.), None);
        paint.set_alpha_f(0.5);
        let [r, g, _, a] = pixel(&blob, Some(&paint), 4, 4);
        assert_eq!((r, g), (255, 0));
        assert!((127..=129).contains(&a), "{a}");
    }
}
