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
    /// How many more times it starts again; `None`: without end.
    repeats: Option<usize>,
    index: usize,
    pixels: Vec<u8>,
}

fn decode_frame(codec: &mut Codec<'_>, index: usize, prior: Option<usize>, pixels: &mut Vec<u8>) -> Option<Image> {
    let info = ImageInfo::new(codec.dimensions(), ColorType::RGBA8888, AlphaType::Premul, None);
    let row = info.min_row_bytes();
    let size = info.compute_byte_size(row);
    if pixels.len() != size {
        pixels.try_reserve_exact(size).ok()?;
        pixels.resize(size, 0);
    }
    let options = Options { frame_index: index, prior_frame: prior, ..Options::default() };
    match codec.get_pixels_with_options(&info, pixels, row, Some(&options)) {
        Decoded::Success | Decoded::IncompleteInput => images::raster_from_data(&info, Data::new_copy(pixels), row),
        _ => None,
    }
}

impl Frames {
    fn next(&mut self) -> Option<(Image, i32)> {
        let index = (self.index + 1) % self.count;
        let info = self.codec.get_frame_info(index).filter(|i| i.fully_received)?;
        let shown = self.codec.get_frame_info(self.index)?;
        // The codec takes the pixels as they are only for a frame that builds on the one in them.
        let over = !self.pixels.is_empty()
            && index > self.index
            && usize::try_from(info.required_frame).is_ok_and(|required| required <= self.index)
            && shown.disposal_method != DisposalMethod::RestorePrevious;
        let image = decode_frame(&mut self.codec, index, over.then_some(self.index), &mut self.pixels)?;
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

fn first_frame(data: &Data) -> Option<Image> {
    let mut codec = Codec::from_data(data.clone())?;
    if codec.get_frame_count() > 1 {
        return decode_frame(&mut codec, 0, None, &mut Vec::new());
    }
    Image::from_encoded(data.clone())?.make_raster_image(None, None)
}

#[class]
pub struct SkAnimatedImage {
    frames: Option<Frames>,
    count: usize,
    image: Image,
    duration: i32,
}

impl SkAnimatedImage {
    fn starting(data: Data, image: Image) -> Self {
        let mut made = Self { frames: None, count: 1, image, duration: FINISHED };
        if let Some(mut codec) = Codec::from_data(data) {
            made.count = codec.get_frame_count().max(1);
            if made.count > 1 {
                made.duration = codec.get_frame_info(0).map_or(0, |i| i.duration);
                let repeats = codec.get_repetition_count();
                made.frames = Some(Frames { codec, count: made.count, repeats, index: 0, pixels: Vec::new() });
            }
        }
        made
    }
}

#[class]
impl SkAnimatedImage {
    pub fn from_encoded(data: &SkData) -> Result<SkAnimatedImage, JsError> {
        let image = first_frame(&data.0).ok_or_else(|| {
            decode("animated-image", "AnimatedImage.MakeFromEncoded: the data is not an image format Skia can decode")
        })?;
        Ok(Self::starting(data.0.clone(), image))
    }
    pub fn from_encoded_async(data: &SkData) -> Later<Instance<SkAnimatedImage>> {
        let data = data.0.clone();
        Later::new(async move {
            let encoded = data.clone();
            let image = off_thread(move || {
                first_frame(&encoded).ok_or_else(|| decode("animated-image", "Could not decode the animated image"))
            })
            .await?;
            Ok::<_, JsError>(Instance::new(Self::starting(data, image)))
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
