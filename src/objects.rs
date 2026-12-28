use std::{
    cell::Cell,
    collections::HashMap,
    rc::{Rc, Weak},
};

use nsh_core::{
    element::{Arg, Class, JsError, JsHost, JsIn, JsOwned, Later, PropError, TsTypes},
    prelude::*,
};
use skia_safe::{
    AlphaType, Color4f, ColorType, Data, Font, FontHinting, FontMgr, FontStyle, GlyphId, ISize, Image, ImageFilter,
    ImageInfo, MaskFilter, Matrix, PathEffect, Picture, Point, Rect, RuntimeEffect, Shader, TextBlob, Typeface,
    Vertices, color_filters, dash_path_effect, font, font_style, gradient, image_filters, images, path_1d_path_effect,
    path_2d_path_effect,
    resources::{ResourceProvider, helpers},
    runtime_effect, shaders, svg,
    vertices::VertexMode,
};

use crate::{
    args::{
        Bytes, ColorArg, Colors, Floats, InfoArg, MatrixArg, Points, Pt, Pt3, RectArg, RectOut, StyleArg, Transforms,
        enums,
    },
    errors,
    paint::SkPaint,
    paragraph::SkTypefaceFontProvider,
    path::bad,
};

pub(crate) fn get<C: Class>(value: JsIn<'_>) -> Option<Instance<C>> {
    let found = value.host().instance(value.raw())?;
    if (found.def().type_id)() != (C::DEF.type_id)() {
        return None;
    }
    <Instance<C> as Arg>::from_js(value).ok()
}

macro_rules! wrapper {
    ($(#[$doc:meta])* $name:ident($inner:ty)) => {
        $(#[$doc])*
        #[class]
        pub struct $name(pub(crate) $inner);
        impl From<$inner> for $name {
            fn from(inner: $inner) -> Self {
                Self(inner)
            }
        }
    };
}
pub(crate) use wrapper;

pub(crate) fn inner<C: Class, T: Clone>(arg: &Option<Instance<C>>, field: fn(&C) -> &T) -> Option<T> {
    arg.as_ref().map(|i| i.with(|c| field(c).clone()))
}

wrapper! { SkData(Data) }

#[class]
pub struct SkMatrix(pub(crate) Matrix, Rc<Cell<u64>>);

impl From<Matrix> for SkMatrix {
    fn from(inner: Matrix) -> Self {
        Self(inner, Rc::new(Cell::new(1)))
    }
}

impl SkMatrix {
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

wrapper! { SkShader(Shader) }
wrapper! { SkColorFilter(skia_safe::ColorFilter) }
wrapper! { SkImageFilter(ImageFilter) }
wrapper! { SkMaskFilter(MaskFilter) }
wrapper! { SkPathEffect(PathEffect) }
wrapper! { SkImage(Image) }
wrapper! { SkPicture(Picture) }
wrapper! { SkTypeface(Typeface) }
wrapper! { SkFontMgr(FontMgr) }

#[class]
pub struct SkFont(pub(crate) Font, Rc<Cell<u64>>);

impl From<Font> for SkFont {
    fn from(inner: Font) -> Self {
        Self(inner, Rc::new(Cell::new(1)))
    }
}

impl SkFont {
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

wrapper! { SkTextBlob(TextBlob) }
wrapper! { SkVertices(Vertices) }
wrapper! { SkSvg(svg::Dom) }

#[class]
impl SkData {
    pub fn from_bytes(bytes: Bytes) -> SkData {
        Data::new_with_owner(bytes.0).into()
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.0.as_bytes().to_vec()
    }
}

#[class]
impl SkMatrix {
    pub fn new(matrix: Option<MatrixArg>) -> Self {
        Self::from(matrix.map_or_else(Matrix::default, |m| m.0))
    }
    pub fn concat(this: Instance<Self>, matrix: MatrixArg) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.pre_concat(&matrix.0);
            m.bump();
        });
        this
    }
    pub fn translate(this: Instance<Self>, x: f32, y: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.pre_translate((x, y));
            m.bump();
        });
        this
    }
    pub fn scale(this: Instance<Self>, x: f32, y: Option<f32>) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.pre_scale((x, y.unwrap_or(x)), None);
            m.bump();
        });
        this
    }
    pub fn skew(this: Instance<Self>, x: f32, y: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.pre_skew((x, y), None);
            m.bump();
        });
        this
    }
    pub fn rotate(this: Instance<Self>, theta: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.pre_rotate(theta.to_degrees(), None);
            m.bump();
        });
        this
    }
    pub fn post_translate(this: Instance<Self>, x: f32, y: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.post_translate((x, y));
            m.bump();
        });
        this
    }
    pub fn post_scale(this: Instance<Self>, x: f32, y: Option<f32>) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.post_scale((x, y.unwrap_or(x)), None);
            m.bump();
        });
        this
    }
    pub fn post_skew(this: Instance<Self>, x: f32, y: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.post_skew((x, y), None);
            m.bump();
        });
        this
    }
    pub fn post_rotate(this: Instance<Self>, theta: f32) -> Instance<Self> {
        this.with_mut(|m| {
            let _ = m.0.post_rotate(theta.to_degrees(), None);
            m.bump();
        });
        this
    }
    pub fn identity(this: Instance<Self>) -> Instance<Self> {
        this.with_mut(|m| {
            m.0 = Matrix::default();
            m.bump();
        });
        this
    }
    pub fn get(&self) -> Vec<f32> {
        let mut out = [0.0; 9];
        self.0.get_9(&mut out);
        out.to_vec()
    }
}

pub(crate) fn with_gradient(
    colors: &[Color4f],
    pos: Option<&[f32]>,
    mode: skia_safe::TileMode,
    flags: u32,
    make: impl FnOnce(&gradient::Gradient<'_>) -> Option<Shader>,
) -> Result<Shader, String> {
    if pos.is_some_and(|p| p.len() != colors.len()) {
        return Err("a gradient needs one position per color".into());
    }
    let colors = gradient::Colors::new(colors, pos, mode, None);
    make(&gradient::Gradient::new(colors, gradient::Interpolation::from_flags(flags))).ok_or_else(bad("gradient"))
}

#[class]
impl SkShader {
    pub fn make_color(color: ColorArg) -> SkShader {
        shaders::color_in_space(color.0, skia_safe::ColorSpace::new_srgb()).into()
    }
    pub fn make_linear_gradient(
        start: Pt,
        end: Pt,
        colors: Colors,
        pos: Option<Floats>,
        mode: i32,
        local_matrix: Option<MatrixArg>,
        flags: Option<u32>,
    ) -> Result<SkShader, String> {
        let m = local_matrix.map(|m| m.0);
        with_gradient(&colors.0, pos.as_ref().map(|p| &p.0[..]), enums::tile(mode)?, flags.unwrap_or(0), |g| {
            gradient::shaders::linear_gradient((start.0, end.0), g, m.as_ref())
        })
        .map(Into::into)
    }
    pub fn make_radial_gradient(
        center: Pt,
        radius: f32,
        colors: Colors,
        pos: Option<Floats>,
        mode: i32,
        local_matrix: Option<MatrixArg>,
        flags: Option<u32>,
    ) -> Result<SkShader, String> {
        let m = local_matrix.map(|m| m.0);
        with_gradient(&colors.0, pos.as_ref().map(|p| &p.0[..]), enums::tile(mode)?, flags.unwrap_or(0), |g| {
            gradient::shaders::radial_gradient((center.0, radius), g, m.as_ref())
        })
        .map(Into::into)
    }
    pub fn make_two_point_conical_gradient(
        start: Pt,
        start_radius: f32,
        end: Pt,
        end_radius: f32,
        colors: Colors,
        pos: Option<Floats>,
        mode: i32,
        local_matrix: Option<MatrixArg>,
        flags: Option<u32>,
    ) -> Result<SkShader, String> {
        let m = local_matrix.map(|m| m.0);
        with_gradient(&colors.0, pos.as_ref().map(|p| &p.0[..]), enums::tile(mode)?, flags.unwrap_or(0), |g| {
            gradient::shaders::two_point_conical_gradient((start.0, start_radius), (end.0, end_radius), g, m.as_ref())
        })
        .map(Into::into)
    }
    pub fn make_sweep_gradient(
        cx: f32,
        cy: f32,
        colors: Colors,
        pos: Option<Floats>,
        mode: i32,
        local_matrix: Option<MatrixArg>,
        flags: Option<u32>,
        start_angle: Option<f32>,
        end_angle: Option<f32>,
    ) -> Result<SkShader, String> {
        let m = local_matrix.map(|m| m.0);
        let angles = (start_angle.unwrap_or(0.0), end_angle.unwrap_or(360.0));
        with_gradient(&colors.0, pos.as_ref().map(|p| &p.0[..]), enums::tile(mode)?, flags.unwrap_or(0), |g| {
            gradient::shaders::sweep_gradient((cx, cy), angles, g, m.as_ref())
        })
        .map(Into::into)
    }
    pub fn make_turbulence(x: f32, y: f32, octaves: u32, seed: f32, w: f32, h: f32) -> Result<SkShader, String> {
        noise(false, x, y, octaves, seed, w, h).map(Into::into)
    }
    pub fn make_fractal_noise(x: f32, y: f32, octaves: u32, seed: f32, w: f32, h: f32) -> Result<SkShader, String> {
        noise(true, x, y, octaves, seed, w, h).map(Into::into)
    }
    pub fn make_blend(mode: i32, one: &SkShader, two: &SkShader) -> Result<SkShader, String> {
        Ok(shaders::blend(enums::blend(mode)?, one.0.clone(), two.0.clone()).into())
    }
}

pub(crate) fn noise(fractal: bool, x: f32, y: f32, octaves: u32, seed: f32, w: f32, h: f32) -> Result<Shader, String> {
    let tile = (w > 0.0 && h > 0.0).then(|| ISize::new(w as i32, h as i32));
    let make = if fractal { shaders::fractal_noise } else { shaders::turbulence };
    make((x, y), octaves as usize, seed, tile).ok_or_else(bad("noise"))
}

#[class]
impl SkColorFilter {
    pub fn make_matrix(matrix: Floats) -> Result<SkColorFilter, String> {
        let m: [f32; 20] = matrix.0.try_into().map_err(|_| "a color matrix has 20 numbers")?;
        Ok(color_filters::matrix_row_major(&m, None).into())
    }
    pub fn make_blend(color: ColorArg, mode: i32) -> Result<SkColorFilter, String> {
        color_filters::blend_with_color_space(color.0, None, enums::blend(mode)?)
            .map(Into::into)
            .ok_or_else(bad("color filter"))
    }
    pub fn make_compose(outer: &SkColorFilter, inner: &SkColorFilter) -> Result<SkColorFilter, String> {
        color_filters::compose(outer.0.clone(), inner.0.clone()).map(Into::into).ok_or_else(bad("color filter"))
    }
    pub fn make_lerp(t: f32, dst: &SkColorFilter, src: &SkColorFilter) -> Result<SkColorFilter, String> {
        color_filters::lerp(t, dst.0.clone(), src.0.clone()).map(Into::into).ok_or_else(bad("color filter"))
    }
    #[allow(non_snake_case)]
    pub fn make_linear_to_srgb_gamma() -> SkColorFilter {
        color_filters::linear_to_srgb_gamma().into()
    }
    pub fn make_srgb_to_linear_gamma() -> SkColorFilter {
        color_filters::srgb_to_linear_gamma().into()
    }
    pub fn make_luma() -> SkColorFilter {
        skia_safe::luma_color_filter::new().into()
    }
}

#[class]
impl SkMaskFilter {
    pub fn make_blur(style: i32, sigma: f32, respect_ctm: bool) -> Result<SkMaskFilter, String> {
        MaskFilter::blur(enums::blur_style(style)?, sigma, respect_ctm).map(Into::into).ok_or_else(bad("mask filter"))
    }
}

#[class]
impl SkPathEffect {
    pub fn make_corner(radius: f32) -> Option<Instance<SkPathEffect>> {
        PathEffect::corner_path(radius).map(|p| Instance::new(p.into()))
    }
    pub fn make_dash(intervals: Floats, phase: Option<f32>) -> Result<SkPathEffect, JsError> {
        dash_path_effect::new(&intervals.0, phase.unwrap_or(0.0)).map(Into::into).ok_or_else(|| {
            errors::validation(
                "MakeDash: the intervals must be an even count of non-negative numbers whose sum is positive",
            )
        })
    }
    pub fn make_discrete(length: f32, deviation: f32, seed: u32) -> Result<SkPathEffect, JsError> {
        PathEffect::discrete(length, deviation, seed)
            .map(Into::into)
            .ok_or_else(|| errors::validation("MakeDiscrete: segLength must be positive"))
    }
    pub fn make_compose(outer: &SkPathEffect, inner: &SkPathEffect) -> SkPathEffect {
        PathEffect::compose(outer.0.clone(), inner.0.clone()).into()
    }
    pub fn make_sum(one: &SkPathEffect, two: &SkPathEffect) -> SkPathEffect {
        PathEffect::sum(one.0.clone(), two.0.clone()).into()
    }
    pub fn make_line_2d(width: f32, matrix: MatrixArg) -> Result<SkPathEffect, JsError> {
        let effect = matrix.0.invert().and_then(|_| PathEffect::line_2d(width, &matrix.0));
        effect
            .map(Into::into)
            .ok_or_else(|| errors::validation("MakeLine2D: the width must be 0 or more and the matrix invertible"))
    }
    pub fn make_path_1d(
        path: &crate::path::SkPath,
        advance: f32,
        phase: f32,
        style: i32,
    ) -> Result<SkPathEffect, JsError> {
        let style = enums::path_1d(style).map_err(JsError::Error)?;
        path_1d_path_effect::new(&path.0, advance, phase, style)
            .map(Into::into)
            .ok_or_else(|| errors::validation("MakePath1D: the advance must be positive and the path not empty"))
    }
    pub fn make_path_2d(matrix: MatrixArg, path: &crate::path::SkPath) -> Result<SkPathEffect, JsError> {
        if matrix.0.invert().is_none() {
            return Err(errors::validation("MakePath2D: the matrix must be invertible"));
        }
        Ok(path_2d_path_effect::new(&matrix.0, &path.0).into())
    }
}

fn filter(made: Option<ImageFilter>) -> Result<SkImageFilter, String> {
    made.map(Into::into).ok_or_else(bad("image filter"))
}

fn crop(rect: Option<RectArg>) -> image_filters::CropRect {
    rect.map_or(image_filters::CropRect::NO_CROP_RECT, |r| r.0.into())
}

type Input = Option<Instance<SkImageFilter>>;

fn input(arg: &Input) -> Option<ImageFilter> {
    inner(arg, |f| &f.0)
}

// why: react-native-skia's MakeImage and its like sample nearest where its other factories sample linear.
fn nearest(filter: Option<i32>, mipmap: Option<i32>) -> Result<skia_safe::SamplingOptions, String> {
    enums::sampling(filter.or(Some(0)), mipmap)
}

#[derive(Debug, Clone)]
pub struct Filters(Vec<Option<ImageFilter>>);

impl JsValue for Filters {
    fn ts_type(_types: &mut TsTypes) -> String {
        "readonly (SkImageFilter | null)[]".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let len = value.array_len()?.ok_or_else(|| value.expected("an array of image filters"))?;
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let item = value.index(i)?;
            let source = <Input as Arg>::from_js(item.get())?;
            out.push(input(&source));
        }
        Ok(Self(out))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

#[class]
impl SkImageFilter {
    pub fn make_offset(
        dx: f32,
        dy: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::offset((dx, dy), input(&source), crop(crop_rect)))
    }
    pub fn make_displacement_map(
        channel_x: i32,
        channel_y: i32,
        scale: f32,
        map: &SkImageFilter,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let channels = (enums::channel(channel_x)?, enums::channel(channel_y)?);
        filter(image_filters::displacement_map(channels, scale, map.0.clone(), input(&source), crop(crop_rect)))
    }
    pub fn make_shader(
        shader: &SkShader,
        dither: Option<bool>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let dither = if dither == Some(true) { image_filters::Dither::Yes } else { image_filters::Dither::No };
        filter(image_filters::shader_with_dither(shader.0.clone(), dither, crop(crop_rect)))
    }
    pub fn make_blur(
        sigma_x: f32,
        sigma_y: f32,
        mode: i32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::blur((sigma_x, sigma_y), enums::tile(mode)?, input(&source), crop(crop_rect)))
    }
    pub fn make_color_filter(
        color_filter: &SkColorFilter,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::color_filter(color_filter.0.clone(), input(&source), crop(crop_rect)))
    }
    pub fn make_compose(outer: Input, inner: Input) -> Result<SkImageFilter, String> {
        match (input(&outer), input(&inner)) {
            (Some(outer), Some(inner)) => filter(image_filters::compose(outer, inner)),
            (Some(one), None) | (None, Some(one)) => Ok(one.into()),
            (None, None) => Err("nothing to compose".into()),
        }
    }
    pub fn make_drop_shadow(
        dx: f32,
        dy: f32,
        sigma_x: f32,
        sigma_y: f32,
        color: ColorArg,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::drop_shadow((dx, dy), (sigma_x, sigma_y), color.0, None, input(&source), crop(crop_rect)))
    }
    pub fn make_drop_shadow_only(
        dx: f32,
        dy: f32,
        sigma_x: f32,
        sigma_y: f32,
        color: ColorArg,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::drop_shadow_only(
            (dx, dy),
            (sigma_x, sigma_y),
            color.0,
            None,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_erode(
        rx: f32,
        ry: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::erode((rx, ry), input(&source), crop(crop_rect)))
    }
    pub fn make_dilate(
        rx: f32,
        ry: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::dilate((rx, ry), input(&source), crop(crop_rect)))
    }
    pub fn make_blend(
        mode: i32,
        background: &SkImageFilter,
        foreground: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::blend(enums::blend(mode)?, background.0.clone(), input(&foreground), crop(crop_rect)))
    }
    pub fn make_empty() -> SkImageFilter {
        image_filters::empty().into()
    }
    pub fn make_crop(
        rect: RectArg,
        tile_mode: Option<i32>,
        source: Option<Instance<SkImageFilter>>,
    ) -> Result<SkImageFilter, String> {
        let tile = tile_mode.map(enums::tile).transpose()?;
        filter(image_filters::crop(rect.0, tile, input(&source)))
    }
    pub fn make_arithmetic(
        k1: f32,
        k2: f32,
        k3: f32,
        k4: f32,
        enforce_pm_color: bool,
        background: Input,
        foreground: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::arithmetic(
            k1,
            k2,
            k3,
            k4,
            enforce_pm_color,
            input(&background),
            input(&foreground),
            crop(crop_rect),
        ))
    }
    pub fn make_runtime_shader(
        builder: &SkRuntimeShaderBuilder,
        child_shader_name: Option<String>,
        source: Option<Instance<SkImageFilter>>,
    ) -> Result<SkImageFilter, String> {
        let name = child_shader_name.unwrap_or_default();
        filter(image_filters::runtime_shader(&builder.0, name, input(&source)))
    }
    pub fn make_image(
        image: &SkImage,
        src_rect: Option<RectArg>,
        dst_rect: Option<RectArg>,
        filter_mode: Option<i32>,
        mipmap: Option<i32>,
    ) -> Result<SkImageFilter, String> {
        let src = src_rect.map_or_else(|| Rect::from_iwh(image.0.width(), image.0.height()), |r| r.0);
        let dst = dst_rect.map_or(src, |r| r.0);
        filter(image_filters::image(image.readable(), &src, &dst, nearest(filter_mode, mipmap)?))
    }
    pub fn make_magnifier(
        lens_bounds: RectArg,
        zoom_amount: f32,
        inset: f32,
        filter_mode: Option<i32>,
        mipmap: Option<i32>,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let sampling = nearest(filter_mode, mipmap)?;
        filter(image_filters::magnifier(lens_bounds.0, zoom_amount, inset, sampling, input(&source), crop(crop_rect)))
    }
    pub fn make_matrix_convolution(
        kernel_size_x: i32,
        kernel_size_y: i32,
        kernel: Floats,
        gain: f32,
        bias: f32,
        kernel_offset_x: i32,
        kernel_offset_y: i32,
        tile_mode: i32,
        convolve_alpha: bool,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let wanted = i64::from(kernel_size_x) * i64::from(kernel_size_y);
        if kernel_size_x < 1 || kernel_size_y < 1 || wanted != kernel.0.len() as i64 {
            return Err(format!(
                "a kernel of {kernel_size_x}x{kernel_size_y} needs as many numbers, not {}",
                kernel.0.len()
            ));
        }
        filter(image_filters::matrix_convolution(
            (kernel_size_x, kernel_size_y),
            &kernel.0,
            gain,
            bias,
            (kernel_offset_x, kernel_offset_y),
            enums::tile(tile_mode)?,
            convolve_alpha,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_matrix_transform(
        matrix: MatrixArg,
        filter_mode: Option<i32>,
        mipmap: Option<i32>,
        source: Option<Instance<SkImageFilter>>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::matrix_transform(&matrix.0, nearest(filter_mode, mipmap)?, input(&source)))
    }
    pub fn make_merge(filters: Filters, crop_rect: Option<RectArg>) -> Result<SkImageFilter, String> {
        filter(image_filters::merge(filters.0, crop(crop_rect)))
    }
    pub fn make_picture(picture: &SkPicture, target_rect: Option<RectArg>) -> Result<SkImageFilter, String> {
        let target = target_rect.map(|r| r.0);
        filter(image_filters::picture(picture.0.clone(), target.as_ref()))
    }
    pub fn make_tile(
        src: RectArg,
        dst: RectArg,
        source: Option<Instance<SkImageFilter>>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::tile(src.0, dst.0, input(&source)))
    }
    pub fn make_distant_lit_diffuse(
        direction: Pt3,
        light_color: ColorArg,
        surface_scale: f32,
        kd: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let color = light_color.0.to_color();
        filter(image_filters::distant_lit_diffuse(
            direction.0,
            color,
            surface_scale,
            kd,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_point_lit_diffuse(
        location: Pt3,
        light_color: ColorArg,
        surface_scale: f32,
        kd: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        let color = light_color.0.to_color();
        filter(image_filters::point_lit_diffuse(location.0, color, surface_scale, kd, input(&source), crop(crop_rect)))
    }
    pub fn make_spot_lit_diffuse(
        location: Pt3,
        target: Pt3,
        falloff_exponent: f32,
        cutoff_angle: f32,
        light_color: ColorArg,
        surface_scale: f32,
        kd: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::spot_lit_diffuse(
            location.0,
            target.0,
            falloff_exponent,
            cutoff_angle,
            light_color.0.to_color(),
            surface_scale,
            kd,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_distant_lit_specular(
        direction: Pt3,
        light_color: ColorArg,
        surface_scale: f32,
        ks: f32,
        shininess: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::distant_lit_specular(
            direction.0,
            light_color.0.to_color(),
            surface_scale,
            ks,
            shininess,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_point_lit_specular(
        location: Pt3,
        light_color: ColorArg,
        surface_scale: f32,
        ks: f32,
        shininess: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::point_lit_specular(
            location.0,
            light_color.0.to_color(),
            surface_scale,
            ks,
            shininess,
            input(&source),
            crop(crop_rect),
        ))
    }
    pub fn make_spot_lit_specular(
        location: Pt3,
        target: Pt3,
        falloff_exponent: f32,
        cutoff_angle: f32,
        light_color: ColorArg,
        surface_scale: f32,
        ks: f32,
        shininess: f32,
        source: Option<Instance<SkImageFilter>>,
        crop_rect: Option<RectArg>,
    ) -> Result<SkImageFilter, String> {
        filter(image_filters::spot_lit_specular(
            location.0,
            target.0,
            falloff_exponent,
            cutoff_angle,
            light_color.0.to_color(),
            surface_scale,
            ks,
            shininess,
            input(&source),
            crop(crop_rect),
        ))
    }
}

#[class]
impl SkImage {
    pub fn from_encoded(data: &SkData) -> Result<SkImage, JsError> {
        decoded(&data.0).map(Into::into).ok_or_else(|| {
            errors::decode("image", "Image.MakeFromEncoded: the data is not an image format Skia can decode")
        })
    }
    pub fn from_encoded_async(data: &SkData) -> Later<Instance<SkImage>> {
        let data = data.0.clone();
        Later::new(async move {
            let image = errors::off_thread(move || {
                decoded(&data).ok_or_else(|| errors::decode("image", "Could not decode the image"))
            })
            .await?;
            Ok::<_, JsError>(Instance::new(SkImage(image)))
        })
    }
    pub fn from_pixels(
        width: i32,
        height: i32,
        bgra: bool,
        alpha_type: i32,
        data: &SkData,
        bytes_per_row: usize,
    ) -> Result<SkImage, JsError> {
        let color = if bgra { ColorType::BGRA8888 } else { ColorType::RGBA8888 };
        let info = ImageInfo::new((width, height), color, enums::alpha(alpha_type), None);
        images::raster_from_data(&info, data.0.clone(), bytes_per_row).map(Into::into).ok_or_else(|| {
            errors::validation(
                "Image.MakeRaster: the image info is invalid, or bytesPerRow is less than a row of pixels, or the data \
                 is shorter than bytesPerRow * height",
            )
        })
    }
    pub fn width(&self) -> i32 {
        self.0.width()
    }
    pub fn height(&self) -> i32 {
        self.0.height()
    }
    pub fn make_shader_options(
        &self,
        tx: i32,
        ty: i32,
        filter: Option<i32>,
        mipmap: Option<i32>,
        local_matrix: Option<MatrixArg>,
    ) -> Result<SkShader, String> {
        let tiles = (enums::tile(tx)?, enums::tile(ty)?);
        let m = local_matrix.map(|m| m.0);
        let shader = self.readable().to_shader(tiles, enums::sampling(filter, mipmap)?, m.as_ref());
        shader.map(Into::into).ok_or_else(bad("shader"))
    }
    pub fn make_shader_cubic(
        &self,
        tx: i32,
        ty: i32,
        b: f32,
        c: f32,
        local_matrix: Option<MatrixArg>,
    ) -> Result<SkShader, String> {
        let tiles = (enums::tile(tx)?, enums::tile(ty)?);
        let m = local_matrix.map(|m| m.0);
        let sampling = skia_safe::CubicResampler { b, c };
        self.readable().to_shader(tiles, sampling, m.as_ref()).map(Into::into).ok_or_else(bad("shader"))
    }
    pub fn get_image_info(&self) -> ImageInfoOut {
        ImageInfoOut {
            alpha_type: self.0.alpha_type() as i32,
            color_type: self.0.color_type() as i32,
            height: self.0.height(),
            width: self.0.width(),
        }
    }
    pub fn encode(&self, format: Option<i32>, quality: Option<u32>) -> Result<Vec<u8>, JsError> {
        encoded(&self.readable(), format, quality, "encode")
    }
    pub fn encode_to_bytes(&self, format: Option<i32>, quality: Option<u32>) -> Later<Vec<u8>> {
        let image = self.readable();
        Later::new(errors::off_thread(move || encoded(&image, format, quality, "encodeToBytes")))
    }
    pub fn encode_to_base64(&self, format: Option<i32>, quality: Option<u32>) -> Later<String> {
        let image = self.readable();
        Later::new(errors::off_thread(move || encoded_base64(&image, format, quality)))
    }
    pub fn pixels(&self) -> Result<Vec<u8>, String> {
        read_pixels(&self.0)
    }
    pub fn read_pixels(&self, src_x: Option<i32>, src_y: Option<i32>, image_info: Option<InfoArg>) -> Later<Vec<u8>> {
        let own = || InfoArg([self.0.width(), self.0.height(), RGBA_8888, self.0.alpha_type() as i32]);
        let info = image_info.unwrap_or_else(own);
        pixels_later(self.readable(), (src_x.unwrap_or(0), src_y.unwrap_or(0)), info)
    }
    pub fn make_raster_image(&self) -> Later<Instance<SkImage>> {
        let image = self.readable();
        Later::new(async move {
            let made = errors::off_thread(move || {
                image
                    .make_raster_image(None, None)
                    .ok_or_else(|| errors::internal("makeRasterImage: reading the image failed"))
            });
            Ok::<_, JsError>(Instance::new(SkImage(made.await?)))
        })
    }
    pub fn make_texture_image(&self) -> SkImage {
        SkImage(crate::interop::texture_image(&self.0).unwrap_or_else(|| self.0.clone()))
    }
}

impl SkImage {
    pub(crate) fn readable(&self) -> Image {
        crate::interop::raster(&self.0).unwrap_or_else(|| self.0.clone())
    }
}

fn decoded(data: &Data) -> Option<Image> {
    Image::from_encoded(data.clone())?.make_raster_image(None, None)
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ImageInfoOut {
    pub alpha_type: i32,
    pub color_type: i32,
    pub height: i32,
    pub width: i32,
}

fn encoded_data(image: &Image, format: Option<i32>, quality: Option<u32>, method: &str) -> Result<Data, JsError> {
    let format = enums::format(format).ok_or_else(|| {
        errors::validation(format!(
            "{method}: the format must be ImageFormat.PNG, ImageFormat.JPEG or ImageFormat.WEBP"
        ))
    })?;
    image
        .encode(None::<&mut skia_safe::gpu::DirectContext>, format, quality.unwrap_or(100))
        .ok_or_else(|| errors::internal(format!("{method}: encoding the image failed")))
}

fn encoded(image: &Image, format: Option<i32>, quality: Option<u32>, method: &str) -> Result<Vec<u8>, JsError> {
    encoded_data(image, format, quality, method).map(|d| d.as_bytes().to_vec())
}

fn encoded_base64(image: &Image, format: Option<i32>, quality: Option<u32>) -> Result<String, JsError> {
    encoded_data(image, format, quality, "encodeToBase64").map(|data| base64(data.as_bytes()))
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn zeroed(len: usize) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let layout = std::alloc::Layout::array::<u8>(len).ok()?;
    // SAFETY: the layout is not empty, and a non-null block of it is len initialized bytes the Vec then owns.
    unsafe {
        let ptr = std::alloc::alloc_zeroed(layout);
        (!ptr.is_null()).then(|| Vec::from_raw_parts(ptr, len, len))
    }
}

const RGBA_8888: i32 = ColorType::RGBA8888 as i32;
const BGRA_8888: i32 = ColorType::BGRA8888 as i32;
const RGBA_F32: i32 = ColorType::RGBAF32 as i32;

pub(crate) fn pixels_later(image: Image, at: (i32, i32), info: InfoArg) -> Later<Vec<u8>> {
    Later::new(errors::off_thread(move || {
        let [width, height, color, alpha] = info.0;
        let color = match color {
            RGBA_8888 => ColorType::RGBA8888,
            BGRA_8888 => ColorType::BGRA8888,
            RGBA_F32 => ColorType::RGBAF32,
            _ => ColorType::Unknown,
        };
        if width < 1 || height < 1 || color == ColorType::Unknown {
            return Err(errors::validation(format!(
                "readPixels: {width}x{height} pixels of color type {} cannot be read (RGBA_8888, BGRA_8888 or \
                 RGBA_F32, at least 1x1)",
                info.0[2]
            )));
        }
        let info = ImageInfo::new((width, height), color, enums::alpha(alpha), None);
        let row = info.min_row_bytes();
        let Some(mut out) = zeroed(info.compute_byte_size(row)) else {
            let size = format!("{width}x{height}");
            return Err(errors::out_of_memory(format!("readPixels: no memory for the pixels of {size}")));
        };
        let area = Rect::from_xywh(at.0 as f32, at.1 as f32, width as f32, height as f32);
        let outside = !area.intersects(Rect::from_iwh(image.width(), image.height()));
        if outside || image.read_pixels(&info, &mut out, row, at, skia_safe::image::CachingHint::Allow) {
            return Ok(out);
        }
        Err(errors::internal("readPixels: reading the image failed"))
    }))
}

pub(crate) fn read_pixels(image: &Image) -> Result<Vec<u8>, String> {
    let image = &crate::interop::raster(image).ok_or_else(bad("pixels"))?;
    let info = ImageInfo::new(image.dimensions(), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let row = image.width() as usize * 4;
    let mut out = zeroed(row * image.height() as usize).ok_or_else(bad("pixels"))?;
    image
        .read_pixels(&info, &mut out, row, (0, 0), skia_safe::image::CachingHint::Allow)
        .then_some(out)
        .ok_or_else(bad("pixels"))
}

fn picture_from(bytes: &[u8]) -> Result<SkPicture, JsError> {
    Picture::from_bytes(bytes)
        .map(Into::into)
        .ok_or_else(|| errors::decode("picture", "Picture.Make: the data is not a serialized picture"))
}

#[class]
impl SkPicture {
    pub fn make_empty() -> Result<SkPicture, String> {
        crate::canvas::record(Rect::default(), |_| Ok(())).map(Into::into)
    }
    pub fn from_bytes(bytes: Bytes) -> Result<SkPicture, JsError> {
        picture_from(&bytes.0)
    }
    pub fn from_data(data: &SkData) -> Result<SkPicture, JsError> {
        picture_from(data.0.as_bytes())
    }
    pub fn serialize(&self) -> Vec<u8> {
        self.0.serialize().as_bytes().to_vec()
    }
    pub fn make_shader(
        &self,
        tx: i32,
        ty: i32,
        mode: i32,
        local_matrix: Option<MatrixArg>,
        tile_rect: Option<RectArg>,
    ) -> Result<SkShader, String> {
        let m = local_matrix.map(|m| m.0);
        let r = tile_rect.map(|r| r.0);
        let tiles = (enums::tile(tx)?, enums::tile(ty)?);
        Ok(self.0.to_shader(tiles, enums::filter(mode)?, m.as_ref(), r.as_ref()).into())
    }
}

#[class]
impl SkTypeface {
    pub fn from_data(data: &SkData) -> Result<SkTypeface, JsError> {
        font_mgr()
            .new_from_data(data.0.clone(), None)
            .map(Into::into)
            .ok_or_else(|| errors::decode("typeface", "Typeface.MakeFromData: the data is not a font Skia can read"))
    }
    pub fn system(weight: Option<i32>, width: Option<i32>, slant: Option<i32>) -> Option<Instance<SkTypeface>> {
        default_typeface(font_style(weight, width, slant)).map(|t| Instance::new(t.into()))
    }
    pub fn get_glyph_i_ds(&self, text: String) -> Vec<u32> {
        Font::new(self.0.clone(), None).str_to_glyphs_vec(text).into_iter().map(u32::from).collect()
    }
}

pub(crate) fn font_mgr() -> FontMgr {
    thread_local!(static MGR: FontMgr = FontMgr::new());
    MGR.with(FontMgr::clone)
}

pub(crate) fn font_style(weight: Option<i32>, width: Option<i32>, slant: Option<i32>) -> FontStyle {
    let slant = match slant {
        Some(1) => font_style::Slant::Italic,
        Some(2) => font_style::Slant::Oblique,
        _ => font_style::Slant::Upright,
    };
    FontStyle::new(weight.unwrap_or(400).into(), width.unwrap_or(5).into(), slant)
}

pub(crate) fn family_name(fonts: &FontMgr, index: usize) -> Result<String, String> {
    if index >= fonts.count_families() {
        return Err(format!("there is no family {index}"));
    }
    Ok(fonts.family_name(index))
}

pub(crate) fn matched(fonts: &FontMgr, name: &str, style: Option<StyleArg>) -> Option<Instance<SkTypeface>> {
    // why: Skia takes the name as a C string, which a NUL would cut short.
    if name.contains('\0') {
        return None;
    }
    let [weight, width, slant] = style.map_or([None; 3], |s| s.0);
    fonts.match_family_style(name, font_style(weight, width, slant)).map(|t| Instance::new(t.into()))
}

#[derive(Debug, Clone)]
pub struct Fonts(FontMgr);

impl JsValue for Fonts {
    fn ts_type(_types: &mut TsTypes) -> String {
        "SkFontMgr | SkTypefaceFontProvider".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let system = get::<SkFontMgr>(value).map(|m| m.with(|m| m.0.clone()));
        system
            .or_else(|| get::<SkTypefaceFontProvider>(value).map(|p| p.with(SkTypefaceFontProvider::fonts)))
            .map(Self)
            .ok_or_else(|| value.expected("a font manager"))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

#[class]
impl SkFontMgr {
    pub fn system() -> SkFontMgr {
        font_mgr().into()
    }
    pub fn count_families(&self) -> usize {
        self.0.count_families()
    }
    pub fn get_family_name(&self, index: usize) -> Result<String, String> {
        family_name(&self.0, index)
    }
    pub fn match_family_style(&self, name: String, style: Option<StyleArg>) -> Option<Instance<SkTypeface>> {
        matched(&self.0, &name, style)
    }
    pub fn match_family_style_numbers(
        &self,
        name: String,
        weight: Option<i32>,
        width: Option<i32>,
        slant: Option<i32>,
    ) -> Option<Instance<SkTypeface>> {
        matched(&self.0, &name, Some(StyleArg([weight, width, slant])))
    }
}

pub(crate) fn default_typeface(style: FontStyle) -> Option<Typeface> {
    font_mgr().legacy_make_typeface(None::<&str>, style)
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct FontMetricsOut {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
    pub bounds: RectOut,
}

fn glyphs(ids: &Floats) -> Vec<GlyphId> {
    ids.0.iter().map(|g| *g as GlyphId).collect()
}

#[class]
impl SkFont {
    pub fn new(typeface: Option<Instance<SkTypeface>>, size: Option<f32>) -> Self {
        let face = inner(&typeface, |t| &t.0).or_else(|| default_typeface(FontStyle::normal()));
        let mut font = face.map_or_else(Font::default, |f| Font::new(f, None));
        font.set_size(size.unwrap_or(14.0));
        font.set_edging(font::Edging::AntiAlias);
        font.set_subpixel(true);
        Self::from(font)
    }
    pub fn measure_text(&self, text: String, paint: Option<Instance<SkPaint>>) -> RectOut {
        let paint = inner(&paint, |p| &p.0);
        self.0.measure_str(text, paint.as_ref()).1.into()
    }
    pub fn get_text_width(&self, text: String, paint: Option<Instance<SkPaint>>) -> f32 {
        let paint = inner(&paint, |p| &p.0);
        self.0.measure_str(text, paint.as_ref()).0
    }
    pub fn get_glyph_i_ds(&self, text: String) -> Vec<u32> {
        self.0.str_to_glyphs_vec(text).into_iter().map(u32::from).collect()
    }
    pub fn get_glyph_widths(&self, ids: Floats) -> Vec<f32> {
        let ids = glyphs(&ids);
        let mut out = vec![0.0; ids.len()];
        self.0.get_widths(&ids, &mut out);
        out
    }
    pub fn get_glyph_intercepts(
        &self,
        ids: Floats,
        positions: Points,
        top: f32,
        bottom: f32,
    ) -> Result<Vec<f32>, String> {
        let ids = glyphs(&ids);
        let at = positions.0.get(..ids.len()).ok_or("glyphs need one position each")?;
        Ok(self.0.get_intercepts(&ids, at, (top, bottom), None))
    }
    pub fn get_metrics(&self) -> FontMetricsOut {
        let m = self.0.metrics().1;
        FontMetricsOut {
            ascent: m.ascent,
            descent: m.descent,
            leading: m.leading,
            bounds: skia_safe::Rect::new(m.x_min, m.top, m.x_max, m.bottom).into(),
        }
    }
    pub fn get_size(&self) -> f32 {
        self.0.size()
    }
    pub fn get_scale_x(&self) -> f32 {
        self.0.scale_x()
    }
    pub fn get_skew_x(&self) -> f32 {
        self.0.skew_x()
    }
    pub fn is_embolden(&self) -> bool {
        self.0.is_embolden()
    }
    pub fn get_typeface(&self) -> SkTypeface {
        self.0.typeface().into()
    }
    pub fn set_size(&mut self, size: f32) {
        self.0.set_size(size);
        self.bump();
    }
    pub fn set_scale_x(&mut self, x: f32) {
        self.0.set_scale_x(x);
        self.bump();
    }
    pub fn set_skew_x(&mut self, x: f32) {
        self.0.set_skew_x(x);
        self.bump();
    }
    pub fn set_embolden(&mut self, on: bool) {
        self.0.set_embolden(on);
        self.bump();
    }
    pub fn set_subpixel(&mut self, on: bool) {
        self.0.set_subpixel(on);
        self.bump();
    }
    pub fn set_linear_metrics(&mut self, on: bool) {
        self.0.set_linear_metrics(on);
        self.bump();
    }
    pub fn set_embedded_bitmaps(&mut self, on: bool) {
        self.0.set_embedded_bitmaps(on);
        self.bump();
    }
    pub fn set_edging(&mut self, edging: i32) {
        self.0.set_edging(match edging {
            0 => font::Edging::Alias,
            2 => font::Edging::SubpixelAntiAlias,
            _ => font::Edging::AntiAlias,
        });
        self.bump();
    }
    pub fn set_hinting(&mut self, hinting: i32) {
        self.0.set_hinting(match hinting {
            0 => FontHinting::None,
            1 => FontHinting::Slight,
            3 => FontHinting::Full,
            _ => FontHinting::Normal,
        });
        self.bump();
    }
    pub fn set_typeface(&mut self, typeface: Option<Instance<SkTypeface>>) {
        if let Some(face) = inner(&typeface, |t| &t.0).or_else(|| default_typeface(FontStyle::normal())) {
            self.0.set_typeface(face);
            self.bump();
        }
    }
}

#[class]
impl SkTextBlob {
    pub fn from_text(text: String, font: &SkFont) -> Result<SkTextBlob, String> {
        TextBlob::from_str(text, &font.0).map(Into::into).ok_or_else(bad("text blob"))
    }
    pub fn from_glyphs(ids: Floats, font: &SkFont) -> Result<SkTextBlob, String> {
        TextBlob::from_text(&glyphs(&ids)[..], &font.0).map(Into::into).ok_or_else(bad("text blob"))
    }
    pub fn from_rs_xform(text: String, transforms: Transforms, font: &SkFont) -> Result<SkTextBlob, String> {
        if font.0.count_str(&text) != transforms.0.len() {
            return Err("a text blob needs one transform per glyph".into());
        }
        TextBlob::from_rsxform(text.as_str(), &transforms.0, &font.0).map(Into::into).ok_or_else(bad("text blob"))
    }
    pub fn from_rs_xform_glyphs(ids: Floats, transforms: Transforms, font: &SkFont) -> Result<SkTextBlob, String> {
        if ids.0.len() != transforms.0.len() {
            return Err("a text blob needs one transform per glyph".into());
        }
        TextBlob::from_rsxform(&glyphs(&ids)[..], &transforms.0, &font.0).map(Into::into).ok_or_else(bad("text blob"))
    }
}

pub(crate) fn vertices(
    mode: VertexMode,
    positions: &[Point],
    textures: Option<&[Point]>,
    colors: Option<&[Color4f]>,
    indices: Option<&[f32]>,
) -> Result<Vertices, String> {
    let n = positions.len();
    if n == 0 {
        return Err("vertices need positions".into());
    }
    if textures.is_some_and(|t| t.len() != n) || colors.is_some_and(|c| c.len() != n) {
        return Err("vertices need as many textures and colors as positions".into());
    }
    if indices.is_some_and(|i| i.iter().any(|i| i.is_nan() || *i < 0.0 || *i as usize >= n)) {
        return Err("a vertex index is out of range".into());
    }
    if n > usize::from(u16::MAX) && indices.is_some() {
        return Err("indexed vertices are 65535 at most".into());
    }
    if let (VertexMode::TriangleFan, Some(fan)) = (mode, indices) {
        let triangles: Vec<f32> = fan.windows(2).skip(1).flat_map(|edge| [fan[0], edge[0], edge[1]]).collect();
        return vertices(VertexMode::Triangles, positions, textures, colors, Some(&triangles));
    }
    use skia_safe::vertices::BuilderFlags;
    let mut flags = BuilderFlags::empty();
    flags.set(BuilderFlags::HAS_TEX_COORDS, textures.is_some());
    flags.set(BuilderFlags::HAS_COLORS, colors.is_some());
    let mut builder = skia_safe::vertices::Builder::new(mode, n, indices.map_or(0, <[f32]>::len), flags);
    builder.positions().copy_from_slice(positions);
    if let (Some(to), Some(from)) = (builder.tex_coords(), textures) {
        to.copy_from_slice(from);
    }
    if let (Some(to), Some(from)) = (builder.colors(), colors) {
        to.iter_mut().zip(from).for_each(|(to, from)| *to = from.to_color());
    }
    if let (Some(to), Some(from)) = (builder.indices(), indices) {
        to.iter_mut().zip(from).for_each(|(to, from)| *to = *from as u16);
    }
    Ok(builder.detach())
}

#[class]
impl SkVertices {
    pub fn make(
        mode: i32,
        positions: Points,
        textures: Option<Points>,
        colors: Option<Colors>,
        indices: Option<Floats>,
    ) -> Result<SkVertices, String> {
        vertices(
            enums::vertex_mode(mode)?,
            &positions.0,
            textures.as_ref().map(|t| &t.0[..]),
            colors.as_ref().map(|c| &c.0[..]),
            indices.as_ref().map(|i| &i.0[..]),
        )
        .map(Into::into)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Assets(pub(crate) HashMap<String, Data>);

impl JsValue for Assets {
    fn ts_type(_types: &mut TsTypes) -> String {
        "Readonly<Record<string, SkData | null>>".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let mut out = HashMap::new();
        for key in value.keys()? {
            let data = <Option<Instance<SkData>> as Arg>::from_js(value.field(&key)?.get())?;
            if let Some(data) = inner(&data, |d| &d.0) {
                out.insert(key, data);
            }
        }
        Ok(Self(out))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

pub(crate) struct Resources {
    pub(crate) assets: Assets,
    pub(crate) fonts: FontMgr,
}

impl ResourceProvider for Resources {
    fn load(&self, path: &str, name: &str) -> Option<Data> {
        if let Some(data) = self.assets.0.get(name) {
            return Some(data.clone());
        }
        // why: skia-safe panics at a `;base64` with no comma after it.
        let embedded = path.is_empty() && name.starts_with("data:") && name.contains(',');
        match embedded.then(|| helpers::identify_resource_kind(path, name))? {
            helpers::ResourceKind::Base64(data) => Some(data),
            helpers::ResourceKind::DownloadFromUrl(_) => None,
        }
    }
    fn load_typeface(&self, name: &str, url: &str) -> Option<Typeface> {
        helpers::load_typeface(self, &self.fonts, name, url)
    }
    fn font_mgr(&self) -> FontMgr {
        self.fonts.clone()
    }
}

fn svg_document(text: &[u8], fonts: Option<Fonts>, assets: Option<Assets>) -> Result<SkSvg, JsError> {
    let fonts = fonts.map_or_else(font_mgr, |f| f.0);
    svg::Dom::from_bytes(text, Resources { assets: assets.unwrap_or_default(), fonts })
        .map(Into::into)
        .map_err(|_| errors::decode("svg", "SVG: the document is not an SVG Skia can read"))
}

#[class]
impl SkSvg {
    pub fn from_text(text: String, font_mgr: Option<Fonts>, assets: Option<Assets>) -> Result<SkSvg, JsError> {
        svg_document(text.as_bytes(), font_mgr, assets)
    }
    pub fn from_data(data: &SkData, font_mgr: Option<Fonts>, assets: Option<Assets>) -> Result<SkSvg, JsError> {
        svg_document(data.0.as_bytes(), font_mgr, assets)
    }
    pub fn width(&self) -> f32 {
        self.0.root().intrinsic_size().width
    }
    pub fn height(&self) -> f32 {
        self.0.root().intrinsic_size().height
    }
}

#[class]
pub struct SkRuntimeEffect {
    pub(crate) effect: RuntimeEffect,
    source: String,
    integer_slots: Vec<bool>,
    has_integers: bool,
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct UniformOut {
    pub columns: i32,
    pub rows: i32,
    pub slot: i32,
    pub is_integer: bool,
}

fn shape(ty: runtime_effect::uniform::Type) -> (i32, i32, bool) {
    use runtime_effect::uniform::Type;
    match ty {
        Type::Float => (1, 1, false),
        Type::Float2 => (1, 2, false),
        Type::Float3 => (1, 3, false),
        Type::Float4 => (1, 4, false),
        Type::Float2x2 => (2, 2, false),
        Type::Float3x3 => (3, 3, false),
        Type::Float4x4 => (4, 4, false),
        Type::Int => (1, 1, true),
        Type::Int2 => (1, 2, true),
        Type::Int3 => (1, 3, true),
        Type::Int4 => (1, 4, true),
    }
}

fn integer_slots(effect: &RuntimeEffect) -> Vec<bool> {
    let mut integer = vec![false; effect.uniform_size() / 4];
    for u in effect.uniforms() {
        if shape(u.ty()).2 {
            integer[u.offset() / 4..(u.offset() + u.size_in_bytes()) / 4].fill(true);
        }
    }
    integer
}

#[class]
impl SkRuntimeEffect {
    pub fn make(sksl: String) -> Result<SkRuntimeEffect, JsError> {
        let effect = RuntimeEffect::make_for_shader(&sksl, None).map_err(|text| errors::compilation(&text))?;
        let integer_slots = integer_slots(&effect);
        let has_integers = integer_slots.contains(&true);
        Ok(SkRuntimeEffect { integer_slots, has_integers, effect, source: sksl })
    }
    pub fn make_shader(&self, uniforms: Floats, local_matrix: Option<MatrixArg>) -> Result<SkShader, String> {
        self.shader(&uniforms.0, &[], local_matrix.map(|m| m.0).as_ref()).map(Into::into)
    }
    pub fn make_shader_with_children(
        &self,
        uniforms: Floats,
        children: Shaders,
        local_matrix: Option<MatrixArg>,
    ) -> Result<SkShader, String> {
        self.shader(&uniforms.0, &children.0, local_matrix.map(|m| m.0).as_ref()).map(Into::into)
    }
    pub fn get_uniform_count(&self) -> usize {
        self.effect.uniforms().len()
    }
    pub fn get_uniform_float_count(&self) -> usize {
        self.effect.uniform_size() / 4
    }
    pub fn get_uniform_name(&self, index: usize) -> Result<String, String> {
        self.effect.uniforms().get(index).map(|u| u.name().to_owned()).ok_or_else(|| format!("no uniform {index}"))
    }
    pub fn get_uniform(&self, index: usize) -> Result<UniformOut, String> {
        let uniforms = self.effect.uniforms();
        let u = uniforms.get(index).ok_or_else(|| format!("no uniform {index}"))?;
        let (columns, rows, is_integer) = shape(u.ty());
        Ok(UniformOut { columns, rows, slot: (u.offset() / 4) as i32, is_integer })
    }
    pub fn source(&self) -> String {
        self.source.clone()
    }
}

impl SkRuntimeEffect {
    pub(crate) fn shader(
        &self,
        uniforms: &[f32],
        children: &[Shader],
        matrix: Option<&Matrix>,
    ) -> Result<Shader, String> {
        let wanted = self.effect.children().len();
        if children.len() != wanted {
            return Err(format!("the program takes {wanted} child shaders, not {}", children.len()));
        }
        let children: Vec<_> = children.iter().cloned().map(runtime_effect::ChildPtr::Shader).collect();
        let data = self.uniform_data(uniforms)?;
        self.effect.make_shader(data, &children, matrix).ok_or_else(bad("shader"))
    }

    fn uniform_data(&self, floats: &[f32]) -> Result<Data, String> {
        if floats.len() != self.integer_slots.len() {
            return Err(format!(
                "the program's uniforms are {} numbers, not {}",
                self.integer_slots.len(),
                floats.len()
            ));
        }
        if !self.has_integers {
            // SAFETY: f32 has no padding and u8 no alignment, so the floats' memory reads as their bytes.
            let bytes = unsafe { std::slice::from_raw_parts(floats.as_ptr().cast::<u8>(), size_of_val(floats)) };
            return Ok(Data::new_copy(bytes));
        }
        let mut bytes = Vec::with_capacity(size_of_val(floats));
        for (f, int) in floats.iter().zip(&self.integer_slots) {
            bytes.extend(if *int { (*f as i32).to_ne_bytes() } else { f.to_ne_bytes() });
        }
        Ok(Data::new_with_owner(bytes))
    }
}

wrapper! { SkRuntimeShaderBuilder(skia_safe::runtime_effect::RuntimeShaderBuilder) }

#[class]
impl SkRuntimeShaderBuilder {
    pub fn new(effect: &SkRuntimeEffect) -> Self {
        Self(skia_safe::runtime_effect::RuntimeShaderBuilder::new(effect.effect.clone()))
    }
    pub fn set_uniform(&mut self, name: String, value: Floats) -> Result<(), String> {
        set_uniform(&mut self.0, &name, &value.0)
    }
}

pub(crate) fn set_uniform(
    builder: &mut skia_safe::runtime_effect::RuntimeShaderBuilder,
    name: &str,
    value: &[f32],
) -> Result<(), String> {
    builder.set_uniform_float(name, value).map_err(|e| format!("uniform `{name}`: {e:?}"))
}

#[derive(Debug, Clone)]
pub struct Shaders(pub(crate) Vec<Shader>);

impl JsValue for Shaders {
    fn ts_type(_types: &mut TsTypes) -> String {
        "readonly SkShader[]".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let len = value.array_len()?.ok_or_else(|| value.expected("an array of shaders"))?;
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let item = value.index(i)?;
            let shader = get::<SkShader>(item.get()).ok_or_else(|| item.get().expected("a shader"))?;
            out.push(shader.with(|s| s.0.clone()));
        }
        Ok(Self(out))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.null()))
    }
}

pub use crate::path::SkPath;

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(sksl: &str, floats: &[f32]) -> (bool, Vec<u8>) {
        let effect = SkRuntimeEffect::make(sksl.into()).unwrap();
        (effect.has_integers, effect.uniform_data(floats).unwrap().as_bytes().to_vec())
    }

    #[test]
    fn uniform_data_writes_floats_as_they_are_and_integers_as_integers() {
        let floats = "uniform float2 a; half4 main(float2 p) { return half4(a, 0, 1); }";
        let (has, data) = bytes(floats, &[1.5, -2.0]);
        assert!(!has);
        assert_eq!(data, [1.5f32.to_ne_bytes(), (-2.0f32).to_ne_bytes()].concat());
        let mixed = "uniform float a; uniform int b; half4 main(float2 p) { return half4(a, half(b), 0, 1); }";
        let (has, data) = bytes(mixed, &[0.25, 3.0]);
        assert!(has);
        assert_eq!(data, [0.25f32.to_ne_bytes(), 3i32.to_ne_bytes()].concat());
        assert!(SkRuntimeEffect::make(floats.into()).unwrap().uniform_data(&[1.0]).is_err());
    }

    #[test]
    fn data_from_bytes_keeps_the_bytes_it_is_given() {
        let bytes = vec![1u8, 2, 3];
        let at = bytes.as_ptr();
        let data = SkData::from_bytes(Bytes(bytes));
        assert_eq!(data.0.as_bytes(), [1, 2, 3]);
        assert_eq!(data.0.as_bytes().as_ptr(), at);
    }

    #[test]
    fn a_picture_comes_back_from_its_serialized_data() {
        let picture = crate::canvas::record(Rect::from_wh(4., 4.), |c| {
            c.clear(skia_safe::Color::RED);
            Ok(())
        })
        .unwrap();
        let back = SkPicture::from_data(&SkData(picture.serialize())).unwrap();
        assert_eq!(back.0.cull_rect(), picture.cull_rect());
        assert!(SkPicture::from_data(&SkData(Data::new_copy(&[1, 2, 3]))).is_err());
    }

    #[test]
    fn base64_is_rfc_4648() {
        let cases =
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")];
        for (text, encoded) in cases {
            assert_eq!(base64(text.as_bytes()), encoded);
        }
    }

    #[test]
    fn encode_to_base64_matches_base64_of_encoded_png() {
        let mut surface = crate::canvas::raster(2, 2).unwrap();
        surface.canvas().clear(skia_safe::Color::RED);
        let image = SkImage(surface.image_snapshot());
        let png = image.encode(Some(4), None).unwrap();
        let b64 = encoded_base64(&image.readable(), Some(4), None).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(b64, base64(&png));
    }

    #[test]
    fn zeroed_bytes_are_zero() {
        assert_eq!(zeroed(0), Some(vec![]));
        assert_eq!(zeroed(5), Some(vec![0; 5]));
    }
}
