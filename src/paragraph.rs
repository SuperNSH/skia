use std::cell::{Cell, RefCell};

use nsh_core::{
    element::{Class, ClassDef, JsHost, JsOwned, PropError, Ret, TsTypes},
    prelude::*,
};
use skia_safe::{
    Font, FontArguments, FontMgr, FourByteTag, GlyphId, PathBuilder, Point, Rect,
    font_arguments::{VariationPosition, variation_position::Coordinate},
    textlayout::{
        FontCollection, Paragraph, ParagraphBuilder, ParagraphStyle, PlaceholderAlignment, PlaceholderStyle,
        RectHeightStyle, RectWidthStyle, StrutStyle, TextAlign, TextBaseline, TextDecoration, TextDecorationStyle,
        TextDirection, TextHeightBehavior, TextShadow, TextStyle, TypefaceFontProvider,
    },
};

use crate::{
    args::{PointOut, RectOut, StyleArg},
    canvas::SkCanvas,
    objects::{SkFont, SkTypeface, family_name, font_mgr, font_style, matched},
    paint::SkPaint,
    path::{SkPath, done},
    value::Value,
};

fn int(v: &Value, key: &str) -> Option<i32> {
    v.num_field(key).map(|n| n as i32)
}

fn texts(v: &Value, key: &str) -> Option<Vec<String>> {
    match v.field(key)? {
        Value::List(l) => Some(l.iter().filter_map(Value::text).map(str::to_owned).collect()),
        _ => None,
    }
}

fn flag(v: &Value, key: &str) -> Option<bool> {
    match v.field(key)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn style_of(v: &Value) -> Option<skia_safe::FontStyle> {
    let s = v.field("fontStyle")?;
    Some(font_style(int(s, "weight"), int(s, "width"), int(s, "slant")))
}

fn text_style(mut style: TextStyle, v: &Value) -> TextStyle {
    if let Some(c) = v.field("color").and_then(Value::color) {
        style.set_color(c.to_color());
    }
    if let Some(c) = v.field("foregroundColor").and_then(Value::color) {
        style.set_foreground_paint(crate::paint::new_paint().set_color4f(c, None));
    }
    if let Some(c) = v.field("backgroundColor").and_then(Value::color) {
        style.set_background_paint(crate::paint::new_paint().set_color4f(c, None));
    }
    if let Some(n) = int(v, "decoration") {
        style.set_decoration_type(TextDecoration::from_bits_truncate(n as u32));
    }
    if let Some(c) = v.field("decorationColor").and_then(Value::color) {
        style.set_decoration_color(c.to_color());
    }
    if let Some(n) = v.num_field("decorationThickness") {
        style.set_decoration_thickness_multiplier(n);
    }
    if let Some(n) = int(v, "decorationStyle") {
        style.set_decoration_style(match n {
            1 => TextDecorationStyle::Double,
            2 => TextDecorationStyle::Dotted,
            3 => TextDecorationStyle::Dashed,
            4 => TextDecorationStyle::Wavy,
            _ => TextDecorationStyle::Solid,
        });
    }
    if let Some(f) = texts(v, "fontFamilies") {
        style.set_font_families(&f);
    }
    if let Some(Value::List(features)) = v.field("fontFeatures") {
        for f in features {
            if let (Some(name), Some(value)) = (f.field("name").and_then(Value::text), int(f, "value")) {
                style.add_font_feature(name, value);
            }
        }
    }
    if let Some(Value::List(axes)) = v.field("fontVariations") {
        let axes: Vec<Coordinate> = axes.iter().filter_map(variation).collect();
        if !axes.is_empty() {
            let position = VariationPosition { coordinates: &axes };
            style.set_font_arguments(&FontArguments::new().set_variation_design_position(position));
        }
    }
    if let Some(n) = v.num_field("fontSize") {
        style.set_font_size(n);
    }
    if let Some(s) = style_of(v) {
        style.set_font_style(s);
    }
    if let Some(n) = v.num_field("heightMultiplier") {
        style.set_height(n).set_height_override(true);
    }
    if let Some(b) = flag(v, "halfLeading") {
        style.set_half_leading(b);
    }
    if let Some(n) = v.num_field("letterSpacing") {
        style.set_letter_spacing(n);
    }
    if let Some(n) = v.num_field("wordSpacing") {
        style.set_word_spacing(n);
    }
    if let Some(t) = v.field("locale").and_then(Value::text) {
        style.set_locale(t);
    }
    if let Some(n) = int(v, "textBaseline") {
        style.set_text_baseline(baseline(n));
    }
    if let Some(Value::List(shadows)) = v.field("shadows") {
        style.reset_shadows();
        for s in shadows {
            style.add_shadow(TextShadow {
                color: s.field("color").and_then(Value::color).map_or(skia_safe::Color::BLACK, |c| c.to_color()),
                offset: s.field("offset").and_then(Value::point).unwrap_or_default(),
                blur_sigma: f64::from(s.num_field("blurRadius").unwrap_or(0.0)),
            });
        }
    }
    style
}

fn variation(v: &Value) -> Option<Coordinate> {
    let letters: [char; 4] = v.field("axis")?.text()?.chars().collect::<Vec<_>>().try_into().ok()?;
    let [a, b, c, d] = letters;
    Some(Coordinate { axis: FourByteTag::from_chars(a, b, c, d), value: v.num_field("value")? })
}

fn baseline(n: i32) -> TextBaseline {
    if n == 1 { TextBaseline::Ideographic } else { TextBaseline::Alphabetic }
}

fn strut_style(v: &Value) -> StrutStyle {
    let mut s = StrutStyle::new();
    if let Some(b) = flag(v, "strutEnabled") {
        s.set_strut_enabled(b);
    }
    if let Some(f) = texts(v, "fontFamilies") {
        s.set_font_families(&f);
    }
    if let Some(f) = style_of(v) {
        s.set_font_style(f);
    }
    if let Some(n) = v.num_field("fontSize") {
        s.set_font_size(n);
    }
    if let Some(n) = v.num_field("heightMultiplier") {
        s.set_height(n).set_height_override(true);
    }
    if let Some(b) = flag(v, "halfLeading") {
        s.set_half_leading(b);
    }
    if let Some(n) = v.num_field("leading") {
        s.set_leading(n);
    }
    if let Some(b) = flag(v, "forceStrutHeight") {
        s.set_force_strut_height(b);
    }
    s
}

fn paragraph_style(v: &Value) -> ParagraphStyle {
    let mut s = ParagraphStyle::new();
    if flag(v, "disableHinting") == Some(true) {
        s.turn_hinting_off();
    }
    if let Some(t) = v.field("ellipsis").and_then(Value::text) {
        s.set_ellipsis(t);
    }
    if let Some(n) = int(v, "maxLines").filter(|n| *n > 0) {
        s.set_max_lines(n as usize);
    }
    if let Some(b) = flag(v, "replaceTabCharacters") {
        s.set_replace_tab_characters(b);
    }
    if let Some(strut) = v.field("strutStyle") {
        s.set_strut_style(strut_style(strut));
    }
    if let Some(n) = int(v, "textAlign") {
        s.set_text_align(match n {
            1 => TextAlign::Right,
            2 => TextAlign::Center,
            3 => TextAlign::Justify,
            4 => TextAlign::Start,
            5 => TextAlign::End,
            _ => TextAlign::Left,
        });
    }
    if let Some(n) = int(v, "textDirection") {
        s.set_text_direction(if n == 0 { TextDirection::RTL } else { TextDirection::LTR });
    }
    if let Some(n) = int(v, "textHeightBehavior") {
        s.set_text_height_behavior(match n {
            1 => TextHeightBehavior::DisableFirstAscent,
            2 => TextHeightBehavior::DisableLastDescent,
            3 => TextHeightBehavior::DisableAll,
            _ => TextHeightBehavior::All,
        });
    }
    let mut base = s.text_style().clone();
    if let Some(n) = v.num_field("heightMultiplier") {
        // why: Skia m158 ignores ParagraphStyle::setHeight; only text and strut styles set line heights.
        base.set_height(n).set_height_override(true);
    }
    if let Some(t) = v.field("textStyle") {
        base = text_style(base, t);
    }
    s.set_text_style(&base);
    s
}

#[class]
pub struct SkTypefaceFontProvider(TypefaceFontProvider);

impl SkTypefaceFontProvider {
    pub(crate) fn fonts(&self) -> FontMgr {
        FontMgr::from(self.0.clone())
    }
}

#[class]
impl SkTypefaceFontProvider {
    pub fn make() -> SkTypefaceFontProvider {
        Self(TypefaceFontProvider::new())
    }
    pub fn register_font(&mut self, typeface: Instance<SkTypeface>, family_name: String) {
        typeface.with(|t| self.0.register_typeface(t.0.clone(), family_name.as_str()));
    }
    pub fn count_families(&self) -> usize {
        self.fonts().count_families()
    }
    pub fn get_family_name(&self, index: usize) -> Result<String, String> {
        family_name(&self.fonts(), index)
    }
    pub fn match_family_style(&self, name: String, style: Option<StyleArg>) -> Option<Instance<SkTypeface>> {
        matched(&self.fonts(), &name, style)
    }
}

fn default_font_collection() -> FontCollection {
    thread_local! {
        static FONTS: FontCollection = {
            let mut fonts = FontCollection::new();
            fonts.set_default_font_manager(font_mgr(), None);
            fonts
        };
    }
    FONTS.with(Clone::clone)
}

#[class]
pub struct SkParagraphBuilder {
    builder: ParagraphBuilder,
    reads_target: bool,
}

#[class]
impl SkParagraphBuilder {
    pub fn new(style: Value, provider: Option<Instance<SkTypefaceFontProvider>>) -> Self {
        let fonts = match provider {
            Some(p) => {
                let mut fonts = FontCollection::new();
                fonts.set_default_font_manager(font_mgr(), None);
                fonts.set_asset_font_manager(p.with(SkTypefaceFontProvider::fonts));
                fonts
            }
            None => default_font_collection(),
        };
        Self { builder: ParagraphBuilder::new(&paragraph_style(&style), fonts), reads_target: false }
    }
    pub fn add_text(this: Instance<Self>, text: String) -> Instance<Self> {
        this.with_mut(|b| done(b.builder.add_text(text)));
        this
    }
    pub fn push_style(
        this: Instance<Self>,
        style: Value,
        foreground: Option<Instance<SkPaint>>,
        background: Option<Instance<SkPaint>>,
    ) -> Instance<Self> {
        this.with_mut(|b| {
            let mut s = text_style(b.builder.peek_style(), &style);
            if let Some(p) = foreground {
                p.with(|p| {
                    b.reads_target |= crate::scene::reads_target(&p.0);
                    done(s.set_foreground_paint(&p.0));
                });
            }
            if let Some(p) = background {
                p.with(|p| {
                    b.reads_target |= crate::scene::reads_target(&p.0);
                    done(s.set_background_paint(&p.0));
                });
            }
            b.builder.push_style(&s);
        });
        this
    }
    pub fn pop(this: Instance<Self>) -> Instance<Self> {
        this.with_mut(|b| done(b.builder.pop()));
        this
    }
    pub fn add_placeholder(
        this: Instance<Self>,
        width: Option<f32>,
        height: Option<f32>,
        alignment: Option<i32>,
        base: Option<i32>,
        offset: Option<f32>,
    ) -> Instance<Self> {
        let alignment = match alignment.unwrap_or(0) {
            1 => PlaceholderAlignment::AboveBaseline,
            2 => PlaceholderAlignment::BelowBaseline,
            3 => PlaceholderAlignment::Top,
            4 => PlaceholderAlignment::Bottom,
            5 => PlaceholderAlignment::Middle,
            _ => PlaceholderAlignment::Baseline,
        };
        let style = PlaceholderStyle::new(
            width.unwrap_or(0.0),
            height.unwrap_or(0.0),
            alignment,
            baseline(base.unwrap_or(0)),
            offset.unwrap_or(0.0),
        );
        this.with_mut(|b| done(b.builder.add_placeholder(&style)));
        this
    }
    pub fn build(&mut self) -> SkParagraph {
        let paragraph = RefCell::new(self.builder.build());
        SkParagraph { paragraph, last_layout_width: Cell::new(None), reads_target: self.reads_target }
    }
    pub fn reset(&mut self) {
        self.builder.reset();
        self.reads_target = false;
    }
}

#[class]
pub struct SkParagraph {
    paragraph: RefCell<Paragraph>,
    last_layout_width: Cell<Option<u32>>,
    reads_target: bool,
}

impl SkParagraph {
    pub(crate) fn reads_target(&self) -> bool {
        self.reads_target
    }
    pub(crate) fn layout_and_paint(&self, width: f32, canvas: &skia_safe::Canvas, at: (f32, f32)) {
        self.layout(width);
        self.paragraph.borrow().paint(canvas, at);
    }
}

impl std::fmt::Debug for SkParagraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SkParagraph")
    }
}

struct GlyphRun {
    font: Font,
    origin: Point,
    advance: (f32, f32),
    glyphs: Vec<GlyphId>,
    positions: Vec<Point>,
    bounds: Vec<Rect>,
    utf8_starts: Vec<u32>,
    flags: u32,
}

pub struct Visit(Option<GlyphRun>);

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct SizeOut {
    pub width: f32,
    pub height: f32,
}

impl Ret for Visit {
    fn ts_type(types: &mut TsTypes) -> String {
        let font = types.class(SkFont::DEF);
        let point = "{ x: number; y: number }";
        let size = "width: number; height: number";
        format!(
            "{{ font: {font}; origin: {point}; advance: {{ {size} }}; glyphs: number[]; positions: {point}[]; bounds: \
             {{ x: number; y: number; {size} }}[]; utf8Starts: number[]; flags: number }} | null"
        )
    }
    fn into_js<'a>(self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let Some(run) = self.0 else { return Ok(JsOwned::new(host, host.null())) };
        let object = JsOwned::new(host, host.new_object()?);
        let set = |key: &str, value: JsOwned<'a>| host.set_field(object.get().raw(), key, value.into_raw());
        let (width, height) = run.advance;
        let glyphs: Vec<u32> = run.glyphs.into_iter().map(u32::from).collect();
        let positions: Vec<PointOut> = run.positions.into_iter().map(Into::into).collect();
        let bounds: Vec<RectOut> = run.bounds.into_iter().map(Into::into).collect();
        set("font", Instance::new(SkFont::from(run.font)).into_js(host)?)?;
        set("origin", PointOut::from(run.origin).to_js(host)?)?;
        set("advance", SizeOut { width, height }.to_js(host)?)?;
        set("glyphs", glyphs.to_js(host)?)?;
        set("positions", positions.to_js(host)?)?;
        set("bounds", bounds.to_js(host)?)?;
        set("utf8Starts", run.utf8_starts.to_js(host)?)?;
        set("flags", run.flags.to_js(host)?)?;
        Ok(object)
    }
    fn classes(out: &mut Vec<&'static ClassDef>) {
        out.push(SkFont::DEF);
    }
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct LineMetricsOut {
    pub start_index: u32,
    pub end_index: u32,
    pub end_excluding_whitespaces: u32,
    pub end_including_newline: u32,
    pub is_hard_break: bool,
    pub ascent: f64,
    pub descent: f64,
    pub height: f64,
    pub width: f64,
    pub left: f64,
    pub baseline: f64,
    pub line_number: u32,
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct RectWithDirection {
    pub rect: RectOut,
    pub direction: i32,
}

#[class]
impl SkParagraph {
    pub fn layout(&self, width: f32) {
        if !width.is_nan() && self.last_layout_width.get() == Some(width.to_bits()) {
            return;
        }
        self.paragraph.borrow_mut().layout(width);
        self.last_layout_width.set((!width.is_nan()).then_some(width.to_bits()));
    }
    pub fn paint(&self, canvas: Instance<SkCanvas>, x: f32, y: f32) -> Result<(), String> {
        canvas.with(|c| c.draw(|c| self.paragraph.borrow().paint(c, (x, y))))
    }
    pub fn get_height(&self) -> f32 {
        self.paragraph.borrow().height()
    }
    pub fn get_max_width(&self) -> f32 {
        self.paragraph.borrow().max_width()
    }
    pub fn get_min_intrinsic_width(&self) -> f32 {
        self.paragraph.borrow().min_intrinsic_width()
    }
    pub fn get_max_intrinsic_width(&self) -> f32 {
        self.paragraph.borrow().max_intrinsic_width()
    }
    pub fn get_longest_line(&self) -> f32 {
        self.paragraph.borrow().longest_line()
    }
    pub fn get_glyph_position_at_coordinate(&self, x: f32, y: f32) -> i32 {
        self.paragraph.borrow().get_glyph_position_at_coordinate((x, y)).position
    }
    pub fn get_rects_for_range(&self, start: usize, end: usize) -> Vec<RectOut> {
        let p = self.paragraph.borrow();
        let boxes = p.get_rects_for_range(start..end, RectHeightStyle::Tight, RectWidthStyle::Tight);
        boxes.iter().map(|b| b.rect.into()).collect()
    }
    pub fn get_rects_for_placeholders(&self) -> Vec<RectWithDirection> {
        let p = self.paragraph.borrow();
        let boxes = p.get_rects_for_placeholders();
        boxes.iter().map(|b| RectWithDirection { rect: b.rect.into(), direction: b.direct as i32 }).collect()
    }
    pub fn get_path(&self, line_number: i32) -> Option<Instance<SkPath>> {
        let mut paragraph = self.paragraph.borrow_mut();
        let line = usize::try_from(line_number).ok().filter(|l| *l < paragraph.line_number())?;
        let mut out = PathBuilder::new();
        // why: skparagraph's own get_path returns only a line's last run.
        paragraph.extended_visit(|at, run| {
            let Some(run) = run.filter(|_| at == line) else { return };
            for (glyph, position) in run.glyphs().iter().zip(run.positions()) {
                if let Some(path) = run.font().get_path(*glyph) {
                    out.add_path_with_offset(&path, run.origin() + *position, None);
                }
            }
        });
        Some(Instance::new(out.detach().into()))
    }
    pub fn extended_visit(this: Instance<Self>, visitor: Callback<(u32, Visit)>) -> Result<(), String> {
        let mut visits = Vec::new();
        this.with(|p| {
            p.paragraph.borrow_mut().extended_visit(|line, run| {
                let run = run.map(|r| GlyphRun {
                    font: r.font().clone(),
                    origin: r.origin(),
                    advance: (r.advance().width, r.advance().height),
                    glyphs: r.glyphs().to_vec(),
                    positions: r.positions().to_vec(),
                    bounds: r.bounds().to_vec(),
                    utf8_starts: r.utf8_starts()[..r.count()].to_vec(),
                    flags: r.flags().bits(),
                });
                visits.push((line as u32, Visit(run)));
            });
        });
        visits.into_iter().try_for_each(|visit| visitor.call(visit))
    }
    pub fn get_line_metrics(&self) -> Vec<LineMetricsOut> {
        let p = self.paragraph.borrow();
        p.get_line_metrics()
            .iter()
            .map(|m| LineMetricsOut {
                start_index: m.start_index as u32,
                end_index: m.end_index as u32,
                end_excluding_whitespaces: m.end_excluding_whitespaces as u32,
                end_including_newline: m.end_including_newline as u32,
                is_hard_break: m.hard_break,
                ascent: m.ascent,
                descent: m.descent,
                height: m.height,
                width: m.width,
                left: m.left,
                baseline: m.baseline,
                line_number: m.line_number as u32,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::BlendMode;

    fn paint_with_blend(mode: BlendMode) -> Instance<SkPaint> {
        let mut paint = crate::paint::new_paint();
        paint.set_blend_mode(mode);
        Instance::new(SkPaint::from(paint))
    }

    #[test]
    fn reads_target_tracks_foreground_and_background_and_clears_on_reset() {
        let builder = Instance::new(SkParagraphBuilder::new(Value::Null, None));
        assert!(!builder.with_mut(SkParagraphBuilder::build).reads_target());

        let builder = SkParagraphBuilder::push_style(
            builder,
            Value::Null,
            Some(paint_with_blend(BlendMode::SrcOver)),
            Some(paint_with_blend(BlendMode::SrcOver)),
        );
        assert!(!builder.with_mut(SkParagraphBuilder::build).reads_target());

        let builder =
            SkParagraphBuilder::push_style(builder, Value::Null, Some(paint_with_blend(BlendMode::Multiply)), None);
        assert!(builder.with_mut(SkParagraphBuilder::build).reads_target());

        builder.with_mut(SkParagraphBuilder::reset);
        assert!(!builder.with_mut(SkParagraphBuilder::build).reads_target());

        let builder =
            SkParagraphBuilder::push_style(builder, Value::Null, None, Some(paint_with_blend(BlendMode::Multiply)));
        assert!(builder.with_mut(SkParagraphBuilder::build).reads_target());

        builder.with_mut(SkParagraphBuilder::reset);
        assert!(!builder.with_mut(SkParagraphBuilder::build).reads_target());
    }

    #[test]
    fn paragraph_height_multiplier_sets_the_line_height_of_its_text() {
        let height = |style: Value| {
            let builder = Instance::new(SkParagraphBuilder::new(style, None));
            let builder = SkParagraphBuilder::add_text(builder, "one\ntwo".into());
            let paragraph = builder.with_mut(SkParagraphBuilder::build);
            paragraph.layout(500.);
            paragraph.get_height()
        };
        let plain = height(Value::Null);
        let tall = height(Value::Fields(Box::new([("heightMultiplier".into(), Value::Number(3.))])));
        assert!(tall > plain * 2.0, "{tall} is not three times {plain}");
    }

    #[test]
    fn layout_caches_last_width_and_skips_redundant_borrow_mut() {
        let builder = Instance::new(SkParagraphBuilder::new(Value::Null, None));
        let builder = SkParagraphBuilder::add_text(builder, "hello world".into());
        let paragraph = builder.with_mut(SkParagraphBuilder::build);
        assert_eq!(paragraph.last_layout_width.get(), None);

        paragraph.layout(120.0);
        assert_eq!(paragraph.last_layout_width.get(), Some(120.0f32.to_bits()));
        assert_eq!(paragraph.get_max_width(), 120.0);

        let held = paragraph.paragraph.borrow();
        paragraph.layout(120.0);
        drop(held);
        assert_eq!(paragraph.last_layout_width.get(), Some(120.0f32.to_bits()));

        paragraph.layout(240.0);
        assert_eq!(paragraph.last_layout_width.get(), Some(240.0f32.to_bits()));
        assert_eq!(paragraph.get_max_width(), 240.0);

        paragraph.layout(f32::NAN);
        assert_eq!(paragraph.last_layout_width.get(), None);
    }
}
