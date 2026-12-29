use std::ffi::{CStr, c_char, c_void};
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::ptr;

use skia_safe::ColorType;

use crate::video::convert::{self, Matrix, Plane};
use crate::video::{Decoder, Frame, Metadata};

const AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM: u32 = 4;
const AMEDIACODEC_INFO_TRY_AGAIN_LATER: isize = -1;
const AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;
const AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC: i32 = 0;
const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
const COLOR_STANDARD_BT709: i32 = 1;
const COLOR_RANGE_FULL: i32 = 1;
const DEQUEUE_TIMEOUT_US: i64 = 10_000;
const MAX_DEQUEUE_ATTEMPTS: usize = 500;

#[repr(C)]
struct AMediaCodecBufferInfo {
    offset: i32,
    size: i32,
    presentation_time_us: i64,
    flags: u32,
}

#[link(name = "mediandk")]
unsafe extern "C" {
    fn AMediaExtractor_new() -> *mut c_void;
    fn AMediaExtractor_delete(extractor: *mut c_void) -> i32;
    fn AMediaExtractor_setDataSourceFd(extractor: *mut c_void, fd: i32, offset: i64, length: i64) -> i32;
    fn AMediaExtractor_getTrackCount(extractor: *mut c_void) -> usize;
    fn AMediaExtractor_getTrackFormat(extractor: *mut c_void, idx: usize) -> *mut c_void;
    fn AMediaExtractor_selectTrack(extractor: *mut c_void, idx: usize) -> i32;
    fn AMediaExtractor_readSampleData(extractor: *mut c_void, buffer: *mut u8, capacity: usize) -> isize;
    fn AMediaExtractor_getSampleTime(extractor: *mut c_void) -> i64;
    fn AMediaExtractor_advance(extractor: *mut c_void) -> bool;
    fn AMediaExtractor_seekTo(extractor: *mut c_void, seek_pos_us: i64, mode: i32) -> i32;
    fn AMediaFormat_delete(format: *mut c_void) -> i32;
    fn AMediaFormat_getInt32(format: *mut c_void, name: *const c_char, out: *mut i32) -> bool;
    fn AMediaFormat_getInt64(format: *mut c_void, name: *const c_char, out: *mut i64) -> bool;
    fn AMediaFormat_getFloat(format: *mut c_void, name: *const c_char, out: *mut f32) -> bool;
    fn AMediaFormat_getString(format: *mut c_void, name: *const c_char, out: *mut *const c_char) -> bool;
    fn AMediaCodec_createDecoderByType(mime_type: *const c_char) -> *mut c_void;
    fn AMediaCodec_delete(codec: *mut c_void) -> i32;
    fn AMediaCodec_configure(
        codec: *mut c_void,
        format: *const c_void,
        surface: *mut c_void,
        crypto: *mut c_void,
        flags: u32,
    ) -> i32;
    fn AMediaCodec_start(codec: *mut c_void) -> i32;
    fn AMediaCodec_stop(codec: *mut c_void) -> i32;
    fn AMediaCodec_flush(codec: *mut c_void) -> i32;
    fn AMediaCodec_dequeueInputBuffer(codec: *mut c_void, timeout_us: i64) -> isize;
    fn AMediaCodec_getInputBuffer(codec: *mut c_void, idx: usize, out_size: *mut usize) -> *mut u8;
    fn AMediaCodec_queueInputBuffer(
        codec: *mut c_void,
        idx: usize,
        offset: usize,
        size: usize,
        time: u64,
        flags: u32,
    ) -> i32;
    fn AMediaCodec_dequeueOutputBuffer(
        codec: *mut c_void,
        info: *mut AMediaCodecBufferInfo,
        timeout_us: i64,
    ) -> isize;
    fn AMediaCodec_getOutputBuffer(codec: *mut c_void, idx: usize, out_size: *mut usize) -> *mut u8;
    fn AMediaCodec_releaseOutputBuffer(codec: *mut c_void, idx: usize, render: bool) -> i32;
    fn AMediaCodec_getOutputFormat(codec: *mut c_void) -> *mut c_void;
}

struct FormatGuard(*mut c_void);

impl Drop for FormatGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = AMediaFormat_delete(self.0);
            }
        }
    }
}

struct ExtractorGuard(*mut c_void);

impl ExtractorGuard {
    fn into_raw(mut self) -> *mut c_void {
        let raw = self.0;
        self.0 = ptr::null_mut();
        raw
    }
}

impl Drop for ExtractorGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = AMediaExtractor_delete(self.0);
            }
        }
    }
}

struct CodecGuard(*mut c_void);

impl CodecGuard {
    fn into_raw(mut self) -> *mut c_void {
        let raw = self.0;
        self.0 = ptr::null_mut();
        raw
    }
}

impl Drop for CodecGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = AMediaCodec_stop(self.0);
                let _ = AMediaCodec_delete(self.0);
            }
        }
    }
}

struct OutputRelease {
    codec: *mut c_void,
    index: usize,
}

impl Drop for OutputRelease {
    fn drop(&mut self) {
        unsafe {
            let _ = AMediaCodec_releaseOutputBuffer(self.codec, self.index, false);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct OutputFormat {
    color_format: i32,
    width: i32,
    height: i32,
    stride: i32,
    slice_height: i32,
    crop_left: i32,
    crop_top: i32,
    crop_right: Option<i32>,
    crop_bottom: Option<i32>,
    color_standard: i32,
    color_range: i32,
}

fn get_i32(format: *mut c_void, key: &CStr) -> Option<i32> {
    let mut value = 0i32;
    if unsafe { AMediaFormat_getInt32(format, key.as_ptr(), &mut value) } { Some(value) } else { None }
}

fn get_i64(format: *mut c_void, key: &CStr) -> Option<i64> {
    let mut value = 0i64;
    if unsafe { AMediaFormat_getInt64(format, key.as_ptr(), &mut value) } { Some(value) } else { None }
}

fn get_f32(format: *mut c_void, key: &CStr) -> Option<f32> {
    let mut value = 0f32;
    if unsafe { AMediaFormat_getFloat(format, key.as_ptr(), &mut value) } { Some(value) } else { None }
}

fn read_output_format(codec: *mut c_void, metadata: &mut Metadata) -> OutputFormat {
    let format_ptr = unsafe { AMediaCodec_getOutputFormat(codec) };
    if format_ptr.is_null() {
        return OutputFormat::default();
    }
    let format = FormatGuard(format_ptr);
    let width = get_i32(format.0, c"width").unwrap_or(metadata.width);
    let height = get_i32(format.0, c"height").unwrap_or(metadata.height);
    let out = OutputFormat {
        color_format: get_i32(format.0, c"color-format").unwrap_or(0),
        width,
        height,
        stride: get_i32(format.0, c"stride").unwrap_or(width),
        slice_height: get_i32(format.0, c"slice-height").unwrap_or(height),
        crop_left: get_i32(format.0, c"crop-left").unwrap_or(0),
        crop_top: get_i32(format.0, c"crop-top").unwrap_or(0),
        crop_right: get_i32(format.0, c"crop-right"),
        crop_bottom: get_i32(format.0, c"crop-bottom"),
        color_standard: get_i32(format.0, c"color-standard").unwrap_or(0),
        color_range: get_i32(format.0, c"color-range").unwrap_or(0),
    };
    if let Some((crop_w, crop_h)) = crop_dimensions(&out) {
        if let Ok(w) = i32::try_from(crop_w) {
            metadata.width = w;
        }
        if let Ok(h) = i32::try_from(crop_h) {
            metadata.height = h;
        }
    }
    out
}

fn crop_dimensions(fmt: &OutputFormat) -> Option<(usize, usize)> {
    let buf_w = usize::try_from(fmt.width).ok()?;
    let buf_h = usize::try_from(fmt.height).ok()?;
    let left = usize::try_from(fmt.crop_left.max(0)).ok()?;
    let top = usize::try_from(fmt.crop_top.max(0)).ok()?;
    let right = fmt
        .crop_right
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or_else(|| buf_w.saturating_sub(1))
        .min(buf_w.saturating_sub(1));
    let bottom = fmt
        .crop_bottom
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or_else(|| buf_h.saturating_sub(1))
        .min(buf_h.saturating_sub(1));
    if buf_w == 0 || buf_h == 0 || right < left || bottom < top {
        return None;
    }
    Some((right - left + 1, bottom - top + 1))
}

fn convert_output(raw: &[u8], info: &AMediaCodecBufferInfo, fmt: &OutputFormat) -> Option<skia_safe::Image> {
    let start = usize::try_from(info.offset).ok()?;
    let len = usize::try_from(info.size).ok()?;
    let end = start.checked_add(len)?;
    let frame = raw.get(start..end)?;
    let row_stride = usize::try_from(fmt.stride.max(fmt.width)).ok()?;
    let slice_h = usize::try_from(fmt.slice_height.max(fmt.height)).ok()?;
    let left = usize::try_from(fmt.crop_left.max(0)).ok()?;
    let top = usize::try_from(fmt.crop_top.max(0)).ok()?;
    let (crop_w, crop_h) = crop_dimensions(fmt)?;
    let y_size = row_stride.checked_mul(slice_h)?;
    if y_size > frame.len() || row_stride == 0 || slice_h == 0 {
        return None;
    }
    let chroma = &frame[y_size..];
    let [u, v] = if fmt.color_format == COLOR_FORMAT_YUV420_PLANAR {
        let uv_row = row_stride.div_ceil(2);
        let uv_h = slice_h.div_ceil(2);
        let plane_size = uv_row.checked_mul(uv_h)?;
        let split = plane_size.min(chroma.len());
        [
            Plane { data: &chroma[..split], row: uv_row, step: 1 },
            Plane { data: &chroma[split..], row: uv_row, step: 1 },
        ]
    } else {
        let v_data = chroma.get(1..).unwrap_or(&[]);
        [
            Plane { data: chroma, row: row_stride, step: 2 },
            Plane { data: v_data, row: row_stride, step: 2 },
        ]
    };
    let y = Plane { data: &frame[..y_size], row: row_stride, step: 1 };
    let matrix = Matrix {
        bt709: fmt.color_standard == COLOR_STANDARD_BT709,
        full: fmt.color_range == COLOR_RANGE_FULL,
    };
    let rgba = convert::yuv_to_rgba([y, u, v], (left, top), (crop_w, crop_h), matrix)?;
    convert::raster(&rgba, crop_w, crop_h, crop_w.checked_mul(4)?, ColorType::RGBA8888)
}

fn check_status(status: i32, context: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("{context}: MediaNDK status {status}")) }
}

pub(crate) struct AndroidDecoder {
    extractor: *mut c_void,
    codec: *mut c_void,
    metadata: Metadata,
    format: OutputFormat,
    input_eof: bool,
    output_eof: bool,
}

unsafe impl Send for AndroidDecoder {}

impl AndroidDecoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|err| format!("failed to open video: {err}"))?;
        let file_len = file.metadata().map_err(|err| format!("failed to stat video: {err}"))?.len();
        let file_len = i64::try_from(file_len).map_err(|_| "video file too large".to_string())?;

        let extractor_ptr = unsafe { AMediaExtractor_new() };
        if extractor_ptr.is_null() {
            return Err("failed to create AMediaExtractor".to_string());
        }
        let extractor = ExtractorGuard(extractor_ptr);
        check_status(
            unsafe { AMediaExtractor_setDataSourceFd(extractor.0, file.as_raw_fd(), 0, file_len) },
            "AMediaExtractor_setDataSourceFd",
        )?;
        drop(file);

        let track_count = unsafe { AMediaExtractor_getTrackCount(extractor.0) };
        let mut selected = None;
        for idx in 0..track_count {
            let fmt_ptr = unsafe { AMediaExtractor_getTrackFormat(extractor.0, idx) };
            if fmt_ptr.is_null() {
                continue;
            }
            let fmt = FormatGuard(fmt_ptr);
            let mut mime_ptr = ptr::null();
            if unsafe { AMediaFormat_getString(fmt.0, c"mime".as_ptr(), &mut mime_ptr) } && !mime_ptr.is_null() {
                let mime = unsafe { CStr::from_ptr(mime_ptr) };
                if mime.to_bytes().starts_with(b"video/") {
                    let mime_owned = mime.to_owned();
                    selected = Some((idx, fmt, mime_owned));
                    break;
                }
            }
        }
        let (track_idx, track_fmt, mime) = selected.ok_or_else(|| "no video track found".to_string())?;
        check_status(unsafe { AMediaExtractor_selectTrack(extractor.0, track_idx) }, "AMediaExtractor_selectTrack")?;

        let width = get_i32(track_fmt.0, c"width").unwrap_or(0);
        let height = get_i32(track_fmt.0, c"height").unwrap_or(0);
        let duration_ms = get_i64(track_fmt.0, c"durationUs").map(|us| us.max(0) as f64 / 1000.0).unwrap_or(0.0);
        let framerate = get_f32(track_fmt.0, c"frame-rate")
            .map(f64::from)
            .or_else(|| get_i32(track_fmt.0, c"frame-rate").map(f64::from))
            .unwrap_or(0.0);
        let rotation = match get_i32(track_fmt.0, c"rotation-degrees").unwrap_or(0).rem_euclid(360) {
            90 => 90,
            180 => 180,
            270 => 270,
            _ => 0,
        };

        let codec_ptr = unsafe { AMediaCodec_createDecoderByType(mime.as_ptr()) };
        if codec_ptr.is_null() {
            return Err("failed to create AMediaCodec decoder".to_string());
        }
        let codec = CodecGuard(codec_ptr);
        check_status(
            unsafe { AMediaCodec_configure(codec.0, track_fmt.0, ptr::null_mut(), ptr::null_mut(), 0) },
            "AMediaCodec_configure",
        )?;
        check_status(unsafe { AMediaCodec_start(codec.0) }, "AMediaCodec_start")?;

        let mut metadata = Metadata { width, height, duration_ms, framerate, rotation };
        let format = read_output_format(codec.0, &mut metadata);

        Ok(Self {
            extractor: extractor.into_raw(),
            codec: codec.into_raw(),
            metadata,
            format,
            input_eof: false,
            output_eof: false,
        })
    }

    fn feed_input(&mut self) -> Result<(), String> {
        if self.input_eof {
            return Ok(());
        }
        let in_idx = unsafe { AMediaCodec_dequeueInputBuffer(self.codec, 0) };
        if in_idx < 0 {
            return Ok(());
        }
        let idx = in_idx as usize;
        let mut cap = 0usize;
        let buf = unsafe { AMediaCodec_getInputBuffer(self.codec, idx, &mut cap) };
        if buf.is_null() || cap == 0 {
            return Err("AMediaCodec_getInputBuffer returned null".to_string());
        }
        let read = unsafe { AMediaExtractor_readSampleData(self.extractor, buf, cap) };
        if read < 0 {
            check_status(
                unsafe {
                    AMediaCodec_queueInputBuffer(self.codec, idx, 0, 0, 0, AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM)
                },
                "AMediaCodec_queueInputBuffer",
            )?;
            self.input_eof = true;
            return Ok(());
        }
        let time_us = unsafe { AMediaExtractor_getSampleTime(self.extractor) }.max(0) as u64;
        check_status(
            unsafe { AMediaCodec_queueInputBuffer(self.codec, idx, 0, read as usize, time_us, 0) },
            "AMediaCodec_queueInputBuffer",
        )?;
        let _ = unsafe { AMediaExtractor_advance(self.extractor) };
        Ok(())
    }
}

impl Decoder for AndroidDecoder {
    fn metadata(&self) -> Metadata {
        self.metadata
    }

    fn read_next(&mut self) -> Result<Option<Frame>, String> {
        if self.output_eof {
            return Ok(None);
        }
        for _ in 0..MAX_DEQUEUE_ATTEMPTS {
            self.feed_input()?;
            let mut info = AMediaCodecBufferInfo { offset: 0, size: 0, presentation_time_us: 0, flags: 0 };
            let out_idx = unsafe { AMediaCodec_dequeueOutputBuffer(self.codec, &mut info, DEQUEUE_TIMEOUT_US) };
            if out_idx == AMEDIACODEC_INFO_TRY_AGAIN_LATER || out_idx == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED {
                continue;
            }
            if out_idx == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED {
                self.format = read_output_format(self.codec, &mut self.metadata);
                continue;
            }
            if out_idx < 0 {
                return Err(format!("AMediaCodec_dequeueOutputBuffer failed: {out_idx}"));
            }
            let idx = out_idx as usize;
            let _release = OutputRelease { codec: self.codec, index: idx };
            if info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM != 0 {
                self.output_eof = true;
                if info.size <= 0 {
                    return Ok(None);
                }
            }
            if info.size <= 0 {
                continue;
            }
            let mut out_size = 0usize;
            let out_ptr = unsafe { AMediaCodec_getOutputBuffer(self.codec, idx, &mut out_size) };
            if out_ptr.is_null() {
                return Err("AMediaCodec_getOutputBuffer returned null".to_string());
            }
            let raw = unsafe { std::slice::from_raw_parts(out_ptr, out_size) };
            let image = convert_output(raw, &info, &self.format)
                .ok_or_else(|| "failed to convert Android video frame".to_string())?;
            let pts_ms = info.presentation_time_us.max(0) as f64 / 1000.0;
            return Ok(Some(Frame { image, pts_ms }));
        }
        Err("timed out waiting for decoded Android video frame".to_string())
    }

    fn seek(&mut self, ms: f64) -> Result<(), String> {
        let us = (ms.max(0.0) * 1000.0) as i64;
        check_status(
            unsafe { AMediaExtractor_seekTo(self.extractor, us, AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC) },
            "AMediaExtractor_seekTo",
        )?;
        check_status(unsafe { AMediaCodec_flush(self.codec) }, "AMediaCodec_flush")?;
        self.input_eof = false;
        self.output_eof = false;
        Ok(())
    }
}

impl Drop for AndroidDecoder {
    fn drop(&mut self) {
        if !self.codec.is_null() {
            unsafe {
                let _ = AMediaCodec_stop(self.codec);
                let _ = AMediaCodec_delete(self.codec);
            }
        }
        if !self.extractor.is_null() {
            unsafe {
                let _ = AMediaExtractor_delete(self.extractor);
            }
        }
    }
}
