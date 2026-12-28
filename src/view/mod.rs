#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) mod apple;
#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "linux")]
mod linux_dmabuf;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", windows, target_os = "linux"))]
mod queue;
#[cfg(any(target_os = "android", windows, all(test, target_os = "linux")))]
mod vulkan;
#[cfg(windows)]
pub(crate) mod windows;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{element::ImageSrc, geometry::Size, prelude::*};
use rustc_hash::{FxHashMap, FxHashSet};
use skia_safe::{
    AlphaType, BlendMode, Canvas, ClipOp, Color, ColorChannel, ColorType, Data, Font, Image, ImageFilter, ImageInfo,
    Matrix, Paint, Path, Picture, Point, RRect, RSXform, Rect, SamplingOptions, Shader, Surface, TextBlob, TileMode,
    Vertices,
    canvas::{PointMode, SaveLayerRec, SrcRectConstraint},
    gpu::DirectContext,
    image_filters, shaders,
};

use crate::interop::{BorrowedCache, GpuImageHandoff, SourceImageGuard};

#[derive(Clone)]
pub(crate) enum ImageSource {
    Ready(Image),
    Handoff(usize),
}

impl ImageSource {
    fn resolve<'a>(&'a self, borrowed: &'a [Option<Image>]) -> Option<&'a Image> {
        match self {
            ImageSource::Ready(image) => Some(image),
            ImageSource::Handoff(index) => borrowed.get(*index).and_then(Option::as_ref),
        }
    }
}

#[derive(Clone)]
pub(crate) enum DeferredShader {
    Ready(Shader),
    Image { handoff: usize, tiles: (TileMode, TileMode), sampling: SamplingOptions, local_matrix: Matrix },
    Blend { mode: BlendMode, outer: Box<DeferredShader>, inner: Box<DeferredShader> },
}

impl DeferredShader {
    pub(crate) fn is_deferred(&self) -> bool {
        !matches!(self, DeferredShader::Ready(_))
    }

    fn resolve(&self, borrowed: &[Option<Image>]) -> Option<Shader> {
        match self {
            DeferredShader::Ready(shader) => Some(shader.clone()),
            DeferredShader::Image { handoff, tiles, sampling, local_matrix } => {
                let image = borrowed.get(*handoff).and_then(Option::as_ref)?;
                image.to_shader(*tiles, *sampling, Some(local_matrix))
            }
            DeferredShader::Blend { mode, outer, inner } => match (outer.resolve(borrowed), inner.resolve(borrowed)) {
                (Some(outer), Some(inner)) => Some(shaders::blend(*mode, outer, inner)),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }
}

#[derive(Clone)]
pub(crate) enum DeferredImageFilter {
    Ready(ImageFilter),
    DisplacementMap { channels: (ColorChannel, ColorChannel), scale: f32, map: DeferredShader },
    Blend { mode: BlendMode, outer: Box<DeferredImageFilter>, inner: Box<DeferredImageFilter> },
    Compose { outer: Box<DeferredImageFilter>, inner: Box<DeferredImageFilter> },
}

impl DeferredImageFilter {
    pub(crate) fn is_deferred(&self) -> bool {
        !matches!(self, DeferredImageFilter::Ready(_))
    }

    fn resolve(&self, borrowed: &[Option<Image>]) -> Option<ImageFilter> {
        match self {
            DeferredImageFilter::Ready(filter) => Some(filter.clone()),
            DeferredImageFilter::DisplacementMap { channels, scale, map } => {
                let shader = map.resolve(borrowed)?;
                let shader_filter = image_filters::shader(shader, None)?;
                image_filters::displacement_map(*channels, *scale, shader_filter, None, None)
            }
            DeferredImageFilter::Blend { mode, outer, inner } => {
                image_filters::blend(*mode, outer.resolve(borrowed), inner.resolve(borrowed), None)
            }
            DeferredImageFilter::Compose { outer, inner } => match (outer.resolve(borrowed), inner.resolve(borrowed)) {
                (Some(outer), Some(inner)) => image_filters::compose(outer, inner),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }
}

#[derive(Clone)]
pub(crate) struct DeferredPaint {
    pub(crate) base: Paint,
    pub(crate) shader: Option<DeferredShader>,
    pub(crate) image_filter: Option<DeferredImageFilter>,
}

impl DeferredPaint {
    pub(crate) fn ready(base: Paint) -> Self {
        Self { base, shader: None, image_filter: None }
    }

    pub(crate) fn is_deferred(&self) -> bool {
        self.shader.is_some() || self.image_filter.is_some()
    }

    fn resolve(&self, borrowed: &[Option<Image>]) -> Paint {
        let mut paint = self.base.clone();
        if let Some(shader) = self.shader.as_ref().and_then(|s| s.resolve(borrowed)) {
            paint.set_shader(shader);
        }
        if let Some(filter) = self.image_filter.as_ref().and_then(|f| f.resolve(borrowed)) {
            paint.set_image_filter(filter);
        }
        paint
    }
}

pub(crate) enum DeferredBoxShadow {
    Outer { rrect: RRect, paint: Paint },
    Inner { outer: RRect, inner: RRect, paint: Paint },
}

pub(crate) enum DeferredShape {
    Fill,
    Circle(Point, f32),
    Rect(Rect),
    RRect(RRect),
    Oval(Rect),
    Line(Point, Point),
    Points(PointMode, Vec<Point>),
    Path(Data),
    DiffRect(RRect, RRect),
    TextBlob(TextBlob, Point),
    Glyphs { ids: Vec<u16>, positions: Vec<Point>, origin: Point, font: Font },
    Vertices(Vertices, BlendMode),
    Patch { cubics: [Point; 12], colors: Option<[Color; 4]>, textures: Option<[Point; 4]>, mode: BlendMode },
    Box { shape: RRect, shadows: Vec<DeferredBoxShadow> },
}

pub(crate) enum FrameOp {
    Picture(Picture),
    Save,
    SaveLayer {
        paint: Option<DeferredPaint>,
        backdrop: Option<DeferredImageFilter>,
    },
    Restore,
    Concat(Matrix),
    ClipRect(Rect, ClipOp, bool),
    ClipRRect(RRect, ClipOp, bool),
    ClipPath(Data, ClipOp, bool),
    Image {
        source: ImageSource,
        src: Rect,
        dst: Rect,
        sampling: SamplingOptions,
        paint: DeferredPaint,
    },
    Atlas {
        source: ImageSource,
        sprites: Vec<Rect>,
        transforms: Vec<RSXform>,
        colors: Option<Vec<Color>>,
        mode: Option<BlendMode>,
        sampling: SamplingOptions,
        paint: DeferredPaint,
    },
    Shape {
        shape: DeferredShape,
        paint: DeferredPaint,
    },
}

pub(crate) struct GpuFrame {
    pub(crate) ops: Vec<FrameOp>,
    pub(crate) handoffs: Vec<GpuImageHandoff>,
}

impl GpuFrame {
    pub(crate) fn guards(&self) -> Vec<Arc<SourceImageGuard>> {
        self.handoffs.iter().map(GpuImageHandoff::guard).collect()
    }
}

pub(crate) fn replay_gpu_frame(
    context: &mut DirectContext,
    borrowed: &mut BorrowedCache,
    canvas: &Canvas,
    frame: &GpuFrame,
) {
    borrowed.begin_frame();
    let images: Vec<Option<Image>> = frame.handoffs.iter().map(|h| borrowed.borrow(context, h)).collect();
    let base_saves = canvas.save_count();
    for op in &frame.ops {
        match op {
            FrameOp::Picture(picture) => {
                canvas.draw_picture(picture, None, None);
            }
            FrameOp::Save => {
                canvas.save();
            }
            FrameOp::SaveLayer { paint, backdrop } => {
                let resolved_paint = paint.as_ref().map(|p| p.resolve(&images));
                let resolved_backdrop = backdrop.as_ref().and_then(|f| f.resolve(&images));
                let mut rec = SaveLayerRec::default();
                if let Some(p) = &resolved_paint {
                    rec = rec.paint(p);
                }
                if let Some(b) = &resolved_backdrop {
                    rec = rec.backdrop(b);
                }
                canvas.save_layer(&rec);
            }
            FrameOp::Restore => {
                canvas.restore();
            }
            FrameOp::Concat(matrix) => {
                canvas.concat(matrix);
            }
            FrameOp::ClipRect(rect, op, anti_alias) => {
                canvas.clip_rect(*rect, *op, *anti_alias);
            }
            FrameOp::ClipRRect(rrect, op, anti_alias) => {
                canvas.clip_rrect(*rrect, *op, *anti_alias);
            }
            FrameOp::ClipPath(data, op, anti_alias) => {
                if let Some(path) = Path::deserialize(data) {
                    canvas.clip_path(&path, *op, *anti_alias);
                }
            }
            FrameOp::Image { source, src, dst, sampling, paint } => {
                let Some(image) = source.resolve(&images) else { continue };
                let resolved = paint.resolve(&images);
                canvas.draw_image_rect_with_sampling_options(
                    image,
                    Some((src, SrcRectConstraint::Strict)),
                    dst,
                    *sampling,
                    &resolved,
                );
            }
            FrameOp::Atlas { source, sprites, transforms, colors, mode, sampling, paint } => {
                let Some(image) = source.resolve(&images) else { continue };
                let resolved = paint.resolve(&images);
                let _ = crate::canvas::atlas_draw(
                    canvas,
                    image,
                    sprites,
                    transforms,
                    colors.as_deref(),
                    *mode,
                    *sampling,
                    &resolved,
                );
            }
            FrameOp::Shape { shape, paint } => {
                let resolved = paint.resolve(&images);
                match shape {
                    DeferredShape::Fill => {
                        canvas.draw_paint(&resolved);
                    }
                    DeferredShape::Circle(center, radius) => {
                        canvas.draw_circle(*center, *radius, &resolved);
                    }
                    DeferredShape::Rect(rect) => {
                        canvas.draw_rect(*rect, &resolved);
                    }
                    DeferredShape::RRect(rrect) => {
                        canvas.draw_rrect(*rrect, &resolved);
                    }
                    DeferredShape::Oval(rect) => {
                        canvas.draw_oval(*rect, &resolved);
                    }
                    DeferredShape::Line(p1, p2) => {
                        canvas.draw_line(*p1, *p2, &resolved);
                    }
                    DeferredShape::Points(mode, points) => {
                        canvas.draw_points(*mode, points, &resolved);
                    }
                    DeferredShape::Path(data) => {
                        if let Some(path) = Path::deserialize(data) {
                            canvas.draw_path(&path, &resolved);
                        }
                    }
                    DeferredShape::DiffRect(outer, inner) => {
                        canvas.draw_drrect(*outer, *inner, &resolved);
                    }
                    DeferredShape::TextBlob(blob, origin) => {
                        canvas.draw_text_blob(blob, *origin, &resolved);
                    }
                    DeferredShape::Glyphs { ids, positions, origin, font } => {
                        canvas.draw_glyphs_at(ids, positions.as_slice(), *origin, font, &resolved);
                    }
                    DeferredShape::Vertices(vertices, mode) => {
                        canvas.draw_vertices(vertices, *mode, &resolved);
                    }
                    DeferredShape::Patch { cubics, colors, textures, mode } => {
                        canvas.draw_patch(cubics, colors.as_ref(), textures.as_ref(), *mode, &resolved);
                    }
                    DeferredShape::Box { shape, shadows } => {
                        for shadow in shadows {
                            if let DeferredBoxShadow::Outer { rrect, paint } = shadow {
                                canvas.draw_rrect(*rrect, paint);
                            }
                        }
                        canvas.draw_rrect(*shape, &resolved);
                        for shadow in shadows {
                            if let DeferredBoxShadow::Inner { outer, inner, paint } = shadow {
                                canvas.save();
                                canvas.clip_rrect(*shape, ClipOp::Intersect, false);
                                canvas.draw_drrect(*outer, *inner, paint);
                                canvas.restore();
                            }
                        }
                    }
                }
            }
        }
    }
    canvas.restore_to_count(base_saves);
    borrowed.prune();
}

pub(crate) struct Frame {
    pub(crate) picture: Picture,
    pub(crate) gpu: Option<Arc<GpuFrame>>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(crate) reads_target: bool,
    pub(crate) device_independent_fonts: bool,
}

#[derive(Default)]
struct Frames {
    pictures: FxHashMap<u32, (Picture, Option<Arc<GpuFrame>>, bool)>,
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
#[derive(Default)]
struct PendingState {
    ids: FxHashSet<u32>,
    scheduled: bool,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) struct Pending(Mutex<Option<PendingState>>);

#[cfg(any(target_os = "linux", test))]
impl Pending {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(None))
    }
    pub(crate) fn mark(&self, id: u32) -> bool {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.get_or_insert_default();
        state.ids.insert(id);
        let schedule = !state.scheduled;
        state.scheduled = true;
        schedule
    }
    pub(crate) fn take(&self) -> Vec<u32> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = guard.as_mut() else {
            return Vec::new();
        };
        state.scheduled = false;
        state.ids.drain().collect()
    }
}

pub(crate) fn frame(id: u32) -> Option<Frame> {
    let frames = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    let frames = frames.as_ref()?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let (picture, gpu, reads_target) = frames.pictures.get(&id)?.clone();
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let (picture, gpu, _) = frames.pictures.get(&id)?.clone();
    Some(Frame {
        picture,
        gpu,
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        reads_target,
        device_independent_fonts: frames.device_independent_fonts.contains(&id),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) fn gl_picture(frame: &Frame, size: (i32, i32), scale: f32) -> Picture {
    let dif = frame.device_independent_fonts;
    frame.gpu.as_deref().and_then(|gpu| read_back_frame(gpu, size, scale, dif)).unwrap_or_else(|| frame.picture.clone())
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
struct Readback {
    context: DirectContext,
    _persistent_cache: Option<skia_safe::gpu::ganesh::context_options::PersistentCacheHandle>,
    owner: Arc<crate::vulkan::SharedVk>,
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
impl Drop for Readback {
    fn drop(&mut self) {
        self.owner.abandon(&mut self.context);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
thread_local! {
    #[cfg_attr(
        target_os = "android",
        allow(
            clippy::missing_const_for_thread_local,
            reason = "fires on const blocks: rust-clippy issue 13422"
        )
    )]
    static READBACK: RefCell<Option<Readback>> = const { RefCell::new(None) };
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn read_back_frame(frame: &GpuFrame, size: (i32, i32), scale: f32, device_independent_fonts: bool) -> Option<Picture> {
    use skia_safe::gpu::{Budgeted, SurfaceOrigin};

    let owner = frame.handoffs.first()?.owner().clone();
    if owner.is_lost() {
        return None;
    }
    let cached = READBACK.take().filter(|kept| Arc::ptr_eq(&kept.owner, &owner));
    let _queue_lock = owner.lock_queue();
    let mut kept = match cached {
        Some(kept) => kept,
        None => {
            let (context, persistent_cache) = owner.context_cached()?;
            Readback { context, _persistent_cache: persistent_cache, owner: owner.clone() }
        }
    };
    let mut borrowed = BorrowedCache::on(owner.clone());
    let info = ImageInfo::new(size, ColorType::RGBA8888, AlphaType::Premul, None);
    let props = surface_props(device_independent_fonts);
    let mut surface = skia_safe::gpu::surfaces::render_target(
        &mut kept.context,
        Budgeted::No,
        &info,
        None,
        SurfaceOrigin::TopLeft,
        props.as_ref(),
        false,
        None,
    )?;
    let canvas = surface.canvas();
    canvas.scale((scale, scale));
    replay_gpu_frame(&mut kept.context, &mut borrowed, canvas, frame);
    let image = match kept.context.flush_submit_and_sync_cpu() {
        Ok(_) => surface.image_snapshot().make_raster_image(Some(&mut kept.context), None),
        Err(error) => {
            eprintln!("nsh-skia: reading a GPU frame back failed: {error:?}");
            None
        }
    };
    drop(surface);
    drop(borrowed);
    READBACK.set(Some(kept));
    let image = image?;
    let bounds = Rect::from_wh(size.0 as f32 / scale, size.1 as f32 / scale);
    crate::canvas::record(bounds, |c| {
        c.draw_image_rect(&image, None, bounds, &Paint::default());
        Ok(())
    })
    .ok()
}

pub(crate) fn show_frame(id: u32, picture: Picture, gpu: Option<Arc<GpuFrame>>, reads_target: bool) {
    let old = PICTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .pictures
        .insert(id, (picture, gpu, reads_target));
    drop(old);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    apple::redraw(id);
    #[cfg(target_os = "linux")]
    linux::redraw(id);
    #[cfg(target_os = "android")]
    android::redraw(id);
    #[cfg(windows)]
    windows::redraw(id);
}

#[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
pub(crate) fn show(id: u32, picture: Picture, reads_target: bool) {
    show_frame(id, picture, None, reads_target);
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
        let old = PICTURES.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|frames| {
            frames.device_independent_fonts.remove(&id);
            frames.pictures.remove(&id)
        });
        drop(old);
        #[cfg(target_os = "linux")]
        linux::forget(id);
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

#[derive(Default)]
pub(crate) struct Held {
    surface: Option<(Surface, bool)>,
    pool: [Option<Arc<Vec<u8>>>; 2],
}

#[component]
pub fn SkiaImage(props: SkiaImageProps) -> impl IntoElement {
    let held = Rc::new(RefCell::new(Held::default()));
    let src = move || {
        props.frame.get();
        let (w, h, scale) = (props.width.get() as f32, props.height.get() as f32, props.scale.get() as f32);
        let (pw, ph, pixels) = pixels(&held, props.canvas.get(), w, h, scale).unwrap_or_else(|| {
            static EMPTY: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
            (1, 1, Arc::clone(EMPTY.get_or_init(|| Arc::new(vec![0; 4]))))
        });
        ImageSrc::rgba(pw, ph, Pixels(pixels)).size(Size::new(px(w), px(h)))
    };
    image(src)
}

pub(crate) fn pixels(held: &RefCell<Held>, id: u32, w: f32, h: f32, scale: f32) -> Option<(u32, u32, Arc<Vec<u8>>)> {
    let frame = frame(id)?;
    let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut held = held.borrow_mut();
    if held
        .surface
        .as_ref()
        .is_none_or(|(s, dif)| (s.width(), s.height()) != (pw, ph) || *dif != frame.device_independent_fonts)
    {
        held.surface = None;
        let info = ImageInfo::new((pw, ph), ColorType::RGBA8888, AlphaType::Premul, None);
        let props = surface_props(frame.device_independent_fonts);
        held.surface =
            Some((skia_safe::surfaces::raster(&info, None, props.as_ref())?, frame.device_independent_fonts));
    }
    let Held { surface, pool } = &mut *held;
    let (surface, _) = surface.as_mut()?;
    let canvas = surface.canvas();
    canvas.clear(skia_safe::Color::TRANSPARENT);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let picture = gl_picture(&frame, (pw, ph), scale);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let picture = frame.picture;
    canvas.save();
    canvas.scale((scale, scale)).draw_picture(&picture, None, None);
    canvas.restore();
    let info = ImageInfo::new((pw, ph), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let row = pw as usize * 4;
    let needed = row * ph as usize;
    let out = if let Some(i) = pool.iter().position(|s| s.as_ref().is_some_and(|a| Arc::strong_count(a) == 1)) {
        let arc = pool[i].as_mut()?;
        let buf = Arc::get_mut(arc)?;
        buf.resize(needed, 0);
        if !surface.read_pixels(&info, buf, row, (0, 0)) {
            return None;
        }
        Arc::clone(arc)
    } else {
        let mut buf = vec![0; needed];
        if !surface.read_pixels(&info, &mut buf, row, (0, 0)) {
            return None;
        }
        let arc = Arc::new(buf);
        if let Some(empty) = pool.iter_mut().find(|s| s.is_none()) {
            *empty = Some(Arc::clone(&arc));
        }
        arc
    };
    Some((pw as u32, ph as u32, out))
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
        PICTURES.lock().unwrap().get_or_insert_default().pictures.insert(id, (picture, None, false));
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
        let held = RefCell::new(Held::default());
        put(id, empty);
        SkiaHost::set_device_independent_fonts(id, false);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().surface.as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((false, false))
        );
        SkiaHost::set_device_independent_fonts(id, true);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().surface.as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((true, true))
        );
        SkiaHost::set_device_independent_fonts(id, false);
        assert!(pixels(&held, id, 2., 2., 1.).is_some());
        assert_eq!(
            held.borrow().surface.as_ref().map(|(s, dif)| (s.props().is_use_device_independent_fonts(), *dif)),
            Some((false, false))
        );
        SkiaHost::release(id);
    }

    #[test]
    fn pending_batches_dirty_ids_until_taken() {
        let pending = Pending::new();
        assert!(pending.mark(1));
        assert!(!pending.mark(1));
        assert!(!pending.mark(2));
        let mut taken = pending.take();
        taken.sort_unstable();
        assert_eq!(taken, vec![1, 2]);
        assert!(pending.take().is_empty());
        assert!(pending.mark(1));
    }

    #[test]
    fn image_frame_reuses_released_buffer_and_allocates_while_held() {
        let id = u32::MAX - 5;
        let rect = skia_safe::Rect::from_wh(2., 2.);
        let empty = crate::canvas::record(rect, |_| Ok(())).unwrap();
        let held = RefCell::new(Held::default());
        put(id, empty);
        let first = pixels(&held, id, 2., 2., 1.).unwrap().2;
        let first_ptr = first.as_ptr();
        let second = pixels(&held, id, 2., 2., 1.).unwrap().2;
        let second_ptr = second.as_ptr();
        assert_ne!(second_ptr, first_ptr);
        drop(first);
        let third = pixels(&held, id, 2., 2., 1.).unwrap().2;
        assert_eq!(third.as_ptr(), first_ptr);
        drop(second);
        let fourth = pixels(&held, id, 2., 2., 1.).unwrap().2;
        assert_eq!(fourth.as_ptr(), second_ptr);
        SkiaHost::release(id);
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
        let held = RefCell::new(Held::default());
        put(u32::MAX, red);
        assert_eq!(*pixels(&held, u32::MAX, 2., 2., 1.).unwrap().2, [255, 0, 0, 255].repeat(4));
        put(u32::MAX, empty);
        assert_eq!(*pixels(&held, u32::MAX, 2., 2., 1.).unwrap().2, [0; 16]);
        assert_eq!(held.borrow().surface.as_ref().map(|(s, _)| (s.width(), s.height())), Some((2, 2)));
    }
}
