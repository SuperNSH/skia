use std::{ffi::c_void, path::Path, ptr};

use objc2::{
    Encode, Encoding, class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_core_foundation::{CGAffineTransform, CGSize};
use objc2_foundation::NSString;
use skia_safe::ColorType;

use super::{Frame, Metadata, convert};

const BGRA_FORMAT: u32 = u32::from_be_bytes(*b"BGRA");
const PIXEL_BUFFER_LOCK_READ_ONLY: u64 = 1;
const READER_STATUS_FAILED: isize = 3;
const TIME_SCALE: i32 = 600;
const CV_RETURN_SUCCESS: i32 = 0;

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTimeRange {
    start: CMTime,
    duration: CMTime,
}

unsafe impl Encode for CMTimeRange {
    const ENCODING: Encoding = Encoding::Struct("?", &[CMTime::ENCODING, CMTime::ENCODING]);
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    #[link_name = "AVMediaTypeVideo"]
    static AV_MEDIA_TYPE_VIDEO: *const AnyObject;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    #[link_name = "kCMTimePositiveInfinity"]
    static CM_TIME_POSITIVE_INFINITY: CMTime;
    fn CMTimeGetSeconds(time: CMTime) -> f64;
    fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> CMTime;
    fn CMSampleBufferGetImageBuffer(sbuf: *mut c_void) -> *mut c_void;
    fn CMSampleBufferGetPresentationTimeStamp(sbuf: *mut c_void) -> CMTime;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    #[link_name = "kCVPixelBufferPixelFormatTypeKey"]
    static CV_PIXEL_BUFFER_PIXEL_FORMAT_TYPE_KEY: *const AnyObject;
    fn CVPixelBufferLockBaseAddress(pixel_buffer: *mut c_void, lock_flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pixel_buffer: *mut c_void, unlock_flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(pixel_buffer: *mut c_void) -> *mut c_void;
    fn CVPixelBufferGetWidth(pixel_buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(pixel_buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetBytesPerRow(pixel_buffer: *mut c_void) -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

struct SampleGuard(*mut c_void);

impl Drop for SampleGuard {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

struct PixelLock(*mut c_void);

impl Drop for PixelLock {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, PIXEL_BUFFER_LOCK_READ_ONLY) };
    }
}

fn error_message(error: Option<Retained<AnyObject>>, fallback: &str) -> String {
    let Some(error) = error else { return fallback.to_owned() };
    let description: Option<Retained<NSString>> = unsafe { msg_send![&*error, localizedDescription] };
    description.map_or_else(|| fallback.to_owned(), |s| s.to_string())
}

fn start_reader(
    asset: &AnyObject,
    track: &AnyObject,
    start_ms: f64,
) -> Result<(Retained<AnyObject>, Retained<AnyObject>), String> {
    let mut err: Option<Retained<AnyObject>> = None;
    let reader: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(AVAssetReader), assetReaderWithAsset: asset, error: &mut err] };
    let reader = reader.ok_or_else(|| error_message(err, "could not create AVAssetReader"))?;

    let format: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSNumber), numberWithUnsignedInt: BGRA_FORMAT] };
    let format = format.ok_or_else(|| "could not create pixel format NSNumber".to_owned())?;
    let key = unsafe { CV_PIXEL_BUFFER_PIXEL_FORMAT_TYPE_KEY };
    let settings: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSDictionary), dictionaryWithObject: &*format, forKey: key] };
    let settings = settings.ok_or_else(|| "could not create output settings dictionary".to_owned())?;

    let output: Option<Retained<AnyObject>> = unsafe {
        msg_send![class!(AVAssetReaderTrackOutput), assetReaderTrackOutputWithTrack: track, outputSettings: &*settings]
    };
    let output = output.ok_or_else(|| "could not create AVAssetReaderTrackOutput".to_owned())?;

    let _: () = unsafe { msg_send![&*output, setAlwaysCopiesSampleData: false] };

    if start_ms > 0.0 {
        let start = unsafe { CMTimeMakeWithSeconds(start_ms / 1000.0, TIME_SCALE) };
        let duration = unsafe { CM_TIME_POSITIVE_INFINITY };
        let _: () = unsafe { msg_send![&*reader, setTimeRange: CMTimeRange { start, duration }] };
    }

    let can_add: bool = unsafe { msg_send![&*reader, canAddOutput: &*output] };
    if !can_add {
        return Err("could not add video track output to AVAssetReader".to_owned());
    }
    let _: () = unsafe { msg_send![&*reader, addOutput: &*output] };

    let started: bool = unsafe { msg_send![&*reader, startReading] };
    if !started {
        let reader_err: Option<Retained<AnyObject>> = unsafe { msg_send![&*reader, error] };
        return Err(error_message(reader_err, "could not start reading video"));
    }

    Ok((reader, output))
}

fn cancel_reader(reader: &mut Option<Retained<AnyObject>>, output: &mut Option<Retained<AnyObject>>) {
    if let Some(active) = reader.take() {
        let _: () = unsafe { msg_send![&*active, cancelReading] };
    }
    output.take();
}

pub(crate) struct AppleDecoder {
    meta: Metadata,
    asset: Retained<AnyObject>,
    track: Retained<AnyObject>,
    reader: Option<Retained<AnyObject>>,
    output: Option<Retained<AnyObject>>,
}

unsafe impl Send for AppleDecoder {}

impl AppleDecoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        autoreleasepool(|_| {
            let path_str = path.to_str().ok_or_else(|| "video path is not valid UTF-8".to_owned())?;
            let ns_path = NSString::from_str(path_str);
            let url: Option<Retained<AnyObject>> = unsafe { msg_send![class!(NSURL), fileURLWithPath: &*ns_path] };
            let url = url.ok_or_else(|| "could not create file URL for video".to_owned())?;

            let asset: Option<Retained<AnyObject>> =
                unsafe { msg_send![class!(AVURLAsset), URLAssetWithURL: &*url, options: ptr::null::<AnyObject>()] };
            let asset = asset.ok_or_else(|| "could not open video asset".to_owned())?;

            let media_type = unsafe { AV_MEDIA_TYPE_VIDEO };
            let tracks: Option<Retained<AnyObject>> = unsafe { msg_send![&*asset, tracksWithMediaType: media_type] };
            let tracks = tracks.ok_or_else(|| "could not query video tracks".to_owned())?;
            let track: Option<Retained<AnyObject>> = unsafe { msg_send![&*tracks, firstObject] };
            let track = track.ok_or_else(|| "video contains no video track".to_owned())?;

            let natural: CGSize = unsafe { msg_send![&*track, naturalSize] };
            let width = natural.width.round() as i32;
            let height = natural.height.round() as i32;
            if width <= 0 || height <= 0 {
                return Err(format!("video track has invalid dimensions: {width}x{height}"));
            }

            let transform: CGAffineTransform = unsafe { msg_send![&*track, preferredTransform] };
            let rotation = convert::rotation(transform.a, transform.b, transform.c, transform.d);

            let duration_time: CMTime = unsafe { msg_send![&*asset, duration] };
            let duration_secs = unsafe { CMTimeGetSeconds(duration_time) };
            let duration_ms =
                if duration_secs.is_finite() && duration_secs > 0.0 { duration_secs * 1000.0 } else { 0.0 };

            let fps: f32 = unsafe { msg_send![&*track, nominalFrameRate] };
            let framerate = if fps.is_finite() && fps > 0.0 { f64::from(fps) } else { 0.0 };

            let (reader, output) = start_reader(&asset, &track, 0.0)?;
            Ok(Self {
                meta: Metadata { width, height, duration_ms, framerate, rotation },
                asset,
                track,
                reader: Some(reader),
                output: Some(output),
            })
        })
    }
}

impl super::Decoder for AppleDecoder {
    fn metadata(&self) -> Metadata {
        self.meta
    }

    fn read_next(&mut self) -> Result<Option<Frame>, String> {
        autoreleasepool(|_| {
            let (Some(reader), Some(output)) = (self.reader.as_deref(), self.output.as_deref()) else {
                return Ok(None);
            };
            let sample: *mut c_void = unsafe { msg_send![output, copyNextSampleBuffer] };
            if sample.is_null() {
                let status: isize = unsafe { msg_send![reader, status] };
                if status == READER_STATUS_FAILED {
                    let err: Option<Retained<AnyObject>> = unsafe { msg_send![reader, error] };
                    return Err(error_message(err, "video decoding failed"));
                }
                return Ok(None);
            }
            let sample = SampleGuard(sample);
            let pts = unsafe { CMSampleBufferGetPresentationTimeStamp(sample.0) };
            let pts_secs = unsafe { CMTimeGetSeconds(pts) };
            let pts_ms = if pts_secs.is_finite() { pts_secs * 1000.0 } else { 0.0 };

            let pixel_buffer = unsafe { CMSampleBufferGetImageBuffer(sample.0) };
            if pixel_buffer.is_null() {
                return Err("video sample has no image buffer".to_owned());
            }
            let lock_status = unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, PIXEL_BUFFER_LOCK_READ_ONLY) };
            if lock_status != CV_RETURN_SUCCESS {
                return Err(format!("could not lock pixel buffer: {lock_status}"));
            }
            let _lock = PixelLock(pixel_buffer);

            let base = unsafe { CVPixelBufferGetBaseAddress(pixel_buffer) };
            if base.is_null() {
                return Err("pixel buffer base address is null".to_owned());
            }
            let width = unsafe { CVPixelBufferGetWidth(pixel_buffer) };
            let height = unsafe { CVPixelBufferGetHeight(pixel_buffer) };
            let row = unsafe { CVPixelBufferGetBytesPerRow(pixel_buffer) };
            let len = row.checked_mul(height).ok_or_else(|| "video frame size overflow".to_owned())?;
            let bytes = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), len) };
            let image = convert::raster(bytes, width, height, row, ColorType::BGRA8888)
                .ok_or_else(|| "could not convert video frame".to_owned())?;
            Ok(Some(Frame { image, pts_ms }))
        })
    }

    fn seek(&mut self, ms: f64) -> Result<(), String> {
        autoreleasepool(|_| {
            cancel_reader(&mut self.reader, &mut self.output);
            let (reader, output) = start_reader(&self.asset, &self.track, ms.max(0.0))?;
            self.reader = Some(reader);
            self.output = Some(output);
            Ok(())
        })
    }
}

impl Drop for AppleDecoder {
    fn drop(&mut self) {
        autoreleasepool(|_| cancel_reader(&mut self.reader, &mut self.output));
    }
}
