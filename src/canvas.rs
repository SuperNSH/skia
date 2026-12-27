use std::{
    cell::RefCell,
    ffi::c_void,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nsh_core::{
    element::{JsError, Later},
    prelude::*,
};
use skia_safe::{
    AlphaType, Canvas, ColorType, CubicResampler, Image, ImageInfo, Paint, Picture, PictureRecorder, Rect, Surface,
    canvas::{SaveLayerFlags, SaveLayerRec, SrcRectConstraint},
    gpu, surfaces,
};

use crate::{
    args::{ColorArg, Colors, Floats, InfoArg, MatrixArg, Points, RRectArg, RectArg, Rects, Transforms, enums},
    errors,
    objects::{
        SkFont, SkImage, SkImageFilter, SkMatrix, SkPicture, SkSvg, SkTextBlob, SkVertices, inner, pixels_later, zeroed,
    },
    paint::SkPaint,
    path::{SkPath, bad},
    shapes::SkShapeBlob,
    value::{Value, sampling_of},
};

enum Target {
    Surface { surface: Surface, gpu: bool },
    Recorder(PictureRecorder),
    Done,
}

type Shared = Rc<RefCell<Target>>;

#[class]
pub struct SkCanvas(Shared);

impl SkCanvas {
    pub(crate) fn draw<R>(&self, f: impl FnOnce(&Canvas) -> R) -> Result<R, String> {
        match &mut *self.0.borrow_mut() {
            Target::Surface { surface, gpu: true } => Ok(crate::interop::locked(|| f(surface.canvas()))),
            Target::Surface { surface, .. } => Ok(f(surface.canvas())),
            Target::Recorder(r) => r.recording_canvas().map(f).ok_or_else(|| "nothing is being recorded".into()),
            Target::Done => Err("the recording this canvas belongs to is finished".into()),
        }
    }
}

impl SkCanvas {
    pub(crate) fn is_gpu(&self) -> bool {
        matches!(&*self.0.borrow(), Target::Surface { gpu: true, .. })
    }

    fn source(&self, image: &SkImage) -> Image {
        if self.is_gpu() { image.0.clone() } else { image.readable() }
    }
}

fn paint_of(p: &Option<Instance<SkPaint>>) -> Option<Paint> {
    inner(p, |p| &p.0)
}

#[class]
impl SkCanvas {
    pub fn clear(&self, color: ColorArg) -> Result<(), String> {
        self.draw(|c| {
            c.clear(color.0);
        })
    }
    pub fn draw_color(&self, color: ColorArg, mode: Option<i32>) -> Result<(), String> {
        let mode = mode.map(enums::blend).transpose()?;
        self.draw(|c| {
            c.draw_color(color.0, mode);
        })
    }
    pub fn draw_paint(&self, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_paint(&paint.0);
        })
    }
    pub fn draw_line(&self, x0: f32, y0: f32, x1: f32, y1: f32, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_line((x0, y0), (x1, y1), &paint.0);
        })
    }
    pub fn draw_rect(&self, rect: RectArg, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_rect(rect.0, &paint.0);
        })
    }
    pub fn draw_r_rect(&self, rrect: RRectArg, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_rrect(rrect.0, &paint.0);
        })
    }
    pub fn draw_d_r_rect(&self, outer: RRectArg, inner: RRectArg, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_drrect(outer.0, inner.0, &paint.0);
        })
    }
    pub fn draw_circle(&self, cx: f32, cy: f32, radius: f32, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_circle((cx, cy), radius, &paint.0);
        })
    }
    pub fn draw_oval(&self, oval: RectArg, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_oval(oval.0, &paint.0);
        })
    }
    pub fn draw_arc(
        &self,
        oval: RectArg,
        start: f32,
        sweep: f32,
        use_center: bool,
        paint: &SkPaint,
    ) -> Result<(), String> {
        self.draw(|c| {
            c.draw_arc(oval.0, start, sweep, use_center, &paint.0);
        })
    }
    pub fn draw_path(&self, path: &SkPath, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_path(&path.0, &paint.0);
        })
    }
    pub fn draw_points(&self, mode: i32, points: Points, paint: &SkPaint) -> Result<(), String> {
        let mode = enums::point_mode(mode)?;
        self.draw(|c| {
            c.draw_points(mode, &points.0, &paint.0);
        })
    }
    pub fn draw_vertices(&self, vertices: &SkVertices, mode: i32, paint: &SkPaint) -> Result<(), String> {
        let mode = enums::blend(mode)?;
        self.draw(|c| {
            c.draw_vertices(&vertices.0, mode, &paint.0);
        })
    }
    pub fn draw_patch(
        &self,
        cubics: Points,
        colors: Option<Colors>,
        texs: Option<Points>,
        mode: Option<i32>,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let cubics = cubics.0.try_into().map_err(|_| "a patch has 12 points")?;
        let colors = colors.map(|c| four_colors(&c.0)).transpose()?;
        let texs = texs.map(|t| t.0.try_into().map_err(|_| "a patch has 4 textures")).transpose()?;
        let mode = mode.map(enums::blend).transpose()?.unwrap_or(default_blend(colors.is_some()));
        let paint = paint_of(&paint).unwrap_or_default();
        self.draw(|c| {
            c.draw_patch(&cubics, colors.as_ref(), texs.as_ref(), mode, &paint);
        })
    }
    pub fn draw_atlas(
        &self,
        atlas: &SkImage,
        sprites: Rects,
        transforms: Transforms,
        paint: &SkPaint,
        mode: Option<i32>,
        colors: Option<Colors>,
        sampling: Option<Value>,
    ) -> Result<(), String> {
        let atlas = self.source(atlas);
        let mode = mode.map(enums::blend).transpose()?;
        let colors = colors.map(|c| c.0);
        let sampling = sampling_of(sampling.as_ref())?;
        self.draw(|c| atlas_on(c, &atlas, &sprites.0, &transforms.0, colors.as_deref(), mode, sampling, &paint.0))?
    }
    pub fn draw_image(&self, image: &SkImage, x: f32, y: f32, paint: Option<Instance<SkPaint>>) -> Result<(), String> {
        let image = self.source(image);
        let paint = paint_of(&paint);
        self.draw(|c| {
            c.draw_image(&image, (x, y), paint.as_ref());
        })
    }
    pub fn draw_image_options(
        &self,
        image: &SkImage,
        x: f32,
        y: f32,
        filter: i32,
        mipmap: i32,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let (paint, sampling) = (paint_of(&paint), enums::sampling(Some(filter), Some(mipmap))?);
        self.draw(|c| {
            c.draw_image_with_sampling_options(&image, (x, y), sampling, paint.as_ref());
        })
    }
    pub fn draw_image_cubic(
        &self,
        image: &SkImage,
        x: f32,
        y: f32,
        b: f32,
        c: f32,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let paint = paint_of(&paint);
        self.draw(|canvas| {
            canvas.draw_image_with_sampling_options(&image, (x, y), CubicResampler { b, c }, paint.as_ref());
        })
    }
    pub fn draw_image_rect(
        &self,
        image: &SkImage,
        src: RectArg,
        dest: RectArg,
        paint: &SkPaint,
        fast_sample: Option<bool>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let constraint = if fast_sample == Some(true) { SrcRectConstraint::Fast } else { SrcRectConstraint::Strict };
        self.draw(|c| {
            c.draw_image_rect(&image, Some((&src.0, constraint)), dest.0, &paint.0);
        })
    }
    pub fn draw_image_rect_options(
        &self,
        image: &SkImage,
        src: RectArg,
        dest: RectArg,
        filter: i32,
        mipmap: i32,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let sampling = enums::sampling(Some(filter), Some(mipmap))?;
        let paint = paint_of(&paint).unwrap_or_default();
        let src = Some((&src.0, SrcRectConstraint::Strict));
        self.draw(|c| {
            c.draw_image_rect_with_sampling_options(&image, src, dest.0, sampling, &paint);
        })
    }
    pub fn draw_image_rect_cubic(
        &self,
        image: &SkImage,
        src: RectArg,
        dest: RectArg,
        b: f32,
        c: f32,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let paint = paint_of(&paint).unwrap_or_default();
        let src = Some((&src.0, SrcRectConstraint::Strict));
        self.draw(|canvas| {
            let sampling = CubicResampler { b, c };
            canvas.draw_image_rect_with_sampling_options(&image, src, dest.0, sampling, &paint);
        })
    }
    pub fn draw_image_nine(
        &self,
        image: &SkImage,
        center: RectArg,
        dest: RectArg,
        filter: i32,
        paint: Option<Instance<SkPaint>>,
    ) -> Result<(), String> {
        let image = self.source(image);
        let (paint, filter) = (paint_of(&paint), enums::filter(filter)?);
        self.draw(|c| {
            c.draw_image_nine(&image, center.0.round(), dest.0, filter, paint.as_ref());
        })
    }
    pub fn draw_text(&self, text: String, x: f32, y: f32, paint: &SkPaint, font: &SkFont) -> Result<(), String> {
        self.draw(|c| {
            c.draw_str(text, (x, y), &font.0, &paint.0);
        })
    }
    pub fn draw_text_blob(&self, blob: &SkTextBlob, x: f32, y: f32, paint: &SkPaint) -> Result<(), String> {
        self.draw(|c| {
            c.draw_text_blob(&blob.0, (x, y), &paint.0);
        })
    }
    pub fn draw_glyphs(
        &self,
        glyphs: Floats,
        positions: Points,
        x: f32,
        y: f32,
        font: &SkFont,
        paint: &SkPaint,
    ) -> Result<(), String> {
        if glyphs.0.len() != positions.0.len() {
            return Err("glyphs need one position each".into());
        }
        let glyphs: Vec<u16> = glyphs.0.iter().map(|g| *g as u16).collect();
        self.draw(|c| c.draw_glyphs_at(&glyphs, &positions.0[..], (x, y), &font.0, &paint.0))
    }
    pub fn draw_shapes(&self, blob: &SkShapeBlob, paint: Option<Instance<SkPaint>>) -> Result<(), String> {
        let paint = paint_of(&paint);
        self.draw(|c| blob.draw(c, paint.as_ref()))
    }
    pub fn draw_svg(&self, svg: &SkSvg, width: Option<f32>, height: Option<f32>) -> Result<(), String> {
        self.draw(|c| svg_on(c, &svg.0, width, height))
    }
    pub fn draw_picture(&self, picture: &SkPicture) -> Result<(), String> {
        self.draw(|c| {
            c.draw_picture(&picture.0, None, None);
        })
    }
    pub fn save(&self) -> Result<usize, String> {
        self.draw(Canvas::save)
    }
    pub fn save_layer(
        &self,
        paint: Option<Instance<SkPaint>>,
        bounds: Option<RectArg>,
        backdrop: Option<Instance<SkImageFilter>>,
        flags: Option<u32>,
    ) -> Result<usize, String> {
        let (paint, backdrop) = (paint_of(&paint), inner(&backdrop, |b| &b.0));
        let bounds = bounds.map(|b| b.0);
        let mut rec = SaveLayerRec::default().flags(SaveLayerFlags::from_bits_truncate(flags.unwrap_or(0)));
        if let Some(p) = &paint {
            rec = rec.paint(p);
        }
        if let Some(b) = &bounds {
            rec = rec.bounds(b);
        }
        if let Some(b) = &backdrop {
            rec = rec.backdrop(b);
        }
        self.draw(|c| c.save_layer(&rec))
    }
    pub fn restore(&self) -> Result<(), String> {
        self.draw(|c| {
            c.restore();
        })
    }
    pub fn restore_to_count(&self, count: usize) -> Result<(), String> {
        self.draw(|c| {
            c.restore_to_count(count);
        })
    }
    pub fn get_save_count(&self) -> Result<usize, String> {
        self.draw(Canvas::save_count)
    }
    pub fn rotate(&self, degrees: f32, rx: f32, ry: f32) -> Result<(), String> {
        self.draw(|c| {
            c.rotate(degrees, Some((rx, ry).into()));
        })
    }
    pub fn scale(&self, sx: f32, sy: f32) -> Result<(), String> {
        self.draw(|c| {
            c.scale((sx, sy));
        })
    }
    pub fn skew(&self, sx: f32, sy: f32) -> Result<(), String> {
        self.draw(|c| {
            c.skew((sx, sy));
        })
    }
    pub fn translate(&self, dx: f32, dy: f32) -> Result<(), String> {
        self.draw(|c| {
            c.translate((dx, dy));
        })
    }
    pub fn concat(&self, matrix: MatrixArg) -> Result<(), String> {
        self.draw(|c| {
            c.concat(&matrix.0);
        })
    }
    pub fn get_total_matrix(&self) -> Result<SkMatrix, String> {
        self.draw(|c| c.local_to_device_as_3x3().into())
    }
    pub fn clip_rect(&self, rect: RectArg, op: i32, anti_alias: bool) -> Result<(), String> {
        let op = enums::clip_op(op)?;
        self.draw(|c| {
            c.clip_rect(rect.0, op, anti_alias);
        })
    }
    pub fn clip_r_rect(&self, rrect: RRectArg, op: i32, anti_alias: bool) -> Result<(), String> {
        let op = enums::clip_op(op)?;
        self.draw(|c| {
            c.clip_rrect(rrect.0, op, anti_alias);
        })
    }
    pub fn clip_path(&self, path: &SkPath, op: i32, anti_alias: bool) -> Result<(), String> {
        let op = enums::clip_op(op)?;
        self.draw(|c| {
            c.clip_path(&path.0, op, anti_alias);
        })
    }
    pub fn read_pixels(&self, src_x: i32, src_y: i32, image_info: InfoArg) -> Result<Later<Vec<u8>>, JsError> {
        match &mut *self.0.borrow_mut() {
            Target::Surface { surface, .. } => {
                let snapshot = surface.image_snapshot();
                let image = crate::interop::raster(&snapshot).unwrap_or(snapshot);
                Ok(pixels_later(image, (src_x, src_y), image_info))
            }
            _ => Err(errors::validation("readPixels: this canvas has no pixels to read (it records a picture)")),
        }
    }
}

pub(crate) fn default_blend(colors: bool) -> skia_safe::BlendMode {
    if colors { skia_safe::BlendMode::DstOver } else { skia_safe::BlendMode::SrcOver }
}

pub(crate) fn four_colors(colors: &[skia_safe::Color4f]) -> Result<[skia_safe::Color; 4], String> {
    match colors {
        [a, b, c, d] => Ok([a.to_color(), b.to_color(), c.to_color(), d.to_color()]),
        _ => Err("a patch has 4 colors".into()),
    }
}

fn check_atlas_len(sprites: usize, transforms: usize, colors: Option<usize>) -> Result<(), String> {
    if sprites != transforms || colors.is_some_and(|c| c != sprites) {
        return Err("an atlas needs as many transforms (and colors) as sprites".into());
    }
    Ok(())
}

pub(crate) fn atlas_draw(
    canvas: &Canvas,
    image: &skia_safe::Image,
    sprites: &[Rect],
    transforms: &[skia_safe::RSXform],
    colors: Option<&[skia_safe::Color]>,
    mode: Option<skia_safe::BlendMode>,
    sampling: skia_safe::SamplingOptions,
    paint: &Paint,
) -> Result<(), String> {
    check_atlas_len(sprites.len(), transforms.len(), colors.map(<[skia_safe::Color]>::len))?;
    let mode = mode.unwrap_or(skia_safe::BlendMode::DstOver);
    canvas.draw_atlas(image, transforms, sprites, colors, mode, sampling, None, paint);
    Ok(())
}

pub(crate) fn atlas_on(
    canvas: &Canvas,
    image: &skia_safe::Image,
    sprites: &[Rect],
    transforms: &[skia_safe::RSXform],
    colors: Option<&[skia_safe::Color4f]>,
    mode: Option<skia_safe::BlendMode>,
    sampling: skia_safe::SamplingOptions,
    paint: &Paint,
) -> Result<(), String> {
    check_atlas_len(sprites.len(), transforms.len(), colors.map(<[skia_safe::Color4f]>::len))?;
    let colors: Option<Vec<_>> = colors.map(|c| c.iter().map(|c| c.to_color()).collect());
    atlas_draw(canvas, image, sprites, transforms, colors.as_deref(), mode, sampling, paint)
}

pub(crate) fn svg_on(canvas: &Canvas, svg: &skia_safe::svg::Dom, width: Option<f32>, height: Option<f32>) {
    let mut svg = svg.clone();
    if let (Some(w), Some(h)) = (width, height) {
        svg.set_container_size((w, h));
    }
    svg.render(canvas);
}

#[class]
pub struct SkSurface {
    target: Shared,
    width: i32,
    height: i32,
}

pub(crate) fn raster(width: i32, height: i32) -> Result<Surface, String> {
    let info = ImageInfo::new((width, height), ColorType::RGBA8888, AlphaType::Premul, None);
    surfaces::raster(&info, None, None).ok_or_else(bad("surface"))
}

impl SkSurface {
    fn made(width: i32, height: i32, gpu: bool) -> Result<SkSurface, JsError> {
        if width < 1 || height < 1 {
            return Err(errors::validation(format!("Surface: the size must be at least 1x1, got {width}x{height}")));
        }
        let info = ImageInfo::new((width, height), ColorType::RGBA8888, AlphaType::Premul, None);
        let on_gpu = gpu
            .then(|| {
                crate::interop::with_context(|context| {
                    let origin = gpu::SurfaceOrigin::TopLeft;
                    gpu::surfaces::render_target(context, gpu::Budgeted::Yes, &info, None, origin, None, false, None)
                })
            })
            .flatten()
            .flatten();
        let gpu = on_gpu.is_some();
        let surface = match on_gpu {
            Some(surface) => surface,
            None => raster(width, height)
                .map_err(|_| errors::out_of_memory(format!("Surface: no memory for a {width}x{height} surface")))?,
        };
        Ok(SkSurface { target: Rc::new(RefCell::new(Target::Surface { surface, gpu })), width, height })
    }

    fn flush_gpu(&self) -> Option<Arc<AtomicBool>> {
        let Target::Surface { surface, gpu: true } = &mut *self.target.borrow_mut() else { return None };
        crate::interop::with_context(|context| {
            let done = Arc::new(AtomicBool::new(false));
            let mut info = gpu::FlushInfo::default();
            // SAFETY: Skia calls on_finished once for this one flush, even when it fails or the context drops.
            unsafe { info.set_finished_proc(Some(on_finished), Arc::into_raw(done.clone()) as *mut c_void) };
            let _ = context.flush_surface_with_access(surface, surfaces::BackendSurfaceAccess::NoAccess, &info);
            context.submit(gpu::SyncCpu::No);
            done
        })
    }
}

#[class]
impl SkSurface {
    pub fn make(width: i32, height: i32) -> Result<SkSurface, JsError> {
        Self::made(width, height, false)
    }
    pub fn make_offscreen(width: i32, height: i32) -> Result<SkSurface, JsError> {
        Self::made(width, height, true)
    }
    pub fn get_canvas(&self) -> SkCanvas {
        SkCanvas(self.target.clone())
    }
    pub fn make_image_snapshot(
        &self,
        bounds: Option<RectArg>,
        output_image: Option<Instance<SkImage>>,
    ) -> Result<Instance<SkImage>, JsError> {
        let Target::Surface { surface: s, .. } = &mut *self.target.borrow_mut() else {
            return Err(errors::internal("no surface"));
        };
        let image = match bounds {
            None => s.image_snapshot(),
            Some(b) if !b.0.intersects(Rect::from_iwh(self.width, self.height)) => {
                return Err(errors::validation("makeImageSnapshot: the bounds lie outside of the surface"));
            }
            Some(b) => s
                .image_snapshot_with_bounds(b.0.round())
                .ok_or_else(|| errors::out_of_memory("makeImageSnapshot: no memory for the snapshot"))?,
        };
        let Some(output) = output_image else { return Ok(Instance::new(image.into())) };
        output.with_mut(|o| o.0 = image);
        Ok(output)
    }
    pub fn as_image(&self) -> Result<Instance<SkImage>, JsError> {
        self.make_image_snapshot(None, None)
    }
    pub fn pixels(&self) -> Result<Vec<u8>, String> {
        let Target::Surface { surface: s, gpu } = &mut *self.target.borrow_mut() else {
            return Err("no surface".into());
        };
        let info = ImageInfo::new((self.width, self.height), ColorType::RGBA8888, AlphaType::Unpremul, None);
        let row = info.min_row_bytes();
        let mut out = zeroed(info.compute_byte_size(row)).ok_or_else(bad("pixels"))?;
        let mut read = || s.read_pixels(&info, &mut out, row, (0, 0));
        let done = if *gpu { crate::interop::locked(read) } else { read() };
        done.then_some(out).ok_or_else(bad("pixels"))
    }
    pub fn flush(&self) {
        if let Target::Surface { surface: s, .. } = &mut *self.target.borrow_mut() {
            crate::interop::with_context(|context| context.flush_and_submit_surface(s, None).is_ok());
        }
    }
    pub fn flush_async(&self) -> Later<()> {
        let Some(done) = self.flush_gpu() else {
            self.flush();
            return Later::new(async { Ok::<_, JsError>(()) });
        };
        Later::new(async move {
            let mut delay_ms = 1;
            while !done.load(Ordering::Acquire) {
                crate::interop::check_async_work_completion();
                if done.load(Ordering::Acquire) || !crate::interop::has_context() {
                    break;
                }
                timer(Duration::from_millis(delay_ms)).await;
                delay_ms = next_poll_ms(delay_ms);
            }
            Ok::<_, JsError>(())
        })
    }
    pub fn width(&self) -> i32 {
        self.width
    }
    pub fn height(&self) -> i32 {
        self.height
    }
}

fn next_poll_ms(ms: u64) -> u64 {
    (ms * 2).min(4)
}

unsafe extern "C" fn on_finished(context: *mut c_void) {
    // SAFETY: the pointer flush_gpu leaked with Arc::into_raw; Skia calls this once per flush.
    let done = unsafe { Arc::from_raw(context as *const AtomicBool) };
    done.store(true, Ordering::Release);
}

#[class]
pub struct SkPictureRecorder(Shared);

pub(crate) const EVERYTHING: Rect = Rect { left: -1e9, top: -1e9, right: 1e9, bottom: 1e9 };

pub(crate) fn record(bounds: Rect, f: impl FnOnce(&Canvas) -> Result<(), String>) -> Result<Picture, String> {
    let mut recorder = PictureRecorder::new();
    f(recorder.begin_recording(bounds, false))?;
    recorder.finish_recording_as_picture(None).ok_or_else(bad("picture"))
}

#[class]
impl SkPictureRecorder {
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new(Target::Done)))
    }
    pub fn begin_recording(&mut self, bounds: Option<RectArg>) -> SkCanvas {
        let mut recorder = PictureRecorder::new();
        recorder.begin_recording(bounds.map_or(EVERYTHING, |b| b.0), false);
        self.0 = Rc::new(RefCell::new(Target::Recorder(recorder)));
        SkCanvas(self.0.clone())
    }
    pub fn finish_recording_as_picture(&self) -> Result<SkPicture, String> {
        match self.0.replace(Target::Done) {
            Target::Recorder(mut r) => r.finish_recording_as_picture(None).map(Into::into).ok_or_else(bad("picture")),
            _ => Err("nothing is being recorded".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_pixels_reads_rgba_unpremul_bytes_from_a_raster_surface() {
        let surface = SkSurface::make(2, 2).unwrap();
        surface
            .get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::from_argb(128, 255, 0, 0));
                let mut paint = Paint::default();
                paint.set_color(skia_safe::Color::from_argb(255, 10, 20, 30));
                c.draw_rect(Rect::from_xywh(1.0, 0.0, 1.0, 1.0), &paint);
            })
            .unwrap();
        assert_eq!(surface.pixels().unwrap(), [255, 0, 0, 128, 10, 20, 30, 255, 255, 0, 0, 128, 255, 0, 0, 128]);
    }

    #[test]
    fn next_poll_ms_doubles_and_caps_at_4() {
        assert_eq!(next_poll_ms(1), 2);
        assert_eq!(next_poll_ms(2), 4);
        assert_eq!(next_poll_ms(4), 4);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn flush_async_waits_for_the_finished_proc_on_the_gpu() {
        use std::time::Instant;

        use crate::interop;

        assert!(SkSurface::make(4, 4).unwrap().flush_gpu().is_none());
        interop::activate().unwrap();
        let surface = SkSurface::make_offscreen(4, 4).unwrap();
        surface
            .get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::RED);
            })
            .unwrap();
        let done = surface.flush_gpu().expect("a GPU surface");
        let start = Instant::now();
        while !done.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
            interop::check_async_work_completion();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(done.load(Ordering::Acquire));
        assert_eq!(Arc::strong_count(&done), 1);
        interop::release();
    }
}
