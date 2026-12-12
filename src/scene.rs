use std::{
    borrow::Cow,
    cell::{RefCell, RefMut},
    rc::Rc,
};

use nsh_core::{
    element::{JsHost, JsIn, JsOwned, PropError, TsTypes},
    prelude::*,
};
use skia_safe::{
    BlendMode, Canvas, ClipOp, Color4f, ColorFilter, ImageFilter, MaskFilter, Matrix, Paint, PathEffect, Picture,
    Point, RRect, RSXform, Rect, SamplingOptions, Shader, TextBlob,
    canvas::{SaveLayerRec, SrcRectConstraint},
    color_filters, dash_path_effect, gradient, image_filters, path_1d_path_effect, path_2d_path_effect, shaders,
};

use crate::{
    args::enums,
    canvas::{SkCanvas, atlas_on, default_blend, four_colors, raster, record, svg_on},
    objects::{SkImage, SkPicture, SkRuntimeEffect, get, noise, set_uniform, vertices, with_gradient},
    paint::{new_paint, set_plus_darker},
    path::{Stroke, done, stroked, trimmed},
    prop::{KnownKey as P, PAINT_MASK},
    value::{Value, sampling_of},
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
    families: u16,
    cache: RefCell<Cache>,
    errors: Vec<String>,
}

#[derive(Default)]
struct Cache {
    path: Option<skia_safe::Path>,
    glyphs: Option<(Vec<u16>, Vec<Point>)>,
    atlas: Option<(Vec<Rect>, Vec<RSXform>)>,
    mask: Option<Option<MaskFilter>>,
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
pub struct Nodes(Vec<NodeRc>);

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
    errors: Vec<String>,
    reads_target: bool,
}

fn picture_of(root: &NodeRc, width: f32, height: f32, on_active_gpu: bool) -> Res<Drawn> {
    let (mut errors, mut reads_target) = (Vec::new(), false);
    let picture = record(Rect::from_wh(width, height), |canvas| {
        let mut ctx = Ctx {
            canvas,
            declarations: Vec::new(),
            errors: &mut errors,
            share_gpu: on_active_gpu,
            reads_target: false,
        };
        let base = Level { paint: new_paint(), opacity: 1.0 };
        ctx.children(root.borrow().children.iter(), &base);
        reads_target = ctx.reads_target;
        Ok(())
    })?;
    root.borrow_mut().errors.clone_from(&errors);
    Ok(Drawn { picture, errors, reads_target })
}

fn reads_target(paint: &Paint) -> bool {
    paint.as_blend_mode() != Some(BlendMode::SrcOver)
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
        let mut node = self.0.borrow_mut();
        node.children = children.0;
        node.drawing = drawing;
        node.families = families;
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
    pub fn present(&self, id: u32, width: f32, height: f32) -> Result<Vec<String>, String> {
        let drawn = picture_of(&self.0, width, height, false)?;
        crate::view::show(id, drawn.picture, drawn.reads_target);
        Ok(drawn.errors)
    }
}

impl SkNode {
    fn set_known(&self, key: P, value: Value) -> Result<(), String> {
        let value = value.prepared(key)?;
        self.0.borrow_mut().put(key, value);
        Ok(())
    }
}

impl Node {
    fn put(&mut self, key: P, value: Value) {
        *self.cache.get_mut() = Cache::default();
        if key == P::ZIndex {
            self.z_index = value.number().unwrap_or(0.0);
        }
        let at = if self.present & key.bit() == 0 { None } else { self.props.iter().position(|(k, _)| *k == key) };
        match (at, value) {
            (Some(i), Value::Null) => {
                self.props.swap_remove(i);
                self.present &= !key.bit();
            }
            (Some(i), value) => self.props[i].1 = value,
            (None, Value::Null) => {}
            (None, value) => {
                self.props.push((key, value));
                self.present |= key.bit();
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
    fn matrix(&self) -> Res<Option<Matrix>> {
        let m = if let Some(m) = self.get(P::Matrix) {
            m.matrix().ok_or_else(|| self.missing(P::Matrix, "a matrix"))?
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

fn compose<T>(stack: &mut Vec<T>, f: impl FnOnce(T, T) -> Option<T>) {
    if stack.len() > 1 {
        let (Some(outer), Some(inner)) = (stack.pop(), stack.pop()) else { return };
        stack.extend(f(outer, inner));
    }
}

fn fold<T>(stack: Vec<T>, f: impl Fn(T, T) -> Option<T>) -> Option<T> {
    let mut items = stack.into_iter().rev();
    let last = items.next()?;
    items.try_fold(last, |inner, outer| f(outer, inner))
}

fn push_color_filters<'a>(nodes: impl Iterator<Item = &'a NodeRc>, stack: &mut Vec<ColorFilter>) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        push_color_filters(node.children.iter(), stack)?;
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
            Kind::LerpColorFilter => {
                let (Some(second), Some(first)) = (stack.pop(), stack.pop()) else {
                    return Err("<Lerp> needs two color filters".into());
                };
                color_filters::lerp(node.need(P::T)?, first, second)
            }
            Kind::LinearToSRGBGammaColorFilter => Some(color_filters::linear_to_srgb_gamma()),
            Kind::SRGBToLinearGammaColorFilter => Some(color_filters::srgb_to_linear_gamma()),
            _ => Some(skia_safe::luma_color_filter::new()),
        };
        stack.push(made.ok_or_else(|| none("color filter", &node))?);
        if node.kind != Kind::LerpColorFilter && !node.children.is_empty() {
            compose(stack, color_filters::compose);
        }
    }
    Ok(())
}

fn push_path_effects<'a>(nodes: impl Iterator<Item = &'a NodeRc>, stack: &mut Vec<PathEffect>) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        push_path_effects(node.children.iter(), stack)?;
        let matrix = || node.get(P::Matrix).and_then(Value::matrix).ok_or_else(|| node.missing(P::Matrix, "a matrix"));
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
                r if r <= 0. => continue,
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
            _ => fold(std::mem::take(stack), |outer, inner| Some(PathEffect::sum(outer, inner))),
        };
        stack.push(made.ok_or_else(|| none("path effect", &node))?);
        if node.kind != Kind::SumPathEffect && !node.children.is_empty() {
            compose(stack, |outer, inner| Some(PathEffect::compose(outer, inner)));
        }
    }
    Ok(())
}

fn push_shaders<'a>(nodes: impl Iterator<Item = &'a NodeRc>, stack: &mut Vec<Shader>, share_gpu: bool) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        let first = stack.len();
        push_shaders(node.children.iter(), stack, share_gpu)?;
        let made = shader(&node, &stack[first..], share_gpu)?;
        stack.truncate(first);
        stack.extend(made);
    }
    Ok(())
}

fn gradient_of(
    node: &Node,
    make: impl FnOnce(&gradient::Gradient<'_>, Option<&Matrix>) -> Option<Shader>,
) -> Res<Shader> {
    let colors = node.colors()?.ok_or_else(|| node.missing(P::Colors, "a list of colors"))?;
    let positions = node.floats(P::Positions)?;
    let mode = node.tile(P::Mode, skia_safe::TileMode::Clamp)?;
    let flags = node.num_or(P::Flags, 0.) as u32;
    let m = node.matrix()?;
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

fn shader(node: &Node, children: &[Shader], share_gpu: bool) -> Res<Option<Shader>> {
    let made = match node.kind {
        Kind::Shader => {
            let Some(Value::Effect(effect)) = node.get(P::Source) else {
                return Err(node.missing(P::Source, "a runtime effect"));
            };
            let m = node.matrix()?;
            return effect.with(|e| {
                let numbers = uniforms(e, node.get(P::Uniforms))?;
                e.shader(&numbers, children, m.as_ref()).map(Some)
            });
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
            Some(gradient_of(node, |g, m| gradient::shaders::linear_gradient(points, g, m))?)
        }
        Kind::RadialGradient => {
            let circle = (node.point(P::C)?, node.need(P::R)?);
            Some(gradient_of(node, |g, m| gradient::shaders::radial_gradient(circle, g, m))?)
        }
        Kind::SweepGradient => {
            let (c, angles) = (node.point(P::C)?, (node.num_or(P::Start, 0.), node.num_or(P::End, 360.)));
            Some(gradient_of(node, |g, m| gradient::shaders::sweep_gradient(c, angles, g, m))?)
        }
        Kind::TwoPointConicalGradient => {
            let start = (node.point(P::Start)?, node.need(P::StartR)?);
            let end = (node.point(P::End)?, node.need(P::EndR)?);
            Some(gradient_of(node, |g, m| gradient::shaders::two_point_conical_gradient(start, end, g, m))?)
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
            if let Some(own) = node.matrix()? {
                m.pre_concat(&own);
            }
            let decal = skia_safe::TileMode::Decal;
            let tiles = (node.tile(P::Tx, decal)?, node.tile(P::Ty, decal)?);
            image.to_shader(tiles, node.sampling()?, &m)
        }
        Kind::Blend => {
            let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
            match fold(children.to_vec(), |outer, inner| Some(shaders::blend(mode, outer, inner))) {
                None => return Ok(None),
                made => made,
            }
        }
        _ => return Err(format!("<{:?}> is no shader", node.kind)),
    };
    made.map(Some).ok_or_else(|| none("shader", node))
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

fn push_image_filters<'a>(
    nodes: impl Iterator<Item = &'a NodeRc>,
    stack: &mut Vec<ImageFilter>,
    shader_stack: &mut Vec<Shader>,
    share_gpu: bool,
) -> Res<()> {
    for node in nodes {
        let node = node.borrow();
        if node.family() == Family::Shaders {
            let first = shader_stack.len();
            push_shaders(node.children.iter(), shader_stack, share_gpu)?;
            let made = shader(&node, &shader_stack[first..], share_gpu)?;
            shader_stack.truncate(first);
            shader_stack.extend(made);
            continue;
        }
        push_image_filters(node.children.iter(), stack, shader_stack, share_gpu)?;
        let made = match node.kind {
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
            Kind::OffsetImageFilter => {
                image_filters::offset((node.num_or(P::X, 0.), node.num_or(P::Y, 0.)), None, None)
            }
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
            Kind::DisplacementMapImageFilter => {
                let channel = |key: P| -> Res<_> {
                    node.one_of(key, CHANNELS, enums::channel)?.ok_or_else(|| node.missing(key, "r, g, b or a"))
                };
                let channels = (channel(P::ChannelX)?, channel(P::ChannelY)?);
                let Some(map) = shader_stack.pop() else { continue };
                let map = image_filters::shader(map, None);
                image_filters::displacement_map(channels, node.need(P::Scale)?, map, None, None)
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
                            let mut numbers = Vec::new();
                            value.flatten(&mut numbers);
                            set_uniform(&mut builder, u.name(), &numbers)?;
                        }
                    }
                    Ok(image_filters::runtime_shader(&builder, "", None))
                })?
            }
            _ => {
                let mode = node.blend(P::Mode)?.ok_or_else(|| node.missing(P::Mode, "a blend mode"))?;
                fold(std::mem::take(stack), |outer, inner| image_filters::blend(mode, outer, inner, None))
            }
        };
        stack.push(made.ok_or_else(|| none("image filter", &node))?);
        if node.kind != Kind::Blend && !node.children.is_empty() {
            compose(stack, image_filters::compose);
        }
    }
    Ok(())
}

fn mask_filter(node: &Node) -> Res<Option<MaskFilter>> {
    let Some(mask) = node.of(Family::MaskFilters).last() else { return Ok(None) };
    let mask = mask.borrow();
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
}

fn set_paint(level: &mut Level, node: &Node, standalone: bool) -> Res<()> {
    if !node.has_paint() {
        return Ok(());
    }
    if let Some(Value::Paint(paint)) = node.get(P::Paint) {
        level.paint = paint.with(|p| p.0.clone());
        let alpha = level.paint.alpha_f();
        level.paint.set_alpha_f((alpha * level.opacity).clamp(0., 1.));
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

struct Effects {
    color_filters: Vec<ColorFilter>,
    image_filters: Vec<ImageFilter>,
    mask: Option<MaskFilter>,
    shaders: Vec<Shader>,
    path_effects: Vec<PathEffect>,
}

impl Effects {
    fn of(node: &Node, share_gpu: bool) -> Res<Self> {
        let mut e = Effects {
            color_filters: Vec::new(),
            image_filters: Vec::new(),
            mask: None,
            shaders: Vec::new(),
            path_effects: Vec::new(),
        };
        if node.has(Family::ColorFilters) {
            push_color_filters(node.of(Family::ColorFilters), &mut e.color_filters)?;
        }
        if node.has(Family::ImageFilters) {
            push_image_filters(node.of(Family::ImageFilters), &mut e.image_filters, &mut e.shaders, share_gpu)?;
        }
        if node.has(Family::MaskFilters) {
            e.mask = mask_filter(node)?;
        }
        if node.has(Family::Shaders) {
            push_shaders(node.of(Family::Shaders), &mut e.shaders, share_gpu)?;
        }
        if node.has(Family::PathEffects) {
            push_path_effects(node.of(Family::PathEffects), &mut e.path_effects)?;
        }
        Ok(e)
    }

    fn apply(self, paint: &mut Paint) {
        if let Some(mask) = self.mask {
            paint.set_mask_filter(mask);
        }
        if let Some(f) = fold(self.color_filters, color_filters::compose) {
            paint.set_color_filter(f);
        }
        if let Some(shader) = self.shaders.into_iter().next_back() {
            paint.set_shader(shader);
        }
        if let Some(f) = fold(self.image_filters, image_filters::compose) {
            paint.set_image_filter(f);
        }
        if let Some(e) = fold(self.path_effects, |outer, inner| Some(PathEffect::compose(outer, inner))) {
            paint.set_path_effect(e);
        }
    }
}

struct Ctx<'a> {
    canvas: &'a Canvas,
    declarations: Vec<Paint>,
    errors: &'a mut Vec<String>,
    share_gpu: bool,
    reads_target: bool,
}

impl Ctx<'_> {
    fn children<'n>(&mut self, nodes: impl Iterator<Item = &'n NodeRc> + Clone, level: &Level) {
        let z = |n: &NodeRc| n.borrow().z_index;
        if nodes.clone().all(|n| z(n) == 0.0) {
            nodes.for_each(|node| self.child(node, level));
            return;
        }
        let mut sorted: Vec<(f32, &NodeRc)> = nodes.map(|n| (z(n), n)).collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        sorted.into_iter().for_each(|(_, node)| self.child(node, level));
    }

    fn child(&mut self, node: &NodeRc, level: &Level) {
        let saves = self.canvas.save_count();
        if let Err(e) = self.node(&node.borrow(), level) {
            self.canvas.restore_to_count(saves);
            self.errors.push(e);
        }
    }

    fn node(&mut self, node: &Node, parent: &Level) -> Res<()> {
        let mut own = None;
        let has_effects = node.families & EFFECTS != 0;
        if has_effects || node.has_paint() {
            let mut level = parent.clone();
            set_paint(&mut level, node, false)?;
            let mut effects = Effects::of(node, self.share_gpu)?;
            if node.kind == Kind::BackdropFilter {
                self.backdrop(&mut effects);
            } else {
                effects.apply(&mut level.paint);
                own = Some(level);
            }
        }
        let level = own.as_ref().unwrap_or(parent);
        for paint in node.of(Family::Paints) {
            let paint = paint.borrow();
            let mut declared = Level { paint: new_paint(), opacity: level.opacity };
            set_paint(&mut declared, &paint, true)?;
            Effects::of(&paint, self.share_gpu)?.apply(&mut declared.paint);
            self.declarations.push(declared.paint);
        }
        let saves = self.canvas.save_count();
        if node.kind == Kind::Layer {
            let paint = self.declarations.pop();
            self.reads_target |= paint.as_ref().is_some_and(reads_target);
            save_layer(self.canvas, paint.as_ref());
        }
        self.ctm(node)?;
        self.drawing(node, level)?;
        self.children(node.drawing.iter(), level);
        self.canvas.restore_to_count(saves);
        Ok(())
    }

    fn backdrop(&mut self, effects: &mut Effects) {
        let filter = effects
            .image_filters
            .pop()
            .or_else(|| image_filters::color_filter(effects.color_filters.pop()?, None, None));
        if let Some(filter) = filter {
            self.reads_target = true;
            self.canvas.save_layer(&SaveLayerRec::default().backdrop(&filter));
            self.canvas.restore();
        }
    }

    fn ctm(&mut self, node: &Node) -> Res<()> {
        let matrix = node.matrix()?;
        let clip = node.get(P::Clip).filter(|c| !matches!(c, Value::Bool(_)));
        let layer = match node.get(P::Layer) {
            Some(Value::Paint(p)) => Some(Some(p.with(|p| p.0.clone()))),
            Some(Value::Bool(true)) => Some(None),
            _ => None,
        };
        match &layer {
            Some(paint) => {
                self.reads_target |= paint.as_ref().is_some_and(reads_target);
                save_layer(self.canvas, paint.as_ref());
            }
            None if matrix.is_some() || clip.is_some() => {
                self.canvas.save();
            }
            None => {}
        }
        if let Some(m) = matrix {
            self.canvas.concat(&m);
        }
        if let Some(clip) = clip {
            let op = if node.flag(P::InvertClip) == Some(true) { ClipOp::Difference } else { ClipOp::Intersect };
            let wrong = || node.missing(P::Clip, "a path, a rectangle or a rounded rectangle");
            if let Some(path) = clip.path() {
                self.canvas.clip_path(&path, op, true);
            } else if clip.is_rrect() {
                self.canvas.clip_rrect(clip.rrect().ok_or_else(wrong)?, op, true);
            } else {
                self.canvas.clip_rect(clip.rect().ok_or_else(wrong)?, op, true);
            }
        }
        Ok(())
    }

    fn drawing(&mut self, node: &Node, level: &Level) -> Res<()> {
        if matches!(node.kind, Kind::Group | Kind::Layer | Kind::BoxShadow | Kind::BackdropFilter) {
            return Ok(());
        }
        let declarations = std::mem::take(&mut self.declarations);
        self.reads_target |= matches!(node.kind, Kind::Picture | Kind::Skottie | Kind::Paragraph | Kind::ImageSVG)
            || reads_target(&level.paint)
            || declarations.iter().any(reads_target);
        self.draw(node, &level.paint)?;
        declarations.iter().try_for_each(|paint| self.draw(node, paint))
    }

    fn draw(&self, node: &Node, paint: &Paint) -> Res<()> {
        let canvas = self.canvas;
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
                let points =
                    self.points(node, P::Points)?.ok_or_else(|| node.missing(P::Points, "a list of points"))?;
                let mode = node
                    .one_of(P::Mode, &["points", "lines", "polygon"], enums::point_mode)?
                    .unwrap_or(skia_safe::canvas::PointMode::Points);
                canvas.draw_points(mode, &points, paint);
            }
            Kind::Path => done(canvas.draw_path(&path_drawn(node)?, paint)),
            Kind::DiffRect => {
                let rrect = |key: P| {
                    node.get(key).and_then(Value::rrect).ok_or_else(|| node.missing(key, "a rounded rectangle"))
                };
                canvas.draw_drrect(rrect(P::Outer)?, rrect(P::Inner)?, paint);
            }
            Kind::Image => {
                let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(()) };
                let image = drawable(image, self.share_gpu);
                let bounds = Rect::from_iwh(image.width(), image.height());
                let (src, dst) = fit_rects(node.text(P::Fit).unwrap_or("contain"), bounds, node.rect()?)?;
                let src = Some((&src, SrcRectConstraint::Strict));
                canvas.draw_image_rect_with_sampling_options(&image, src, dst, node.sampling()?, paint);
            }
            Kind::Text => {
                let Some(Value::Font(font)) = node.get(P::Font) else { return Ok(()) };
                let text: Cow<'_, str> = match node.get(P::Text) {
                    Some(Value::Number(n)) => Cow::Owned(n.to_string()),
                    v => Cow::Borrowed(v.and_then(Value::text).ok_or_else(|| node.missing(P::Text, "a string"))?),
                };
                let at = (node.num_or(P::X, 0.), node.num_or(P::Y, 0.));
                font.with(|f| done(canvas.draw_str(&*text, at, &f.0, paint)));
            }
            Kind::TextPath => {
                let Some(Value::Font(font)) = node.get(P::Font) else { return Ok(()) };
                let text = node.text(P::Text).ok_or_else(|| node.missing(P::Text, "a string"))?;
                let path = node.path()?;
                let offset = node.num_or(P::InitialOffset, 0.);
                if let Some(blob) = font.with(|f| text_on_path(text, &path, &f.0, offset)) {
                    canvas.draw_text_blob(&blob, (0., 0.), paint);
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
                p.with(|p| {
                    p.0.borrow_mut().layout(width);
                    p.0.borrow().paint(canvas, at);
                });
            }
            Kind::ImageSVG => {
                let Some(Value::SvgDom(svg)) = node.get(P::Svg) else { return Ok(()) };
                let of = |key: P| match node.get(P::Rect) {
                    Some(r) => r.num_field(key.as_str()),
                    None => node.num(key),
                };
                canvas.save();
                if let (Some(x), Some(y)) = (of(P::X), of(P::Y)) {
                    canvas.translate((x, y));
                }
                svg.with(|s| svg_on(canvas, &s.0, of(P::Width), of(P::Height)));
                canvas.restore();
            }
            Kind::Vertices => {
                let positions =
                    self.points(node, P::Vertices)?.ok_or_else(|| node.missing(P::Vertices, "a list of points"))?;
                let textures = self.points(node, P::Textures)?;
                let colors = node.colors()?;
                let indices = node.floats(P::Indices)?;
                let mode = node
                    .one_of(P::Mode, &["triangles", "trianglesStrip", "triangleFan"], enums::vertex_mode)?
                    .unwrap_or(skia_safe::vertices::VertexMode::Triangles);
                let mesh = vertices(mode, &positions, textures.as_deref(), colors, indices)?;
                let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(colors.is_some()));
                canvas.draw_vertices(&mesh, blend, paint);
            }
            Kind::Patch => {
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
                let blend = node.blend(P::BlendMode)?.unwrap_or(default_blend(colors.is_some()));
                canvas.draw_patch(&cubics, colors.as_ref(), texture.as_ref(), blend, paint);
            }
            Kind::Atlas => {
                let Some(Value::Image(image)) = node.get(P::Image) else { return Ok(()) };
                let list = |key: P| match node.get(key) {
                    Some(Value::List(l)) => Ok(&l[..]),
                    Some(Value::Floats(f)) if f.is_empty() => Ok(&[][..]),
                    _ => Err(node.missing(key, "a list")),
                };
                let parsed = cached(
                    &node.cache,
                    |c| &mut c.atlas,
                    || {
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
                        Ok((sprites, transforms))
                    },
                )?;
                let (colors, mode, sampling) = (node.colors()?, node.blend(P::ColorBlendMode)?, node.sampling()?);
                atlas_on(
                    canvas,
                    &drawable(image, self.share_gpu),
                    &parsed.0,
                    &parsed.1,
                    colors,
                    mode,
                    sampling,
                    paint,
                )?;
            }
            Kind::Box => self.draw_box(node, paint)?,
            _ => {}
        }
        Ok(())
    }

    fn points<'n>(&self, node: &'n Node, key: P) -> Res<Option<Cow<'n, [Point]>>> {
        node.get(key).map(|v| v.points().ok_or_else(|| node.missing(key, "a list of points"))).transpose()
    }

    fn draw_box(&self, node: &Node, paint: &Paint) -> Res<()> {
        let canvas = self.canvas;
        let shape = node
            .get(P::Box)
            .and_then(Value::rrect)
            .ok_or_else(|| node.missing(P::Box, "a rectangle or a rounded rectangle"))?;
        let grown = |by: (f32, f32), at: (f32, f32)| {
            let r = shape.rect();
            let radii = shape.simple_radii();
            let rect = Rect::from_xywh(
                r.left - by.0 + at.0,
                r.top - by.1 + at.1,
                r.width() + 2. * by.0,
                r.height() + 2. * by.1,
            );
            RRect::new_rect_xy(rect, radii.x + by.0, radii.y + by.1)
        };
        let mut inner = Vec::new();
        for shadow in node.children.iter().filter(|c| c.borrow().kind == Kind::BoxShadow) {
            let s = shadow.borrow();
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
                inner.push((p, spread, at));
            } else {
                canvas.draw_rrect(grown((spread, spread), at), &p);
            }
        }
        canvas.draw_rrect(shape, paint);
        for (p, spread, at) in inner {
            canvas.save();
            canvas.clip_rrect(shape, ClipOp::Intersect, false);
            let outer = grown((10. + at.0.abs(), 10. + at.1.abs()), (0., 0.));
            canvas.draw_drrect(outer, grown((-spread, -spread), at), &p);
            canvas.restore();
        }
        Ok(())
    }
}

fn drawable(image: &Instance<SkImage>, share_gpu: bool) -> skia_safe::Image {
    let image = image.with(|i| i.0.clone());
    if share_gpu && crate::interop::is_on_active_gpu(&image) {
        return image;
    }
    crate::interop::raster(&image).unwrap_or(image)
}

fn save_layer(canvas: &Canvas, paint: Option<&Paint>) {
    let mut rec = SaveLayerRec::default();
    if let Some(p) = paint {
        rec = rec.paint(p);
    }
    canvas.save_layer(&rec);
}

fn path_drawn(node: &Node) -> Res<skia_safe::Path> {
    if !matches!(node.get(P::Path), Some(Value::Svg(_))) {
        return path_made(node);
    }
    Ok(cached(&node.cache, |c| &mut c.path, || path_made(node))?.clone())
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
        let reads = |extra: &dyn Fn(&SkNode) -> Vec<NodeRc>| {
            let rect = SkNode::new("Rect".into()).unwrap();
            for (key, n) in [("width", 10.), ("height", 10.)] {
                rect.set(key.into(), Value::Number(n)).unwrap();
            }
            let root = SkNode::new("Group".into()).unwrap();
            root.set_children(Nodes([vec![rect.0.clone()], extra(&rect)].concat()));
            picture_of(&root.0, 10., 10., false).unwrap().reads_target
        };
        assert!(!reads(&|_| vec![]));
        assert!(!reads(&|rect| {
            rect.set("blendMode".into(), Value::Text("srcOver".into())).unwrap();
            vec![]
        }));
        assert!(reads(&|rect| {
            rect.set("blendMode".into(), Value::Text("multiply".into())).unwrap();
            vec![]
        }));
        assert!(reads(&|_| {
            let blur = SkNode::new("BlurImageFilter".into()).unwrap();
            blur.set("blur".into(), Value::Number(2.)).unwrap();
            let backdrop = SkNode::new("BackdropFilter".into()).unwrap();
            backdrop.set_children(Nodes(vec![blur.0.clone()]));
            vec![backdrop.0.clone()]
        }));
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
}
