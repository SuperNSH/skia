use nsh_core::{
    element::{Class, ClassDef, JsClass, JsHost, JsIn, JsKind, JsOwned, PropError, TsTypes},
    prelude::*,
};
use std::borrow::Cow;

use skia_safe::{BlendMode, Color4f, Matrix, Point, RRect, Rect};

use crate::{
    args,
    objects::{SkFont, SkImage, SkImageFilter, SkMatrix, SkPath, SkPicture, SkRuntimeEffect, SkSvg, SkTextBlob},
    paint::SkPaint,
    paragraph::SkParagraph,
    prop::KnownKey,
    skottie::SkSkottie,
};

pub(crate) fn floats(value: JsIn<'_>) -> Result<Option<Vec<f32>>, PropError> {
    match value.class() {
        Some(JsClass::Array) => {
            if !matches!(value.index(0)?.get().kind(), JsKind::Number | JsKind::Undefined) {
                return Ok(None);
            }
            let Some(items) = value.primitives()? else { return Ok(None) };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    nsh_core::element::JsPrimitive::Number(n) => out.push(n as f32),
                    _ => return Ok(None),
                }
            }
            Ok(Some(out))
        }
        Some(JsClass::View(name)) => {
            let Some(bytes) = value.as_buffer() else { return Ok(None) };
            Ok(match name {
                "Float32Array" => Some(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect()),
                "Float64Array" => {
                    Some(bytes.as_chunks::<8>().0.iter().map(|b| f64::from_ne_bytes(*b) as f32).collect())
                }
                "Uint16Array" => Some(bytes.as_chunks::<2>().0.iter().map(|b| u16::from_ne_bytes(*b) as f32).collect()),
                "Uint32Array" => Some(bytes.as_chunks::<4>().0.iter().map(|b| u32::from_ne_bytes(*b) as f32).collect()),
                "Int32Array" => Some(bytes.as_chunks::<4>().0.iter().map(|b| i32::from_ne_bytes(*b) as f32).collect()),
                _ => None,
            })
        }
        _ => Ok(None),
    }
}

pub(crate) fn sampling_of(value: Option<&Value>) -> Result<skia_safe::SamplingOptions, String> {
    let Some(s) = value else { return args::enums::sampling(None, None) };
    if let (Some(b), Some(c)) = (s.num_field("B"), s.num_field("C")) {
        return Ok(skia_safe::CubicResampler { b, c }.into());
    }
    let int = |key| s.num_field(key).map(|n| n as i32);
    args::enums::sampling(int("filter"), int("mipmap"))
}

#[derive(Debug, Clone)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(Box<str>),
    Floats(Box<[f32]>),
    List(Box<[Value]>),
    Fields(Box<[(Box<str>, Value)]>),
    Path(Instance<SkPath>),
    Svg(Box<skia_safe::Path>),
    Color(Color4f),
    Blend(Option<BlendMode>),
    Colors(Box<[Color4f]>),
    Points(Box<[Point]>),
    Image(Instance<SkImage>),
    Font(Instance<SkFont>),
    Paint(Instance<SkPaint>),
    Picture(Instance<SkPicture>),
    SvgDom(Instance<SkSvg>),
    Blob(Instance<SkTextBlob>),
    Effect(Instance<SkRuntimeEffect>),
    ImageFilter(Instance<SkImageFilter>),
    Matrix(Instance<SkMatrix>),
    Paragraph(Instance<SkParagraph>),
    Skottie(Instance<SkSkottie>),
}

impl PartialEq for Value {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl JsValue for Value {
    fn ts_type(_types: &mut TsTypes) -> String {
        "unknown".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        match value.kind() {
            JsKind::Undefined | JsKind::Null => Ok(Value::Null),
            JsKind::Bool => Ok(Value::Bool(value.as_bool().unwrap_or_default())),
            JsKind::Number => Ok(Value::Number(value.as_number().unwrap_or_default())),
            JsKind::String => Ok(Value::Text(value.as_string().unwrap_or_default().into())),
            JsKind::Array => {
                if let Some(f) = floats(value)? {
                    return Ok(Value::Floats(f.into()));
                }
                let len = value.array_len()?.unwrap_or(0);
                (0..len).map(|i| Value::from_js(value.index(i)?.get())).collect::<Result<_, _>>().map(Value::List)
            }
            JsKind::Object => {
                if let Some(found) = value.host().instance(value.raw()) {
                    return instance(value, found.def()).ok_or_else(|| value.expected("a Skia object"));
                }
                if let Some(f) = floats(value)? {
                    return Ok(Value::Floats(f.into()));
                }
                let keys = value.keys()?;
                let mut fields = Vec::with_capacity(keys.len());
                for key in keys {
                    let field = Value::from_js(value.field(&key)?.get())?;
                    fields.push((key.into_boxed_str(), field));
                }
                Ok(Value::Fields(fields.into()))
            }
            _ => Err(value.expected("a prop's value")),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

fn take<C: Class>(v: JsIn<'_>) -> Option<Instance<C>> {
    <Instance<C> as nsh_core::element::Arg>::from_js(v).ok()
}

fn instance(v: JsIn<'_>, def: &ClassDef) -> Option<Value> {
    let found = (def.type_id)();
    let is = |class: &ClassDef| (class.type_id)() == found;
    Some(if is(SkPaint::DEF) {
        Value::Paint(take(v)?)
    } else if is(SkPath::DEF) {
        Value::Path(take(v)?)
    } else if is(SkFont::DEF) {
        Value::Font(take(v)?)
    } else if is(SkImage::DEF) {
        Value::Image(take(v)?)
    } else if is(SkMatrix::DEF) {
        Value::Matrix(take(v)?)
    } else if is(SkRuntimeEffect::DEF) {
        Value::Effect(take(v)?)
    } else if is(SkParagraph::DEF) {
        Value::Paragraph(take(v)?)
    } else if is(SkImageFilter::DEF) {
        Value::ImageFilter(take(v)?)
    } else if is(SkPicture::DEF) {
        Value::Picture(take(v)?)
    } else if is(SkTextBlob::DEF) {
        Value::Blob(take(v)?)
    } else if is(SkSvg::DEF) {
        Value::SvgDom(take(v)?)
    } else if is(SkSkottie::DEF) {
        Value::Skottie(take(v)?)
    } else {
        return None;
    })
}

fn same_color4f(a: Color4f, b: Color4f) -> bool {
    a.r.to_bits() == b.r.to_bits()
        && a.g.to_bits() == b.g.to_bits()
        && a.b.to_bits() == b.b.to_bits()
        && a.a.to_bits() == b.a.to_bits()
}

const MAX_LENGTH: usize = 64;
const MAX_DEPTH: u8 = 3;

impl Value {
    pub(crate) fn same_scalar_or_bytes(&self, other: &Self) -> bool {
        self.same_within(other, 0)
    }

    fn same_within(&self, other: &Self, depth: u8) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
            (Value::Text(a), Value::Text(b)) => a == b,
            (Value::Color(a), Value::Color(b)) => same_color4f(*a, *b),
            (Value::Blend(a), Value::Blend(b)) => a == b,
            (Value::Floats(a), Value::Floats(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.to_bits() == y.to_bits())
            }
            (Value::Colors(a), Value::Colors(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| same_color4f(*x, *y))
            }
            (Value::Points(a), Value::Points(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.x.to_bits() == y.x.to_bits() && x.y.to_bits() == y.y.to_bits())
            }
            (Value::List(a), Value::List(b)) => {
                depth < MAX_DEPTH
                    && a.len() == b.len()
                    && a.len() <= MAX_LENGTH
                    && a.iter().zip(b.iter()).all(|(x, y)| x.same_within(y, depth + 1))
            }
            (Value::Fields(a), Value::Fields(b)) => {
                depth < MAX_DEPTH
                    && a.len() == b.len()
                    && a.len() <= MAX_LENGTH
                    && a.iter().zip(b.iter()).all(|((ka, va), (kb, vb))| ka == kb && va.same_within(vb, depth + 1))
            }
            _ => false,
        }
    }

    pub(crate) fn prepared(self, key: KnownKey) -> Result<Self, String> {
        let bad = |what: &str| format!("`{}`: not {what}", key.as_str());
        Ok(match (key, self) {
            (_, Value::Null) => Value::Null,
            (KnownKey::Color, v) => Value::Color(v.color().ok_or_else(|| bad("a color"))?),
            (KnownKey::Colors, Value::List(list)) => Value::Colors(
                list.iter().map(Value::color).collect::<Option<_>>().ok_or_else(|| bad("a list of colors"))?,
            ),
            (KnownKey::Colors, Value::Floats(list)) => {
                Value::Colors(list.iter().map(|n| args::argb(*n as i64 as u32)).collect())
            }
            (KnownKey::Path | KnownKey::Clip, Value::Text(text)) => {
                Value::Svg(Box::new(skia_safe::utils::parse_path::from_svg(&text).ok_or_else(|| bad("an SVG path"))?))
            }
            (
                KnownKey::Points | KnownKey::Vertices | KnownKey::Textures | KnownKey::Texture,
                v @ (Value::Floats(_) | Value::List(_)),
            ) => Value::Points(v.points().ok_or_else(|| bad("a list of points"))?.into_owned().into()),
            (KnownKey::BlendMode | KnownKey::ColorBlendMode, Value::Text(text)) => {
                match crate::scene::blend_named(&text) {
                    Some(mode) => Value::Blend(mode),
                    None => Value::Text(text),
                }
            }
            (_, v) => v,
        })
    }

    pub(crate) fn number(&self) -> Option<f32> {
        match self {
            Value::Number(n) => Some(*n as f32),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    pub(crate) fn field(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Fields(f) => f.iter().find(|(k, _)| &**k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn num_field(&self, key: &str) -> Option<f32> {
        self.field(key)?.number()
    }

    pub(crate) fn color(&self) -> Option<Color4f> {
        match self {
            Value::Color(c) => Some(*c),
            Value::Text(t) => args::parse_color(t),
            Value::Number(n) => Some(args::argb(*n as i64 as u32)),
            Value::Floats(f) => match f[..] {
                [r, g, b] => Some(Color4f::new(r, g, b, 1.0)),
                [r, g, b, a] => Some(Color4f::new(r, g, b, a)),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn point(&self) -> Option<Point> {
        Some(Point::new(self.num_field("x")?, self.num_field("y")?))
    }

    pub(crate) fn points(&self) -> Option<Cow<'_, [Point]>> {
        match self {
            Value::Points(p) => Some(Cow::Borrowed(p)),
            Value::Floats(f) => Some(Cow::Owned(f.as_chunks::<2>().0.iter().map(|p| Point::new(p[0], p[1])).collect())),
            Value::List(l) => l.iter().map(Value::point).collect::<Option<Vec<_>>>().map(Cow::Owned),
            _ => None,
        }
    }

    pub(crate) fn radius(&self) -> Option<Point> {
        self.number().map(|n| Point::new(n, n)).or_else(|| self.point())
    }

    pub(crate) fn rect(&self) -> Option<Rect> {
        Some(Rect::from_xywh(
            self.num_field("x").unwrap_or(0.0),
            self.num_field("y").unwrap_or(0.0),
            self.num_field("width")?,
            self.num_field("height")?,
        ))
    }

    pub(crate) fn is_rrect(&self) -> bool {
        self.field("rect").is_some()
    }

    pub(crate) fn rrect(&self) -> Option<RRect> {
        let Some(inner) = self.field("rect") else { return self.rect().map(RRect::new_rect) };
        let rect = inner.rect()?;
        if self.field("topLeft").is_some() {
            let corner = |key| self.field(key).and_then(Value::point);
            let radii = [corner("topLeft")?, corner("topRight")?, corner("bottomRight")?, corner("bottomLeft")?];
            return Some(RRect::new_rect_radii(rect, &radii));
        }
        let (rx, ry) = (self.num_field("rx").unwrap_or(0.0), self.num_field("ry").unwrap_or(0.0));
        Some(RRect::new_rect_xy(rect, rx, ry))
    }

    pub(crate) fn path(&self) -> Option<skia_safe::Path> {
        match self {
            Value::Path(p) => Some(p.with(|p| p.0.clone())),
            Value::Svg(p) => Some((**p).clone()),
            _ => None,
        }
    }

    pub(crate) fn matrix(&self) -> Option<Matrix> {
        match self {
            Value::Matrix(m) => Some(m.with(|m| m.0)),
            Value::Floats(f) => args::matrix_of(f),
            _ => None,
        }
    }

    pub(crate) fn flatten(&self, out: &mut Vec<f32>) {
        match self {
            Value::Number(n) => out.push(*n as f32),
            Value::Floats(f) => out.extend_from_slice(f),
            Value::List(l) => l.iter().for_each(|v| v.flatten(out)),
            Value::Fields(_) => {
                if let Some(p) = self.point() {
                    out.extend([p.x, p.y]);
                }
            }
            Value::Color(c) => out.extend([c.r, c.g, c.b, c.a]),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &str, value: Value) -> (Box<str>, Value) {
        (key.into(), value)
    }

    fn nested_list(depth: u8, leaf: Value) -> Value {
        (0..depth).fold(leaf, |acc, _| Value::List(vec![acc].into()))
    }

    fn nested_fields(depth: u8, leaf: Value) -> Value {
        (0..depth).fold(leaf, |acc, _| Value::Fields(vec![field("k", acc)].into()))
    }

    #[test]
    fn a_value_fits_in_three_words() {
        assert!(size_of::<Value>() <= 24, "a Value is {} bytes", size_of::<Value>());
    }

    #[test]
    fn same_scalar_or_bytes_compares_bounded_lists_and_fields() {
        let a = Value::List(vec![Value::Number(1.0), Value::Text("x".into())].into());
        let b = Value::List(vec![Value::Number(1.0), Value::Text("x".into())].into());
        let c = Value::List(vec![Value::Number(1.0), Value::Text("y".into())].into());
        assert!(a.same_scalar_or_bytes(&b));
        assert!(!a.same_scalar_or_bytes(&c));

        let f1 = Value::Fields(vec![field("x", Value::Number(1.0)), field("y", Value::Number(2.0))].into());
        let f2 = Value::Fields(vec![field("x", Value::Number(1.0)), field("y", Value::Number(2.0))].into());
        let swapped = Value::Fields(vec![field("y", Value::Number(2.0)), field("x", Value::Number(1.0))].into());
        let renamed = Value::Fields(vec![field("x", Value::Number(1.0)), field("z", Value::Number(2.0))].into());
        assert!(f1.same_scalar_or_bytes(&f2));
        assert!(!f1.same_scalar_or_bytes(&swapped));
        assert!(!f1.same_scalar_or_bytes(&renamed));

        let list_of = |n: usize| Value::List((0..n).map(|i| Value::Number(i as f64)).collect());
        assert!(list_of(MAX_LENGTH).same_scalar_or_bytes(&list_of(MAX_LENGTH)));
        assert!(!list_of(MAX_LENGTH + 1).same_scalar_or_bytes(&list_of(MAX_LENGTH + 1)));

        let fields_of =
            |n: usize| Value::Fields((0..n).map(|i| field(&format!("k{i}"), Value::Number(i as f64))).collect());
        assert!(fields_of(MAX_LENGTH).same_scalar_or_bytes(&fields_of(MAX_LENGTH)));
        assert!(!fields_of(MAX_LENGTH + 1).same_scalar_or_bytes(&fields_of(MAX_LENGTH + 1)));

        let list_ok = nested_list(MAX_DEPTH, Value::Number(1.0));
        let list_too_deep = nested_list(MAX_DEPTH + 1, Value::Number(1.0));
        let empty_too_deep = nested_list(MAX_DEPTH, Value::List(vec![].into()));
        assert!(list_ok.same_scalar_or_bytes(&list_ok));
        assert!(!list_too_deep.same_scalar_or_bytes(&list_too_deep));
        assert!(!empty_too_deep.same_scalar_or_bytes(&empty_too_deep));

        let fields_ok = nested_fields(MAX_DEPTH, Value::Number(1.0));
        let fields_too_deep = nested_fields(MAX_DEPTH + 1, Value::Number(1.0));
        assert!(fields_ok.same_scalar_or_bytes(&fields_ok));
        assert!(!fields_too_deep.same_scalar_or_bytes(&fields_too_deep));
    }

    #[test]
    fn prepared_texture_converts_floats_and_point_lists_to_points() {
        let expected = [Point::new(1.0, 2.0), Point::new(3.0, 4.0)];
        let from_floats = Value::Floats(vec![1.0, 2.0, 3.0, 4.0].into()).prepared(KnownKey::Texture).unwrap();
        let Value::Points(points) = from_floats else { panic!("expected Value::Points") };
        assert_eq!(&*points, expected.as_slice());

        let point =
            |x: f64, y: f64| Value::Fields(vec![field("x", Value::Number(x)), field("y", Value::Number(y))].into());
        let from_list = Value::List(vec![point(1.0, 2.0), point(3.0, 4.0)].into()).prepared(KnownKey::Texture).unwrap();
        let Value::Points(points) = from_list else { panic!("expected Value::Points") };
        assert_eq!(&*points, expected.as_slice());
    }
}
