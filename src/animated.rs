use nsh_core::{
    element::{JsError, Later},
    prelude::*,
};
use skia_safe::{
    AlphaType, Codec, ColorType, Data, Image, ImageInfo,
    codec::{Options, Result as Decoded, codec_animation::DisposalMethod},
    images,
};

use crate::{
    errors::{decode, off_thread},
    objects::{SkData, SkImage},
};

const FINISHED: i32 = -1;

struct Frames {
    codec: Codec<'static>,
    count: usize,
    repeats: Option<usize>,
    index: usize,
    pixels: Option<Data>,
}

fn decode_frame(codec: &mut Codec<'_>, index: usize, prior: Option<(usize, &Data)>) -> Option<(Image, Data)> {
    let info = ImageInfo::new(codec.dimensions(), ColorType::RGBA8888, AlphaType::Premul, None);
    let row = info.min_row_bytes();
    let size = info.compute_byte_size(row);
    let prior = prior.filter(|(_, shown)| shown.len() == size);
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(size).ok()?;
    match prior {
        Some((_, shown)) => pixels.extend_from_slice(shown),
        None => pixels.resize(size, 0),
    }
    let options = Options { frame_index: index, prior_frame: prior.map(|(i, _)| i), ..Options::default() };
    match codec.get_pixels_with_options(&info, &mut pixels, row, Some(&options)) {
        Decoded::Success | Decoded::IncompleteInput => {
            let pixels = Data::new_with_owner(pixels);
            Some((images::raster_from_data(&info, pixels.clone(), row)?, pixels))
        }
        _ => None,
    }
}

impl Frames {
    fn next(&mut self) -> Option<(Image, i32)> {
        let index = (self.index + 1) % self.count;
        let info = self.codec.get_frame_info(index).filter(|i| i.fully_received)?;
        let shown = self.codec.get_frame_info(self.index)?;
        // why: Skia's codec reuses the pixels given only for a frame that builds on the one in them.
        let over = self.pixels.is_some()
            && index > self.index
            && usize::try_from(info.required_frame).is_ok_and(|required| required <= self.index)
            && shown.disposal_method != DisposalMethod::RestorePrevious;
        let prior = self.pixels.as_ref().filter(|_| over).map(|shown| (self.index, shown));
        let (image, pixels) = decode_frame(&mut self.codec, index, prior)?;
        self.pixels = Some(pixels);
        self.index = index;
        if index + 1 == self.count {
            match &mut self.repeats {
                Some(0) => return Some((image, FINISHED)),
                Some(n) => *n -= 1,
                None => {}
            }
        }
        Some((image, info.duration))
    }
}

fn first_frame(data: &Data) -> Option<(Image, Option<Codec<'static>>)> {
    let mut codec = Codec::from_data(data.clone());
    if let Some(animated) = codec.as_mut()
        && animated.get_frame_count() > 1
    {
        let (image, _) = decode_frame(animated, 0, None)?;
        return Some((image, codec));
    }
    Some((Image::from_encoded(data.clone())?.make_raster_image(None, None)?, codec))
}

#[class]
pub struct SkAnimatedImage {
    frames: Option<Frames>,
    count: usize,
    image: Image,
    duration: i32,
}

impl SkAnimatedImage {
    fn starting(codec: Option<Codec<'static>>, image: Image) -> Self {
        let mut made = Self { frames: None, count: 1, image, duration: FINISHED };
        if let Some(mut codec) = codec {
            made.count = codec.get_frame_count().max(1);
            if made.count > 1 {
                made.duration = codec.get_frame_info(0).map_or(0, |i| i.duration);
                let repeats = codec.get_repetition_count();
                made.frames = Some(Frames { codec, count: made.count, repeats, index: 0, pixels: None });
            }
        }
        made
    }
}

#[class]
impl SkAnimatedImage {
    pub fn from_encoded(data: &SkData) -> Result<SkAnimatedImage, JsError> {
        let (image, codec) = first_frame(&data.0).ok_or_else(|| {
            decode("animated-image", "AnimatedImage.MakeFromEncoded: the data is not an image format Skia can decode")
        })?;
        Ok(Self::starting(codec, image))
    }
    pub fn from_encoded_async(data: &SkData) -> Later<Instance<SkAnimatedImage>> {
        let data = data.0.clone();
        Later::new(async move {
            let encoded = data.clone();
            let image = off_thread(move || {
                first_frame(&encoded)
                    .map(|(image, _)| image)
                    .ok_or_else(|| decode("animated-image", "Could not decode the animated image"))
            })
            .await?;
            Ok::<_, JsError>(Instance::new(Self::starting(Codec::from_data(data), image)))
        })
    }
    pub fn decode_next_frame(&mut self) -> i32 {
        match self.frames.as_mut().and_then(Frames::next) {
            Some((image, duration)) => {
                self.image = image;
                self.duration = duration;
            }
            None => self.duration = FINISHED,
        }
        if self.duration == FINISHED {
            self.frames = None;
        }
        self.duration
    }
    pub fn get_current_frame(&self) -> SkImage {
        self.image.clone().into()
    }
    pub fn current_frame_duration(&self) -> i32 {
        self.duration
    }
    pub fn get_frame_count(&self) -> usize {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] = &[
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 1, 0, 1, 0, 0x80, 0, 0, 255, 0, 0, 0, 0, 255, 0x21, 0xff, 0x0b, 0x4e, 0x45,
        0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30, 3, 1, 0, 0, 0, 0x21, 0xf9, 4, 0, 10, 0, 0, 0, 0x2c, 0, 0,
        0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0, 0x21, 0xf9, 4, 0, 20, 0, 0, 0, 0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2,
        0x4c, 1, 0, 0x3b,
    ];

    fn first_pixel(image: &SkImage) -> Vec<u8> {
        crate::objects::read_pixels(&image.0).unwrap()[..4].to_vec()
    }

    #[test]
    fn the_first_frame_hands_on_the_codec_that_read_it() {
        let (_, codec) = first_frame(&Data::new_copy(GIF)).unwrap();
        assert_eq!(codec.map(|mut c| c.get_frame_count()), Some(2));
    }

    #[test]
    fn frames_follow_each_other_and_start_again() {
        let (first, codec) = first_frame(&Data::new_copy(GIF)).unwrap();
        let mut image = SkAnimatedImage::starting(codec, first);
        let (red, blue) = (vec![255, 0, 0, 255], vec![0, 0, 255, 255]);
        assert_eq!(first_pixel(&image.get_current_frame()), red);
        assert_eq!(image.decode_next_frame(), 200);
        assert_eq!(first_pixel(&image.get_current_frame()), blue);
        assert_eq!(image.decode_next_frame(), 100);
        assert_eq!(first_pixel(&image.get_current_frame()), red);
    }
}
