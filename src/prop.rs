use std::sync::Arc;

macro_rules! keys {
    ($($key:ident = $name:literal,)*) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub(crate) enum PropKey {
            $($key,)*
            Custom(Arc<str>),
        }

        #[derive(Clone, Copy)]
        #[allow(dead_code)]
        enum Bit { $($key,)* }

        const _: () = assert!([$(Bit::$key,)*].len() <= 128);

        impl PropKey {
            #[cfg(test)]
            const NAMES: &[&str] = &[$($name,)*];

            pub(crate) fn bit(&self) -> u128 {
                match self {
                    $(PropKey::$key => 1 << Bit::$key as u32,)*
                    PropKey::Custom(_) => 0,
                }
            }

            pub(crate) fn as_str(&self) -> &str {
                match self {
                    $(PropKey::$key => $name,)*
                    PropKey::Custom(name) => name,
                }
            }
        }

        impl From<String> for PropKey {
            fn from(name: String) -> Self {
                match name.as_str() {
                    $($name => PropKey::$key,)*
                    _ => PropKey::Custom(name.into()),
                }
            }
        }
    };
}

keys! {
    Advance = "advance",
    Animation = "animation",
    AntiAlias = "antiAlias",
    BlendMode = "blendMode",
    Blob = "blob",
    Blur = "blur",
    Box = "box",
    C = "c",
    ChannelX = "channelX",
    ChannelY = "channelY",
    Clip = "clip",
    Color = "color",
    ColorBlendMode = "colorBlendMode",
    Colors = "colors",
    Cx = "cx",
    Cy = "cy",
    Deviation = "deviation",
    Dither = "dither",
    Dx = "dx",
    Dy = "dy",
    End = "end",
    EndR = "endR",
    FillType = "fillType",
    Filter = "filter",
    Fit = "fit",
    Flags = "flags",
    Font = "font",
    Frame = "frame",
    FreqX = "freqX",
    FreqY = "freqY",
    Glyphs = "glyphs",
    Height = "height",
    Image = "image",
    Indices = "indices",
    InitialOffset = "initialOffset",
    Inner = "inner",
    Intervals = "intervals",
    InvertClip = "invertClip",
    Layer = "layer",
    Length = "length",
    Matrix = "matrix",
    Mode = "mode",
    Octaves = "octaves",
    Opacity = "opacity",
    Operator = "operator",
    Origin = "origin",
    Outer = "outer",
    P1 = "p1",
    P2 = "p2",
    Paint = "paint",
    Paragraph = "paragraph",
    Patch = "patch",
    Path = "path",
    Phase = "phase",
    Picture = "picture",
    Points = "points",
    Positions = "positions",
    R = "r",
    Radius = "radius",
    Rect = "rect",
    RespectCTM = "respectCTM",
    Sampling = "sampling",
    Scale = "scale",
    Seed = "seed",
    ShadowOnly = "shadowOnly",
    Source = "source",
    Spread = "spread",
    Sprites = "sprites",
    Start = "start",
    StartR = "startR",
    Stroke = "stroke",
    StrokeCap = "strokeCap",
    StrokeJoin = "strokeJoin",
    StrokeMiter = "strokeMiter",
    StrokeWidth = "strokeWidth",
    Style = "style",
    Svg = "svg",
    T = "t",
    Text = "text",
    Texture = "texture",
    Textures = "textures",
    TileHeight = "tileHeight",
    TileWidth = "tileWidth",
    Transform = "transform",
    Transforms = "transforms",
    Tx = "tx",
    Ty = "ty",
    Uniforms = "uniforms",
    Vertices = "vertices",
    Width = "width",
    X = "x",
    Y = "y",
    ZIndex = "zIndex",
}

const fn mask(bits: &[Bit]) -> u128 {
    let (mut out, mut i) = (0, 0);
    while i < bits.len() {
        out |= 1 << bits[i] as u32;
        i += 1;
    }
    out
}

pub(crate) const PAINT_MASK: u128 = mask(&[
    Bit::Opacity,
    Bit::Color,
    Bit::StrokeWidth,
    Bit::BlendMode,
    Bit::Style,
    Bit::StrokeJoin,
    Bit::StrokeCap,
    Bit::StrokeMiter,
    Bit::AntiAlias,
    Bit::Dither,
    Bit::Paint,
]);

impl PropKey {
    #[cfg(test)]
    fn is_paint(&self) -> bool {
        self.bit() & PAINT_MASK != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_name_is_its_own_key() {
        for name in PropKey::NAMES {
            let key = PropKey::from(name.to_string());
            assert!(!matches!(key, PropKey::Custom(_)), "{name} fell back to a custom key");
            assert_eq!(key.as_str(), *name);
        }
    }

    #[test]
    fn an_unknown_name_is_a_custom_key() {
        let key = PropKey::from("myOwnProp".to_string());
        assert_eq!(key, PropKey::Custom("myOwnProp".into()));
        assert_eq!(key.as_str(), "myOwnProp");
        assert_ne!(key, PropKey::Custom("another".into()));
    }

    #[test]
    fn every_known_key_has_its_own_bit_and_a_custom_one_none() {
        let mut seen = 0u128;
        for name in PropKey::NAMES {
            let bit = PropKey::from(name.to_string()).bit();
            assert_eq!(bit.count_ones(), 1, "{name}");
            assert_eq!(seen & bit, 0, "{name} shares a bit");
            seen |= bit;
        }
        assert_eq!(PropKey::Custom("x".into()).bit(), 0);
    }

    #[test]
    fn only_paint_props_are_paint_props() {
        assert!(PropKey::StrokeWidth.is_paint());
        assert!(PropKey::Opacity.is_paint());
        assert!(!PropKey::ZIndex.is_paint());
        assert!(!PropKey::Custom("color".into()).is_paint());
    }
}
