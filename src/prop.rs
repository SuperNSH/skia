macro_rules! keys {
    ($($key:ident = $name:literal,)*) => {
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum KnownKey {
            $($key,)*
        }

        const _: () = assert!([$(KnownKey::$key,)*].len() <= 128);

        impl KnownKey {
            pub(crate) const NAMES: &[&str] = &[$($name,)*];
            const ALL: &[KnownKey] = &[$(KnownKey::$key,)*];

            pub(crate) const fn bit(self) -> u128 {
                1 << self as u32
            }

            pub(crate) fn as_str(self) -> &'static str {
                Self::NAMES[self as usize]
            }

            pub(crate) fn from_id(id: u32) -> Option<Self> {
                Self::ALL.get(id as usize).copied()
            }

            pub(crate) fn parse(name: &str) -> Option<Self> {
                Some(match name {
                    $($name => KnownKey::$key,)*
                    _ => return None,
                })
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

const fn mask(keys: &[KnownKey]) -> u128 {
    let (mut out, mut i) = (0, 0);
    while i < keys.len() {
        out |= keys[i].bit();
        i += 1;
    }
    out
}

pub(crate) const PAINT_MASK: u128 = mask(&[
    KnownKey::Opacity,
    KnownKey::Color,
    KnownKey::StrokeWidth,
    KnownKey::BlendMode,
    KnownKey::Style,
    KnownKey::StrokeJoin,
    KnownKey::StrokeCap,
    KnownKey::StrokeMiter,
    KnownKey::AntiAlias,
    KnownKey::Dither,
    KnownKey::Paint,
]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_name_is_its_own_key_and_id() {
        for (id, name) in KnownKey::NAMES.iter().enumerate() {
            let key = KnownKey::parse(name).unwrap_or_else(|| panic!("{name} is no known key"));
            assert_eq!(key.as_str(), *name);
            assert_eq!(key as usize, id);
            assert_eq!(KnownKey::from_id(id as u32), Some(key));
        }
        assert_eq!(KnownKey::from_id(KnownKey::NAMES.len() as u32), None);
    }

    #[test]
    fn an_unknown_name_is_no_known_key() {
        assert_eq!(KnownKey::parse("myOwnProp"), None);
    }

    #[test]
    fn every_known_key_has_its_own_bit() {
        let mut seen = 0u128;
        for name in KnownKey::NAMES {
            let bit = KnownKey::parse(name).unwrap().bit();
            assert_eq!(bit.count_ones(), 1, "{name}");
            assert_eq!(seen & bit, 0, "{name} shares a bit");
            seen |= bit;
        }
    }

    #[test]
    fn only_paint_props_are_paint_props() {
        let is_paint = |key: KnownKey| key.bit() & PAINT_MASK != 0;
        assert!(is_paint(KnownKey::StrokeWidth));
        assert!(is_paint(KnownKey::Opacity));
        assert!(!is_paint(KnownKey::ZIndex));
    }
}
