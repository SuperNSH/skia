use skia_safe::{AlphaType, ColorType, Data, ISize, Image, ImageInfo, images};

fn pack_raster(data: &[u8], width: usize, height: usize, row: usize, color: ColorType, flip: bool) -> Option<Image> {
    let tight = width.checked_mul(4)?;
    let needed = row.checked_mul(height.checked_sub(1)?)?.checked_add(tight)?;
    if tight == 0 || row < tight || data.len() < needed {
        return None;
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(tight.checked_mul(height)?).ok()?;
    let rows = data.chunks(row).take(height);
    if flip {
        for line in rows.rev() {
            pixels.extend_from_slice(&line[..tight]);
        }
    } else {
        for line in rows {
            pixels.extend_from_slice(&line[..tight]);
        }
    }
    for alpha in pixels.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    let size = ISize::new(i32::try_from(width).ok()?, i32::try_from(height).ok()?);
    let info = ImageInfo::new(size, color, AlphaType::Opaque, None);
    images::raster_from_data(&info, Data::new_with_owner(pixels), tight)
}

pub(crate) fn raster(data: &[u8], width: usize, height: usize, row: usize, color: ColorType) -> Option<Image> {
    pack_raster(data, width, height, row, color, false)
}

#[cfg(any(windows, test))]
pub(crate) fn raster_flipped(data: &[u8], width: usize, height: usize, row: usize, color: ColorType) -> Option<Image> {
    pack_raster(data, width, height, row, color, true)
}

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy)]
pub(crate) struct Plane<'a> {
    pub data: &'a [u8],
    pub row: usize,
    pub step: usize,
}

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Matrix {
    pub bt709: bool,
    pub full: bool,
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn yuv_to_rgba(
    [y, u, v]: [Plane<'_>; 3],
    (left, top): (usize, usize),
    (width, height): (usize, usize),
    matrix: Matrix,
) -> Option<Vec<u8>> {
    let (luma, black) = if matrix.full { (65536, 0) } else { (76309, 16) };
    let [red_v, green_u, green_v, blue_u] = match (matrix.bt709, matrix.full) {
        (false, false) => [104597, -25675, -53279, 132201],
        (true, false) => [117489, -13975, -34925, 138438],
        (false, true) => [91881, -22554, -46802, 116130],
        (true, true) => [103206, -12276, -30679, 121609],
    };
    let mut out = Vec::new();
    out.try_reserve_exact(width.checked_mul(height)?.checked_mul(4)?).ok()?;
    for line in top..top.checked_add(height)? {
        for column in left..left.checked_add(width)? {
            let l = i32::from(*y.data.get(line * y.row + column * y.step)?);
            let cb = i32::from(*u.data.get((line / 2) * u.row + (column / 2) * u.step)?) - 128;
            let cr = i32::from(*v.data.get((line / 2) * v.row + (column / 2) * v.step)?) - 128;
            let base = (l - black) * luma + 32768;
            let channel = |value: i32| (value >> 16).clamp(0, 255) as u8;
            out.extend([
                channel(base + red_v * cr),
                channel(base + green_u * cb + green_v * cr),
                channel(base + blue_u * cb),
                255,
            ]);
        }
    }
    Some(out)
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux", test))]
pub(crate) fn rotation(a: f64, b: f64, c: f64, d: f64) -> i32 {
    let near = |value: f64, to: f64| (value - to).abs() < 0.001;
    let is = |m: [f64; 4]| near(a, m[0]) && near(b, m[1]) && near(c, m[2]) && near(d, m[3]);
    if is([0.0, 1.0, -1.0, 0.0]) {
        90
    } else if is([-1.0, 0.0, 0.0, -1.0]) {
        180
    } else if is([0.0, -1.0, 1.0, 0.0]) {
        270
    } else {
        0
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn mp4_rotation(bytes: &[u8]) -> Option<i32> {
    fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
        std::iter::from_fn(move || {
            let size32 = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
            let kind: [u8; 4] = data.get(4..8)?.try_into().ok()?;
            let (total, header) = match size32 {
                0 => (data.len(), 8),
                1 => (usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?, 16),
                n => (n, 8),
            };
            if total < header || total > data.len() {
                return None;
            }
            let body = &data[header..total];
            data = &data[total..];
            Some((kind, body))
        })
    }

    for (top_kind, top_body) in boxes(bytes) {
        if top_kind != *b"moov" {
            continue;
        }
        for (moov_kind, moov_body) in boxes(top_body) {
            if moov_kind != *b"trak" {
                continue;
            }
            let mut is_video = false;
            let mut angle = None;
            for (trak_kind, trak_body) in boxes(moov_body) {
                if trak_kind == *b"tkhd" {
                    let version = *trak_body.first()?;
                    let offset = if version == 0 { 40 } else { 52 };
                    let m = trak_body.get(offset..offset + 24)?;
                    let fixed = |i: usize| f64::from(i32::from_be_bytes(m[i..i + 4].try_into().unwrap())) / 65536.0;
                    angle = Some(rotation(fixed(0), fixed(4), fixed(12), fixed(16)));
                } else if trak_kind == *b"mdia" {
                    for (mdia_kind, mdia_body) in boxes(trak_body) {
                        if mdia_kind == *b"hdlr" && mdia_body.get(8..12) == Some(b"vide") {
                            is_video = true;
                        }
                    }
                }
            }
            if is_video {
                return angle;
            }
        }
    }
    None
}

pub(crate) fn extension(bytes: &[u8]) -> &'static str {
    if bytes.get(4..8) == Some(b"ftyp") {
        return if bytes.get(8..12) == Some(b"qt  ") { "mov" } else { "mp4" };
    }
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return "webm";
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI ") {
        return "avi";
    }
    "mp4"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(y: u8, u: u8, v: u8, matrix: Matrix) -> Vec<u8> {
        let plane = |data| Plane { data, row: 1, step: 1 };
        yuv_to_rgba([plane(&[y]), plane(&[u]), plane(&[v])], (0, 0), (1, 1), matrix).unwrap()
    }

    #[test]
    fn yuv_becomes_rgb_by_its_matrix_and_range() {
        let close = |got: Vec<u8>, want: [u8; 4]| {
            assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "{got:?} is not {want:?}");
        };
        let sd = Matrix { bt709: false, full: false };
        close(one(16, 128, 128, sd), [0, 0, 0, 255]);
        close(one(235, 128, 128, sd), [255, 255, 255, 255]);
        close(one(81, 90, 240, sd), [255, 0, 0, 255]);
        close(one(41, 240, 110, sd), [0, 0, 255, 255]);
        close(one(63, 102, 240, Matrix { bt709: true, full: false }), [255, 0, 0, 255]);
        close(one(76, 85, 255, Matrix { bt709: false, full: true }), [255, 0, 0, 255]);
        close(one(54, 99, 255, Matrix { bt709: true, full: true }), [255, 0, 0, 255]);
    }

    #[test]
    fn yuv_is_cropped_and_follows_strides() {
        let y = [0, 0, 0, 0, 0, 0, 235, 16, 0, 0, 235, 16];
        let chroma = [0, 0, 0, 128, 0];
        let y = Plane { data: &y, row: 4, step: 1 };
        let c = Plane { data: &chroma, row: 0, step: 3 };
        let rgba = yuv_to_rgba([y, c, c], (2, 1), (2, 2), Matrix { bt709: false, full: false }).unwrap();
        assert_eq!(rgba, [255, 255, 255, 255, 0, 0, 0, 255].repeat(2));
        assert!(yuv_to_rgba([y, c, c], (2, 2), (2, 2), Matrix { bt709: false, full: false }).is_none());
    }

    #[test]
    fn rows_are_packed_and_opaque() {
        let data = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0];
        let image = raster(&data, 1, 2, 8, ColorType::RGBA8888).unwrap();
        assert_eq!(crate::objects::read_pixels(&image).unwrap(), [1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(raster(&data, 1, 3, 8, ColorType::RGBA8888).is_none());
        assert!(raster(&data, 0, 2, 8, ColorType::RGBA8888).is_none());
        assert!(raster(&data, 4, 1, 8, ColorType::RGBA8888).is_none());
    }

    #[test]
    fn rows_are_flipped_vertically_and_opaque() {
        let data = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0];
        let image = raster_flipped(&data, 1, 2, 8, ColorType::RGBA8888).unwrap();
        assert_eq!(crate::objects::read_pixels(&image).unwrap(), [4, 5, 6, 255, 1, 2, 3, 255]);
        assert!(raster_flipped(&data, 1, 3, 8, ColorType::RGBA8888).is_none());
        assert!(raster_flipped(&data, 0, 2, 8, ColorType::RGBA8888).is_none());
        assert!(raster_flipped(&data, 4, 1, 8, ColorType::RGBA8888).is_none());
    }

    #[test]
    fn the_track_matrix_gives_the_rotation() {
        assert_eq!(rotation(1.0, 0.0, 0.0, 1.0), 0);
        assert_eq!(rotation(0.0, 1.0, -1.0, 0.0), 90);
        assert_eq!(rotation(-1.0, 0.0, 0.0, -1.0), 180);
        assert_eq!(rotation(0.0, -1.0, 1.0, 0.0), 270);
    }

    #[test]
    fn a_container_is_known_by_its_first_bytes() {
        assert_eq!(extension(b"\0\0\0\x20ftypisom"), "mp4");
        assert_eq!(extension(b"\0\0\0\x14ftypqt  "), "mov");
        assert_eq!(extension(&[0x1a, 0x45, 0xdf, 0xa3, 0]), "webm");
        assert_eq!(extension(b"RIFF\0\0\0\0AVI LIST"), "avi");
        assert_eq!(extension(b""), "mp4");
    }

    #[test]
    fn mp4_tkhd_matrix_gives_the_rotation() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tsx-app/assets/rotated.mp4");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(mp4_rotation(&bytes), Some(90));
    }
}
