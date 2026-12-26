use std::{
    borrow::Cow,
    cell::{Cell, RefCell, RefMut},
    collections::{BTreeMap, HashSet},
    rc::{Rc, Weak},
    sync::Arc,
};

use nsh_core::{
    element::{JsHost, JsIn, JsOwned, PropError, TsTypes},
    prelude::*,
};
use rustc_hash::FxHashMap;
use skia_safe::{
    BlendMode, Canvas, ClipOp, Color4f, ColorFilter, ImageFilter, MaskFilter, Matrix, Paint, PathEffect, Picture,
    PictureRecorder, Point, RRect, RSXform, Rect, SamplingOptions, Shader, TextBlob,
    canvas::{SaveLayerRec, SrcRectConstraint},
    color_filters, dash_path_effect, gradient, image_filters, path_1d_path_effect, path_2d_path_effect, shaders,
};

use crate::{
    args::enums,
    canvas::{SkCanvas, atlas_draw, default_blend, four_colors, raster, record, svg_on},
    interop::GpuImageHandoff,
    objects::{
        SkFont, SkImage, SkMatrix, SkPicture, SkRuntimeEffect, get, noise, set_uniform, vertices, with_gradient,
    },
    paint::{SkPaint, new_paint, set_plus_darker},
    paragraph::SkParagraph,
    path::{Stroke, done, stroked, trimmed},
    prop::{KnownKey as P, PAINT_MASK},
    value::{Value, sampling_of},
    view::{
        DeferredBoxShadow, DeferredImageFilter, DeferredPaint, DeferredShader, DeferredShape, FrameOp, GpuFrame,
        ImageSource,
    },
};

type Res<T> = Result<T, String>;

macro_rules! kinds {
    ($($group:ident { $($kind:ident)* })*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Kind { $($($kind,)*)* }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Family { $($group,)* }

        impl Kind {
            fn parse(name: &str) -> Option<Self> {
                Some(match name {
                    $($(stringify!($kind) => Kind::$kind,)*)*
                    _ => return None,
                })
            }
            fn family(self) -> Family {
                match self {
                    $($(Kind::$kind => Family::$group,)*)*
                }
            }
        }

        impl Family {
            const fn bit(self) -> u16 {
                1 << self as u16
            }
        }
    };
}

kinds! {
    Drawing {
        Group Layer Circle Fill Image Points Path Rect RRect Oval Line Patch Vertices DiffRect Text TextPath TextBlob
        Glyphs Picture ImageSVG Atlas Paragraph Box BoxShadow BackdropFilter Skottie
    }
    Paints { Paint }
    Shaders {
        Shader ImageShader ColorShader Turbulence FractalNoise LinearGradient RadialGradient SweepGradient
        TwoPointConicalGradient
    }
    Mixed { Blend }
    MaskFilters { BlurMaskFilter }
    PathEffects {
        DiscretePathEffect DashPathEffect Path1DPathEffect Path2DPathEffect CornerPathEffect SumPathEffect
        Line2DPathEffect
    }
    ColorFilters {
        MatrixColorFilter BlendColorFilter LinearToSRGBGammaColorFilter SRGBToLinearGammaColorFilter LumaColorFilter
        LerpColorFilter
    }
    ImageFilters {
        ImageFilter OffsetImageFilter DisplacementMapImageFilter BlurImageFilter DropShadowImageFilter
        MorphologyImageFilter RuntimeShaderImageFilter
    }
}

pub(crate) struct Node {
    kind: Kind,
    props: Vec<(P, Value)>,
    custom: Vec<Custom>,
    present: u128,
    z_index: f32,
    children: Vec<NodeRc>,
    drawing: Vec<NodeRc>,
    parents: Vec<Weak<RefCell<Node>>>,
    subtree_dirty: Cell<bool>,
    clean_frames: Cell<u8>,
    last_had_handoff: Cell<bool>,
    families: u16,
    cache: RefCell<Cache>,
    errors: Vec<String>,
}

const SUBTREE_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
const SUBTREE_CACHE_CLEAN_FRAMES: u8 = 2;
const SUBTREE_CACHE_MIN_OPS: usize = 4;

#[derive(Clone)]
enum SubtreeDep {
    Gen(Weak<Cell<u64>>, u64),
    Image(Weak<RefCell<Node>>, P, u32),
    Path(Weak<RefCell<Node>>, P, u64),
}

impl SubtreeDep {
    fn valid(&self) -> bool {
        match self {
            SubtreeDep::Gen(weak, expected) => weak.upgrade().is_some_and(|cell| cell.get() == *expected),
            SubtreeDep::Image(weak, key, expected) => weak.upgrade().is_some_and(|rc| {
                let Ok(node) = rc.try_borrow() else { return false };
                matches!(node.get(*key), Some(Value::Image(img)) if img.with(|i| i.0.unique_id()) == *expected)
            }),
            SubtreeDep::Path(weak, key, expected) => weak.upgrade().is_some_and(|rc| {
                let Ok(node) = rc.try_borrow() else { return false };
                matches!(node.get(*key), Some(Value::Path(path)) if path.with(|p| p.0.generation_id()) == *expected)
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageMode {
    Raster,
    SameContext,
    Handoff,
}

struct SubtreeCacheKey {
    image_mode: ImageMode,
    parent_opacity_bits: u32,
    parent_paint: Paint,
}

impl SubtreeCacheKey {
    fn new(image_mode: ImageMode, parent: &Level) -> Self {
        Self { image_mode, parent_opacity_bits: parent.opacity.to_bits(), parent_paint: parent.paint.clone() }
    }
    fn matches(&self, image_mode: ImageMode, parent: &Level) -> bool {
        self.image_mode == image_mode
            && self.parent_opacity_bits == parent.opacity.to_bits()
            && self.parent_paint == parent.paint
    }
}

struct SubtreePicture {
    picture: Picture,
    reads_target: bool,
    key: SubtreeCacheKey,
    deps: Vec<SubtreeDep>,
    approx_bytes: usize,
    lru_seq: u64,
}

impl Drop for SubtreePicture {
    fn drop(&mut self) {
        lru_remove(self.lru_seq);
    }
}

struct SubtreeLruEntry {
    node: Weak<RefCell<Node>>,
    bytes: usize,
}

#[derive(Default)]
struct SubtreeLru {
    next_seq: u64,
    total_bytes: usize,
    entries: BTreeMap<u64, SubtreeLruEntry>,
    #[cfg(test)]
    max_bytes_override: Option<usize>,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
}

impl SubtreeLru {
    fn max_bytes(&self) -> usize {
        #[cfg(test)]
        if let Some(cap) = self.max_bytes_override {
            return cap;
        }
        SUBTREE_CACHE_MAX_BYTES
    }
    fn alloc_seq(&mut self) -> u64 {
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.next_seq == 0 {
            self.next_seq = 1;
        }
        self.next_seq
    }
}

thread_local! {
    static SUBTREE_LRU: RefCell<SubtreeLru> = RefCell::new(SubtreeLru::default());
}

fn lru_remove(seq: u64) {
    let _ = SUBTREE_LRU.try_with(|lru| {
        if let Ok(mut lru) = lru.try_borrow_mut()
            && let Some(entry) = lru.entries.remove(&seq)
        {
            lru.total_bytes = lru.total_bytes.saturating_sub(entry.bytes);
        }
    });
}

fn lru_touch(old_seq: u64, node: Weak<RefCell<Node>>, bytes: usize) -> u64 {
    SUBTREE_LRU.with(|lru| {
        let mut lru = lru.borrow_mut();
        if let Some(entry) = lru.entries.remove(&old_seq) {
            lru.total_bytes = lru.total_bytes.saturating_sub(entry.bytes);
        }
        let seq = lru.alloc_seq();
        lru.total_bytes = lru.total_bytes.saturating_add(bytes);
        lru.entries.insert(seq, SubtreeLruEntry { node, bytes });
        seq
    })
}

fn lru_register(node: Weak<RefCell<Node>>, bytes: usize) -> Option<u64> {
    let (seq, evicted) = SUBTREE_LRU.with(|lru| {
        let mut lru = lru.borrow_mut();
        let cap = lru.max_bytes();
        if bytes > cap {
            return (None, Vec::new());
        }
        let mut evicted = Vec::new();
        while lru.total_bytes.saturating_add(bytes) > cap {
            let Some((seq, entry)) = lru.entries.pop_first() else { break };
            lru.total_bytes = lru.total_bytes.saturating_sub(entry.bytes);
            evicted.push((seq, entry.node));
        }
        let seq = lru.alloc_seq();
        lru.total_bytes = lru.total_bytes.saturating_add(bytes);
        lru.entries.insert(seq, SubtreeLruEntry { node, bytes });
        (Some(seq), evicted)
    });
    for (evicted_seq, weak_node) in evicted {
        if let Some(rc) = weak_node.upgrade()
            && let Ok(n) = rc.try_borrow()
            && let Ok(mut cache) = n.cache.try_borrow_mut()
            && cache.subtree_picture.as_ref().is_some_and(|p| p.lru_seq == evicted_seq)
        {
            cache.subtree_picture = None;
        }
    }
    seq
}

#[cfg(test)]
pub(crate) fn subtree_cache_stats() -> (u64, u64, usize) {
    SUBTREE_LRU.with(|lru| {
        let lru = lru.borrow();
        (lru.hits, lru.misses, lru.total_bytes)
    })
}

#[cfg(test)]
pub(crate) fn reset_subtree_cache_stats() {
    SUBTREE_LRU.with(|lru| {
        let mut lru = lru.borrow_mut();
        lru.hits = 0;
        lru.misses = 0;
    });
}

fn mark_subtree_dirty(start: &NodeRc) {
    let mut stack = vec![start.clone()];
    while let Some(rc) = stack.pop() {
        let parents = {
            let Ok(mut node) = rc.try_borrow_mut() else { continue };
            if node.subtree_dirty.get() {
                continue;
            }
            node.subtree_dirty.set(true);
            node.clean_frames.set(0);
            node.cache.get_mut().drop_subtree_picture();
            node.parents.retain(|p| p.strong_count() > 0);
            node.parents.iter().filter_map(Weak::upgrade).collect::<Vec<_>>()
        };
        stack.extend(parents);
    }
}

fn subtree_drawing_at_least(node: &Node, target: usize) -> bool {
    let mut count = 0usize;
    let mut stack: Vec<NodeRc> = node.drawing.clone();
    let mut visited = 0usize;
    while let Some(rc) = stack.pop() {
        visited += 1;
        if visited > 64 {
            return true;
        }
        let Ok(child) = rc.try_borrow() else { continue };
        match child.kind {
            Kind::Group | Kind::Layer => {
                stack.extend(child.drawing.iter().cloned());
            }
            Kind::Box => {
                count += 1 + child
                    .children
                    .iter()
                    .filter(|c| c.try_borrow().is_ok_and(|s| s.kind == Kind::BoxShadow))
                    .count();
            }
            Kind::Picture | Kind::ImageSVG => return true,
            _ => count += 1,
        }
        if count >= target {
            return true;
        }
    }
    false
}

fn collect_subtree_deps(node_rc: &NodeRc, seen: &mut HashSet<usize>, deps: &mut Vec<SubtreeDep>) {
    if !seen.insert(Rc::as_ptr(node_rc) as usize) {
        return;
    }
    let Ok(node) = node_rc.try_borrow() else { return };
    for (key, value) in &node.props {
        match value {
            Value::Paint(p) => {
                let (version, weak) = p.with(SkPaint::gen_token);
                deps.push(SubtreeDep::Gen(weak, version));
            }
            Value::Font(f) => {
                let (version, weak) = f.with(SkFont::gen_token);
                deps.push(SubtreeDep::Gen(weak, version));
            }
            Value::Matrix(m) => {
                let (version, weak) = m.with(SkMatrix::gen_token);
                deps.push(SubtreeDep::Gen(weak, version));
            }
            Value::Image(img) => {
                let id = img.with(|i| i.0.unique_id());
                deps.push(SubtreeDep::Image(Rc::downgrade(node_rc), *key, id));
            }
            Value::Path(path) => {
                let version = path.with(|p| p.0.generation_id());
                deps.push(SubtreeDep::Path(Rc::downgrade(node_rc), *key, version));
            }
            _ => {}
        }
    }
    for child in &node.children {
        collect_subtree_deps(child, seen, deps);
    }
}

struct CachedTextBlob {
    font: skia_safe::Font,
    path_gen: Option<u64>,
    blob: Option<TextBlob>,
}

struct CachedShader {
    raw_matrix: Option<Matrix>,
    image_key: Option<(u32, bool)>,
    shader: Option<Shader>,
}

type CachedPatch = ([Point; 12], Option<[skia_safe::Color; 4]>, Option<[Point; 4]>);

#[derive(Default)]
struct Cache {
    path: Option<(u64, skia_safe::Path)>,
    text_blob: Option<CachedTextBlob>,
    glyphs: Option<(Vec<u16>, Vec<Point>)>,
    vertices: Option<skia_safe::Vertices>,
    patch: Option<CachedPatch>,
    atlas: Option<(Vec<Rect>, Vec<RSXform>)>,
    atlas_colors: Option<Option<Box<[skia_safe::Color]>>>,
    raster_image: Option<((u32, bool), skia_safe::Image)>,
    svg_picture: Option<(skia_safe::svg::Dom, Option<u32>, Option<u32>, Picture)>,
    mask: Option<Option<MaskFilter>>,
    matrix: Option<(Option<Matrix>, Option<Matrix>)>,
    uniforms: Option<Vec<f32>>,
    shader: Option<CachedShader>,
    blend_shader: Option<(Vec<Shader>, Shader)>,
    color_filter: Option<ColorFilter>,
    lerp_color_filter: Option<(ColorFilter, ColorFilter, ColorFilter)>,
    image_filter: Option<Option<ImageFilter>>,
    displacement_map: Option<(Shader, ImageFilter)>,
    blend_image_filter: Option<(Vec<ImageFilter>, ImageFilter)>,
    path_effect: Option<(Option<Matrix>, Option<u64>, Option<PathEffect>)>,
    sum_path_effect: Option<(Vec<PathEffect>, PathEffect)>,
    subtree_picture: Option<SubtreePicture>,
    subtree_skip: bool,
}

impl Cache {
    fn invalidate(&mut self, key: P) {
        match key {
            P::Path => {
                self.path = None;
                self.text_blob = None;
                self.path_effect = None;
            }
            P::Start | P::End => {
                self.path = None;
                self.shader = None;
            }
            P::FillType | P::Stroke => {
                self.path = None;
            }
            P::Text | P::Font | P::InitialOffset => {
                self.text_blob = None;
            }
            P::Glyphs => {
                self.glyphs = None;
            }
            P::Vertices | P::Textures | P::Indices => {
                self.vertices = None;
            }
            P::Patch | P::Texture => {
                self.patch = None;
            }
            P::Colors => {
                self.vertices = None;
                self.atlas_colors = None;
                self.patch = None;
                self.shader = None;
            }
            P::Mode => {
                self.vertices = None;
                self.shader = None;
                self.blend_shader = None;
                self.color_filter = None;
                self.image_filter = None;
                self.blend_image_filter = None;
            }
            P::Sprites | P::Transforms => {
                self.atlas = None;
            }
            P::Style => {
                self.mask = None;
                self.path_effect = None;
            }
            P::Blur => {
                self.mask = None;
                self.image_filter = None;
            }
            P::RespectCTM => {
                self.mask = None;
            }
            P::Matrix => {
                self.matrix = None;
                self.shader = None;
                self.color_filter = None;
                self.path_effect = None;
            }
            P::Transform | P::Origin => {
                self.matrix = None;
                self.shader = None;
            }
            P::Source | P::Uniforms => {
                self.uniforms = None;
                self.shader = None;
                self.image_filter = None;
            }
            P::Color => {
                self.shader = None;
                self.color_filter = None;
                self.image_filter = None;
            }
            P::T => {
                self.lerp_color_filter = None;
            }
            P::ChannelX | P::ChannelY | P::Scale => {
                self.displacement_map = None;
            }
            P::Svg => {
                self.svg_picture = None;
            }
            P::Image => {
                self.shader = None;
                self.raster_image = None;
            }
            P::Rect | P::Height => {
                self.shader = None;
                self.svg_picture = None;
            }
            P::FreqX
            | P::FreqY
            | P::Octaves
            | P::TileWidth
            | P::TileHeight
            | P::StartR
            | P::EndR
            | P::C
            | P::Positions
            | P::Flags
            | P::Fit
            | P::Tx
            | P::Ty
            | P::Sampling => {
                self.shader = None;
            }
            P::Seed | P::R => {
                self.shader = None;
                self.path_effect = None;
            }
            P::Width => {
                self.shader = None;
                self.path_effect = None;
                self.svg_picture = None;
            }
            P::X | P::Y => {
                self.shader = None;
                self.image_filter = None;
            }
            P::Filter | P::Radius | P::Operator | P::Dx | P::Dy | P::ShadowOnly | P::Inner => {
                self.image_filter = None;
            }
            P::Length | P::Deviation | P::Intervals | P::Phase | P::Advance => {
                self.path_effect = None;
            }
            _ => {}
        }
    }

    fn invalidate_children(&mut self) {
        self.shader = None;
        self.blend_shader = None;
        self.color_filter = None;
        self.lerp_color_filter = None;
        self.image_filter = None;
        self.displacement_map = None;
        self.blend_image_filter = None;
        self.path_effect = None;
        self.sum_path_effect = None;
    }

    fn drop_subtree_picture(&mut self) {
        self.subtree_picture = None;
        self.subtree_skip = false;
    }
}

fn cached<'a, T>(
    cache: &'a RefCell<Cache>,
    slot: fn(&mut Cache) -> &mut Option<T>,
    make: impl FnOnce() -> Res<T>,
) -> Res<RefMut<'a, T>> {
    let mut held = cache.borrow_mut();
    if slot(&mut held).is_none() {
        *slot(&mut held) = Some(make()?);
    }
    RefMut::filter_map(held, |c| slot(c).as_mut()).map_err(|_| "a cache lost its value".to_string())
}

const EFFECTS: u16 = !(Family::Drawing.bit() | Family::Paints.bit());

pub(crate) type NodeRc = Rc<RefCell<Node>>;
type Custom = (Box<str>, Value);

#[class]
pub struct SkNode(NodeRc);

#[derive(Clone)]
pub struct Nodes(pub(crate) Vec<NodeRc>);

impl JsValue for Nodes {
    fn ts_type(_types: &mut TsTypes) -> String {
        "readonly SkNode[]".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let len = value.array_len()?.ok_or_else(|| value.expected("an array of nodes"))?;
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let item = value.index(i)?;
            let node = get::<SkNode>(item.get()).ok_or_else(|| item.get().expected("a node"))?;
            out.push(node.with(|n| n.0.clone()));
        }
        Ok(Self(out))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

struct Drawn {
    picture: Picture,
    gpu: Option<Arc<GpuFrame>>,
    errors: Vec<String>,
    reads_target: bool,
}

#[derive(Default)]
struct HandoffState {
    handoffs: Vec<GpuImageHandoff>,
    ids: FxHashMap<u32, usize>,
    abort_on_hit: bool,
    aborted: bool,
}

impl HandoffState {
    fn try_handoff(&mut self, image: &skia_safe::Image) -> Option<usize> {
        let id = image.unique_id();
        if let Some(&index) = self.ids.get(&id) {
            if self.abort_on_hit {
                self.aborted = true;
            }
            return Some(index);
        }
        let handoff = crate::interop::handoff_image(image)?;
        let index = self.handoffs.len();
        self.handoffs.push(handoff);
        self.ids.insert(id, index);
        if self.abort_on_hit {
            self.aborted = true;
        }
        Some(index)
    }
}

struct FrameRecorder {
    ops: Vec<FrameOp>,
    active: Option<PictureRecorder>,
    dirty: bool,
    save_depth: usize,
}

impl FrameRecorder {
    fn new() -> Self {
        Self { ops: Vec::new(), active: None, dirty: false, save_depth: 0 }
    }

    fn canvas(&mut self) -> &Canvas {
        self.dirty = true;
        let recorder = self.active.get_or_insert_with(|| {
            let mut r = PictureRecorder::new();
            r.begin_recording(crate::canvas::EVERYTHING, false);
            r
        });
        recorder.recording_canvas().expect("active recording canvas")
    }

    fn flush_chunk(&mut self) {
        if let Some(mut recorder) = self.active.take()
            && self.dirty
            && let Some(picture) = recorder.finish_recording_as_picture(None)
        {
            self.ops.push(FrameOp::Picture(picture));
        }
        self.dirty = false;
    }

    fn push(&mut self, op: FrameOp) {
        self.flush_chunk();
        self.ops.push(op);
    }

    fn save_count(&self) -> usize {
        self.save_depth
    }

    fn save(&mut self) {
        self.save_depth += 1;
        self.push(FrameOp::Save);
    }

    fn save_layer(&mut self, paint: Option<DeferredPaint>, backdrop: Option<DeferredImageFilter>) {
        self.save_depth += 1;
        self.push(FrameOp::SaveLayer { paint, backdrop });
    }

    fn restore(&mut self) {
        if self.save_depth > 0 {
            self.save_depth -= 1;
            self.push(FrameOp::Restore);
        }
    }

    fn restore_to_count(&mut self, target: usize) {
        while self.save_depth > target {
            self.restore();
        }
    }

    fn finish(mut self) -> Vec<FrameOp> {
        self.flush_chunk();
        self.restore_to_count(0);
        self.ops
    }
}

enum Output<'a> {
    Picture(&'a Canvas),
    Segmented(FrameRecorder),
}

fn picture_of(root: &NodeRc, width: f32, height: f32, on_active_gpu: bool) -> Res<Drawn> {
    let mode = if on_active_gpu { ImageMode::SameContext } else { ImageMode::Raster };
    picture_of_mode(root, width, height, mode)
}

fn record_segmented(root: &NodeRc, width: f32, height: f32, mut handoff: HandoffState) -> Res<Drawn> {
    handoff.abort_on_hit = false;
    handoff.aborted = false;
    let mut errors = Vec::new();
    let mut ctx = Ctx {
        output: Output::Segmented(FrameRecorder::new()),
        declarations: Vec::new(),
        errors: &mut errors,
        image_mode: ImageMode::Handoff,
        handoff: Some(handoff),
        reads_target: false,
        layer_depth: 0,
        has_uncacheable: false,
        color_filters: Vec::new(),
        image_filters: Vec::new(),
        shaders: Vec::new(),
        path_effects: Vec::new(),
        sort: Vec::new(),
        uniforms: Vec::new(),
    };
    let base = Level::ready(new_paint(), 1.0);
    ctx.children(root.borrow().children.iter(), &base);
    let reads_target = ctx.reads_target;
    let handoffs = ctx.handoff.take().map(|h| h.handoffs).unwrap_or_default();
    let Output::Segmented(recorder) = ctx.output else { unreachable!("segmented output") };
    let ops = recorder.finish();
    root.borrow_mut().errors.clone_from(&errors);
    if handoffs.is_empty() {
        root.borrow().last_had_handoff.set(false);
        let picture = match ops.as_slice() {
            [FrameOp::Picture(pic)] => pic.clone(),
            _ => record(Rect::from_wh(width, height), |canvas| {
                for op in &ops {
                    match op {
                        FrameOp::Picture(pic) => {
                            canvas.draw_picture(pic, None, None);
                        }
                        FrameOp::Save => {
                            canvas.save();
                        }
                        FrameOp::SaveLayer { paint, backdrop } => {
                            let p = paint.as_ref().map(|p| p.base.clone());
                            let mut rec = SaveLayerRec::default();
                            if let Some(p) = &p {
                                rec = rec.paint(p);
                            }
                            if let Some(DeferredImageFilter::Ready(b)) = backdrop {
                                rec = rec.backdrop(b);
                            }
                            canvas.save_layer(&rec);
                        }
                        FrameOp::Restore => {
                            canvas.restore();
                        }
                        FrameOp::Concat(m) => {
                            canvas.concat(m);
                        }
                        FrameOp::ClipRect(r, op, aa) => {
                            canvas.clip_rect(*r, *op, *aa);
                        }
                        FrameOp::ClipRRect(r, op, aa) => {
                            canvas.clip_rrect(*r, *op, *aa);
                        }
                        FrameOp::ClipPath(data, op, aa) => {
                            if let Some(p) = skia_safe::Path::deserialize(data) {
                                canvas.clip_path(&p, *op, *aa);
                            }
                        }
                        FrameOp::Image { source: ImageSource::Ready(img), src, dst, sampling, paint } => {
                            canvas.draw_image_rect_with_sampling_options(
                                img,
                                Some((src, SrcRectConstraint::Strict)),
                                dst,
                                *sampling,
                                &paint.base,
                            );
                        }
                        FrameOp::Atlas {
                            source: ImageSource::Ready(img),
                            sprites,
                            transforms,
                            colors,
                            mode,
                            sampling,
                            paint,
                        } => {
                            let _ = atlas_draw(
                                canvas,
                                img,
                                sprites,
                                transforms,
                                colors.as_deref(),
                                *mode,
                                *sampling,
                                &paint.base,
                            );
                        }
                        _ => {}
                    }
                }
                Ok(())
            })?,
        };
        return Ok(Drawn { picture, gpu: None, errors, reads_target });
    }
    let picture = record(Rect::from_wh(width, height), |_| Ok(()))?;
    Ok(Drawn { picture, gpu: Some(Arc::new(GpuFrame { ops, handoffs })), errors, reads_target })
}

fn picture_of_mode(root: &NodeRc, width: f32, height: f32, image_mode: ImageMode) -> Res<Drawn> {
    root.borrow().subtree_dirty.set(false);
    if image_mode == ImageMode::Handoff && root.borrow().last_had_handoff.get() {
        return record_segmented(root, width, height, HandoffState::default());
    }
    let (mut errors, mut reads_target) = (Vec::new(), false);
    let mut aborted_handoff = None;
    let picture = record(Rect::from_wh(width, height), |canvas| {
        let handoff =
            (image_mode == ImageMode::Handoff).then(|| HandoffState { abort_on_hit: true, ..HandoffState::default() });
        let mut ctx = Ctx {
            output: Output::Picture(canvas),
            declarations: Vec::new(),
            errors: &mut errors,
            image_mode,
            handoff,
            reads_target: false,
            layer_depth: 0,
            has_uncacheable: false,
            color_filters: Vec::new(),
            image_filters: Vec::new(),
            shaders: Vec::new(),
            path_effects: Vec::new(),
            sort: Vec::new(),
            uniforms: Vec::new(),
        };
        let base = Level::ready(new_paint(), 1.0);
        ctx.children(root.borrow().children.iter(), &base);
        reads_target = ctx.reads_target;
        if let Some(handoff) = ctx.handoff.take()
            && handoff.aborted
        {
            aborted_handoff = Some(handoff);
        }
        Ok(())
    })?;
    if let Some(handoff) = aborted_handoff {
        root.borrow().last_had_handoff.set(true);
        return record_segmented(root, width, height, handoff);
    }
    root.borrow_mut().errors.clone_from(&errors);
    Ok(Drawn { picture, gpu: None, errors, reads_target })
}

pub(crate) fn reads_target(paint: &Paint) -> bool {
    !matches!(
        paint.as_blend_mode(),
        Some(
            BlendMode::Clear
                | BlendMode::Src
                | BlendMode::Dst
                | BlendMode::SrcOver
                | BlendMode::DstOver
                | BlendMode::SrcIn
                | BlendMode::DstIn
                | BlendMode::SrcOut
                | BlendMode::DstOut
                | BlendMode::SrcATop
                | BlendMode::DstATop
                | BlendMode::Xor
                | BlendMode::Plus
                | BlendMode::Modulate
                | BlendMode::Screen
        )
    )
}

#[class]
impl SkNode {
    pub fn new(kind: String) -> Result<SkNode, String> {
        let kind = Kind::parse(&kind).ok_or_else(|| format!("there is no node `{kind}`"))?;
        Ok(SkNode(Rc::new(RefCell::new(Node {
            kind,
            props: Vec::new(),
            custom: Vec::new(),
            present: 0,
            z_index: 0.0,
            children: Vec::new(),
            drawing: Vec::new(),
            parents: Vec::new(),
            subtree_dirty: Cell::new(false),
            clean_frames: Cell::new(0),
            last_had_handoff: Cell::new(false),
            families: 0,
            cache: RefCell::default(),
            errors: Vec::new(),
        }))))
    }
    pub fn set(&self, name: String, value: Value) -> Result<(), String> {
        match P::parse(&name) {
            Some(key) => self.set_known(key, value),
            None => {
                self.0.borrow_mut().set_custom(name, value);
                Ok(())
            }
        }
    }
    pub fn set_id(&self, id: u32, value: Value) -> Result<(), String> {
        let key = P::from_id(id).ok_or_else(|| format!("there is no prop {id}"))?;
        self.set_known(key, value)
    }
    pub fn prop_names() -> Vec<String> {
        P::NAMES.iter().map(|n| n.to_string()).collect()
    }
    pub fn set_children(&self, children: Nodes) {
        let mut families = 0;
        let mut drawing = Vec::new();
        for child in &children.0 {
            let Ok(child_node) = child.try_borrow() else { continue };
            families |= match child_node.kind.family() {
                Family::Mixed => Family::Shaders.bit() | Family::ImageFilters.bit(),
                family => family.bit(),
            };
            if child_node.kind.family() == Family::Drawing {
                drawing.push(child.clone());
            }
        }
        let self_weak = Rc::downgrade(&self.0);
        let (removed, added) = {
            let mut node = self.0.borrow_mut();
            let same = node.children.len() == children.0.len()
                && node.children.iter().zip(&children.0).all(|(a, b)| Rc::ptr_eq(a, b));
            if same {
                return;
            }
            let removed: Vec<NodeRc> =
                node.children.iter().filter(|old| !children.0.iter().any(|c| Rc::ptr_eq(old, c))).cloned().collect();
            let added: Vec<NodeRc> =
                children.0.iter().filter(|new| !node.children.iter().any(|c| Rc::ptr_eq(new, c))).cloned().collect();
            node.children = children.0;
            node.drawing = drawing;
            node.families = families;
            node.cache.get_mut().invalidate_children();
            (removed, added)
        };
        for child in removed {
            if let Ok(mut c) = child.try_borrow_mut() {
                c.parents.retain(|p| p.strong_count() > 0 && !p.ptr_eq(&self_weak));
            }
        }
        for child in added {
            if let Ok(mut c) = child.try_borrow_mut() {
                c.parents.retain(|p| p.strong_count() > 0);
                if !c.parents.iter().any(|p| p.ptr_eq(&self_weak)) {
                    c.parents.push(self_weak.clone());
                }
            }
        }
        mark_subtree_dirty(&self.0);
    }
    pub fn picture(&self, width: f32, height: f32) -> Result<SkPicture, String> {
        let Drawn { picture, errors, .. } = picture_of(&self.0, width, height, false)?;
        errors.into_iter().next().map_or(Ok(picture.into()), Err)
    }
    pub fn draw_on(&self, canvas: Instance<SkCanvas>, width: f32, height: f32) -> Result<(), String> {
        let Drawn { picture, errors, .. } = picture_of(&self.0, width, height, canvas.with(|c| c.is_gpu()))?;
        canvas.with(|c| {
            c.draw(|c| {
                c.draw_picture(&picture, None, None);
            })
        })?;
        errors.into_iter().next().map_or(Ok(()), Err)
    }
    #[getter]
    pub fn errors(&self) -> Vec<String> {
        self.0.borrow().errors.clone()
    }
    pub fn snapshot(&self, width: f32, height: f32, scale: f32) -> Result<SkImage, String> {
        let picture = picture_of(&self.0, width, height, false)?.picture;
        let mut surface = raster((width * scale).round().max(1.0) as i32, (height * scale).round().max(1.0) as i32)?;
        surface.canvas().scale((scale, scale)).draw_picture(&picture, None, None);
        Ok(surface.image_snapshot().into())
    }
    pub fn snapshot_rect(
        &self,
        width: f32,
        height: f32,
        scale: f32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) -> Result<SkImage, String> {
        let picture = picture_of(&self.0, width, height, false)?.picture;
        let mut surface = raster((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32)?;
        let canvas = surface.canvas();
        canvas.scale((scale, scale)).translate((-x, -y)).clip_rect(Rect::from_wh(width, height), None, None);
        canvas.draw_picture(&picture, None, None);
        Ok(surface.image_snapshot().into())
    }
    pub fn present(&self, id: u32, width: f32, height: f32) -> Result<Option<Vec<String>>, String> {
        let mode = if crate::interop::has_gpu_handoff() { ImageMode::Handoff } else { ImageMode::Raster };
        let drawn = picture_of_mode(&self.0, width, height, mode)?;
        crate::view::show_frame(id, drawn.picture, drawn.gpu, drawn.reads_target);
        Ok((!drawn.errors.is_empty()).then_some(drawn.errors))
    }
}

impl SkNode {
    #[cfg(test)]
    pub(crate) fn rc(&self) -> NodeRc {
        self.0.clone()
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn has_subtree_picture(&self) -> bool {
        self.0.borrow().cache.borrow().subtree_picture.is_some()
    }
    fn set_known(&self, key: P, value: Value) -> Result<(), String> {
        let value = value.prepared(key)?;
        let changed = self.0.borrow_mut().put(key, value);
        if changed {
            mark_subtree_dirty(&self.0);
        }
        Ok(())
    }
}

impl Node {
    fn put(&mut self, key: P, value: Value) -> bool {
        let at = if self.present & key.bit() == 0 { None } else { self.props.iter().position(|(k, _)| *k == key) };
        match (at, value) {
            (Some(i), Value::Null) => {
                self.props.swap_remove(i);
                self.present &= !key.bit();
                if key == P::ZIndex {
                    self.z_index = 0.0;
                }
                self.cache.get_mut().invalidate(key);
                true
            }
            (Some(i), value) => {
                if self.props[i].1.same_scalar_or_bytes(&value) {
                    return false;
                }
                if key == P::ZIndex {
                    self.z_index = value.number().unwrap_or(0.0);
                }
                self.props[i].1 = value;
                self.cache.get_mut().invalidate(key);
                true
            }
            (None, Value::Null) => false,
            (None, value) => {
                if key == P::ZIndex {
                    self.z_index = value.number().unwrap_or(0.0);
                }
                self.props.push((key, value));
                self.present |= key.bit();
                self.cache.get_mut().invalidate(key);
                true
            }
        }
    }
    fn set_custom(&mut self, name: String, value: Value) {
        let custom = &mut self.custom;
        let at = custom.iter().position(|(k, _)| **k == *name);
        match (at, value) {
            (Some(i), Value::Null) => {
                custom.swap_remove(i);
            }
            (Some(i), value) => custom[i].1 = value,
            (None, Value::Null) => {}
            (None, value) => custom.push((name.into_boxed_str(), value)),
        }
    }
    #[cfg(test)]
    fn custom(&self, name: &str) -> Option<&Value> {
        self.custom.iter().find(|(k, _)| **k == *name).map(|(_, v)| v)
    }
    fn get(&self, key: P) -> Option<&Value> {
        if self.present & key.bit() == 0 {
            return None;
        }
        self.props.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    fn has_paint(&self) -> bool {
        self.present & PAINT_MASK != 0
    }
    fn num(&self, key: P) -> Option<f32> {
        self.get(key)?.number()
    }
    fn num_or(&self, key: P, default: f32) -> f32 {
        self.num(key).unwrap_or(default)
    }
    fn need(&self, key: P) -> Res<f32> {
        self.num(key).ok_or_else(|| self.missing(key, "a number"))
    }
    fn missing(&self, key: P, what: &str) -> String {
        format!("<{:?}>: `{}` must be {what}", self.kind, key.as_str())
    }
    fn text(&self, key: P) -> Option<&str> {
        self.get(key)?.text()
    }
    fn flag(&self, key: P) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn point(&self, key: P) -> Res<Point> {
        self.get(key).and_then(Value::point).ok_or_else(|| self.missing(key, "a point"))
    }
    fn one_of<T>(&self, key: P, names: &[&str], make: fn(i32) -> Result<T, String>) -> Res<Option<T>> {
        let Some(text) = self.text(key) else { return Ok(None) };
        let at = names
            .iter()
            .position(|n| *n == text)
            .ok_or_else(|| self.missing(key, &format!("one of {}", names.join(", "))))?;
        make(at as i32).map(Some)
    }
    fn blend(&self, key: P) -> Res<Option<BlendMode>> {
        match self.get(key) {
            Some(Value::Blend(Some(mode))) => return Ok(Some(*mode)),
            Some(Value::Blend(None)) => return Err(self.missing(key, &format!("one of {}", BLENDS.join(", ")))),
            _ => {}
        }
        if self.text(key) == Some("plusLighter") {
            return Ok(Some(BlendMode::Plus));
        }
        self.one_of(key, BLENDS, enums::blend)
    }
    fn tile(&self, key: P, default: skia_safe::TileMode) -> Res<skia_safe::TileMode> {
        Ok(self.one_of(key, TILES, enums::tile)?.unwrap_or(default))
    }
    fn rect(&self) -> Res<Rect> {
        if let Some(r) = self.get(P::Rect) {
            return r.rect().ok_or_else(|| self.missing(P::Rect, "a rectangle"));
        }
        let (x, y) = (self.num_or(P::X, 0.0), self.num_or(P::Y, 0.0));
        Ok(Rect::from_xywh(x, y, self.need(P::Width)?, self.need(P::Height)?))
    }
    fn rrect(&self) -> Res<RRect> {
        if let Some(r) = self.get(P::Rect) {
            return r.rrect().ok_or_else(|| self.missing(P::Rect, "a rounded rectangle"));
        }
        let r = self.get(P::R).and_then(Value::radius).unwrap_or_default();
        Ok(RRect::new_rect_xy(self.rect()?, r.x, r.y))
    }
    fn path(&self) -> Res<skia_safe::Path> {
        self.get(P::Path).and_then(Value::path).ok_or_else(|| self.missing(P::Path, "a path or an SVG path string"))
    }
    fn colors(&self) -> Res<Option<&[Color4f]>> {
        match self.get(P::Colors) {
            None => Ok(None),
            Some(Value::Colors(c)) => Ok(Some(c)),
            Some(_) => Err(self.missing(P::Colors, "a list of colors")),
        }
    }
    fn color(&self) -> Option<Color4f> {
        self.get(P::Color).and_then(Value::color)
    }
    fn floats(&self, key: P) -> Res<Option<&[f32]>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Floats(f)) => Ok(Some(f)),
            Some(_) => Err(self.missing(key, "a list of numbers")),
        }
    }
    fn raw_matrix(&self) -> Option<Matrix> {
        match self.get(P::Matrix) {
            Some(Value::Matrix(m)) => Some(m.with(|m| m.0)),
            _ => None,
        }
    }
    fn compute_matrix(&self, raw: Option<Matrix>) -> Res<Option<Matrix>> {
        let m = if let Some(m) = self.get(P::Matrix) {
            match raw {
                Some(m) => m,
                None => m.matrix().ok_or_else(|| self.missing(P::Matrix, "a matrix"))?,
            }
        } else if let Some(t) = self.get(P::Transform) {
            transform(t).ok_or_else(|| self.missing(P::Transform, "a list of transforms"))?
        } else {
            return Ok(None);
        };
        Ok(Some(match self.get(P::Origin).and_then(Value::point) {
            None => m,
            Some(o) => {
                let mut out = Matrix::translate(o);
                out.pre_concat(&m).pre_translate((-o.x, -o.y));
                out
            }
        }))
    }
    fn matrix(&self) -> Res<Option<Matrix>> {
        if self.get(P::Matrix).is_none() && self.get(P::Transform).is_none() {
            return Ok(None);
        }
        let raw = self.raw_matrix();
        let mut cache = self.cache.borrow_mut();
        if let Some((cached_raw, final_m)) = &cache.matrix
            && *cached_raw == raw
        {
            return Ok(*final_m);
        }
        let computed = self.compute_matrix(raw)?;
        cache.matrix = Some((raw, computed));
        Ok(computed)
    }
    fn sampling(&self) -> Res<SamplingOptions> {
        sampling_of(self.get(P::Sampling))
    }
    fn family(&self) -> Family {
        match self.kind.family() {
            Family::Mixed => match self.children.first().map(|c| c.borrow().family()) {
                Some(Family::ImageFilters) => Family::ImageFilters,
                _ => Family::Shaders,
            },
            family => family,
        }
    }
    fn of(&self, family: Family) -> impl Iterator<Item = &NodeRc> + Clone {
        let any = self.families & family.bit() != 0;
        self.children.iter().filter(move |c| any && c.borrow().family() == family)
    }
    fn has(&self, family: Family) -> bool {
        self.families & family.bit() != 0
    }
}

const BLENDS: &[&str] = &[
    "clear",
    "src",
    "dst",
    "srcOver",
    "dstOver",
    "srcIn",
    "dstIn",
    "srcOut",
    "dstOut",
    "srcATop",
    "dstATop",
    "xor",
    "plus",
    "modulate",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "colorDodge",
    "colorBurn",
    "hardLight",
    "softLight",
    "difference",
    "exclusion",
    "multiply",
    "hue",
    "saturation",
    "color",
    "luminosity",
];
pub(crate) fn blend_named(name: &str) -> Option<Option<BlendMode>> {
    match name {
        "plusDarker" => Some(None),
        "plusLighter" => Some(Some(BlendMode::Plus)),
        _ => enums::blend(BLENDS.iter().position(|n| *n == name)? as i32).ok().map(Some),
    }
}

const TILES: &[&str] = &["clamp", "repeat", "mirror", "decal"];
const BLURS: &[&str] = &["normal", "solid", "outer", "inner"];
const CHANNELS: &[&str] = &["r", "g", "b", "a"];
const FILLS: &[&str] = &["winding", "evenOdd", "inverseWinding", "inverseEvenOdd"];
const CAPS: &[&str] = &["butt", "round", "square"];
const JOINS: &[&str] = &["miter", "round", "bevel"];

type M4 = [f32; 16];

fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|i| (0..4).map(|k| a[i / 4 * 4 + k] * b[k * 4 + i % 4]).sum())
}

fn translate4(x: f32, y: f32, z: f32) -> M4 {
    [1., 0., 0., x, 0., 1., 0., y, 0., 0., 1., z, 0., 0., 0., 1.]
}

fn scale4(x: f32, y: f32) -> M4 {
    [x, 0., 0., 0., 0., y, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]
}

fn rotate4(axis: usize, angle: f32) -> M4 {
    let (s, c) = angle.sin_cos();
    match axis {
        0 => [1., 0., 0., 0., 0., c, -s, 0., 0., s, c, 0., 0., 0., 0., 1.],
        1 => [c, 0., s, 0., 0., 1., 0., 0., -s, 0., c, 0., 0., 0., 0., 1.],
        _ => [c, -s, 0., 0., s, c, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.],
    }
}

pub(crate) fn transform(value: &Value) -> Option<Matrix> {
    let list = match value {
        Value::List(l) => &l[..],
        Value::Floats(f) if f.is_empty() => &[],
        _ => return None,
    };
    let mut m = translate4(0., 0., 0.);
    for item in list {
        let Value::Fields(fields) = item else { return None };
        for (key, v) in fields {
            let n = || v.number();
            let step = match &**key {
                "translateX" => translate4(n()?, 0., 0.),
                "translateY" => translate4(0., n()?, 0.),
                "translateZ" => translate4(0., 0., n()?),
                "translate" => match v {
                    Value::Floats(f) if f.len() >= 2 => translate4(f[0], f[1], f.get(2).copied().unwrap_or(0.)),
                    _ => return None,
                },
                "scale" => scale4(n()?, n()?),
                "scaleX" => scale4(n()?, 1.),
                "scaleY" => scale4(1., n()?),
                "skewX" => [1., n()?.tan(), 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.],
                "skewY" => [1., 0., 0., 0., n()?.tan(), 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.],
                "rotate" | "rotateZ" => rotate4(2, n()?),
                "rotateX" => rotate4(0, n()?),
                "rotateY" => rotate4(1, n()?),
                "perspective" => [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., -1. / n()?, 1.],
                "matrix" => match v {
                    Value::Floats(f) => f[..].try_into().ok()?,
                    _ => return None,
                },
                _ => return None,
            };
            m = mul(&m, &step);
        }
    }
    crate::args::matrix_of(&m)
}

fn fit_rects(fit: &str, rect: Rect, dst: Rect) -> Res<(Rect, Rect)> {
    type Size = (f32, f32);
    let (input, output): (Size, Size) = ((rect.width(), rect.height()), (dst.width(), dst.height()));
    let empty = input.0 <= 0. || input.1 <= 0. || output.0 <= 0. || output.1 <= 0.;
    let wider = output.0 / output.1 > input.0 / input.1;
    let (src, to): (Size, Size) = match fit {
        _ if empty => ((0., 0.), (0., 0.)),
        "fill" => (input, output),
        "contain" if wider => (input, (input.0 * output.1 / input.1, output.1)),
        "contain" => (input, (output.0, input.1 * output.0 / input.0)),
        "cover" if wider => ((input.0, input.0 * output.1 / output.0), output),
        "cover" => ((input.1 * output.0 / output.1, input.1), output),
        "fitWidth" => {
            let src = (input.0, input.0 * output.1 / output.0);
            (src, (output.0, src.1 * output.0 / src.0))
        }
        "fitHeight" => {
            let src = (input.1 * output.0 / output.1, input.1);
            (src, (src.0 * output.1 / src.1, output.1))
        }
        "none" => {
            let s = (input.0.min(output.0), input.1.min(output.1));
            (s, s)
        }
        "scaleDown" => {
            let ratio = input.0 / input.1;
            let mut to = input;
            if to.1 > output.1 {
                to = (output.1 * ratio, output.1);
            }
            if to.0 > output.0 {
                to = (output.0, output.0 / ratio);
            }
            (input, to)
        }
        _ => return Err(format!("`fit`: there is no {fit}")),
    };
    let inscribe =
        |s: Size, r: Rect| Rect::from_xywh(r.left + (r.width() - s.0) / 2., r.top + (r.height() - s.1) / 2., s.0, s.1);
    Ok((inscribe(src, rect), inscribe(to, dst)))
}

fn none(what: &str, node: &Node) -> String {
    format!("<{:?}>: Skia made no {what} of these props", node.kind)
}

fn rc_addr<T>(handle: &T) -> *const () {
    assert_eq!(size_of::<T>(), size_of::<*const ()>());
    // SAFETY: skia-safe RCHandle<N> is #[repr(transparent)] around NonNull<N>.
    unsafe { std::ptr::read_unaligned(std::ptr::from_ref(handle).cast::<*const ()>()) }
}

fn same_handles<T>(cached: &[T], current: &[T]) -> bool {
    cached.len() == current.len() && cached.iter().zip(current).all(|(a, b)| rc_addr(a) == rc_addr(b))
}

fn compose<T>(stack: &mut Vec<T>, first: usize, f: impl FnOnce(T, T) -> Option<T>) {
    if stack.len() - first > 1 {
        let (Some(outer), Some(inner)) = (stack.pop(), stack.pop()) else { return };
        stack.extend(f(outer, inner));
    }
}

fn fold<T>(items: impl DoubleEndedIterator<Item = T>, f: impl Fn(T, T) -> Option<T>) -> Option<T> {
    let mut items = items.rev();
    let last = items.next()?;
    items.try_fold(last, |inner, outer| f(outer, inner))
}

fn path_gen(node: &Node) -> Option<u64> {
    match node.get(P::Path) {
        Some(Value::Path(p)) => Some(p.with(|p| p.0.generation_id())),
        Some(Value::Svg(p)) => Some(p.generation_id()),
        _ => None,
    }
}

fn make_color_filter(node: &Node) -> Res<ColorFilter> {
    let made = match node.kind {
        Kind::MatrixColorFilter => {
            let m: [f32; 20] = node
                .floats(P::Matrix)?
                .and_then(|m| m.try_into().ok())
                .ok_or_else(|| node.missing(P::Matrix, "20 numbers"))?;
            Some(color_filters::matrix_row_major(&m, None))
        }
        Kind::BlendColorFilter => {
            let color = node.color().ok_or_else(|| node.missing(P::Color, "a color"))?;
            let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
            color_filters::blend_with_color_space(color, None, mode)
        }
        Kind::LinearToSRGBGammaColorFilter => Some(color_filters::linear_to_srgb_gamma()),
        Kind::SRGBToLinearGammaColorFilter => Some(color_filters::srgb_to_linear_gamma()),
        _ => Some(skia_safe::luma_color_filter::new()),
    };
    made.ok_or_else(|| none("color filter", node))
}

fn push_color_filters<'a>(nodes: impl Iterator<Item = &'a NodeRc>, stack: &mut Vec<ColorFilter>) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        node.subtree_dirty.set(false);
        let first = stack.len();
        push_color_filters(node.children.iter(), stack)?;
        if node.kind == Kind::LerpColorFilter {
            if stack.len() - first < 2 {
                return Err("<Lerp> needs two color filters".into());
            }
            let (Some(second), Some(first_cf)) = (stack.pop(), stack.pop()) else {
                return Err("<Lerp> needs two color filters".into());
            };
            let hit = node
                .cache
                .borrow()
                .lerp_color_filter
                .as_ref()
                .filter(|(a, b, _)| rc_addr(a) == rc_addr(&first_cf) && rc_addr(b) == rc_addr(&second))
                .map(|(_, _, out)| out.clone());
            let made = match hit {
                Some(cf) => cf,
                None => {
                    let t = node.need(P::T)?;
                    let cf = color_filters::lerp(t, first_cf.clone(), second.clone())
                        .ok_or_else(|| none("color filter", &node))?;
                    node.cache.borrow_mut().lerp_color_filter = Some((first_cf, second, cf.clone()));
                    cf
                }
            };
            stack.push(made);
            continue;
        }
        if node.children.is_empty() {
            let hit = node.cache.borrow().color_filter.clone();
            if let Some(cf) = hit {
                stack.push(cf);
                continue;
            }
            let cf = make_color_filter(&node)?;
            node.cache.borrow_mut().color_filter = Some(cf.clone());
            stack.push(cf);
            continue;
        }
        stack.push(make_color_filter(&node)?);
        compose(stack, first, color_filters::compose);
    }
    Ok(())
}

fn make_path_effect(node: &Node, raw: Option<Matrix>) -> Res<Option<PathEffect>> {
    let matrix = || match raw {
        Some(m) => Ok(m),
        None => node.get(P::Matrix).and_then(Value::matrix).ok_or_else(|| node.missing(P::Matrix, "a matrix")),
    };
    let made = match node.kind {
        Kind::DiscretePathEffect => {
            PathEffect::discrete(node.need(P::Length)?, node.need(P::Deviation)?, node.num_or(P::Seed, 0.) as u32)
        }
        Kind::DashPathEffect => {
            let intervals =
                node.floats(P::Intervals)?.ok_or_else(|| node.missing(P::Intervals, "a list of numbers"))?;
            dash_path_effect::new(intervals, node.num_or(P::Phase, 0.))
        }
        Kind::CornerPathEffect => match node.need(P::R)? {
            r if r <= 0. => return Ok(None),
            r => PathEffect::corner_path(r),
        },
        Kind::Line2DPathEffect => PathEffect::line_2d(node.need(P::Width)?, &matrix()?),
        Kind::Path2DPathEffect => Some(path_2d_path_effect::new(&matrix()?, &node.path()?)),
        Kind::Path1DPathEffect => {
            let style = node
                .one_of(P::Style, &["translate", "rotate", "morph"], enums::path_1d)?
                .unwrap_or(path_1d_path_effect::Style::Translate);
            path_1d_path_effect::new(&node.path()?, node.need(P::Advance)?, node.num_or(P::Phase, 0.), style)
        }
        _ => None,
    };
    made.map(Some).ok_or_else(|| none("path effect", node))
}

fn push_path_effects<'a>(nodes: impl Iterator<Item = &'a NodeRc>, stack: &mut Vec<PathEffect>) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        node.subtree_dirty.set(false);
        let first = stack.len();
        push_path_effects(node.children.iter(), stack)?;
        if node.kind == Kind::SumPathEffect {
            let inputs = &stack[first..];
            if inputs.is_empty() {
                return Err(none("path effect", &node));
            }
            let hit = node
                .cache
                .borrow()
                .sum_path_effect
                .as_ref()
                .filter(|(cached_inputs, _)| same_handles(cached_inputs, inputs))
                .map(|(_, out)| out.clone());
            let made = match hit {
                Some(effect) => {
                    stack.truncate(first);
                    effect
                }
                None => {
                    let saved_inputs = inputs.to_vec();
                    let effect = fold(stack.drain(first..), |outer, inner| Some(PathEffect::sum(outer, inner)))
                        .ok_or_else(|| none("path effect", &node))?;
                    node.cache.borrow_mut().sum_path_effect = Some((saved_inputs, effect.clone()));
                    effect
                }
            };
            stack.push(made);
            continue;
        }
        let raw = match node.kind {
            Kind::Line2DPathEffect | Kind::Path2DPathEffect => node.raw_matrix(),
            _ => None,
        };
        if node.children.is_empty() {
            let source_gen = match node.kind {
                Kind::Path1DPathEffect | Kind::Path2DPathEffect => path_gen(&node),
                _ => None,
            };
            let hit = node
                .cache
                .borrow()
                .path_effect
                .as_ref()
                .filter(|(r, g, _)| *r == raw && *g == source_gen)
                .map(|(_, _, e)| e.clone());
            if let Some(effect) = hit {
                stack.extend(effect);
                continue;
            }
            let made = make_path_effect(&node, raw)?;
            node.cache.borrow_mut().path_effect = Some((raw, source_gen, made.clone()));
            stack.extend(made);
            continue;
        }
        let Some(made) = make_path_effect(&node, raw)? else { continue };
        stack.push(made);
        compose(stack, first, |outer, inner| Some(PathEffect::compose(outer, inner)));
    }
    Ok(())
}

fn eval_shader(
    node: &Node,
    children: &[DeferredShader],
    image_mode: ImageMode,
    allow_handoff: bool,
    handoff: &mut Option<HandoffState>,
) -> Res<Option<DeferredShader>> {
    let raw = match node.kind {
        Kind::Shader
        | Kind::LinearGradient
        | Kind::RadialGradient
        | Kind::SweepGradient
        | Kind::TwoPointConicalGradient
        | Kind::ImageShader => node.raw_matrix(),
        _ => None,
    };
    let share_gpu = image_mode == ImageMode::SameContext;
    let try_gpu_handoff = image_mode == ImageMode::Handoff && allow_handoff;
    if node.kind == Kind::ImageShader
        && try_gpu_handoff
        && let Some(Value::Image(image)) = node.get(P::Image)
        && let Some(state) = handoff.as_mut()
    {
        let img = image.with(|i| i.0.clone());
        if crate::interop::is_on_active_gpu(&img)
            && let Some(index) = state.try_handoff(&img)
        {
            let mut m = Matrix::default();
            let has_rect =
                node.get(P::Rect).is_some() || (node.num(P::Width).is_some() && node.num(P::Height).is_some());
            if has_rect {
                let bounds = Rect::from_iwh(img.width(), img.height());
                let (src, dst) = fit_rects(node.text(P::Fit).unwrap_or("none"), bounds, node.rect()?)?;
                let (sx, sy) = (dst.width() / src.width(), dst.height() / src.height());
                m.pre_translate((dst.left - src.left * sx, dst.top - src.top * sy)).pre_scale((sx, sy), None);
            }
            if let Some(own) = node.compute_matrix(raw)? {
                m.pre_concat(&own);
            }
            let decal = skia_safe::TileMode::Decal;
            let tiles = (node.tile(P::Tx, decal)?, node.tile(P::Ty, decal)?);
            return Ok(Some(DeferredShader::Image {
                handoff: index,
                tiles,
                sampling: node.sampling()?,
                local_matrix: m,
            }));
        }
    }
    if !node.children.is_empty() || node.kind == Kind::Blend {
        return shader(node, children, share_gpu, raw);
    }
    let img_key = if node.kind == Kind::ImageShader {
        match node.get(P::Image) {
            Some(Value::Image(image)) => Some((image.with(|i| i.0.unique_id()), share_gpu)),
            _ => None,
        }
    } else {
        None
    };
    let hit = node
        .cache
        .borrow()
        .shader
        .as_ref()
        .filter(|c| c.raw_matrix == raw && c.image_key == img_key)
        .map(|c| c.shader.clone());
    if let Some(s) = hit {
        return Ok(s.map(DeferredShader::Ready));
    }
    let made = shader(node, children, share_gpu, raw)?;
    let ready = match &made {
        Some(DeferredShader::Ready(s)) => Some(s.clone()),
        None => None,
        Some(_) => return Ok(made),
    };
    node.cache.borrow_mut().shader = Some(CachedShader { raw_matrix: raw, image_key: img_key, shader: ready });
    Ok(made)
}

fn push_shaders<'a>(
    nodes: impl Iterator<Item = &'a NodeRc>,
    stack: &mut Vec<DeferredShader>,
    image_mode: ImageMode,
    allow_handoff: bool,
    handoff: &mut Option<HandoffState>,
) -> Res<()> {
    for node in nodes {
        if handoff.as_ref().is_some_and(|h| h.aborted) {
            return Ok(());
        }
        let node = node.borrow();
        node.subtree_dirty.set(false);
        let first = stack.len();
        let child_handoff = allow_handoff && node.kind != Kind::Shader;
        push_shaders(node.children.iter(), stack, image_mode, child_handoff, handoff)?;
        if handoff.as_ref().is_some_and(|h| h.aborted) {
            stack.truncate(first);
            return Ok(());
        }
        let made = eval_shader(&node, &stack[first..], image_mode, allow_handoff, handoff)?;
        stack.truncate(first);
        stack.extend(made);
    }
    Ok(())
}

fn gradient_of(
    node: &Node,
    raw: Option<Matrix>,
    make: impl FnOnce(&gradient::Gradient<'_>, Option<&Matrix>) -> Option<Shader>,
) -> Res<Shader> {
    let colors = node.colors()?.ok_or_else(|| node.missing(P::Colors, "a list of colors"))?;
    let positions = node.floats(P::Positions)?;
    let mode = node.tile(P::Mode, skia_safe::TileMode::Clamp)?;
    let flags = node.num_or(P::Flags, 0.) as u32;
    let m = node.compute_matrix(raw)?;
    with_gradient(colors, positions, mode, flags, |g| make(g, m.as_ref()))
}

fn uniforms(effect: &SkRuntimeEffect, values: Option<&Value>) -> Res<Vec<f32>> {
    let mut out = Vec::new();
    for u in effect.effect.uniforms() {
        let value = values
            .and_then(|v| v.field(u.name()))
            .ok_or_else(|| format!("the program's uniform `{}` is missing from `uniforms`", u.name()))?;
        value.flatten(&mut out);
    }
    Ok(out)
}

fn shader(
    node: &Node,
    children: &[DeferredShader],
    share_gpu: bool,
    raw: Option<Matrix>,
) -> Res<Option<DeferredShader>> {
    let made = match node.kind {
        Kind::Shader => {
            let Some(Value::Effect(effect)) = node.get(P::Source) else {
                return Err(node.missing(P::Source, "a runtime effect"));
            };
            let numbers =
                cached(&node.cache, |c| &mut c.uniforms, || effect.with(|e| uniforms(e, node.get(P::Uniforms))))?;
            let m = node.compute_matrix(raw)?;
            let ready: Vec<Shader> = children
                .iter()
                .filter_map(|child| match child {
                    DeferredShader::Ready(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            return effect.with(|e| e.shader(&numbers, &ready, m.as_ref()).map(|s| Some(DeferredShader::Ready(s))));
        }
        Kind::ColorShader => {
            let color = node.color().ok_or_else(|| node.missing(P::Color, "a color"))?;
            Some(shaders::color_in_space(color, skia_safe::ColorSpace::new_srgb()))
        }
        Kind::Turbulence | Kind::FractalNoise => Some(noise(
            node.kind == Kind::FractalNoise,
            node.need(P::FreqX)?,
            node.need(P::FreqY)?,
            node.need(P::Octaves)? as u32,
            node.num_or(P::Seed, 0.),
            node.num_or(P::TileWidth, 0.),
            node.num_or(P::TileHeight, 0.),
        )?),
        Kind::LinearGradient => {
            let points = (node.point(P::Start)?, node.point(P::End)?);
            Some(gradient_of(node, raw, |g, m| gradient::shaders::linear_gradient(points, g, m))?)
        }
        Kind::RadialGradient => {
            let circle = (node.point(P::C)?, node.need(P::R)?);
            Some(gradient_of(node, raw, |g, m| gradient::shaders::radial_gradient(circle, g, m))?)
        }
        Kind::SweepGradient => {
            let (c, angles) = (node.point(P::C)?, (node.num_or(P::Start, 0.), node.num_or(P::End, 360.)));
            Some(gradient_of(node, raw, |g, m| gradient::shaders::sweep_gradient(c, angles, g, m))?)
        }
        Kind::TwoPointConicalGradient => {
            let start = (node.point(P::Start)?, node.need(P::StartR)?);
            let end = (node.point(P::End)?, node.need(P::EndR)?);
            Some(gradient_of(node, raw, |g, m| gradient::shaders::two_point_conical_gradient(start, end, g, m))?)
        }
        Kind::ImageShader => {
            let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(None) };
            let image = drawable(image, share_gpu);
            let mut m = Matrix::default();
            let has_rect =
                node.get(P::Rect).is_some() || (node.num(P::Width).is_some() && node.num(P::Height).is_some());
            if has_rect {
                let bounds = Rect::from_iwh(image.width(), image.height());
                let (src, dst) = fit_rects(node.text(P::Fit).unwrap_or("none"), bounds, node.rect()?)?;
                let (sx, sy) = (dst.width() / src.width(), dst.height() / src.height());
                m.pre_translate((dst.left - src.left * sx, dst.top - src.top * sy)).pre_scale((sx, sy), None);
            }
            if let Some(own) = node.compute_matrix(raw)? {
                m.pre_concat(&own);
            }
            let decal = skia_safe::TileMode::Decal;
            let tiles = (node.tile(P::Tx, decal)?, node.tile(P::Ty, decal)?);
            image.to_shader(tiles, node.sampling()?, &m)
        }
        Kind::Blend => {
            if children.is_empty() {
                let _ = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                return Ok(None);
            }
            if children.iter().any(DeferredShader::is_deferred) {
                let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                let mut items = children.iter().rev();
                let Some(last) = items.next() else { return Ok(None) };
                let made = items.fold(last.clone(), |inner, outer| DeferredShader::Blend {
                    mode,
                    outer: Box::new(outer.clone()),
                    inner: Box::new(inner),
                });
                return Ok(Some(made));
            }
            let ready: Vec<Shader> = children
                .iter()
                .filter_map(|child| match child {
                    DeferredShader::Ready(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            let hit = node
                .cache
                .borrow()
                .blend_shader
                .as_ref()
                .filter(|(cached_inputs, _)| same_handles(cached_inputs, &ready))
                .map(|(_, out)| out.clone());
            if let Some(out) = hit {
                return Ok(Some(DeferredShader::Ready(out)));
            }
            let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
            let mut items = ready.iter().rev();
            let Some(last) = items.next() else { return Ok(None) };
            let made = items.try_fold(last.clone(), |inner, outer| Some(shaders::blend(mode, outer.clone(), inner)));
            if let Some(out) = &made {
                node.cache.borrow_mut().blend_shader = Some((ready, out.clone()));
            }
            return Ok(made.map(DeferredShader::Ready));
        }
        _ => return Err(format!("<{:?}> is no shader", node.kind)),
    };
    made.map(|s| Some(DeferredShader::Ready(s))).ok_or_else(|| none("shader", node))
}

fn inner_shadow(shadow_only: bool, offset: (f32, f32), sigma: f32, color: Color4f) -> Option<ImageFilter> {
    let black = Color4f::new(0., 0., 0., 1.);
    let of = |mode| color_filters::blend_with_color_space(black, None, mode);
    let alpha = image_filters::color_filter(of(BlendMode::SrcIn)?, None, None)?;
    let mut saturate = [0.0; 20];
    saturate[18] = 255.0;
    let coverage = image_filters::color_filter(color_filters::matrix_row_major(&saturate, None), None, None)?;
    let out = color_filters::blend_with_color_space(color, None, BlendMode::SrcOut)?;
    let f = image_filters::color_filter(out, coverage, None)?;
    let f = image_filters::offset(offset, f, None)?;
    let f = image_filters::blur((sigma, sigma), skia_safe::TileMode::Decal, f, None)?;
    let f = image_filters::blend(BlendMode::SrcIn, alpha, f, None)?;
    if shadow_only { Some(f) } else { image_filters::blend(BlendMode::SrcOver, None, f, None) }
}

fn make_image_filter(node: &Node, uniforms: &mut Vec<f32>) -> Res<Option<ImageFilter>> {
    Ok(match node.kind {
        Kind::ImageFilter => {
            let Some(Value::ImageFilter(f)) = node.get(P::Filter) else {
                return Err(node.missing(P::Filter, "an image filter"));
            };
            Some(f.with(|f| f.0.clone()))
        }
        Kind::BlurImageFilter => {
            let s = node
                .get(P::Blur)
                .and_then(Value::radius)
                .ok_or_else(|| node.missing(P::Blur, "a number or a point"))?;
            image_filters::blur((s.x, s.y), node.tile(P::Mode, skia_safe::TileMode::Decal)?, None, None)
        }
        Kind::OffsetImageFilter => image_filters::offset((node.num_or(P::X, 0.), node.num_or(P::Y, 0.)), None, None),
        Kind::MorphologyImageFilter => {
            let r = node
                .get(P::Radius)
                .and_then(Value::radius)
                .ok_or_else(|| node.missing(P::Radius, "a number or a point"))?;
            if node.text(P::Operator) == Some("erode") {
                image_filters::erode((r.x, r.y), None, None)
            } else {
                image_filters::dilate((r.x, r.y), None, None)
            }
        }
        Kind::DropShadowImageFilter => {
            let offset = (node.need(P::Dx)?, node.need(P::Dy)?);
            let (sigma, color) = (node.need(P::Blur)?, node.color().unwrap_or(Color4f::new(0., 0., 0., 1.)));
            let only = node.flag(P::ShadowOnly) == Some(true);
            if node.flag(P::Inner) == Some(true) {
                inner_shadow(only, offset, sigma, color)
            } else if only {
                image_filters::drop_shadow_only(offset, (sigma, sigma), color, None, None, None)
            } else {
                image_filters::drop_shadow(offset, (sigma, sigma), color, None, None, None)
            }
        }
        Kind::RuntimeShaderImageFilter => {
            let Some(Value::Effect(effect)) = node.get(P::Source) else {
                return Err(node.missing(P::Source, "a runtime effect"));
            };
            effect.with(|e| -> Res<_> {
                let mut builder = skia_safe::runtime_effect::RuntimeShaderBuilder::new(e.effect.clone());
                let values = node.get(P::Uniforms);
                for u in e.effect.uniforms() {
                    if let Some(value) = values.and_then(|v| v.field(u.name())) {
                        uniforms.clear();
                        value.flatten(uniforms);
                        set_uniform(&mut builder, u.name(), uniforms)?;
                    }
                }
                Ok(image_filters::runtime_shader(&builder, "", None))
            })?
        }
        _ => None,
    })
}

fn compose_image_filter(outer: DeferredImageFilter, inner: DeferredImageFilter) -> Option<DeferredImageFilter> {
    match (outer, inner) {
        (DeferredImageFilter::Ready(outer), DeferredImageFilter::Ready(inner)) => {
            image_filters::compose(outer, inner).map(DeferredImageFilter::Ready)
        }
        (outer, inner) => Some(DeferredImageFilter::Compose { outer: Box::new(outer), inner: Box::new(inner) }),
    }
}

fn push_image_filters<'a>(
    nodes: impl Iterator<Item = &'a NodeRc>,
    stack: &mut Vec<DeferredImageFilter>,
    shader_stack: &mut Vec<DeferredShader>,
    uniforms: &mut Vec<f32>,
    image_mode: ImageMode,
    handoff: &mut Option<HandoffState>,
) -> Res<()> {
    for node in nodes {
        if handoff.as_ref().is_some_and(|h| h.aborted) {
            return Ok(());
        }
        let node = node.borrow();
        node.subtree_dirty.set(false);
        if node.family() == Family::Shaders {
            let first = shader_stack.len();
            let child_handoff = node.kind != Kind::Shader;
            push_shaders(node.children.iter(), shader_stack, image_mode, child_handoff, handoff)?;
            if handoff.as_ref().is_some_and(|h| h.aborted) {
                shader_stack.truncate(first);
                return Ok(());
            }
            let made = eval_shader(&node, &shader_stack[first..], image_mode, true, handoff)?;
            shader_stack.truncate(first);
            shader_stack.extend(made);
            continue;
        }
        let first = stack.len();
        let first_shader = shader_stack.len();
        push_image_filters(node.children.iter(), stack, shader_stack, uniforms, image_mode, handoff)?;
        if handoff.as_ref().is_some_and(|h| h.aborted) {
            stack.truncate(first);
            shader_stack.truncate(first_shader);
            return Ok(());
        }
        let made = match node.kind {
            Kind::DisplacementMapImageFilter => {
                let map = (shader_stack.len() > first_shader).then(|| shader_stack.pop()).flatten();
                shader_stack.truncate(first_shader);
                let channels = || -> Res<_> {
                    let channel = |key: P| {
                        node.one_of(key, CHANNELS, enums::channel)?.ok_or_else(|| node.missing(key, "r, g, b or a"))
                    };
                    Ok((channel(P::ChannelX)?, channel(P::ChannelY)?))
                };
                let Some(map) = map else {
                    let _ = channels()?;
                    continue;
                };
                match map {
                    DeferredShader::Ready(map) => {
                        let hit = node
                            .cache
                            .borrow()
                            .displacement_map
                            .as_ref()
                            .filter(|(cached_map, _)| rc_addr(cached_map) == rc_addr(&map))
                            .map(|(_, out)| out.clone());
                        match hit {
                            Some(out) => Some(DeferredImageFilter::Ready(out)),
                            None => {
                                let channels = channels()?;
                                let scale = node.need(P::Scale)?;
                                let shader_filter = image_filters::shader(map.clone(), None);
                                let made = image_filters::displacement_map(channels, scale, shader_filter, None, None);
                                if let Some(out) = &made {
                                    node.cache.borrow_mut().displacement_map = Some((map, out.clone()));
                                }
                                made.map(DeferredImageFilter::Ready)
                            }
                        }
                    }
                    deferred => Some(DeferredImageFilter::DisplacementMap {
                        channels: channels()?,
                        scale: node.need(P::Scale)?,
                        map: deferred,
                    }),
                }
            }
            Kind::Blend => {
                let inputs = &stack[first..];
                if inputs.is_empty() {
                    let _ = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                    None
                } else if inputs.iter().any(DeferredImageFilter::is_deferred) {
                    let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                    fold(stack.drain(first..), |outer, inner| {
                        Some(DeferredImageFilter::Blend { mode, outer: Box::new(outer), inner: Box::new(inner) })
                    })
                } else {
                    let ready: Vec<ImageFilter> = inputs
                        .iter()
                        .filter_map(|f| match f {
                            DeferredImageFilter::Ready(f) => Some(f.clone()),
                            _ => None,
                        })
                        .collect();
                    let hit = node
                        .cache
                        .borrow()
                        .blend_image_filter
                        .as_ref()
                        .filter(|(cached_inputs, _)| same_handles(cached_inputs, &ready))
                        .map(|(_, out)| out.clone());
                    if let Some(out) = hit {
                        stack.truncate(first);
                        Some(DeferredImageFilter::Ready(out))
                    } else {
                        let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                        stack.truncate(first);
                        let made =
                            fold(ready.iter().cloned(), |outer, inner| image_filters::blend(mode, outer, inner, None));
                        if let Some(out) = &made {
                            node.cache.borrow_mut().blend_image_filter = Some((ready, out.clone()));
                        }
                        made.map(DeferredImageFilter::Ready)
                    }
                }
            }
            _ if node.children.is_empty() => {
                let hit = node.cache.borrow().image_filter.clone();
                match hit {
                    Some(cached_filter) => cached_filter.map(DeferredImageFilter::Ready),
                    None => {
                        let made = make_image_filter(&node, uniforms)?;
                        node.cache.borrow_mut().image_filter = Some(made.clone());
                        made.map(DeferredImageFilter::Ready)
                    }
                }
            }
            _ => make_image_filter(&node, uniforms)?.map(DeferredImageFilter::Ready),
        };
        stack.push(made.ok_or_else(|| none("image filter", &node))?);
        if node.kind != Kind::Blend && !node.children.is_empty() {
            compose(stack, first, compose_image_filter);
        }
    }
    Ok(())
}

fn mask_filter(node: &Node) -> Res<Option<MaskFilter>> {
    let Some(mask) = node.of(Family::MaskFilters).last() else { return Ok(None) };
    let mask = mask.borrow();
    mask.subtree_dirty.set(false);
    let made = cached(
        &mask.cache,
        |c| &mut c.mask,
        || {
            let style = mask.one_of(P::Style, BLURS, enums::blur_style)?.unwrap_or(skia_safe::BlurStyle::Normal);
            let respect = mask.flag(P::RespectCTM).unwrap_or(true);
            Ok(MaskFilter::blur(style, mask.need(P::Blur)?, respect))
        },
    )?;
    Ok(made.clone())
}

#[derive(Clone)]
struct Level {
    paint: Paint,
    opacity: f32,
    shader: Option<DeferredShader>,
    image_filter: Option<DeferredImageFilter>,
}

impl Level {
    fn ready(paint: Paint, opacity: f32) -> Self {
        Self { paint, opacity, shader: None, image_filter: None }
    }

    fn is_deferred(&self) -> bool {
        self.shader.is_some() || self.image_filter.is_some()
    }

    fn to_deferred_paint(&self) -> DeferredPaint {
        DeferredPaint { base: self.paint.clone(), shader: self.shader.clone(), image_filter: self.image_filter.clone() }
    }
}

fn set_paint(level: &mut Level, node: &Node, standalone: bool) -> Res<()> {
    if !node.has_paint() {
        return Ok(());
    }
    if let Some(Value::Paint(paint)) = node.get(P::Paint) {
        level.paint = paint.with(|p| p.0.clone());
        let alpha = level.paint.alpha_f();
        level.paint.set_alpha_f((alpha * level.opacity).clamp(0., 1.));
        level.shader = None;
        level.image_filter = None;
        return Ok(());
    }
    let paint = &mut level.paint;
    if let Some(opacity) = node.num(P::Opacity) {
        if !standalone {
            level.opacity = (level.opacity * opacity).clamp(0., 1.);
        }
        paint.set_alpha_f((paint.alpha_f() * opacity).clamp(0., 1.));
    }
    if let Some(color) = node.color() {
        paint.set_shader(None).set_color4f(color, None);
        level.shader = None;
        if !standalone {
            paint.set_alpha_f((color.a * level.opacity).clamp(0., 1.));
        }
    }
    if let Some(Value::Blend(None)) = node.get(P::BlendMode) {
        set_plus_darker(paint);
    } else if let Some(mode) = node.blend(P::BlendMode)? {
        paint.set_blend_mode(mode);
    }
    if let Some(width) = node.num(P::StrokeWidth) {
        paint.set_stroke_width(width);
    }
    if let Some(style) = node.one_of(P::Style, &["fill", "stroke"], enums::paint_style)? {
        paint.set_style(style);
    }
    if let Some(join) = node.one_of(P::StrokeJoin, JOINS, enums::join)? {
        paint.set_stroke_join(join);
    }
    if let Some(cap) = node.one_of(P::StrokeCap, CAPS, enums::cap)? {
        paint.set_stroke_cap(cap);
    }
    if let Some(miter) = node.num(P::StrokeMiter) {
        paint.set_stroke_miter(miter);
    }
    if let Some(on) = node.flag(P::AntiAlias) {
        paint.set_anti_alias(on);
    }
    if let Some(on) = node.flag(P::Dither) {
        paint.set_dither(on);
    }
    Ok(())
}

struct EffectMark {
    color_filters: usize,
    image_filters: usize,
    shaders: usize,
    path_effects: usize,
    mask: Option<MaskFilter>,
}

struct Ctx<'a> {
    output: Output<'a>,
    declarations: Vec<DeferredPaint>,
    errors: &'a mut Vec<String>,
    image_mode: ImageMode,
    handoff: Option<HandoffState>,
    reads_target: bool,
    layer_depth: usize,
    has_uncacheable: bool,
    color_filters: Vec<ColorFilter>,
    image_filters: Vec<DeferredImageFilter>,
    shaders: Vec<DeferredShader>,
    path_effects: Vec<PathEffect>,
    sort: Vec<(f32, NodeRc)>,
    uniforms: Vec<f32>,
}

impl Ctx<'_> {
    fn handoff_aborted(&self) -> bool {
        self.handoff.as_ref().is_some_and(|h| h.aborted)
    }

    fn is_segmented(&self) -> bool {
        matches!(self.output, Output::Segmented(_))
    }

    fn save_count(&self) -> usize {
        match &self.output {
            Output::Picture(c) => c.save_count(),
            Output::Segmented(r) => r.save_count(),
        }
    }

    fn save(&mut self) {
        match &mut self.output {
            Output::Picture(c) => {
                c.save();
            }
            Output::Segmented(r) => r.save(),
        }
    }

    fn save_layer(&mut self, paint: Option<&DeferredPaint>, backdrop: Option<DeferredImageFilter>) {
        match &mut self.output {
            Output::Picture(c) => {
                let mut rec = SaveLayerRec::default();
                if let Some(p) = paint {
                    rec = rec.paint(&p.base);
                }
                if let Some(DeferredImageFilter::Ready(b)) = &backdrop {
                    rec = rec.backdrop(b);
                }
                c.save_layer(&rec);
            }
            Output::Segmented(r) => r.save_layer(paint.cloned(), backdrop),
        }
    }

    fn restore(&mut self) {
        match &mut self.output {
            Output::Picture(c) => {
                c.restore();
            }
            Output::Segmented(r) => r.restore(),
        }
    }

    fn restore_to_count(&mut self, count: usize) {
        match &mut self.output {
            Output::Picture(c) => {
                c.restore_to_count(count);
            }
            Output::Segmented(r) => r.restore_to_count(count),
        }
    }

    fn concat(&mut self, m: &Matrix) {
        match &mut self.output {
            Output::Picture(c) => {
                c.concat(m);
            }
            Output::Segmented(r) => r.push(FrameOp::Concat(*m)),
        }
    }

    fn clip_rect(&mut self, r: Rect, op: ClipOp, aa: bool) {
        match &mut self.output {
            Output::Picture(c) => {
                c.clip_rect(r, op, aa);
            }
            Output::Segmented(rec) => rec.push(FrameOp::ClipRect(r, op, aa)),
        }
    }

    fn clip_rrect(&mut self, r: RRect, op: ClipOp, aa: bool) {
        match &mut self.output {
            Output::Picture(c) => {
                c.clip_rrect(r, op, aa);
            }
            Output::Segmented(rec) => rec.push(FrameOp::ClipRRect(r, op, aa)),
        }
    }

    fn clip_path(&mut self, p: &skia_safe::Path, op: ClipOp, aa: bool) {
        match &mut self.output {
            Output::Picture(c) => {
                c.clip_path(p, op, aa);
            }
            Output::Segmented(rec) => rec.push(FrameOp::ClipPath(p.serialize(), op, aa)),
        }
    }

    fn draw_picture(&mut self, pic: &Picture) {
        match &mut self.output {
            Output::Picture(c) => done(c.draw_picture(pic, None, None)),
            Output::Segmented(rec) => rec.push(FrameOp::Picture(pic.clone())),
        }
    }

    fn try_handoff(&mut self, image: &skia_safe::Image) -> Option<usize> {
        if self.image_mode != ImageMode::Handoff || !crate::interop::is_on_active_gpu(image) {
            return None;
        }
        self.handoff.as_mut()?.try_handoff(image)
    }

    fn collect_effects(&mut self, node: &Node) -> Res<EffectMark> {
        let mut mark = EffectMark {
            color_filters: self.color_filters.len(),
            image_filters: self.image_filters.len(),
            shaders: self.shaders.len(),
            path_effects: self.path_effects.len(),
            mask: None,
        };
        if node.has(Family::ColorFilters) {
            push_color_filters(node.of(Family::ColorFilters), &mut self.color_filters)?;
        }
        if node.has(Family::ImageFilters) {
            push_image_filters(
                node.of(Family::ImageFilters),
                &mut self.image_filters,
                &mut self.shaders,
                &mut self.uniforms,
                self.image_mode,
                &mut self.handoff,
            )?;
            if self.handoff_aborted() {
                return Ok(mark);
            }
        }
        if node.has(Family::MaskFilters) {
            mark.mask = mask_filter(node)?;
        }
        if node.has(Family::Shaders) {
            push_shaders(node.of(Family::Shaders), &mut self.shaders, self.image_mode, true, &mut self.handoff)?;
            if self.handoff_aborted() {
                return Ok(mark);
            }
        }
        if node.has(Family::PathEffects) {
            push_path_effects(node.of(Family::PathEffects), &mut self.path_effects)?;
        }
        Ok(mark)
    }

    fn apply_effects(&mut self, mark: EffectMark, level: &mut Level) {
        if let Some(mask) = mark.mask {
            level.paint.set_mask_filter(mask);
        }
        if let Some(f) = fold(self.color_filters.drain(mark.color_filters..), color_filters::compose) {
            level.paint.set_color_filter(f);
        }
        if let Some(shader) = self.shaders.drain(mark.shaders..).next_back() {
            match shader {
                DeferredShader::Ready(s) => {
                    level.paint.set_shader(s);
                    level.shader = None;
                }
                deferred => {
                    level.paint.set_shader(None);
                    level.shader = Some(deferred);
                }
            }
        }
        if let Some(f) = fold(self.image_filters.drain(mark.image_filters..), compose_image_filter) {
            match f {
                DeferredImageFilter::Ready(f) => {
                    level.paint.set_image_filter(f);
                    level.image_filter = None;
                }
                deferred => {
                    level.paint.set_image_filter(None);
                    level.image_filter = Some(deferred);
                }
            }
        }
        if let Some(e) =
            fold(self.path_effects.drain(mark.path_effects..), |outer, inner| Some(PathEffect::compose(outer, inner)))
        {
            level.paint.set_path_effect(e);
        }
    }

    fn children<'n>(&mut self, nodes: impl Iterator<Item = &'n NodeRc> + Clone, level: &Level) {
        if self.handoff_aborted() {
            return;
        }
        let z = |n: &NodeRc| n.borrow().z_index;
        if nodes.clone().all(|n| z(n) == 0.0) {
            for node in nodes {
                self.child(node, level);
                if self.handoff_aborted() {
                    return;
                }
            }
            return;
        }
        let first = self.sort.len();
        self.sort.extend(nodes.map(|n| (z(n), n.clone())));
        self.sort[first..].sort_by(|a, b| a.0.total_cmp(&b.0));
        let end = self.sort.len();
        for i in first..end {
            let node = self.sort[i].1.clone();
            self.child(&node, level);
            if self.handoff_aborted() {
                break;
            }
        }
        self.sort.truncate(first);
    }

    fn child(&mut self, node: &NodeRc, level: &Level) {
        if self.handoff_aborted() {
            return;
        }
        let saves = self.save_count();
        let depth = self.layer_depth;
        let color_filters = self.color_filters.len();
        let image_filters = self.image_filters.len();
        let shaders = self.shaders.len();
        let path_effects = self.path_effects.len();
        let sort = self.sort.len();
        let res = self.node(node, level);
        self.color_filters.truncate(color_filters);
        self.image_filters.truncate(image_filters);
        self.shaders.truncate(shaders);
        self.path_effects.truncate(path_effects);
        self.sort.truncate(sort);
        self.uniforms.clear();
        self.layer_depth = depth;
        if self.handoff_aborted() {
            self.restore_to_count(saves);
            return;
        }
        if let Err(e) = res {
            self.restore_to_count(saves);
            self.errors.push(e);
        }
    }

    fn node(&mut self, node_rc: &NodeRc, parent: &Level) -> Res<()> {
        let node = node_rc.borrow();
        let was_dirty = node.subtree_dirty.replace(false);
        if matches!(node.kind, Kind::BackdropFilter | Kind::Skottie) {
            self.has_uncacheable = true;
        }
        let is_group = matches!(node.kind, Kind::Group | Kind::Layer);
        if is_group && was_dirty {
            node.clean_frames.set(0);
            node.cache.borrow_mut().drop_subtree_picture();
        } else if is_group
            && !parent.is_deferred()
            && self.declarations.is_empty()
            && !node.has(Family::Paints)
            && !node.cache.borrow().subtree_skip
        {
            enum Lookup {
                Hit(Picture, bool, u64, usize),
                Stale,
                Empty,
            }
            let lookup = {
                let cache = node.cache.borrow();
                match cache.subtree_picture.as_ref() {
                    Some(cached)
                        if cached.key.matches(self.image_mode, parent) && cached.deps.iter().all(SubtreeDep::valid) =>
                    {
                        Lookup::Hit(cached.picture.clone(), cached.reads_target, cached.lru_seq, cached.approx_bytes)
                    }
                    Some(_) => Lookup::Stale,
                    None => Lookup::Empty,
                }
            };
            match lookup {
                Lookup::Hit(pic, reads_target, old_seq, bytes) => {
                    let new_seq = lru_touch(old_seq, Rc::downgrade(node_rc), bytes);
                    if let Ok(mut cache) = node.cache.try_borrow_mut()
                        && let Some(cached) = cache.subtree_picture.as_mut()
                        && cached.lru_seq == old_seq
                    {
                        cached.lru_seq = new_seq;
                    }
                    #[cfg(test)]
                    SUBTREE_LRU.with(|lru| lru.borrow_mut().hits += 1);
                    if self.layer_depth == 0 {
                        self.reads_target |= reads_target;
                    }
                    self.draw_picture(&pic);
                    return Ok(());
                }
                Lookup::Stale => {
                    #[cfg(test)]
                    SUBTREE_LRU.with(|lru| lru.borrow_mut().misses += 1);
                    node.cache.borrow_mut().drop_subtree_picture();
                    node.clean_frames.set(0);
                }
                Lookup::Empty => {
                    let clean = node.clean_frames.get().saturating_add(1);
                    node.clean_frames.set(clean);
                    if clean >= SUBTREE_CACHE_CLEAN_FRAMES {
                        return self.record_subtree(node_rc, &node, parent);
                    }
                }
            }
        }
        self.node_body(&node, parent)
    }

    fn record_subtree(&mut self, node_rc: &NodeRc, node: &Node, parent: &Level) -> Res<()> {
        if !subtree_drawing_at_least(node, SUBTREE_CACHE_MIN_OPS) {
            node.cache.borrow_mut().subtree_skip = true;
            return self.node_body(node, parent);
        }
        #[cfg(test)]
        SUBTREE_LRU.with(|lru| lru.borrow_mut().misses += 1);
        let was_segmented = self.is_segmented();
        let mut sub_errors = Vec::new();
        let mut sub_reads_target = false;
        let mut sub_has_uncacheable = false;
        let mut sub_declarations = Vec::new();
        let mut body_err = None;
        let mut parent_handoff = self.handoff.take();
        let prev_abort_on_hit = parent_handoff.as_ref().map(|h| h.abort_on_hit);
        if was_segmented && let Some(h) = parent_handoff.as_mut() {
            h.abort_on_hit = true;
        }
        let picture = record(crate::canvas::EVERYTHING, |canvas| {
            let mut sub_ctx = Ctx {
                output: Output::Picture(canvas),
                declarations: Vec::new(),
                errors: &mut sub_errors,
                image_mode: self.image_mode,
                handoff: parent_handoff.take(),
                reads_target: false,
                layer_depth: 0,
                has_uncacheable: false,
                color_filters: Vec::new(),
                image_filters: Vec::new(),
                shaders: Vec::new(),
                path_effects: Vec::new(),
                sort: Vec::new(),
                uniforms: Vec::new(),
            };
            if let Err(e) = sub_ctx.node_body(node, parent) {
                body_err = Some(e);
            }
            sub_reads_target = sub_ctx.reads_target;
            sub_has_uncacheable = sub_ctx.has_uncacheable;
            sub_declarations = sub_ctx.declarations;
            parent_handoff = sub_ctx.handoff;
            Ok(())
        })?;
        let aborted = parent_handoff.as_ref().is_some_and(|h| h.aborted);
        if let (Some(h), Some(prev)) = (parent_handoff.as_mut(), prev_abort_on_hit) {
            h.abort_on_hit = prev;
        }
        if was_segmented && aborted {
            if let Some(h) = parent_handoff.as_mut() {
                h.aborted = false;
            }
            self.handoff = parent_handoff;
            node.cache.borrow_mut().subtree_skip = true;
            return self.node_body(node, parent);
        }
        self.handoff = parent_handoff;
        if aborted {
            return Ok(());
        }
        self.has_uncacheable |= sub_has_uncacheable;
        if let Some(e) = body_err {
            self.errors.extend(sub_errors);
            return Err(e);
        }
        if self.layer_depth == 0 {
            self.reads_target |= sub_reads_target;
        }
        self.errors.extend(sub_errors.iter().cloned());
        if !sub_declarations.is_empty() {
            self.declarations.extend(sub_declarations);
            node.cache.borrow_mut().subtree_skip = true;
            self.draw_picture(&picture);
            return Ok(());
        }
        self.draw_picture(&picture);
        if !sub_errors.is_empty() {
            return Ok(());
        }
        if sub_has_uncacheable || picture.approximate_op_count_nested(true) < SUBTREE_CACHE_MIN_OPS {
            node.cache.borrow_mut().subtree_skip = true;
            return Ok(());
        }
        let approx_bytes = picture.approximate_bytes_used();
        let Some(lru_seq) = lru_register(Rc::downgrade(node_rc), approx_bytes) else {
            node.cache.borrow_mut().subtree_skip = true;
            return Ok(());
        };
        let mut deps = Vec::new();
        let mut seen = HashSet::new();
        collect_subtree_deps(node_rc, &mut seen, &mut deps);
        node.cache.borrow_mut().subtree_picture = Some(SubtreePicture {
            picture,
            reads_target: sub_reads_target,
            key: SubtreeCacheKey::new(self.image_mode, parent),
            deps,
            approx_bytes,
            lru_seq,
        });
        Ok(())
    }

    fn node_body(&mut self, node: &Node, parent: &Level) -> Res<()> {
        let mut own = None;
        let has_effects = node.families & EFFECTS != 0;
        if has_effects || node.has_paint() {
            let mut level = parent.clone();
            set_paint(&mut level, node, false)?;
            let mark = self.collect_effects(node)?;
            if self.handoff_aborted() {
                return Ok(());
            }
            if node.kind == Kind::BackdropFilter {
                self.backdrop(mark);
            } else {
                self.apply_effects(mark, &mut level);
                own = Some(level);
            }
        }
        let level = own.as_ref().unwrap_or(parent);
        for paint in node.of(Family::Paints) {
            let paint = paint.borrow();
            paint.subtree_dirty.set(false);
            let mut declared = Level::ready(new_paint(), level.opacity);
            set_paint(&mut declared, &paint, true)?;
            let mark = self.collect_effects(&paint)?;
            if self.handoff_aborted() {
                return Ok(());
            }
            self.apply_effects(mark, &mut declared);
            self.declarations.push(declared.to_deferred_paint());
        }
        let saves = self.save_count();
        let depth = self.layer_depth;
        if node.kind == Kind::Layer {
            let paint = self.declarations.pop();
            if self.layer_depth == 0 {
                self.reads_target |= paint.as_ref().is_some_and(|p| reads_target(&p.base));
            }
            self.save_layer(paint.as_ref(), None);
            self.layer_depth += 1;
        }
        self.ctm(node)?;
        self.drawing(node, level)?;
        if !self.handoff_aborted() {
            self.children(node.drawing.iter(), level);
        }
        self.restore_to_count(saves);
        self.layer_depth = depth;
        Ok(())
    }

    fn backdrop(&mut self, mark: EffectMark) {
        let filter = self.image_filters.drain(mark.image_filters..).next_back().or_else(|| {
            let cf = self.color_filters.drain(mark.color_filters..).next_back()?;
            image_filters::color_filter(cf, None, None).map(DeferredImageFilter::Ready)
        });
        self.color_filters.truncate(mark.color_filters);
        self.shaders.truncate(mark.shaders);
        self.path_effects.truncate(mark.path_effects);
        if let Some(filter) = filter {
            if self.layer_depth == 0 {
                self.reads_target = true;
            }
            self.save_layer(None, Some(filter));
            self.restore();
        }
    }

    fn ctm(&mut self, node: &Node) -> Res<()> {
        let matrix = node.matrix()?;
        let clip = node.get(P::Clip).filter(|c| !matches!(c, Value::Bool(_)));
        let layer = match node.get(P::Layer) {
            Some(Value::Paint(p)) => Some(Some(DeferredPaint::ready(p.with(|p| p.0.clone())))),
            Some(Value::Bool(true)) => Some(None),
            _ => None,
        };
        match &layer {
            Some(paint) => {
                if self.layer_depth == 0 {
                    self.reads_target |= paint.as_ref().is_some_and(|p| reads_target(&p.base));
                }
                self.save_layer(paint.as_ref(), None);
                self.layer_depth += 1;
            }
            None if matrix.is_some() || clip.is_some() => {
                self.save();
            }
            None => {}
        }
        if let Some(m) = matrix {
            self.concat(&m);
        }
        if let Some(clip) = clip {
            let op = if node.flag(P::InvertClip) == Some(true) { ClipOp::Difference } else { ClipOp::Intersect };
            let wrong = || node.missing(P::Clip, "a path, a rectangle or a rounded rectangle");
            if let Some(path) = clip.path() {
                self.clip_path(&path, op, true);
            } else if clip.is_rrect() {
                self.clip_rrect(clip.rrect().ok_or_else(wrong)?, op, true);
            } else {
                self.clip_rect(clip.rect().ok_or_else(wrong)?, op, true);
            }
        }
        Ok(())
    }

    fn drawing(&mut self, node: &Node, level: &Level) -> Res<()> {
        if matches!(node.kind, Kind::Group | Kind::Layer | Kind::BoxShadow | Kind::BackdropFilter) {
            return Ok(());
        }
        let declarations = std::mem::take(&mut self.declarations);
        if self.layer_depth == 0 {
            self.reads_target |= match node.kind {
                Kind::Picture | Kind::Skottie | Kind::ImageSVG => true,
                Kind::Paragraph => match node.get(P::Paragraph) {
                    Some(Value::Paragraph(p)) => p.with(SkParagraph::reads_target),
                    _ => false,
                },
                _ => false,
            } || reads_target(&level.paint)
                || declarations.iter().any(|p| reads_target(&p.base));
        }
        let primary = level.to_deferred_paint();
        self.draw(node, &primary)?;
        if self.handoff_aborted() {
            return Ok(());
        }
        for paint in &declarations {
            self.draw(node, paint)?;
            if self.handoff_aborted() {
                return Ok(());
            }
        }
        Ok(())
    }

    fn draw(&mut self, node: &Node, paint: &DeferredPaint) -> Res<()> {
        if matches!(node.kind, Kind::Image | Kind::Atlas) {
            return self.draw_image_or_atlas(node, paint);
        }
        if paint.is_deferred() && !matches!(node.kind, Kind::Picture | Kind::Skottie | Kind::Paragraph | Kind::ImageSVG)
        {
            let shape = self.build_deferred_shape(node, &paint.base)?;
            if let Output::Segmented(rec) = &mut self.output {
                rec.push(FrameOp::Shape { shape, paint: paint.clone() });
            }
            return Ok(());
        }
        let share_gpu = self.image_mode == ImageMode::SameContext;
        match &mut self.output {
            Output::Picture(canvas) => draw_on_canvas(canvas, node, &paint.base, share_gpu),
            Output::Segmented(rec) => draw_on_canvas(rec.canvas(), node, &paint.base, share_gpu),
        }
    }

    fn draw_image_or_atlas(&mut self, node: &Node, paint: &DeferredPaint) -> Res<()> {
        let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(()) };
        let raw_image = image.with(|i| i.0.clone());
        let handed_off = self.try_handoff(&raw_image);
        if self.handoff_aborted() {
            return Ok(());
        }
        let source = match handed_off {
            Some(index) => Some(ImageSource::Handoff(index)),
            None if paint.is_deferred() => {
                Some(ImageSource::Ready(drawable_cached(node, image, self.image_mode == ImageMode::SameContext)))
            }
            None => None,
        };
        if let Some(source) = source {
            if let Output::Segmented(rec) = &mut self.output {
                match node.kind {
                    Kind::Image => {
                        let bounds = Rect::from_iwh(raw_image.width(), raw_image.height());
                        let (src, dst) = fit_rects(node.text(P::Fit).unwrap_or("contain"), bounds, node.rect()?)?;
                        rec.push(FrameOp::Image { source, src, dst, sampling: node.sampling()?, paint: paint.clone() });
                    }
                    Kind::Atlas => {
                        let (sprites, transforms, colors, mode, sampling) = atlas_args(node)?;
                        rec.push(FrameOp::Atlas {
                            source,
                            sprites,
                            transforms,
                            colors,
                            mode,
                            sampling,
                            paint: paint.clone(),
                        });
                    }
                    _ => unreachable!(),
                }
            }
            return Ok(());
        }
        let share_gpu = self.image_mode == ImageMode::SameContext;
        match &mut self.output {
            Output::Picture(canvas) => draw_on_canvas(canvas, node, &paint.base, share_gpu),
            Output::Segmented(rec) => draw_on_canvas(rec.canvas(), node, &paint.base, share_gpu),
        }
    }

    fn build_deferred_shape(&self, node: &Node, paint: &Paint) -> Res<DeferredShape> {
        Ok(match node.kind {
            Kind::Fill => DeferredShape::Fill,
            Kind::Circle => {
                let c = match (node.num(P::Cx), node.num(P::Cy)) {
                    (None, None) => node.get(P::C).and_then(Value::point).unwrap_or_default(),
                    (x, y) => Point::new(x.unwrap_or(0.), y.unwrap_or(0.)),
                };
                DeferredShape::Circle(c, node.need(P::R)?)
            }
            Kind::Rect => DeferredShape::Rect(node.rect()?),
            Kind::RRect => DeferredShape::RRect(node.rrect()?),
            Kind::Oval => DeferredShape::Oval(node.rect()?),
            Kind::Line => DeferredShape::Line(node.point(P::P1)?, node.point(P::P2)?),
            Kind::Points => {
                let pts = points_of(node, P::Points)?.ok_or_else(|| node.missing(P::Points, "a list of points"))?;
                let mode = node
                    .one_of(P::Mode, &["points", "lines", "polygon"], enums::point_mode)?
                    .unwrap_or(skia_safe::canvas::PointMode::Points);
                DeferredShape::Points(mode, pts.into_owned())
            }
            Kind::Path => DeferredShape::Path(resolved_path(node)?.serialize()),
            Kind::DiffRect => {
                let rrect = |key: P| {
                    node.get(key).and_then(Value::rrect).ok_or_else(|| node.missing(key, "a rounded rectangle"))
                };
                DeferredShape::DiffRect(rrect(P::Outer)?, rrect(P::Inner)?)
            }
            Kind::Text => {
                let Some(Value::Font(font)) = node.get(P::Font) else {
                    return Ok(DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()));
                };
                let at = Point::new(node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
                let mut cache = node.cache.borrow_mut();
                let fresh = font.with(|f| cache.text_blob.as_ref().is_some_and(|c| c.font == f.0));
                if !fresh {
                    let text: Cow<'_, str> = match node.get(P::Text) {
                        Some(Value::Number(n)) => Cow::Owned(n.to_string()),
                        v => Cow::Borrowed(v.and_then(Value::text).ok_or_else(|| node.missing(P::Text, "a string"))?),
                    };
                    let (snapshot, blob) = font.with(|f| (f.0.clone(), TextBlob::from_str(&text, &f.0)));
                    cache.text_blob = Some(CachedTextBlob { font: snapshot, path_gen: None, blob });
                }
                match cache.text_blob.as_ref().and_then(|c| c.blob.as_ref()) {
                    Some(blob) => DeferredShape::TextBlob(blob.clone(), at),
                    None => DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()),
                }
            }
            Kind::TextPath => {
                let Some(Value::Font(font)) = node.get(P::Font) else {
                    return Ok(DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()));
                };
                let current_gen = path_gen(node);
                let mut cache = node.cache.borrow_mut();
                let fresh = current_gen.is_some()
                    && font
                        .with(|f| cache.text_blob.as_ref().is_some_and(|c| c.font == f.0 && c.path_gen == current_gen));
                if !fresh {
                    let text = node.text(P::Text).ok_or_else(|| node.missing(P::Text, "a string"))?;
                    let path = node.path()?;
                    let source_gen = current_gen.unwrap_or_else(|| path.generation_id());
                    let offset = node.num_or(P::InitialOffset, 0.);
                    let (snapshot, blob) = font.with(|f| (f.0.clone(), text_on_path(text, &path, &f.0, offset)));
                    cache.text_blob = Some(CachedTextBlob { font: snapshot, path_gen: Some(source_gen), blob });
                }
                match cache.text_blob.as_ref().and_then(|c| c.blob.as_ref()) {
                    Some(blob) => DeferredShape::TextBlob(blob.clone(), Point::new(0., 0.)),
                    None => DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()),
                }
            }
            Kind::TextBlob => {
                let Some(Value::Blob(blob)) = node.get(P::Blob) else {
                    return Err(node.missing(P::Blob, "a text blob"));
                };
                let at = Point::new(node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
                DeferredShape::TextBlob(blob.with(|b| b.0.clone()), at)
            }
            Kind::Glyphs => {
                let Some(Value::Font(font)) = node.get(P::Font) else {
                    return Ok(DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()));
                };
                let glyphs = match node.get(P::Glyphs) {
                    Some(Value::List(l)) => &l[..],
                    Some(Value::Floats(f)) if f.is_empty() => &[],
                    _ => return Err(node.missing(P::Glyphs, "a list of glyphs")),
                };
                let parsed = cached(
                    &node.cache,
                    |c| &mut c.glyphs,
                    || {
                        let ids: Vec<u16> = glyphs.iter().filter_map(|g| g.num_field("id")).map(|g| g as u16).collect();
                        let at: Vec<Point> = glyphs.iter().filter_map(|g| g.field("pos")?.point()).collect();
                        if ids.len() != glyphs.len() || at.len() != glyphs.len() {
                            return Err(node.missing(P::Glyphs, "a list of { id, pos }"));
                        }
                        Ok((ids, at))
                    },
                )?;
                let origin = Point::new(node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
                DeferredShape::Glyphs {
                    ids: parsed.0.clone(),
                    positions: parsed.1.clone(),
                    origin,
                    font: font.with(|f| f.0.clone()),
                }
            }
            Kind::Vertices => {
                let mesh = cached(
                    &node.cache,
                    |c| &mut c.vertices,
                    || {
                        let positions = points_of(node, P::Vertices)?
                            .ok_or_else(|| node.missing(P::Vertices, "a list of points"))?;
                        let textures = points_of(node, P::Textures)?;
                        let colors = node.colors()?;
                        let indices = node.floats(P::Indices)?;
                        let mode = node
                            .one_of(P::Mode, &["triangles", "trianglesStrip", "triangleFan"], enums::vertex_mode)?
                            .unwrap_or(skia_safe::vertices::VertexMode::Triangles);
                        vertices(mode, &positions, textures.as_deref(), colors, indices)
                    },
                )?;
                let has_colors = matches!(node.get(P::Colors), Some(Value::Colors(_)));
                let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(has_colors));
                DeferredShape::Vertices((*mesh).clone(), blend)
            }
            Kind::Patch => {
                let parsed = cached(
                    &node.cache,
                    |c| &mut c.patch,
                    || {
                        let Some(Value::List(corners)) = node.get(P::Patch) else {
                            return Err(node.missing(P::Patch, "4 bezier handles"));
                        };
                        let at = |i: usize, key: &str| {
                            corners
                                .get(i)
                                .and_then(|c| c.field(key)?.point())
                                .ok_or_else(|| node.missing(P::Patch, "4 bezier handles"))
                        };
                        let cubics = [
                            at(0, "pos")?,
                            at(0, "c2")?,
                            at(1, "c1")?,
                            at(1, "pos")?,
                            at(1, "c2")?,
                            at(2, "c1")?,
                            at(2, "pos")?,
                            at(2, "c2")?,
                            at(3, "c1")?,
                            at(3, "pos")?,
                            at(3, "c2")?,
                            at(0, "c1")?,
                        ];
                        let colors = node.colors()?.map(four_colors).transpose()?;
                        let texture: Option<[Point; 4]> = node
                            .get(P::Texture)
                            .map(|t| t.points().and_then(|p| <[Point; 4]>::try_from(&*p).ok()))
                            .map(|t| t.ok_or_else(|| node.missing(P::Texture, "4 points")))
                            .transpose()?;
                        Ok((cubics, colors, texture))
                    },
                )?;
                let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(parsed.1.is_some()));
                DeferredShape::Patch { cubics: parsed.0, colors: parsed.1, textures: parsed.2, mode: blend }
            }
            Kind::Box => {
                let (shape, shadows) = box_args(node, paint)?;
                DeferredShape::Box { shape, shadows }
            }
            _ => DeferredShape::Points(skia_safe::canvas::PointMode::Points, Vec::new()),
        })
    }
}

type AtlasArgs = (Vec<Rect>, Vec<RSXform>, Option<Vec<skia_safe::Color>>, Option<BlendMode>, SamplingOptions);

fn atlas_args(node: &Node) -> Res<AtlasArgs> {
    let list = |key: P| match node.get(key) {
        Some(Value::List(l)) => Ok(&l[..]),
        Some(Value::Floats(f)) if f.is_empty() => Ok(&[][..]),
        _ => Err(node.missing(key, "a list")),
    };
    let mut cache = node.cache.borrow_mut();
    if cache.atlas.is_none() {
        let sprites: Option<Vec<Rect>> = list(P::Sprites)?.iter().map(Value::rect).collect();
        let transforms: Option<Vec<RSXform>> = list(P::Transforms)?
            .iter()
            .map(|t| {
                let at = (t.num_field("tx")?, t.num_field("ty")?);
                Some(RSXform::new(t.num_field("scos")?, t.num_field("ssin")?, at))
            })
            .collect();
        let sprites = sprites.ok_or_else(|| node.missing(P::Sprites, "a list of rectangles"))?;
        let transforms = transforms.ok_or_else(|| node.missing(P::Transforms, "a list of RSXforms"))?;
        cache.atlas = Some((sprites, transforms));
    }
    if cache.atlas_colors.is_none() {
        cache.atlas_colors = Some(node.colors()?.map(|c| c.iter().map(|c| c.to_color()).collect()));
    }
    let (Some((sprites, transforms)), Some(colors)) = (&cache.atlas, &cache.atlas_colors) else {
        return Err("a cache lost its value".to_string());
    };
    Ok((
        sprites.clone(),
        transforms.clone(),
        colors.as_deref().map(<[skia_safe::Color]>::to_vec),
        node.blend(P::ColorBlendMode)?,
        node.sampling()?,
    ))
}

fn box_args(node: &Node, paint: &Paint) -> Res<(RRect, Vec<DeferredBoxShadow>)> {
    let shape = node
        .get(P::Box)
        .and_then(Value::rrect)
        .ok_or_else(|| node.missing(P::Box, "a rectangle or a rounded rectangle"))?;
    let grown = |by: (f32, f32), at: (f32, f32)| {
        let r = shape.rect();
        let radii = shape.simple_radii();
        let rect =
            Rect::from_xywh(r.left - by.0 + at.0, r.top - by.1 + at.1, r.width() + 2. * by.0, r.height() + 2. * by.1);
        RRect::new_rect_xy(rect, radii.x + by.0, radii.y + by.1)
    };
    let mut shadows = Vec::new();
    for shadow in node.children.iter().filter(|c| c.borrow().kind == Kind::BoxShadow) {
        let s = shadow.borrow();
        s.subtree_dirty.set(false);
        let color = s.color().unwrap_or(Color4f::new(0., 0., 0., 1.));
        let mut p = new_paint();
        p.set_color4f(Color4f { a: color.a * paint.alpha_f(), ..color }, None);
        let blur = cached(
            &s.cache,
            |c| &mut c.mask,
            || Ok(MaskFilter::blur(skia_safe::BlurStyle::Normal, s.need(P::Blur)?, true)),
        )?;
        p.set_mask_filter(blur.clone());
        let (spread, at) = (s.num_or(P::Spread, 0.), (s.num_or(P::Dx, 0.), s.num_or(P::Dy, 0.)));
        if s.flag(P::Inner) == Some(true) {
            let outer = grown((10. + at.0.abs(), 10. + at.1.abs()), (0., 0.));
            shadows.push(DeferredBoxShadow::Inner { outer, inner: grown((-spread, -spread), at), paint: p });
        } else {
            shadows.push(DeferredBoxShadow::Outer { rrect: grown((spread, spread), at), paint: p });
        }
    }
    Ok((shape, shadows))
}

fn resolved_path(node: &Node) -> Res<skia_safe::Path> {
    let (start, end) = (node.num_or(P::Start, 0.).clamp(0., 1.), node.num_or(P::End, 1.).clamp(0., 1.));
    let unmodified = start == 0. && end == 1. && node.get(P::FillType).is_none() && node.get(P::Stroke).is_none();
    if unmodified {
        return match node.get(P::Path) {
            Some(Value::Svg(p)) => Ok(p.as_ref().clone()),
            Some(Value::Path(p)) => Ok(p.with(|p| p.0.clone())),
            _ => Err(node.missing(P::Path, "a path or an SVG path string")),
        };
    }
    let source_gen = path_gen(node).ok_or_else(|| node.missing(P::Path, "a path or an SVG path string"))?;
    let mut cache = node.cache.borrow_mut();
    if cache.path.as_ref().is_none_or(|(cached_gen, _)| *cached_gen != source_gen) {
        let made = path_made(node)?;
        cache.path = Some((source_gen, made));
    }
    Ok(cache.path.as_ref().expect("cached path").1.clone())
}

fn points_of<'n>(node: &'n Node, key: P) -> Res<Option<Cow<'n, [Point]>>> {
    node.get(key).map(|v| v.points().ok_or_else(|| node.missing(key, "a list of points"))).transpose()
}

fn draw_on_canvas(canvas: &Canvas, node: &Node, paint: &Paint, share_gpu: bool) -> Res<()> {
    match node.kind {
        Kind::Fill => done(canvas.draw_paint(paint)),
        Kind::Circle => {
            let c = match (node.num(P::Cx), node.num(P::Cy)) {
                (None, None) => node.get(P::C).and_then(Value::point).unwrap_or_default(),
                (x, y) => Point::new(x.unwrap_or(0.), y.unwrap_or(0.)),
            };
            canvas.draw_circle(c, node.need(P::R)?, paint);
        }
        Kind::Rect => done(canvas.draw_rect(node.rect()?, paint)),
        Kind::RRect => done(canvas.draw_rrect(node.rrect()?, paint)),
        Kind::Oval => done(canvas.draw_oval(node.rect()?, paint)),
        Kind::Line => done(canvas.draw_line(node.point(P::P1)?, node.point(P::P2)?, paint)),
        Kind::Points => {
            let pts = points_of(node, P::Points)?.ok_or_else(|| node.missing(P::Points, "a list of points"))?;
            let mode = node
                .one_of(P::Mode, &["points", "lines", "polygon"], enums::point_mode)?
                .unwrap_or(skia_safe::canvas::PointMode::Points);
            canvas.draw_points(mode, &pts, paint);
        }
        Kind::Path => draw_path(canvas, node, paint)?,
        Kind::DiffRect => {
            let rrect =
                |key: P| node.get(key).and_then(Value::rrect).ok_or_else(|| node.missing(key, "a rounded rectangle"));
            canvas.draw_drrect(rrect(P::Outer)?, rrect(P::Inner)?, paint);
        }
        Kind::Image => {
            let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(()) };
            let image = drawable_cached(node, image, share_gpu);
            let bounds = Rect::from_iwh(image.width(), image.height());
            let (src, dst) = fit_rects(node.text(P::Fit).unwrap_or("contain"), bounds, node.rect()?)?;
            let src = Some((&src, SrcRectConstraint::Strict));
            canvas.draw_image_rect_with_sampling_options(&image, src, dst, node.sampling()?, paint);
        }
        Kind::Text => {
            let Some(Value::Font(font)) = node.get(P::Font) else { return Ok(()) };
            let at = (node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
            let mut cache = node.cache.borrow_mut();
            let fresh = font.with(|f| cache.text_blob.as_ref().is_some_and(|c| c.font == f.0));
            if !fresh {
                let text: Cow<'_, str> = match node.get(P::Text) {
                    Some(Value::Number(n)) => Cow::Owned(n.to_string()),
                    v => Cow::Borrowed(v.and_then(Value::text).ok_or_else(|| node.missing(P::Text, "a string"))?),
                };
                let (snapshot, blob) = font.with(|f| (f.0.clone(), TextBlob::from_str(&text, &f.0)));
                cache.text_blob = Some(CachedTextBlob { font: snapshot, path_gen: None, blob });
            }
            if let Some(blob) = cache.text_blob.as_ref().and_then(|c| c.blob.as_ref()) {
                canvas.draw_text_blob(blob, at, paint);
            }
        }
        Kind::TextPath => {
            let Some(Value::Font(font)) = node.get(P::Font) else { return Ok(()) };
            let current_gen = path_gen(node);
            let mut cache = node.cache.borrow_mut();
            let fresh = current_gen.is_some()
                && font.with(|f| cache.text_blob.as_ref().is_some_and(|c| c.font == f.0 && c.path_gen == current_gen));
            if !fresh {
                let text = node.text(P::Text).ok_or_else(|| node.missing(P::Text, "a string"))?;
                let path = node.path()?;
                let source_gen = current_gen.unwrap_or_else(|| path.generation_id());
                let offset = node.num_or(P::InitialOffset, 0.);
                let (snapshot, blob) = font.with(|f| (f.0.clone(), text_on_path(text, &path, &f.0, offset)));
                cache.text_blob = Some(CachedTextBlob { font: snapshot, path_gen: Some(source_gen), blob });
            }
            if let Some(blob) = cache.text_blob.as_ref().and_then(|c| c.blob.as_ref()) {
                canvas.draw_text_blob(blob, (0., 0.), paint);
            }
        }
        Kind::TextBlob => {
            let Some(Value::Blob(blob)) = node.get(P::Blob) else {
                return Err(node.missing(P::Blob, "a text blob"));
            };
            let at = (node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
            blob.with(|b| done(canvas.draw_text_blob(&b.0, at, paint)));
        }
        Kind::Glyphs => {
            let Some(Value::Font(font)) = node.get(P::Font) else { return Ok(()) };
            let glyphs = match node.get(P::Glyphs) {
                Some(Value::List(l)) => &l[..],
                Some(Value::Floats(f)) if f.is_empty() => &[],
                _ => return Err(node.missing(P::Glyphs, "a list of glyphs")),
            };
            let parsed = cached(
                &node.cache,
                |c| &mut c.glyphs,
                || {
                    let ids: Vec<u16> = glyphs.iter().filter_map(|g| g.num_field("id")).map(|g| g as u16).collect();
                    let at: Vec<Point> = glyphs.iter().filter_map(|g| g.field("pos")?.point()).collect();
                    if ids.len() != glyphs.len() || at.len() != glyphs.len() {
                        return Err(node.missing(P::Glyphs, "a list of { id, pos }"));
                    }
                    Ok((ids, at))
                },
            )?;
            let origin = (node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
            font.with(|f| canvas.draw_glyphs_at(&parsed.0, &parsed.1[..], origin, &f.0, paint));
        }
        Kind::Picture => {
            let Some(Value::Picture(p)) = node.get(P::Picture) else {
                return Err(node.missing(P::Picture, "a picture"));
            };
            p.with(|p| done(canvas.draw_picture(&p.0, None, None)));
        }
        Kind::Skottie => {
            let Some(Value::Skottie(animation)) = node.get(P::Animation) else { return Ok(()) };
            let frame = node.need(P::Frame)?;
            animation.with(|a| a.draw(canvas, frame.into()));
        }
        Kind::Paragraph => {
            let Some(Value::Paragraph(p)) = node.get(P::Paragraph) else { return Ok(()) };
            let at = (node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
            let width = node.need(P::Width)?;
            p.with(|p| p.layout_and_paint(width, canvas, at));
        }
        Kind::ImageSVG => {
            let Some(Value::SvgDom(svg)) = node.get(P::Svg) else { return Ok(()) };
            let of = |key: P| match node.get(P::Rect) {
                Some(r) => r.num_field(key.as_str()),
                None => node.num(key),
            };
            let (w, h) = (of(P::Width), of(P::Height));
            let (w_bits, h_bits) = (w.map(f32::to_bits), h.map(f32::to_bits));
            let mut cache = node.cache.borrow_mut();
            let hit = svg.with(|s| {
                cache
                    .svg_picture
                    .as_ref()
                    .is_some_and(|(dom, cw, ch, _)| rc_addr(dom) == rc_addr(&s.0) && *cw == w_bits && *ch == h_bits)
            });
            if !hit {
                let recorded = svg.with(|s| {
                    let pic = record(crate::canvas::EVERYTHING, |c| {
                        svg_on(c, &s.0, w, h);
                        Ok(())
                    })?;
                    Ok::<_, String>((s.0.clone(), pic))
                })?;
                cache.svg_picture = Some((recorded.0, w_bits, h_bits, recorded.1));
            }
            if let Some((_, _, _, picture)) = &cache.svg_picture {
                canvas.save();
                if let (Some(x), Some(y)) = (of(P::X), of(P::Y)) {
                    canvas.translate((x, y));
                }
                done(canvas.draw_picture(picture, None, None));
                canvas.restore();
            }
        }
        Kind::Vertices => {
            let mesh = cached(
                &node.cache,
                |c| &mut c.vertices,
                || {
                    let positions =
                        points_of(node, P::Vertices)?.ok_or_else(|| node.missing(P::Vertices, "a list of points"))?;
                    let textures = points_of(node, P::Textures)?;
                    let colors = node.colors()?;
                    let indices = node.floats(P::Indices)?;
                    let mode = node
                        .one_of(P::Mode, &["triangles", "trianglesStrip", "triangleFan"], enums::vertex_mode)?
                        .unwrap_or(skia_safe::vertices::VertexMode::Triangles);
                    vertices(mode, &positions, textures.as_deref(), colors, indices)
                },
            )?;
            let has_colors = matches!(node.get(P::Colors), Some(Value::Colors(_)));
            let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(has_colors));
            canvas.draw_vertices(&mesh, blend, paint);
        }
        Kind::Patch => {
            let parsed = cached(
                &node.cache,
                |c| &mut c.patch,
                || {
                    let Some(Value::List(corners)) = node.get(P::Patch) else {
                        return Err(node.missing(P::Patch, "4 bezier handles"));
                    };
                    let at = |i: usize, key: &str| {
                        corners
                            .get(i)
                            .and_then(|c| c.field(key)?.point())
                            .ok_or_else(|| node.missing(P::Patch, "4 bezier handles"))
                    };
                    let cubics = [
                        at(0, "pos")?,
                        at(0, "c2")?,
                        at(1, "c1")?,
                        at(1, "pos")?,
                        at(1, "c2")?,
                        at(2, "c1")?,
                        at(2, "pos")?,
                        at(2, "c2")?,
                        at(3, "c1")?,
                        at(3, "pos")?,
                        at(3, "c2")?,
                        at(0, "c1")?,
                    ];
                    let colors = node.colors()?.map(four_colors).transpose()?;
                    let texture: Option<[Point; 4]> = node
                        .get(P::Texture)
                        .map(|t| t.points().and_then(|p| <[Point; 4]>::try_from(&*p).ok()))
                        .map(|t| t.ok_or_else(|| node.missing(P::Texture, "4 points")))
                        .transpose()?;
                    Ok((cubics, colors, texture))
                },
            )?;
            let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(parsed.1.is_some()));
            canvas.draw_patch(&parsed.0, parsed.1.as_ref(), parsed.2.as_ref(), blend, paint);
        }
        Kind::Atlas => {
            let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(()) };
            let image = drawable_cached(node, image, share_gpu);
            let list = |key: P| match node.get(key) {
                Some(Value::List(l)) => Ok(&l[..]),
                Some(Value::Floats(f)) if f.is_empty() => Ok(&[][..]),
                _ => Err(node.missing(key, "a list")),
            };
            let mut cache = node.cache.borrow_mut();
            if cache.atlas.is_none() {
                let sprites: Option<Vec<Rect>> = list(P::Sprites)?.iter().map(Value::rect).collect();
                let transforms: Option<Vec<RSXform>> = list(P::Transforms)?
                    .iter()
                    .map(|t| {
                        let at = (t.num_field("tx")?, t.num_field("ty")?);
                        Some(RSXform::new(t.num_field("scos")?, t.num_field("ssin")?, at))
                    })
                    .collect();
                let sprites = sprites.ok_or_else(|| node.missing(P::Sprites, "a list of rectangles"))?;
                let transforms = transforms.ok_or_else(|| node.missing(P::Transforms, "a list of RSXforms"))?;
                cache.atlas = Some((sprites, transforms));
            }
            if cache.atlas_colors.is_none() {
                cache.atlas_colors = Some(node.colors()?.map(|c| c.iter().map(|c| c.to_color()).collect()));
            }
            let (Some((sprites, transforms)), Some(colors)) = (&cache.atlas, &cache.atlas_colors) else {
                return Err("a cache lost its value".to_string());
            };
            let (mode, sampling) = (node.blend(P::ColorBlendMode)?, node.sampling()?);
            atlas_draw(canvas, &image, sprites, transforms, colors.as_deref(), mode, sampling, paint)?;
        }
        Kind::Box => {
            let (shape, shadows) = box_args(node, paint)?;
            for shadow in &shadows {
                if let DeferredBoxShadow::Outer { rrect, paint } = shadow {
                    canvas.draw_rrect(*rrect, paint);
                }
            }
            canvas.draw_rrect(shape, paint);
            for shadow in &shadows {
                if let DeferredBoxShadow::Inner { outer, inner, paint } = shadow {
                    canvas.save();
                    canvas.clip_rrect(shape, ClipOp::Intersect, false);
                    canvas.draw_drrect(*outer, *inner, paint);
                    canvas.restore();
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn drawable(image: &Instance<SkImage>, share_gpu: bool) -> skia_safe::Image {
    let image = image.with(|i| i.0.clone());
    if share_gpu && crate::interop::is_on_active_gpu(&image) {
        return image;
    }
    crate::interop::raster(&image).unwrap_or(image)
}

fn drawable_cached(node: &Node, image: &Instance<SkImage>, share_gpu: bool) -> skia_safe::Image {
    let image = image.with(|i| i.0.clone());
    if share_gpu && crate::interop::is_on_active_gpu(&image) {
        return image;
    }
    let key = (image.unique_id(), share_gpu);
    if let Some((_, cached)) = node.cache.borrow().raster_image.as_ref().filter(|(k, _)| *k == key) {
        return cached.clone();
    }
    let rasterized = crate::interop::raster(&image).unwrap_or(image);
    node.cache.borrow_mut().raster_image = Some((key, rasterized.clone()));
    rasterized
}

fn draw_path(canvas: &Canvas, node: &Node, paint: &Paint) -> Res<()> {
    let (start, end) = (node.num_or(P::Start, 0.).clamp(0., 1.), node.num_or(P::End, 1.).clamp(0., 1.));
    let unmodified = start == 0. && end == 1. && node.get(P::FillType).is_none() && node.get(P::Stroke).is_none();
    if unmodified {
        return match node.get(P::Path) {
            Some(Value::Svg(p)) => {
                done(canvas.draw_path(p, paint));
                Ok(())
            }
            Some(Value::Path(p)) => {
                p.with(|p| done(canvas.draw_path(&p.0, paint)));
                Ok(())
            }
            _ => Err(node.missing(P::Path, "a path or an SVG path string")),
        };
    }
    let source_gen = path_gen(node).ok_or_else(|| node.missing(P::Path, "a path or an SVG path string"))?;
    let mut cache = node.cache.borrow_mut();
    if cache.path.as_ref().is_none_or(|(cached_gen, _)| *cached_gen != source_gen) {
        let made = path_made(node)?;
        cache.path = Some((source_gen, made));
    }
    if let Some((_, p)) = &cache.path {
        done(canvas.draw_path(p, paint));
    }
    Ok(())
}

fn path_made(node: &Node) -> Res<skia_safe::Path> {
    let mut path = node.path()?;
    let (start, end) = (node.num_or(P::Start, 0.).clamp(0., 1.), node.num_or(P::End, 1.).clamp(0., 1.));
    if (start != 0. || end != 1.)
        && let Some(t) = trimmed(&path, start, end, false)
    {
        path = t;
    }
    if let Some(fill) = node.one_of(P::FillType, FILLS, enums::fill_type)? {
        path = path.with_fill_type(fill);
    }
    if let Some(s) = node.get(P::Stroke) {
        let int = |key| s.num_field(key).map(|n| n as i32);
        let stroke = Stroke {
            width: s.num_field("width").unwrap_or(1.),
            miter: s.num_field("miter_limit").unwrap_or(4.),
            precision: s.num_field("precision").unwrap_or(1.),
            join: int("join").map(enums::join).transpose()?,
            cap: int("cap").map(enums::cap).transpose()?,
        };
        if let Some(out) = stroked(&path, &stroke) {
            path = out;
        }
    }
    Ok(path)
}

fn text_on_path(text: &str, path: &skia_safe::Path, font: &skia_safe::Font, offset: f32) -> Option<TextBlob> {
    let ids = font.str_to_glyphs_vec(text);
    let mut widths = vec![0.; ids.len()];
    font.get_widths(&ids, &mut widths);
    let mut contours = skia_safe::ContourMeasureIter::new(path, false, 1.);
    let mut contour = contours.next()?;
    let mut at = offset;
    let mut transforms = Vec::with_capacity(ids.len());
    for width in &widths {
        at += width / 2.;
        if at > contour.length() {
            let Some(next) = contours.next() else { break };
            contour = next;
            at = width / 2.;
        }
        let (p, t) = contour.pos_tan(at)?;
        transforms.push(RSXform::new(t.x, t.y, (p.x - width / 2. * t.x, p.y - width / 2. * t.y)));
        at += width / 2.;
    }
    TextBlob::from_rsxform(&ids[..transforms.len()], &transforms, font)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(image: &SkImage, x: usize, y: usize) -> Vec<u8> {
        let i = (y * image.0.width() as usize + x) * 4;
        crate::objects::read_pixels(&image.0).unwrap()[i..i + 4].to_vec()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_gpu_canvas_draws_a_texture_image_as_it_is() {
        use crate::{canvas::SkSurface, interop};
        interop::activate().unwrap();
        let mut red = raster(2, 2).unwrap();
        red.canvas().clear(skia_safe::Color::RED);
        let texture = Instance::new(SkImage(red.image_snapshot()).make_texture_image());
        assert!(drawable(&texture, true).is_texture_backed());
        assert!(!drawable(&texture, false).is_texture_backed());
        let image = SkNode::new("Image".into()).unwrap();
        image.set("image".into(), Value::Image(texture)).unwrap();
        image.set("width".into(), Value::Number(2.)).unwrap();
        image.set("height".into(), Value::Number(2.)).unwrap();
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![image.0.clone()]));
        let surface = SkSurface::make_offscreen(2, 2).unwrap();
        root.draw_on(Instance::new(surface.get_canvas()), 2., 2.).unwrap();
        assert_eq!(surface.pixels().unwrap(), [255, 0, 0, 255].repeat(4));
        interop::release();
    }

    #[cfg(all(feature = "skottie", target_os = "linux"))]
    #[test]
    fn a_skottie_node_draws_its_animation_with_the_image_assets_given() {
        use crate::{objects::Assets, skottie::SkSkottie};
        const LOTTIE: &str = r#"{"v":"5.7.0","fr":30,"ip":0,"op":30,"w":2,"h":2,
            "assets":[{"id":"red","w":2,"h":2,"u":"","p":"red.png","e":0}],
            "layers":[{"ty":2,"refId":"red","ind":1,"ip":0,"op":30,"st":0,"ks":{"o":{"a":0,"k":100},
            "r":{"a":0,"k":0},"p":{"a":0,"k":[0,0,0]},"a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}}}]}"#;
        let mut red = raster(2, 2).unwrap();
        red.canvas().clear(skia_safe::Color::RED);
        let png = red.image_snapshot().encode(None, skia_safe::EncodedImageFormat::PNG, None).unwrap();
        let assets = Assets([("red.png".to_string(), png)].into());
        let animation = SkSkottie::make(LOTTIE.into(), Some(assets)).unwrap();
        let node = SkNode::new("Skottie".into()).unwrap();
        node.set("animation".into(), Value::Skottie(Instance::new(animation))).unwrap();
        node.set("frame".into(), Value::Number(0.)).unwrap();
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![node.0.clone()]));
        let image = root.snapshot(2., 2., 1.).unwrap();
        assert_eq!(crate::objects::read_pixels(&image.0).unwrap(), [255, 0, 0, 255].repeat(4));
    }

    #[test]
    fn z_index_and_paint_props_follow_set_and_null() {
        let node = SkNode::new("Rect".into()).unwrap();
        node.set("zIndex".into(), Value::Number(2.)).unwrap();
        node.set("color".into(), Value::Text("red".into())).unwrap();
        assert_eq!(node.0.borrow().z_index, 2.);
        assert!(node.0.borrow().has_paint());
        node.set("zIndex".into(), Value::Null).unwrap();
        node.set("color".into(), Value::Null).unwrap();
        let node = node.0.borrow();
        assert_eq!(node.z_index, 0.);
        assert!(!node.has_paint());
        assert!(node.get(P::ZIndex).is_none());
    }

    #[test]
    fn a_custom_prop_is_kept_beside_known_ones_and_null_removes_it() {
        let node = SkNode::new("Rect".into()).unwrap();
        node.set("width".into(), Value::Number(4.)).unwrap();
        node.set("myProp".into(), Value::Number(7.)).unwrap();
        let read = |key: P| node.0.borrow().num(key);
        assert_eq!(read(P::Width), Some(4.));
        assert_eq!(node.0.borrow().custom("myProp").and_then(Value::number), Some(7.));
        assert_eq!(read(P::Height), None);
        node.set("myProp".into(), Value::Null).unwrap();
        assert!(node.0.borrow().custom("myProp").is_none());
        assert!(node.0.borrow().custom.is_empty());
        assert_eq!(node.0.borrow().props.len(), 1);
    }

    #[test]
    fn a_prop_set_by_id_is_the_prop_set_by_name() {
        let node = SkNode::new("Rect".into()).unwrap();
        node.set_id(P::Width as u32, Value::Number(4.)).unwrap();
        assert_eq!(node.0.borrow().num(P::Width), Some(4.));
        assert!(node.set_id(P::NAMES.len() as u32, Value::Number(1.)).is_err());
        assert_eq!(SkNode::prop_names()[P::Width as usize], "width");
    }

    #[test]
    fn a_known_prop_set_again_keeps_its_slot() {
        let node = SkNode::new("Rect".into()).unwrap();
        node.set("width".into(), Value::Number(1.)).unwrap();
        node.set("height".into(), Value::Number(2.)).unwrap();
        node.set("width".into(), Value::Number(3.)).unwrap();
        let node = node.0.borrow();
        let keys: Vec<P> = node.props.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, [P::Width, P::Height]);
        assert_eq!(node.num(P::Width), Some(3.));
        assert_eq!(size_of::<P>(), 1);
    }

    #[test]
    fn a_blend_mode_is_read_when_it_is_set() {
        let node = SkNode::new("Rect".into()).unwrap();
        let blend = |name: &str| {
            node.set("blendMode".into(), Value::Text(name.into())).unwrap();
            let node = node.0.borrow();
            (matches!(node.get(P::BlendMode), Some(Value::Blend(_))), node.blend(P::BlendMode))
        };
        assert_eq!(blend("multiply"), (true, Ok(Some(BlendMode::Multiply))));
        assert_eq!(blend("plusLighter"), (true, Ok(Some(BlendMode::Plus))));
        assert!(matches!(blend("plusDarker"), (true, Err(_))));
        assert!(matches!(blend("nope"), (false, Err(_))));
    }

    #[test]
    fn a_drawn_path_follows_a_prop_set_after_it_was_cached() {
        let path = SkNode::new("Path".into()).unwrap();
        path.set("path".into(), Value::Text("M2 2 H8 V8 H2 Z".into())).unwrap();
        path.set("color".into(), Value::Text("red".into())).unwrap();
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![path.0.clone()]));
        let image = root.snapshot(10., 10., 1.).unwrap();
        assert_eq!((pixel(&image, 5, 5), pixel(&image, 0, 0)), (vec![255, 0, 0, 255], vec![0, 0, 0, 0]));
        path.set("fillType".into(), Value::Text("inverseWinding".into())).unwrap();
        let image = root.snapshot(10., 10., 1.).unwrap();
        assert_eq!((pixel(&image, 5, 5), pixel(&image, 0, 0)), (vec![0, 0, 0, 0], vec![255, 0, 0, 255]));
    }

    #[test]
    fn a_node_draws_its_drawing_children_and_takes_effects_from_the_others() {
        let shader = SkNode::new("ColorShader".into()).unwrap();
        shader.set("color".into(), Value::Text("blue".into())).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        for (key, n) in [("width", 10.), ("height", 10.)] {
            rect.set(key.into(), Value::Number(n)).unwrap();
        }
        rect.set_children(Nodes(vec![shader.0.clone()]));
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![rect.0.clone()]));
        assert_eq!(pixel(&root.snapshot(10., 10., 1.).unwrap(), 5, 5), [0, 0, 255, 255]);
        assert_eq!(rect.0.borrow().drawing.len(), 0);
        assert_eq!(root.0.borrow().drawing.len(), 1);
    }

    #[test]
    fn a_scene_reads_its_target_only_for_a_backdrop_or_a_blend_that_needs_it() {
        use crate::{canvas::SkPictureRecorder, objects::SkSvg, paint::SkPaint, paragraph::SkParagraphBuilder};
        let reads = |extra: &dyn Fn(&SkNode) -> Vec<NodeRc>| {
            let rect = SkNode::new("Rect".into()).unwrap();
            for (key, n) in [("width", 10.), ("height", 10.)] {
                rect.set(key.into(), Value::Number(n)).unwrap();
            }
            let root = SkNode::new("Group".into()).unwrap();
            root.set_children(Nodes([vec![rect.0.clone()], extra(&rect)].concat()));
            picture_of(&root.0, 10., 10., false).unwrap().reads_target
        };
        let reads_root = |children: Vec<NodeRc>| {
            let root = SkNode::new("Group".into()).unwrap();
            root.set_children(Nodes(children));
            picture_of(&root.0, 10., 10., false).unwrap().reads_target
        };
        assert!(!reads(&|_| vec![]));
        for mode in [
            "clear", "src", "dst", "srcOver", "dstOver", "srcIn", "dstIn", "srcOut", "dstOut", "srcATop", "dstATop",
            "xor", "plus", "modulate", "screen",
        ] {
            assert!(
                !reads(&|rect| {
                    rect.set("blendMode".into(), Value::Text(mode.into())).unwrap();
                    vec![]
                }),
                "{mode} should not read target"
            );
        }
        for mode in ["multiply", "overlay", "plusDarker"] {
            assert!(
                reads(&|rect| {
                    rect.set("blendMode".into(), Value::Text(mode.into())).unwrap();
                    vec![]
                }),
                "{mode} should read target"
            );
        }
        let blur_backdrop = || {
            let blur = SkNode::new("BlurImageFilter".into()).unwrap();
            blur.set("blur".into(), Value::Number(2.)).unwrap();
            let backdrop = SkNode::new("BackdropFilter".into()).unwrap();
            backdrop.set_children(Nodes(vec![blur.rc()]));
            backdrop
        };
        assert!(reads(&|_| vec![blur_backdrop().rc()]));
        let make_rect = |blend: Option<&str>| {
            let rect = SkNode::new("Rect".into()).unwrap();
            rect.set("width".into(), Value::Number(10.)).unwrap();
            rect.set("height".into(), Value::Number(10.)).unwrap();
            if let Some(mode) = blend {
                rect.set("blendMode".into(), Value::Text(mode.into())).unwrap();
            }
            rect
        };
        let isolated = SkNode::new("Group".into()).unwrap();
        isolated.set("layer".into(), Value::Bool(true)).unwrap();
        isolated.set_children(Nodes(vec![make_rect(Some("multiply")).rc(), blur_backdrop().rc()]));
        assert!(!reads_root(vec![isolated.rc()]));

        let mut multiply_paint = SkPaint::new();
        multiply_paint.set_blend_mode(BlendMode::Multiply as i32).unwrap();
        let layered_group = SkNode::new("Group".into()).unwrap();
        layered_group.set("layer".into(), Value::Paint(Instance::new(multiply_paint))).unwrap();
        layered_group.set_children(Nodes(vec![make_rect(None).rc()]));
        assert!(reads_root(vec![layered_group.rc()]));

        let layer_paint = SkNode::new("Paint".into()).unwrap();
        layer_paint.set("blendMode".into(), Value::Text("multiply".into())).unwrap();
        let layer_node = SkNode::new("Layer".into()).unwrap();
        layer_node.set_children(Nodes(vec![layer_paint.rc(), make_rect(None).rc()]));
        assert!(reads_root(vec![layer_node.rc()]));

        let paragraph_node = |fg: Option<BlendMode>, bg: Option<BlendMode>| {
            let builder = Instance::new(SkParagraphBuilder::new(Value::Null, None));
            let paint_of = |mode: BlendMode| {
                let mut p = SkPaint::new();
                p.set_blend_mode(mode as i32).unwrap();
                Instance::new(p)
            };
            if fg.is_some() || bg.is_some() {
                SkParagraphBuilder::push_style(builder.clone(), Value::Null, fg.map(paint_of), bg.map(paint_of));
            }
            SkParagraphBuilder::add_text(builder.clone(), "hi".into());
            let paragraph = Instance::new(builder.with_mut(SkParagraphBuilder::build));
            let node = SkNode::new("Paragraph".into()).unwrap();
            node.set("paragraph".into(), Value::Paragraph(paragraph)).unwrap();
            node.set("width".into(), Value::Number(40.)).unwrap();
            node.rc()
        };
        assert!(!reads_root(vec![paragraph_node(None, None)]));
        assert!(reads_root(vec![paragraph_node(Some(BlendMode::Multiply), None)]));
        assert!(reads_root(vec![paragraph_node(None, Some(BlendMode::Multiply))]));

        let mut recorder = SkPictureRecorder::new();
        let _ = recorder.begin_recording(None);
        let pic = Instance::new(recorder.finish_recording_as_picture().unwrap());
        let pic_node = SkNode::new("Picture".into()).unwrap();
        pic_node.set("picture".into(), Value::Picture(pic)).unwrap();
        assert!(reads_root(vec![pic_node.rc()]));

        let svg = Instance::new(
            SkSvg::from_text(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>"#.into(),
                None,
                None,
            )
            .unwrap(),
        );
        let svg_node = SkNode::new("ImageSVG".into()).unwrap();
        svg_node.set("svg".into(), Value::SvgDom(svg)).unwrap();
        assert!(reads_root(vec![svg_node.rc()]));
    }

    #[test]
    fn a_rect_snapshot_is_the_canvas_moved_and_nothing_past_it() {
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![SkNode::new("Fill".into()).unwrap().0]));
        let image = root.snapshot_rect(10., 10., 2., 5., 5., 10., 10.).unwrap();
        assert_eq!((image.0.width(), image.0.height()), (20, 20));
        assert_eq!(pixel(&image, 9, 9), [0, 0, 0, 255]);
        assert_eq!(pixel(&image, 10, 10), [0, 0, 0, 0]);
    }

    fn point_value(x: f64, y: f64) -> Value {
        Value::Fields(Box::new([("x".into(), Value::Number(x)), ("y".into(), Value::Number(y))]))
    }

    fn rect_value(x: f64, y: f64, w: f64, h: f64) -> Value {
        Value::Fields(Box::new([
            ("x".into(), Value::Number(x)),
            ("y".into(), Value::Number(y)),
            ("width".into(), Value::Number(w)),
            ("height".into(), Value::Number(h)),
        ]))
    }

    fn xform_value(scos: f64, ssin: f64, tx: f64, ty: f64) -> Value {
        Value::Fields(Box::new([
            ("scos".into(), Value::Number(scos)),
            ("ssin".into(), Value::Number(ssin)),
            ("tx".into(), Value::Number(tx)),
            ("ty".into(), Value::Number(ty)),
        ]))
    }

    fn root_with(child: &SkNode) -> SkNode {
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![child.rc()]));
        root
    }

    #[test]
    fn text_blob_cache_invalidates_when_font_mutates() {
        use crate::objects::SkFont;
        let font = Instance::new(SkFont::new(None, Some(14.)));
        let node = SkNode::new("Text".into()).unwrap();
        node.set("font".into(), Value::Font(font.clone())).unwrap();
        node.set("text".into(), Value::Text("hi".into())).unwrap();
        node.set("x".into(), Value::Number(0.)).unwrap();
        node.set("y".into(), Value::Number(12.)).unwrap();
        let root = root_with(&node);
        root.picture(40., 40.).unwrap();
        let blob_id = |n: &SkNode| {
            n.rc().borrow().cache.borrow().text_blob.as_ref().and_then(|c| c.blob.as_ref()).map(TextBlob::unique_id)
        };
        let first = blob_id(&node).expect("cached blob");
        node.set("x".into(), Value::Number(6.)).unwrap();
        node.set("color".into(), Value::Text("red".into())).unwrap();
        root.picture(40., 40.).unwrap();
        assert_eq!(blob_id(&node), Some(first));
        font.with_mut(|f| f.set_size(28.));
        root.picture(40., 40.).unwrap();
        let second = blob_id(&node).expect("rebuilt blob");
        assert_ne!(second, first);
        node.set("text".into(), Value::Number(42.)).unwrap();
        assert!(node.rc().borrow().cache.borrow().text_blob.is_none());
        root.picture(40., 40.).unwrap();
        assert!(blob_id(&node).is_some());
        node.set("text".into(), Value::Text("".into())).unwrap();
        root.picture(40., 40.).unwrap();
        assert!(node.rc().borrow().cache.borrow().text_blob.is_some());
        assert_eq!(blob_id(&node), None);
    }

    #[test]
    fn text_path_cache_invalidates_on_font_and_offset() {
        use crate::objects::SkFont;
        let font = Instance::new(SkFont::new(None, Some(12.)));
        let node = SkNode::new("TextPath".into()).unwrap();
        node.set("font".into(), Value::Font(font.clone())).unwrap();
        node.set("text".into(), Value::Text("ab".into())).unwrap();
        node.set("path".into(), Value::Text("M0 10 H100".into())).unwrap();
        node.set("initialOffset".into(), Value::Number(0.)).unwrap();
        let root = root_with(&node);
        let blob_id = |n: &SkNode| {
            n.rc().borrow().cache.borrow().text_blob.as_ref().and_then(|c| c.blob.as_ref()).map(TextBlob::unique_id)
        };
        root.picture(120., 40.).unwrap();
        let first = blob_id(&node).expect("cached text path blob");
        node.set("color".into(), Value::Text("blue".into())).unwrap();
        root.picture(120., 40.).unwrap();
        assert_eq!(blob_id(&node), Some(first));
        font.with_mut(|f| f.set_size(24.));
        root.picture(120., 40.).unwrap();
        let second = blob_id(&node).expect("rebuilt after font mutation");
        assert_ne!(second, first);
        node.set("initialOffset".into(), Value::Number(10.)).unwrap();
        root.picture(120., 40.).unwrap();
        let third = blob_id(&node).expect("rebuilt after offset change");
        assert_ne!(third, second);
        node.set("text".into(), Value::Text("".into())).unwrap();
        root.picture(120., 40.).unwrap();
        assert!(node.rc().borrow().cache.borrow().text_blob.is_some());
        assert_eq!(blob_id(&node), None);
    }

    #[test]
    fn vertices_cache_reuses_and_invalidates_and_rejects_nan_index() {
        let pts = [Point::new(0., 0.), Point::new(10., 0.), Point::new(0., 10.)];
        assert!(
            vertices(skia_safe::vertices::VertexMode::Triangles, &pts, None, None, Some(&[0., f32::NAN, 2.])).is_err()
        );
        let node = SkNode::new("Vertices".into()).unwrap();
        node.set("vertices".into(), Value::Points(Box::new(pts))).unwrap();
        node.set("indices".into(), Value::Floats(Box::new([0., 1., 2.]))).unwrap();
        let root = root_with(&node);
        let vid = |n: &SkNode| n.rc().borrow().cache.borrow().vertices.as_ref().map(skia_safe::Vertices::unique_id);
        root.picture(10., 10.).unwrap();
        let first = vid(&node).expect("cached vertices");
        node.set("blendMode".into(), Value::Text("multiply".into())).unwrap();
        node.set("color".into(), Value::Text("red".into())).unwrap();
        root.picture(10., 10.).unwrap();
        assert_eq!(vid(&node), Some(first));
        node.set("indices".into(), Value::Floats(Box::new([0., 2., 1.]))).unwrap();
        assert!(vid(&node).is_none());
        root.picture(10., 10.).unwrap();
        let second = vid(&node).expect("rebuilt vertices");
        assert_ne!(second, first);
        node.set("indices".into(), Value::Floats(Box::new([0., f32::NAN, 2.]))).unwrap();
        assert!(root.picture(10., 10.).is_err());
    }

    #[test]
    fn path_unmodified_skips_cache_and_modified_skips_recompute_on_paint_change() {
        let node = SkNode::new("Path".into()).unwrap();
        node.set("path".into(), Value::Text("M0 0 H10 V10 H0 Z".into())).unwrap();
        let root = root_with(&node);
        root.picture(10., 10.).unwrap();
        assert!(node.rc().borrow().cache.borrow().path.is_none());
        let sk_path = Instance::new(crate::path::SkPath::from_svg("M0 0 H10 V10 H0 Z".into()).unwrap());
        node.set("path".into(), Value::Path(sk_path)).unwrap();
        root.picture(10., 10.).unwrap();
        assert!(node.rc().borrow().cache.borrow().path.is_none());
        let path_gen_of = |n: &SkNode| n.rc().borrow().cache.borrow().path.as_ref().map(|(_, p)| p.generation_id());
        node.set("fillType".into(), Value::Text("evenOdd".into())).unwrap();
        root.picture(10., 10.).unwrap();
        let first = path_gen_of(&node).expect("cached modified path");
        node.set("color".into(), Value::Text("blue".into())).unwrap();
        root.picture(10., 10.).unwrap();
        assert_eq!(path_gen_of(&node), Some(first));
        node.set("start".into(), Value::Number(0.5)).unwrap();
        assert!(path_gen_of(&node).is_none());
        root.picture(10., 10.).unwrap();
        let second = path_gen_of(&node).expect("rebuilt trimmed path");
        assert_ne!(second, first);
        node.set("start".into(), Value::Null).unwrap();
        node.set("fillType".into(), Value::Null).unwrap();
        root.picture(10., 10.).unwrap();
        assert!(node.rc().borrow().cache.borrow().path.is_none());
    }

    #[test]
    fn atlas_colors_cache_invalidates_on_colors_change() {
        use crate::canvas::SkSurface;
        let surface = SkSurface::make(2, 2).unwrap();
        surface
            .get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::WHITE);
            })
            .unwrap();
        let image = surface.make_image_snapshot(None, None).unwrap();
        let node = SkNode::new("Atlas".into()).unwrap();
        node.set("image".into(), Value::Image(image)).unwrap();
        node.set("sprites".into(), Value::List(Box::new([rect_value(0., 0., 2., 2.)]))).unwrap();
        node.set("transforms".into(), Value::List(Box::new([xform_value(1., 0., 0., 0.)]))).unwrap();
        node.set("colors".into(), Value::Colors(Box::new([Color4f::new(1., 0., 0., 1.)]))).unwrap();
        let root = root_with(&node);
        root.picture(2., 2.).unwrap();
        let (atlas_ptr, colors_ptr) = {
            let n = node.rc();
            let b = n.borrow();
            let c = b.cache.borrow();
            let (s, _) = c.atlas.as_ref().expect("cached atlas");
            let colors = c.atlas_colors.as_ref().and_then(Option::as_deref).expect("cached colors");
            (s.as_ptr(), colors.as_ptr())
        };
        node.set("colorBlendMode".into(), Value::Text("modulate".into())).unwrap();
        root.picture(2., 2.).unwrap();
        {
            let n = node.rc();
            let b = n.borrow();
            let c = b.cache.borrow();
            assert_eq!(c.atlas.as_ref().map(|(s, _)| s.as_ptr()), Some(atlas_ptr));
            assert_eq!(c.atlas_colors.as_ref().and_then(Option::as_deref).map(<[_]>::as_ptr), Some(colors_ptr));
        }
        node.set("colors".into(), Value::Colors(Box::new([Color4f::new(0., 0., 1., 1.)]))).unwrap();
        assert!(node.rc().borrow().cache.borrow().atlas_colors.is_none());
        assert!(node.rc().borrow().cache.borrow().atlas.is_some());
        root.picture(2., 2.).unwrap();
        let n = node.rc();
        let b = n.borrow();
        let c = b.cache.borrow();
        assert_eq!(c.atlas.as_ref().map(|(s, _)| s.as_ptr()), Some(atlas_ptr));
        assert_eq!(c.atlas_colors.as_ref().and_then(Option::as_deref), Some(&[skia_safe::Color::BLUE][..]));
    }

    #[test]
    fn image_shader_cache_invalidates_on_output_image_mutation() {
        use crate::canvas::SkSurface;
        let red = SkSurface::make(2, 2).unwrap();
        red.get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::RED);
            })
            .unwrap();
        let blue = SkSurface::make(2, 2).unwrap();
        blue.get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::BLUE);
            })
            .unwrap();
        let output = red.make_image_snapshot(None, None).unwrap();
        let shader_node = SkNode::new("ImageShader".into()).unwrap();
        shader_node.set("image".into(), Value::Image(output.clone())).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(2.)).unwrap();
        rect.set("height".into(), Value::Number(2.)).unwrap();
        rect.set_children(Nodes(vec![shader_node.rc()]));
        let root = root_with(&rect);
        let shader_addr =
            |n: &SkNode| n.rc().borrow().cache.borrow().shader.as_ref().and_then(|c| c.shader.as_ref()).map(rc_addr);
        assert_eq!(pixel(&root.snapshot(2., 2., 1.).unwrap(), 0, 0), [255, 0, 0, 255]);
        let first = shader_addr(&shader_node).expect("cached image shader");
        blue.make_image_snapshot(None, Some(output)).unwrap();
        assert_eq!(pixel(&root.snapshot(2., 2., 1.).unwrap(), 0, 0), [0, 0, 255, 255]);
        let second = shader_addr(&shader_node).expect("rebuilt image shader");
        assert_ne!(second, first);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn image_shader_cache_invalidates_on_share_gpu_change() {
        use crate::interop;
        interop::activate().unwrap();
        let mut red = raster(2, 2).unwrap();
        red.canvas().clear(skia_safe::Color::RED);
        let texture = Instance::new(SkImage(red.image_snapshot()).make_texture_image());
        let id = texture.with(|i| i.0.unique_id());
        let shader_node = SkNode::new("ImageShader".into()).unwrap();
        shader_node.set("image".into(), Value::Image(texture)).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(2.)).unwrap();
        rect.set("height".into(), Value::Number(2.)).unwrap();
        rect.set_children(Nodes(vec![shader_node.rc()]));
        let root = root_with(&rect);
        picture_of(&root.0, 2., 2., false).unwrap();
        let (k1, a1) = {
            let n = shader_node.rc();
            let b = n.borrow();
            let c = b.cache.borrow();
            let s = c.shader.as_ref().expect("cached shader");
            (s.image_key, s.shader.as_ref().map(rc_addr))
        };
        assert_eq!(k1, Some((id, false)));
        picture_of(&root.0, 2., 2., true).unwrap();
        let (k2, a2) = {
            let n = shader_node.rc();
            let b = n.borrow();
            let c = b.cache.borrow();
            let s = c.shader.as_ref().expect("rebuilt shader");
            (s.image_key, s.shader.as_ref().map(rc_addr))
        };
        assert_eq!(k2, Some((id, true)));
        assert_ne!(a2, a1);
        interop::release();
    }

    #[test]
    fn leaf_shader_and_matrix_caches_invalidate_on_skmatrix_mutation() {
        use crate::objects::SkMatrix;
        let matrix = Instance::new(SkMatrix::new(None));
        let grad = SkNode::new("LinearGradient".into()).unwrap();
        grad.set("start".into(), point_value(0., 0.)).unwrap();
        grad.set("end".into(), point_value(10., 0.)).unwrap();
        grad.set(
            "colors".into(),
            Value::Colors(Box::new([Color4f::new(1., 0., 0., 1.), Color4f::new(0., 0., 1., 1.)])),
        )
        .unwrap();
        grad.set("matrix".into(), Value::Matrix(matrix.clone())).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(10.)).unwrap();
        rect.set("height".into(), Value::Number(10.)).unwrap();
        rect.set("matrix".into(), Value::Matrix(matrix.clone())).unwrap();
        rect.set_children(Nodes(vec![grad.rc()]));
        let root = root_with(&rect);
        let grad_addr =
            |n: &SkNode| n.rc().borrow().cache.borrow().shader.as_ref().and_then(|c| c.shader.as_ref()).map(rc_addr);
        root.picture(10., 10.).unwrap();
        let first_addr = grad_addr(&grad).expect("cached gradient");
        let first_matrix = rect.rc().borrow().cache.borrow().matrix.expect("cached matrix");
        root.picture(10., 10.).unwrap();
        assert_eq!(grad_addr(&grad), Some(first_addr));
        assert_eq!(rect.rc().borrow().cache.borrow().matrix, Some(first_matrix));
        SkMatrix::translate(matrix.clone(), 5., 0.);
        let updated = matrix.with(|m| m.0);
        root.picture(10., 10.).unwrap();
        let second_addr = grad_addr(&grad).expect("rebuilt gradient");
        assert_ne!(second_addr, first_addr);
        assert_eq!(grad.rc().borrow().cache.borrow().shader.as_ref().and_then(|c| c.raw_matrix), Some(updated));
        assert_eq!(rect.rc().borrow().cache.borrow().matrix, Some((Some(updated), Some(updated))));
    }

    #[test]
    fn leaf_filter_not_stale_when_child_changes() {
        let outer = SkNode::new("OffsetImageFilter".into()).unwrap();
        outer.set("x".into(), Value::Number(0.)).unwrap();
        let inner = SkNode::new("OffsetImageFilter".into()).unwrap();
        inner.set("x".into(), Value::Number(4.)).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(2.)).unwrap();
        rect.set("height".into(), Value::Number(2.)).unwrap();
        rect.set("color".into(), Value::Text("red".into())).unwrap();
        rect.set_children(Nodes(vec![outer.rc()]));
        let root = root_with(&rect);
        let img = root.snapshot(10., 4., 1.).unwrap();
        assert_eq!((pixel(&img, 1, 1), pixel(&img, 5, 1)), (vec![255, 0, 0, 255], vec![0, 0, 0, 0]));
        assert!(outer.rc().borrow().cache.borrow().image_filter.is_some());
        outer.set_children(Nodes(vec![inner.rc()]));
        assert!(outer.rc().borrow().cache.borrow().image_filter.is_none());
        let img = root.snapshot(10., 4., 1.).unwrap();
        assert_eq!((pixel(&img, 1, 1), pixel(&img, 5, 1)), (vec![0, 0, 0, 0], vec![255, 0, 0, 255]));
        assert!(outer.rc().borrow().cache.borrow().image_filter.is_none());
        assert!(inner.rc().borrow().cache.borrow().image_filter.is_some());
        outer.set_children(Nodes(vec![]));
        assert!(outer.rc().borrow().cache.borrow().image_filter.is_none());
        let img = root.snapshot(10., 4., 1.).unwrap();
        assert_eq!((pixel(&img, 1, 1), pixel(&img, 5, 1)), (vec![255, 0, 0, 255], vec![0, 0, 0, 0]));
        assert!(outer.rc().borrow().cache.borrow().image_filter.is_some());
    }

    #[test]
    fn inner_shadow_cache_reused_across_unrelated_prop_change() {
        let shadow = SkNode::new("DropShadowImageFilter".into()).unwrap();
        shadow.set("dx".into(), Value::Number(1.)).unwrap();
        shadow.set("dy".into(), Value::Number(1.)).unwrap();
        shadow.set("blur".into(), Value::Number(2.)).unwrap();
        shadow.set("color".into(), Value::Text("black".into())).unwrap();
        shadow.set("inner".into(), Value::Bool(true)).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(10.)).unwrap();
        rect.set("height".into(), Value::Number(10.)).unwrap();
        rect.set_children(Nodes(vec![shadow.rc()]));
        let root = root_with(&rect);
        let filter_addr =
            |n: &SkNode| n.rc().borrow().cache.borrow().image_filter.as_ref().and_then(Option::as_ref).map(rc_addr);
        root.picture(10., 10.).unwrap();
        let first = filter_addr(&shadow).expect("cached inner shadow");
        shadow.set("zIndex".into(), Value::Number(3.)).unwrap();
        assert_eq!(filter_addr(&shadow), Some(first));
        root.picture(10., 10.).unwrap();
        assert_eq!(filter_addr(&shadow), Some(first));
        shadow.set("color".into(), Value::Text("blue".into())).unwrap();
        assert!(filter_addr(&shadow).is_none());
    }

    #[test]
    fn same_scalar_or_bytes_keeps_cache_on_identical_prop_set() {
        use crate::objects::SkFont;
        assert!(Value::Null.same_scalar_or_bytes(&Value::Null));
        assert!(Value::Bool(true).same_scalar_or_bytes(&Value::Bool(true)));
        assert!(!Value::Bool(true).same_scalar_or_bytes(&Value::Bool(false)));
        assert!(Value::Number(1.5).same_scalar_or_bytes(&Value::Number(1.5)));
        assert!(!Value::Number(0.0).same_scalar_or_bytes(&Value::Number(-0.0)));
        assert!(Value::Text("a".into()).same_scalar_or_bytes(&Value::Text("a".into())));
        assert!(
            Value::Color(Color4f::new(1., 0., 0., 1.))
                .same_scalar_or_bytes(&Value::Color(Color4f::new(1., 0., 0., 1.)))
        );
        assert!(
            !Value::Color(Color4f::new(0., 0., 0., 1.))
                .same_scalar_or_bytes(&Value::Color(Color4f::new(-0.0, 0., 0., 1.)))
        );
        assert!(Value::Blend(Some(BlendMode::Multiply)).same_scalar_or_bytes(&Value::Blend(Some(BlendMode::Multiply))));
        assert!(Value::Blend(None).same_scalar_or_bytes(&Value::Blend(None)));
        assert!(!Value::Blend(Some(BlendMode::Multiply)).same_scalar_or_bytes(&Value::Blend(None)));
        assert!(Value::Floats(Box::new([1., 2.])).same_scalar_or_bytes(&Value::Floats(Box::new([1., 2.]))));
        assert!(!Value::Floats(Box::new([0., 2.])).same_scalar_or_bytes(&Value::Floats(Box::new([-0.0, 2.]))));
        assert!(
            Value::Colors(Box::new([Color4f::new(1., 0., 0., 1.)]))
                .same_scalar_or_bytes(&Value::Colors(Box::new([Color4f::new(1., 0., 0., 1.)])))
        );
        assert!(
            Value::Points(Box::new([Point::new(1., 2.)]))
                .same_scalar_or_bytes(&Value::Points(Box::new([Point::new(1., 2.)])))
        );
        assert!(Value::List(Box::new([])).same_scalar_or_bytes(&Value::List(Box::new([]))));
        assert!(point_value(1., 2.).same_scalar_or_bytes(&point_value(1., 2.)));
        let font = Instance::new(SkFont::new(None, Some(14.)));
        assert!(!Value::Font(font.clone()).same_scalar_or_bytes(&Value::Font(font.clone())));
        let node = SkNode::new("Text".into()).unwrap();
        node.set("font".into(), Value::Font(font)).unwrap();
        node.set("text".into(), Value::Text("hi".into())).unwrap();
        let root = root_with(&node);
        root.picture(40., 40.).unwrap();
        let first = node
            .rc()
            .borrow()
            .cache
            .borrow()
            .text_blob
            .as_ref()
            .and_then(|c| c.blob.as_ref())
            .map(TextBlob::unique_id)
            .expect("cached blob");
        node.set("text".into(), Value::Text("hi".into())).unwrap();
        assert!(node.rc().borrow().cache.borrow().text_blob.is_some());
        root.picture(40., 40.).unwrap();
        let again =
            node.rc().borrow().cache.borrow().text_blob.as_ref().and_then(|c| c.blob.as_ref()).map(TextBlob::unique_id);
        assert_eq!(again, Some(first));
        node.set("text".into(), Value::Text("bye".into())).unwrap();
        assert!(node.rc().borrow().cache.borrow().text_blob.is_none());
        let shader = SkNode::new("ColorShader".into()).unwrap();
        shader.set("color".into(), Value::Text("red".into())).unwrap();
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(4.)).unwrap();
        rect.set("height".into(), Value::Number(4.)).unwrap();
        rect.set_children(Nodes(vec![shader.rc()]));
        let shader_root = root_with(&rect);
        shader_root.picture(4., 4.).unwrap();
        let first_shader = shader
            .rc()
            .borrow()
            .cache
            .borrow()
            .shader
            .as_ref()
            .and_then(|c| c.shader.as_ref())
            .map(rc_addr)
            .expect("cached shader");
        shader.set("color".into(), Value::Text("red".into())).unwrap();
        assert_eq!(
            shader.rc().borrow().cache.borrow().shader.as_ref().and_then(|c| c.shader.as_ref()).map(rc_addr),
            Some(first_shader)
        );
    }

    #[test]
    fn non_leaf_effects_cache_and_invalidate_on_prop_and_child_changes() {
        let make_rect = |effect: &SkNode| {
            let rect = SkNode::new("Rect".into()).unwrap();
            rect.set("width".into(), Value::Number(8.)).unwrap();
            rect.set("height".into(), Value::Number(8.)).unwrap();
            rect.set_children(Nodes(vec![effect.rc()]));
            root_with(&rect)
        };

        let cf_a = SkNode::new("BlendColorFilter".into()).unwrap();
        cf_a.set("color".into(), Value::Text("red".into())).unwrap();
        cf_a.set("mode".into(), Value::Text("srcIn".into())).unwrap();
        let cf_b = SkNode::new("BlendColorFilter".into()).unwrap();
        cf_b.set("color".into(), Value::Text("blue".into())).unwrap();
        cf_b.set("mode".into(), Value::Text("srcIn".into())).unwrap();
        let lerp = SkNode::new("LerpColorFilter".into()).unwrap();
        lerp.set("t".into(), Value::Number(0.5)).unwrap();
        lerp.set_children(Nodes(vec![cf_a.rc(), cf_b.rc()]));
        let lerp_root = make_rect(&lerp);
        let lerp_get =
            |n: &SkNode| n.rc().borrow().cache.borrow().lerp_color_filter.as_ref().map(|(_, _, o)| o.clone());
        lerp_root.picture(8., 8.).unwrap();
        let l1 = lerp_get(&lerp).expect("cached lerp");
        lerp.set("zIndex".into(), Value::Number(1.)).unwrap();
        lerp_root.picture(8., 8.).unwrap();
        assert_eq!(lerp_get(&lerp).as_ref().map(rc_addr), Some(rc_addr(&l1)));
        lerp.set("t".into(), Value::Number(0.25)).unwrap();
        assert!(lerp_get(&lerp).is_none());
        lerp_root.picture(8., 8.).unwrap();
        let l2 = lerp_get(&lerp).expect("rebuilt lerp after t");
        assert_ne!(rc_addr(&l2), rc_addr(&l1));
        cf_a.set("color".into(), Value::Text("green".into())).unwrap();
        lerp_root.picture(8., 8.).unwrap();
        let l3 = lerp_get(&lerp).expect("rebuilt lerp after child change");
        assert_ne!(rc_addr(&l3), rc_addr(&l2));

        let dash_a = SkNode::new("DashPathEffect".into()).unwrap();
        dash_a.set("intervals".into(), Value::Floats(Box::new([2., 2.]))).unwrap();
        let dash_b = SkNode::new("DashPathEffect".into()).unwrap();
        dash_b.set("intervals".into(), Value::Floats(Box::new([4., 2.]))).unwrap();
        let sum = SkNode::new("SumPathEffect".into()).unwrap();
        sum.set_children(Nodes(vec![dash_a.rc(), dash_b.rc()]));
        let sum_root = make_rect(&sum);
        let sum_get = |n: &SkNode| n.rc().borrow().cache.borrow().sum_path_effect.as_ref().map(|(_, o)| o.clone());
        sum_root.picture(8., 8.).unwrap();
        let p1 = sum_get(&sum).expect("cached sum");
        sum.set("zIndex".into(), Value::Number(1.)).unwrap();
        sum_root.picture(8., 8.).unwrap();
        assert_eq!(sum_get(&sum).as_ref().map(rc_addr), Some(rc_addr(&p1)));
        dash_a.set("intervals".into(), Value::Floats(Box::new([3., 1.]))).unwrap();
        sum_root.picture(8., 8.).unwrap();
        let p2 = sum_get(&sum).expect("rebuilt sum after child change");
        assert_ne!(rc_addr(&p2), rc_addr(&p1));

        let sh_a = SkNode::new("ColorShader".into()).unwrap();
        sh_a.set("color".into(), Value::Text("red".into())).unwrap();
        let sh_b = SkNode::new("ColorShader".into()).unwrap();
        sh_b.set("color".into(), Value::Text("blue".into())).unwrap();
        let sh_blend = SkNode::new("Blend".into()).unwrap();
        sh_blend.set("mode".into(), Value::Text("multiply".into())).unwrap();
        sh_blend.set_children(Nodes(vec![sh_a.rc(), sh_b.rc()]));
        let sh_root = make_rect(&sh_blend);
        let sh_get = |n: &SkNode| n.rc().borrow().cache.borrow().blend_shader.as_ref().map(|(_, o)| o.clone());
        sh_root.picture(8., 8.).unwrap();
        let s1 = sh_get(&sh_blend).expect("cached blend shader");
        sh_blend.set("zIndex".into(), Value::Number(1.)).unwrap();
        sh_root.picture(8., 8.).unwrap();
        assert_eq!(sh_get(&sh_blend).as_ref().map(rc_addr), Some(rc_addr(&s1)));
        sh_blend.set("mode".into(), Value::Text("screen".into())).unwrap();
        assert!(sh_get(&sh_blend).is_none());
        sh_root.picture(8., 8.).unwrap();
        let s2 = sh_get(&sh_blend).expect("rebuilt blend shader after mode");
        assert_ne!(rc_addr(&s2), rc_addr(&s1));
        sh_a.set("color".into(), Value::Text("green".into())).unwrap();
        sh_root.picture(8., 8.).unwrap();
        let s3 = sh_get(&sh_blend).expect("rebuilt blend shader after child change");
        assert_ne!(rc_addr(&s3), rc_addr(&s2));

        let f_a = SkNode::new("BlurImageFilter".into()).unwrap();
        f_a.set("blur".into(), Value::Number(1.)).unwrap();
        let f_b = SkNode::new("BlurImageFilter".into()).unwrap();
        f_b.set("blur".into(), Value::Number(2.)).unwrap();
        let f_blend = SkNode::new("Blend".into()).unwrap();
        f_blend.set("mode".into(), Value::Text("srcOver".into())).unwrap();
        f_blend.set_children(Nodes(vec![f_a.rc(), f_b.rc()]));
        let f_root = make_rect(&f_blend);
        let f_get = |n: &SkNode| n.rc().borrow().cache.borrow().blend_image_filter.as_ref().map(|(_, o)| o.clone());
        f_root.picture(8., 8.).unwrap();
        let f1 = f_get(&f_blend).expect("cached blend image filter");
        f_blend.set("zIndex".into(), Value::Number(1.)).unwrap();
        f_root.picture(8., 8.).unwrap();
        assert_eq!(f_get(&f_blend).as_ref().map(rc_addr), Some(rc_addr(&f1)));
        f_blend.set("mode".into(), Value::Text("multiply".into())).unwrap();
        assert!(f_get(&f_blend).is_none());
        f_root.picture(8., 8.).unwrap();
        let f2 = f_get(&f_blend).expect("rebuilt blend image filter after mode");
        assert_ne!(rc_addr(&f2), rc_addr(&f1));
        f_a.set("blur".into(), Value::Number(4.)).unwrap();
        f_root.picture(8., 8.).unwrap();
        let f3 = f_get(&f_blend).expect("rebuilt blend image filter after child change");
        assert_ne!(rc_addr(&f3), rc_addr(&f2));

        let map = SkNode::new("ColorShader".into()).unwrap();
        map.set("color".into(), Value::Text("red".into())).unwrap();
        let disp = SkNode::new("DisplacementMapImageFilter".into()).unwrap();
        disp.set("channelX".into(), Value::Text("r".into())).unwrap();
        disp.set("channelY".into(), Value::Text("g".into())).unwrap();
        disp.set("scale".into(), Value::Number(4.)).unwrap();
        disp.set_children(Nodes(vec![map.rc()]));
        let d_root = make_rect(&disp);
        let d_get = |n: &SkNode| n.rc().borrow().cache.borrow().displacement_map.as_ref().map(|(_, o)| o.clone());
        d_root.picture(8., 8.).unwrap();
        let d1 = d_get(&disp).expect("cached displacement map");
        disp.set("zIndex".into(), Value::Number(1.)).unwrap();
        d_root.picture(8., 8.).unwrap();
        assert_eq!(d_get(&disp).as_ref().map(rc_addr), Some(rc_addr(&d1)));
        disp.set("scale".into(), Value::Number(8.)).unwrap();
        assert!(d_get(&disp).is_none());
        d_root.picture(8., 8.).unwrap();
        let d2 = d_get(&disp).expect("rebuilt displacement map after scale");
        assert_ne!(rc_addr(&d2), rc_addr(&d1));
        disp.set("channelX".into(), Value::Text("b".into())).unwrap();
        assert!(d_get(&disp).is_none());
        d_root.picture(8., 8.).unwrap();
        let d3 = d_get(&disp).expect("rebuilt displacement map after channelX");
        assert_ne!(rc_addr(&d3), rc_addr(&d2));
        map.set("color".into(), Value::Text("blue".into())).unwrap();
        d_root.picture(8., 8.).unwrap();
        let d4 = d_get(&disp).expect("rebuilt displacement map after child change");
        assert_ne!(rc_addr(&d4), rc_addr(&d3));
    }

    #[test]
    fn patch_cache_reuses_and_invalidates() {
        let corner = |x: f64, y: f64| {
            Value::Fields(Box::new([
                ("pos".into(), point_value(x, y)),
                ("c1".into(), point_value(x, y)),
                ("c2".into(), point_value(x, y)),
            ]))
        };
        let corners = Value::List(Box::new([corner(0., 0.), corner(10., 0.), corner(10., 10.), corner(0., 10.)]));
        let red = Color4f::new(1., 0., 0., 1.);
        let blue = Color4f::new(0., 0., 1., 1.);
        let node = SkNode::new("Patch".into()).unwrap();
        node.set("patch".into(), corners.clone()).unwrap();
        node.set("colors".into(), Value::Colors(Box::new([red; 4]))).unwrap();
        node.set(
            "texture".into(),
            Value::Points(Box::new([
                Point::new(0., 0.),
                Point::new(10., 0.),
                Point::new(10., 10.),
                Point::new(0., 10.),
            ])),
        )
        .unwrap();
        let root = root_with(&node);
        assert_eq!(pixel(&root.snapshot(10., 10., 1.).unwrap(), 5, 5), [255, 0, 0, 255]);
        assert!(node.rc().borrow().cache.borrow().patch.is_some());
        node.set("blendMode".into(), Value::Text("dst".into())).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_some());
        node.set("blendMode".into(), Value::Null).unwrap();
        node.set("colors".into(), Value::Colors(Box::new([blue; 4]))).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_none());
        assert_eq!(pixel(&root.snapshot(10., 10., 1.).unwrap(), 5, 5), [0, 0, 255, 255]);
        assert!(node.rc().borrow().cache.borrow().patch.is_some());
        node.set("texture".into(), Value::Null).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_none());
        root.picture(10., 10.).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_some());
        node.set("patch".into(), corners).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_some());
        let shifted = Value::List(Box::new([corner(0., 0.), corner(9., 0.), corner(9., 9.), corner(0., 9.)]));
        node.set("patch".into(), shifted).unwrap();
        assert!(node.rc().borrow().cache.borrow().patch.is_none());
    }

    #[test]
    fn image_svg_picture_cache_reuses_and_invalidates_on_size_and_dom() {
        use crate::objects::SkSvg;
        let svg_of = |color: &str| {
            let text = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="5">
                <rect width="5" height="5" fill="{color}"/></svg>"#
            );
            Instance::new(SkSvg::from_text(text, None, None).unwrap())
        };
        let red = svg_of("red");
        let blue = svg_of("blue");
        let node = SkNode::new("ImageSVG".into()).unwrap();
        node.set("svg".into(), Value::SvgDom(red)).unwrap();
        node.set("x".into(), Value::Number(0.)).unwrap();
        node.set("y".into(), Value::Number(0.)).unwrap();
        node.set("width".into(), Value::Number(5.)).unwrap();
        node.set("height".into(), Value::Number(5.)).unwrap();
        let root = root_with(&node);
        let pic_get = |n: &SkNode| n.rc().borrow().cache.borrow().svg_picture.as_ref().map(|(_, _, _, p)| p.clone());
        let img = root.snapshot(10., 10., 1.).unwrap();
        assert_eq!((pixel(&img, 2, 2), pixel(&img, 7, 2)), (vec![255, 0, 0, 255], vec![0, 0, 0, 0]));
        let first = pic_get(&node).expect("cached svg picture");
        node.set("x".into(), Value::Number(5.)).unwrap();
        let img = root.snapshot(10., 10., 1.).unwrap();
        assert_eq!((pixel(&img, 2, 2), pixel(&img, 7, 2)), (vec![0, 0, 0, 0], vec![255, 0, 0, 255]));
        assert_eq!(pic_get(&node).as_ref().map(rc_addr), Some(rc_addr(&first)));
        node.set("width".into(), Value::Number(10.)).unwrap();
        assert!(pic_get(&node).is_none());
        root.picture(10., 10.).unwrap();
        let second = pic_get(&node).expect("rebuilt after width");
        assert_ne!(rc_addr(&second), rc_addr(&first));
        node.set("height".into(), Value::Number(10.)).unwrap();
        assert!(pic_get(&node).is_none());
        root.picture(10., 10.).unwrap();
        let third = pic_get(&node).expect("rebuilt after height");
        assert_ne!(rc_addr(&third), rc_addr(&second));
        node.set("rect".into(), rect_value(0., 0., 8., 8.)).unwrap();
        assert!(pic_get(&node).is_none());
        root.picture(10., 10.).unwrap();
        let fourth = pic_get(&node).expect("rebuilt after rect");
        assert_ne!(rc_addr(&fourth), rc_addr(&third));
        node.set("svg".into(), Value::SvgDom(blue)).unwrap();
        assert!(pic_get(&node).is_none());
        let img = root.snapshot(10., 10., 1.).unwrap();
        assert_eq!(pixel(&img, 2, 2), [0, 0, 255, 255]);
        assert_ne!(rc_addr(&pic_get(&node).expect("rebuilt after dom")), rc_addr(&fourth));
    }

    #[test]
    fn nested_sibling_effects_do_not_leak_across_scratch_stacks() {
        let cf_sibling = SkNode::new("LinearToSRGBGammaColorFilter".into()).unwrap();
        let cf_only_child = SkNode::new("SRGBToLinearGammaColorFilter".into()).unwrap();
        let bad_lerp = SkNode::new("LerpColorFilter".into()).unwrap();
        bad_lerp.set("t".into(), Value::Number(0.5)).unwrap();
        bad_lerp.set_children(Nodes(vec![cf_only_child.rc()]));
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("width".into(), Value::Number(4.)).unwrap();
        rect.set("height".into(), Value::Number(4.)).unwrap();
        rect.set_children(Nodes(vec![cf_sibling.rc(), bad_lerp.rc()]));
        assert!(root_with(&rect).picture(4., 4.).is_err());

        let cf_a = SkNode::new("LinearToSRGBGammaColorFilter".into()).unwrap();
        let cf_b = SkNode::new("SRGBToLinearGammaColorFilter".into()).unwrap();
        let good_lerp = SkNode::new("LerpColorFilter".into()).unwrap();
        good_lerp.set("t".into(), Value::Number(0.5)).unwrap();
        good_lerp.set_children(Nodes(vec![cf_a.rc(), cf_b.rc()]));
        rect.set_children(Nodes(vec![cf_sibling.rc(), good_lerp.rc()]));
        root_with(&rect).picture(4., 4.).unwrap();
        let cf_a_addr = cf_a.rc().borrow().cache.borrow().color_filter.as_ref().map(rc_addr);
        let cf_b_addr = cf_b.rc().borrow().cache.borrow().color_filter.as_ref().map(rc_addr);
        let cached_lerp = good_lerp
            .rc()
            .borrow()
            .cache
            .borrow()
            .lerp_color_filter
            .as_ref()
            .map(|(a, b, _)| (Some(rc_addr(a)), Some(rc_addr(b))));
        assert_eq!(cached_lerp, Some((cf_a_addr, cf_b_addr)));

        let outer_dash = SkNode::new("DashPathEffect".into()).unwrap();
        outer_dash.set("intervals".into(), Value::Floats(Box::new([1., 1.]))).unwrap();
        let dash = SkNode::new("DashPathEffect".into()).unwrap();
        dash.set("intervals".into(), Value::Floats(Box::new([2., 2.]))).unwrap();
        let zero_corner = SkNode::new("CornerPathEffect".into()).unwrap();
        zero_corner.set("r".into(), Value::Number(0.)).unwrap();
        let discrete = SkNode::new("DiscretePathEffect".into()).unwrap();
        discrete.set("length".into(), Value::Number(2.)).unwrap();
        discrete.set("deviation".into(), Value::Number(1.)).unwrap();
        discrete.set_children(Nodes(vec![zero_corner.rc()]));
        let sum = SkNode::new("SumPathEffect".into()).unwrap();
        sum.set_children(Nodes(vec![dash.rc(), discrete.rc()]));
        rect.set_children(Nodes(vec![outer_dash.rc(), sum.rc()]));
        root_with(&rect).picture(4., 4.).unwrap();
        assert_eq!(sum.rc().borrow().cache.borrow().sum_path_effect.as_ref().map(|(v, _)| v.len()), Some(2));

        let outer_blur = SkNode::new("BlurImageFilter".into()).unwrap();
        outer_blur.set("blur".into(), Value::Number(3.)).unwrap();
        let blur_sib = SkNode::new("BlurImageFilter".into()).unwrap();
        blur_sib.set("blur".into(), Value::Number(1.)).unwrap();
        let map = SkNode::new("ColorShader".into()).unwrap();
        map.set("color".into(), Value::Text("red".into())).unwrap();
        let disp = SkNode::new("DisplacementMapImageFilter".into()).unwrap();
        disp.set("channelX".into(), Value::Text("r".into())).unwrap();
        disp.set("channelY".into(), Value::Text("g".into())).unwrap();
        disp.set("scale".into(), Value::Number(2.)).unwrap();
        disp.set_children(Nodes(vec![map.rc()]));
        let blend = SkNode::new("Blend".into()).unwrap();
        blend.set("mode".into(), Value::Text("srcOver".into())).unwrap();
        blend.set_children(Nodes(vec![blur_sib.rc(), disp.rc()]));
        rect.set_children(Nodes(vec![outer_blur.rc(), blend.rc()]));
        root_with(&rect).picture(4., 4.).unwrap();
        assert_eq!(blend.rc().borrow().cache.borrow().blend_image_filter.as_ref().map(|(v, _)| v.len()), Some(2));

        let shift = SkNode::new("OffsetImageFilter".into()).unwrap();
        shift.set("x".into(), Value::Number(5.)).unwrap();
        let broken_blur = SkNode::new("BlurImageFilter".into()).unwrap();
        let failing = SkNode::new("Rect".into()).unwrap();
        failing.set("width".into(), Value::Number(2.)).unwrap();
        failing.set("height".into(), Value::Number(2.)).unwrap();
        failing.set_children(Nodes(vec![shift.rc(), broken_blur.rc()]));
        let clean = SkNode::new("Rect".into()).unwrap();
        clean.set("width".into(), Value::Number(2.)).unwrap();
        clean.set("height".into(), Value::Number(2.)).unwrap();
        clean.set("color".into(), Value::Text("red".into())).unwrap();
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![failing.rc(), clean.rc()]));
        let drawn = picture_of(&root.0, 10., 4., false).unwrap();
        assert!(!drawn.errors.is_empty());
        let mut surface = raster(10, 4).unwrap();
        surface.canvas().draw_picture(&drawn.picture, None, None);
        let snap = SkImage(surface.image_snapshot());
        assert_eq!((pixel(&snap, 1, 1), pixel(&snap, 6, 1)), (vec![255, 0, 0, 255], vec![0, 0, 0, 0]));
    }

    #[test]
    fn present_returns_none_when_clean_and_errors_when_invalid() {
        let valid = SkNode::new("Rect".into()).unwrap();
        valid.set("width".into(), Value::Number(4.)).unwrap();
        valid.set("height".into(), Value::Number(4.)).unwrap();
        assert_eq!(root_with(&valid).present(u32::MAX, 4., 4.), Ok(None));

        let invalid = SkNode::new("Rect".into()).unwrap();
        assert!(matches!(root_with(&invalid).present(u32::MAX, 4., 4.), Ok(Some(errs)) if !errs.is_empty()));
    }

    fn make_rect(x: f64, y: f64, w: f64, h: f64, color: &str) -> SkNode {
        let rect = SkNode::new("Rect".into()).unwrap();
        rect.set("x".into(), Value::Number(x)).unwrap();
        rect.set("y".into(), Value::Number(y)).unwrap();
        rect.set("width".into(), Value::Number(w)).unwrap();
        rect.set("height".into(), Value::Number(h)).unwrap();
        rect.set("color".into(), Value::Text(color.into())).unwrap();
        rect
    }

    fn make_cacheable_group(color: &str) -> (SkNode, Vec<SkNode>) {
        let group = SkNode::new("Group".into()).unwrap();
        let children: Vec<SkNode> = (0..4).map(|i| make_rect(i as f64 * 2., 0., 2., 2., color)).collect();
        group.set_children(Nodes(children.iter().map(SkNode::rc).collect()));
        (group, children)
    }

    fn warm_until_cached(root: &SkNode, w: f32, h: f32) {
        for _ in 0..=SUBTREE_CACHE_CLEAN_FRAMES {
            root.picture(w, h).unwrap();
        }
    }

    fn has_subtree_picture(node: &SkNode) -> bool {
        node.rc().borrow().cache.borrow().subtree_picture.is_some()
    }

    fn is_dirty(node: &SkNode) -> bool {
        node.rc().borrow().subtree_dirty.get()
    }

    struct LruCapGuard(Option<usize>);

    impl LruCapGuard {
        fn set(cap: usize) -> Self {
            let prev = SUBTREE_LRU.with(|lru| lru.borrow_mut().max_bytes_override.replace(cap));
            Self(prev)
        }
    }

    impl Drop for LruCapGuard {
        fn drop(&mut self) {
            SUBTREE_LRU.with(|lru| lru.borrow_mut().max_bytes_override = self.0);
        }
    }

    #[test]
    fn dirty_propagation_stops_at_already_dirty_ancestor() {
        let grandparent = SkNode::new("Group".into()).unwrap();
        let parent = SkNode::new("Group".into()).unwrap();
        let child = make_rect(0., 0., 4., 4., "red");
        parent.set_children(Nodes(vec![child.rc()]));
        grandparent.set_children(Nodes(vec![parent.rc()]));
        grandparent.picture(10., 10.).unwrap();
        assert!(!is_dirty(&grandparent));
        assert!(!is_dirty(&parent));
        assert!(!is_dirty(&child));

        parent.rc().borrow().subtree_dirty.set(true);
        child.set("width".into(), Value::Number(6.)).unwrap();
        assert!(is_dirty(&child));
        assert!(is_dirty(&parent));
        assert!(!is_dirty(&grandparent));
    }

    #[test]
    fn z_index_change_marks_parent_dirty() {
        let (group, children) = make_cacheable_group("red");
        let root = root_with(&group);
        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group));

        children[0].set("zIndex".into(), Value::Number(2.)).unwrap();
        assert!(is_dirty(&group));
        assert!(is_dirty(&root));
        assert!(!has_subtree_picture(&group));

        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group));
        children[0].set("zIndex".into(), Value::Number(2.)).unwrap();
        assert!(!is_dirty(&group));
        assert!(has_subtree_picture(&group));
    }

    #[test]
    fn set_children_and_shared_child_propagate_dirty() {
        let (group_a, mut children_a) = make_cacheable_group("red");
        let (group_b, _) = make_cacheable_group("blue");
        let shared = make_rect(0., 0., 4., 4., "green");
        let mut list_a: Vec<NodeRc> = children_a.iter().map(SkNode::rc).collect();
        list_a.push(shared.rc());
        group_a.set_children(Nodes(list_a.clone()));
        let group_b_children: Vec<NodeRc> =
            (0..4).map(|i| make_rect(i as f64 * 2., 0., 2., 2., "blue").rc()).chain([shared.rc()]).collect();
        group_b.set_children(Nodes(group_b_children));
        let root = SkNode::new("Group".into()).unwrap();
        root.set_children(Nodes(vec![group_a.rc(), group_b.rc()]));
        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group_a));
        assert!(has_subtree_picture(&group_b));

        group_a.set_children(Nodes(list_a.clone()));
        assert!(!is_dirty(&group_a));
        assert!(has_subtree_picture(&group_a));

        shared.set("color".into(), Value::Text("yellow".into())).unwrap();
        assert!(is_dirty(&group_a));
        assert!(is_dirty(&group_b));
        assert!(!has_subtree_picture(&group_a));
        assert!(!has_subtree_picture(&group_b));

        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group_a));
        assert!(has_subtree_picture(&group_b));

        children_a.swap(0, 1);
        let reordered: Vec<NodeRc> = children_a.iter().map(SkNode::rc).chain([shared.rc()]).collect();
        group_a.set_children(Nodes(reordered));
        assert!(is_dirty(&group_a));
        assert!(!has_subtree_picture(&group_a));

        warm_until_cached(&root, 10., 10.);
        let removed_shared: Vec<NodeRc> = children_a.iter().map(SkNode::rc).collect();
        group_a.set_children(Nodes(removed_shared));
        assert!(is_dirty(&group_a));
        assert!(!has_subtree_picture(&group_a));

        warm_until_cached(&root, 10., 10.);
        shared.set("width".into(), Value::Number(8.)).unwrap();
        assert!(!is_dirty(&group_a));
        assert!(is_dirty(&group_b));
        assert!(has_subtree_picture(&group_a));
        assert!(!has_subtree_picture(&group_b));

        let extra = make_rect(0., 0., 1., 1., "white");
        let with_extra: Vec<NodeRc> = children_a.iter().map(SkNode::rc).chain([extra.rc()]).collect();
        group_a.set_children(Nodes(with_extra));
        assert!(is_dirty(&group_a));
        assert!(!has_subtree_picture(&group_a));
    }

    #[test]
    fn same_scalar_or_bytes_and_custom_prop_do_not_dirty_subtree() {
        let (group, children) = make_cacheable_group("red");
        let root = root_with(&group);
        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group));

        children[0].set("color".into(), Value::Text("red".into())).unwrap();
        children[0].set("width".into(), Value::Number(2.)).unwrap();
        children[0].set("customFlag".into(), Value::Bool(true)).unwrap();
        assert!(!is_dirty(&children[0]));
        assert!(!is_dirty(&group));
        assert!(!is_dirty(&root));
        assert!(has_subtree_picture(&group));
    }

    #[test]
    fn external_mutations_invalidate_cached_subtree() {
        use crate::{args::ColorArg, canvas::SkSurface};

        let paint = Instance::new(SkPaint::new());
        paint.with_mut(|p| p.set_color(ColorArg(Color4f::new(1., 0., 0., 1.))));
        let p_rect = SkNode::new("Rect".into()).unwrap();
        p_rect.set("width".into(), Value::Number(10.)).unwrap();
        p_rect.set("height".into(), Value::Number(10.)).unwrap();
        p_rect.set("paint".into(), Value::Paint(paint.clone())).unwrap();
        let p_group = SkNode::new("Group".into()).unwrap();
        p_group.set_children(Nodes(vec![
            p_rect.rc(),
            make_rect(0., 0., 1., 1., "black").rc(),
            make_rect(1., 0., 1., 1., "black").rc(),
            make_rect(2., 0., 1., 1., "black").rc(),
        ]));
        let p_root = root_with(&p_group);
        warm_until_cached(&p_root, 10., 10.);
        assert!(has_subtree_picture(&p_group));
        assert_eq!(paint.with(SkPaint::gen_strong_count), 1);
        assert_eq!(pixel(&p_root.snapshot(10., 10., 1.).unwrap(), 8, 8), [255, 0, 0, 255]);
        paint.with_mut(|p| p.set_color(ColorArg(Color4f::new(0., 0., 1., 1.))));
        assert_eq!(pixel(&p_root.snapshot(10., 10., 1.).unwrap(), 8, 8), [0, 0, 255, 255]);
        assert!(!has_subtree_picture(&p_group));

        let font = Instance::new(SkFont::new(None, Some(10.)));
        let text = SkNode::new("Text".into()).unwrap();
        text.set("font".into(), Value::Font(font.clone())).unwrap();
        text.set("text".into(), Value::Text("A".into())).unwrap();
        text.set("x".into(), Value::Number(0.)).unwrap();
        text.set("y".into(), Value::Number(16.)).unwrap();
        let f_group = SkNode::new("Group".into()).unwrap();
        f_group.set_children(Nodes(vec![
            text.rc(),
            make_rect(0., 0., 1., 1., "red").rc(),
            make_rect(1., 0., 1., 1., "red").rc(),
            make_rect(2., 0., 1., 1., "red").rc(),
        ]));
        let f_root = root_with(&f_group);
        warm_until_cached(&f_root, 40., 40.);
        assert!(has_subtree_picture(&f_group));
        assert_eq!(font.with(SkFont::gen_strong_count), 1);
        font.with_mut(|f| f.set_size(24.));
        reset_subtree_cache_stats();
        f_root.picture(40., 40.).unwrap();
        assert_eq!(subtree_cache_stats().0, 0);
        assert!(!has_subtree_picture(&f_group));

        let matrix = Instance::new(SkMatrix::new(None));
        let m_group = SkNode::new("Group".into()).unwrap();
        let m_rect = make_rect(0., 0., 4., 4., "red");
        m_rect.set("matrix".into(), Value::Matrix(matrix.clone())).unwrap();
        m_group.set_children(Nodes(vec![
            m_rect.rc(),
            make_rect(0., 6., 1., 1., "green").rc(),
            make_rect(1., 6., 1., 1., "green").rc(),
            make_rect(2., 6., 1., 1., "green").rc(),
        ]));
        let m_root = root_with(&m_group);
        warm_until_cached(&m_root, 12., 12.);
        assert!(has_subtree_picture(&m_group));
        assert_eq!(matrix.with(SkMatrix::gen_strong_count), 1);
        assert_eq!(pixel(&m_root.snapshot(12., 12., 1.).unwrap(), 1, 1), [255, 0, 0, 255]);
        SkMatrix::translate(matrix, 6., 0.);
        let img = m_root.snapshot(12., 12., 1.).unwrap();
        assert_eq!((pixel(&img, 1, 1), pixel(&img, 7, 1)), (vec![0, 0, 0, 0], vec![255, 0, 0, 255]));
        assert!(!has_subtree_picture(&m_group));

        let red = SkSurface::make(4, 4).unwrap();
        red.get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::RED);
            })
            .unwrap();
        let blue = SkSurface::make(4, 4).unwrap();
        blue.get_canvas()
            .draw(|c| {
                c.clear(skia_safe::Color::BLUE);
            })
            .unwrap();
        let output = red.make_image_snapshot(None, None).unwrap();
        let img_node = SkNode::new("Image".into()).unwrap();
        img_node.set("image".into(), Value::Image(output.clone())).unwrap();
        img_node.set("width".into(), Value::Number(4.)).unwrap();
        img_node.set("height".into(), Value::Number(4.)).unwrap();
        let i_group = SkNode::new("Group".into()).unwrap();
        i_group.set_children(Nodes(vec![
            img_node.rc(),
            make_rect(4., 0., 1., 1., "green").rc(),
            make_rect(5., 0., 1., 1., "green").rc(),
            make_rect(6., 0., 1., 1., "green").rc(),
        ]));
        let i_root = root_with(&i_group);
        warm_until_cached(&i_root, 10., 10.);
        assert!(has_subtree_picture(&i_group));
        assert_eq!(pixel(&i_root.snapshot(10., 10., 1.).unwrap(), 2, 2), [255, 0, 0, 255]);
        blue.make_image_snapshot(None, Some(output)).unwrap();
        assert_eq!(pixel(&i_root.snapshot(10., 10., 1.).unwrap(), 2, 2), [0, 0, 255, 255]);
        assert!(!has_subtree_picture(&i_group));
    }

    #[test]
    fn subtree_cache_skips_backdrop_filter_skottie_and_parent_paint() {
        let blur = SkNode::new("BlurImageFilter".into()).unwrap();
        blur.set("blur".into(), Value::Number(2.)).unwrap();
        let backdrop = SkNode::new("BackdropFilter".into()).unwrap();
        backdrop.set_children(Nodes(vec![blur.rc()]));
        let (bd_group, bd_children) = make_cacheable_group("red");
        let mut bd_list: Vec<NodeRc> = bd_children.iter().map(SkNode::rc).collect();
        bd_list.push(backdrop.rc());
        bd_group.set_children(Nodes(bd_list));
        let bd_root = root_with(&bd_group);
        warm_until_cached(&bd_root, 10., 10.);
        assert!(!has_subtree_picture(&bd_group));

        let skottie = SkNode::new("Skottie".into()).unwrap();
        let (sk_group, sk_children) = make_cacheable_group("red");
        let mut sk_list: Vec<NodeRc> = sk_children.iter().map(SkNode::rc).collect();
        sk_list.push(skottie.rc());
        sk_group.set_children(Nodes(sk_list));
        let sk_root = root_with(&sk_group);
        warm_until_cached(&sk_root, 10., 10.);
        assert!(!has_subtree_picture(&sk_group));

        let paint_decl = SkNode::new("Paint".into()).unwrap();
        paint_decl.set("color".into(), Value::Text("blue".into())).unwrap();
        let inner = SkNode::new("Group".into()).unwrap();
        inner.set_children(Nodes((0..4).map(|i| make_rect(i as f64 * 2., 0., 2., 2., "red").rc()).collect()));
        let outer = SkNode::new("Group".into()).unwrap();
        outer.set_children(Nodes(vec![paint_decl.rc(), inner.rc()]));
        let root = root_with(&outer);
        warm_until_cached(&root, 10., 10.);
        assert!(!has_subtree_picture(&inner));
        assert!(!has_subtree_picture(&outer));

        let leaking = SkNode::new("Group".into()).unwrap();
        let extra_paint = SkNode::new("Paint".into()).unwrap();
        extra_paint.set("color".into(), Value::Text("blue".into())).unwrap();
        let mut leaking_list: Vec<NodeRc> = (0..4).map(|_| SkNode::new("BoxShadow".into()).unwrap().rc()).collect();
        leaking_list.push(extra_paint.rc());
        leaking.set_children(Nodes(leaking_list));
        let trailing = SkNode::new("Rect".into()).unwrap();
        trailing.set("x".into(), Value::Number(0.)).unwrap();
        trailing.set("y".into(), Value::Number(4.)).unwrap();
        trailing.set("width".into(), Value::Number(4.)).unwrap();
        trailing.set("height".into(), Value::Number(4.)).unwrap();
        let leak_root = SkNode::new("Group".into()).unwrap();
        leak_root.set_children(Nodes(vec![leaking.rc(), trailing.rc()]));
        warm_until_cached(&leak_root, 10., 10.);
        assert!(!has_subtree_picture(&leaking));
        assert_eq!(pixel(&leak_root.snapshot(10., 10., 1.).unwrap(), 2, 6), [0, 0, 255, 255]);
    }

    #[test]
    fn subtree_cache_key_includes_share_gpu_and_reads_target_rules() {
        let (group, children) = make_cacheable_group("red");
        children[0].set("blendMode".into(), Value::Text("multiply".into())).unwrap();
        let root = root_with(&group);
        for _ in 0..=SUBTREE_CACHE_CLEAN_FRAMES {
            assert!(picture_of(&root.0, 10., 10., false).unwrap().reads_target);
        }
        assert!(has_subtree_picture(&group));

        reset_subtree_cache_stats();
        let drawn = picture_of(&root.0, 10., 10., false).unwrap();
        assert!(drawn.reads_target);
        assert_eq!(subtree_cache_stats().0, 1);

        let isolated = SkNode::new("Group".into()).unwrap();
        isolated.set("layer".into(), Value::Bool(true)).unwrap();
        isolated.set_children(Nodes(vec![group.rc()]));
        let isolated_root = root_with(&isolated);
        reset_subtree_cache_stats();
        let drawn_isolated = picture_of(&isolated_root.0, 10., 10., false).unwrap();
        assert!(!drawn_isolated.reads_target);
        assert_eq!(subtree_cache_stats().0, 1);

        reset_subtree_cache_stats();
        picture_of(&root.0, 10., 10., true).unwrap();
        assert_eq!(subtree_cache_stats().0, 0);
        assert!(!has_subtree_picture(&group));

        warm_until_cached(&root, 10., 10.);
        assert!(has_subtree_picture(&group));
        let tinted_parent = SkNode::new("Group".into()).unwrap();
        tinted_parent.set("opacity".into(), Value::Number(0.5)).unwrap();
        tinted_parent.set_children(Nodes(vec![group.rc()]));
        let tinted_root = root_with(&tinted_parent);
        reset_subtree_cache_stats();
        picture_of(&tinted_root.0, 10., 10., false).unwrap();
        assert_eq!(subtree_cache_stats().0, 0);
        assert!(!has_subtree_picture(&group));
    }

    #[test]
    fn subtree_cache_does_not_swallow_or_cache_errors() {
        let (group, mut children) = make_cacheable_group("red");
        let bad_rect = SkNode::new("Rect".into()).unwrap();
        let mut list: Vec<NodeRc> = children.drain(..).map(|c| c.rc()).collect();
        list.push(bad_rect.rc());
        group.set_children(Nodes(list));
        let root = root_with(&group);
        for _ in 0..=SUBTREE_CACHE_CLEAN_FRAMES {
            assert!(root.picture(10., 10.).is_err());
        }
        assert!(!has_subtree_picture(&group));
        assert!(root.picture(10., 10.).is_err());
    }

    #[test]
    fn subtree_cache_lru_evicts_oldest_over_byte_cap() {
        let (g1, _) = make_cacheable_group("red");
        let (g2, _) = make_cacheable_group("green");
        let (g3, _) = make_cacheable_group("blue");
        let r1 = root_with(&g1);
        let r2 = root_with(&g2);
        let r3 = root_with(&g3);

        warm_until_cached(&r1, 10., 10.);
        let single_bytes = g1.rc().borrow().cache.borrow().subtree_picture.as_ref().unwrap().approx_bytes;
        assert!(single_bytes > 0);
        let _guard = LruCapGuard::set(single_bytes * 2);

        warm_until_cached(&r2, 10., 10.);
        assert!(has_subtree_picture(&g1));
        assert!(has_subtree_picture(&g2));

        r1.picture(10., 10.).unwrap();
        warm_until_cached(&r3, 10., 10.);
        assert!(has_subtree_picture(&g1));
        assert!(!has_subtree_picture(&g2));
        assert!(has_subtree_picture(&g3));
        assert!(subtree_cache_stats().2 <= single_bytes * 2);
    }

    #[test]
    fn subtree_cache_preserves_inverse_winding_and_fill() {
        let fill = SkNode::new("Fill".into()).unwrap();
        fill.set("color".into(), Value::Text("green".into())).unwrap();
        let inv = SkNode::new("Path".into()).unwrap();
        inv.set("path".into(), Value::Text("M2 2 H8 V8 H2 Z".into())).unwrap();
        inv.set("fillType".into(), Value::Text("inverseWinding".into())).unwrap();
        inv.set("color".into(), Value::Text("red".into())).unwrap();
        let group = SkNode::new("Group".into()).unwrap();
        group.set_children(Nodes(vec![
            fill.rc(),
            inv.rc(),
            make_rect(1., 1., 1., 1., "blue").rc(),
            make_rect(8., 8., 1., 1., "blue").rc(),
        ]));
        let warm_root = root_with(&group);
        let cold_fill = SkNode::new("Fill".into()).unwrap();
        cold_fill.set("color".into(), Value::Text("green".into())).unwrap();
        let cold_inv = SkNode::new("Path".into()).unwrap();
        cold_inv.set("path".into(), Value::Text("M2 2 H8 V8 H2 Z".into())).unwrap();
        cold_inv.set("fillType".into(), Value::Text("inverseWinding".into())).unwrap();
        cold_inv.set("color".into(), Value::Text("red".into())).unwrap();
        let cold_group = SkNode::new("Group".into()).unwrap();
        cold_group.set_children(Nodes(vec![
            cold_fill.rc(),
            cold_inv.rc(),
            make_rect(1., 1., 1., 1., "blue").rc(),
            make_rect(8., 8., 1., 1., "blue").rc(),
        ]));
        let cold_root = root_with(&cold_group);

        warm_until_cached(&warm_root, 10., 10.);
        assert!(has_subtree_picture(&group));
        let cached_img = warm_root.snapshot(10., 10., 1.).unwrap();
        let uncached_img = cold_root.snapshot(10., 10., 1.).unwrap();
        assert_eq!(read_pixels_of(&cached_img), read_pixels_of(&uncached_img));
    }

    fn read_pixels_of(image: &SkImage) -> Vec<u8> {
        crate::objects::read_pixels(&image.0).unwrap()
    }
}
