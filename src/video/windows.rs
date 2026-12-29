use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use skia_safe::ColorType;

use crate::video::{Decoder, Frame, Metadata, convert};

const MF_SOURCE_READER_FIRST_VIDEO_STREAM: u32 = 0xFFFF_FFFC;
const MF_SOURCE_READER_MEDIASOURCE: u32 = 0xFFFF_FFFF;
const MF_SOURCE_READER_ALL_STREAMS: u32 = 0xFFFF_FFFE;
const MF_SOURCE_READERF_ENDOFSTREAM: u32 = 0x0000_0002;
const MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED: u32 = 0x0000_0020;
const MF_VERSION: u32 = 0x0002_0070;
const MFSTARTUP_LITE: u32 = 1;
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    _data1: u32,
    _data2: u16,
    _data3: u16,
    _data4: [u8; 8],
}

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
    Guid { _data1: data1, _data2: data2, _data3: data3, _data4: data4 }
}

const GUID_NULL: Guid = guid(0, 0, 0, [0; 8]);

const MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING: Guid =
    guid(0xfb394f3d, 0xccf1, 0x42ee, [0xbb, 0xb3, 0xf9, 0xb8, 0x45, 0xd5, 0x68, 0x1d]);

const MF_MT_MAJOR_TYPE: Guid = guid(0x48eba18e, 0xf8c9, 0x4687, [0xbf, 0x11, 0x0a, 0x74, 0xc9, 0xf9, 0x6a, 0x8f]);

const MF_MT_SUBTYPE: Guid = guid(0xf7e34c9a, 0x42e8, 0x4714, [0xb7, 0x4b, 0xcb, 0x29, 0xd7, 0x2c, 0x35, 0xe5]);

const MF_MEDIA_TYPE_VIDEO: Guid = guid(0x73646976, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);

const MF_VIDEO_FORMAT_RGB32: Guid = guid(0x00000016, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);

const MF_MT_FRAME_SIZE: Guid = guid(0x1652c33d, 0xd6b2, 0x4012, [0xb8, 0x34, 0x72, 0x03, 0x08, 0x49, 0xa3, 0x7d]);

const MF_MT_FRAME_RATE: Guid = guid(0xc459a2e8, 0x3d2c, 0x4e44, [0xb1, 0x32, 0xfe, 0xe5, 0x15, 0x6c, 0x7b, 0xb0]);

const MF_MT_DEFAULT_STRIDE: Guid = guid(0x644b4e48, 0x1e02, 0x4516, [0xb0, 0xeb, 0xc0, 0x1c, 0xa9, 0xd4, 0x9a, 0xc6]);

const MF_MT_VIDEO_ROTATION: Guid = guid(0xc380465d, 0x2271, 0x428c, [0x9b, 0x83, 0xec, 0xea, 0x3b, 0x4a, 0x85, 0xc1]);

const MF_PD_DURATION: Guid = guid(0x6c990d33, 0xbb8e, 0x477a, [0x85, 0x98, 0x0d, 0x5d, 0x96, 0xfc, 0xd8, 0x8a]);

#[repr(C)]
struct PropVariant {
    vt: u16,
    _reserved1: u16,
    _reserved2: u16,
    _reserved3: u16,
    val: u64,
    _pad: u64,
}

impl PropVariant {
    fn empty() -> Self {
        Self { vt: 0, _reserved1: 0, _reserved2: 0, _reserved3: 0, val: 0, _pad: 0 }
    }

    fn i8(value: i64) -> Self {
        Self { vt: VT_I8, _reserved1: 0, _reserved2: 0, _reserved3: 0, val: value as u64, _pad: 0 }
    }
}

impl Drop for PropVariant {
    fn drop(&mut self) {
        unsafe {
            let _ = PropVariantClear(self);
        }
    }
}

#[link(name = "mfplat")]
#[link(name = "mfreadwrite")]
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(pv_reserved: *const c_void, dw_co_init: u32) -> i32;
    fn MFStartup(version: u32, dw_flags: u32) -> i32;
    fn MFShutdown() -> i32;
    fn MFCreateMediaType(pp_mf_type: *mut *mut c_void) -> i32;
    fn MFCreateAttributes(pp_mf_attrs: *mut *mut c_void, c_initial_size: u32) -> i32;
    fn MFCreateSourceReaderFromURL(
        pwsz_url: *const u16,
        p_attributes: *mut c_void,
        pp_source_reader: *mut *mut c_void,
    ) -> i32;
    fn PropVariantClear(pvar: *mut PropVariant) -> i32;
}

unsafe fn vtable_entry(obj: *mut c_void, slot: usize) -> *const c_void {
    unsafe {
        let vtable = *obj.cast::<*const *const c_void>();
        *vtable.add(slot)
    }
}

unsafe fn com_release(obj: *mut c_void) {
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    let f: ReleaseFn = unsafe { std::mem::transmute(vtable_entry(obj, 2)) };
    unsafe {
        let _ = f(obj);
    }
}

unsafe fn attrs_get_u32(obj: *mut c_void, key: *const Guid, value: *mut u32) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut u32) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(obj, 7)) };
    unsafe { f(obj, key, value) }
}

unsafe fn attrs_get_u64(obj: *mut c_void, key: *const Guid, value: *mut u64) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut u64) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(obj, 8)) };
    unsafe { f(obj, key, value) }
}

unsafe fn attrs_set_u32(obj: *mut c_void, key: *const Guid, value: u32) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *const Guid, u32) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(obj, 21)) };
    unsafe { f(obj, key, value) }
}

unsafe fn attrs_set_guid(obj: *mut c_void, key: *const Guid, value: *const Guid) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *const Guid, *const Guid) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(obj, 24)) };
    unsafe { f(obj, key, value) }
}

unsafe fn sample_to_contiguous_buffer(sample: *mut c_void, buffer: *mut *mut c_void) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(sample, 41)) };
    unsafe { f(sample, buffer) }
}

unsafe fn buffer_lock(buffer: *mut c_void, data: *mut *mut u8, max_len: *mut u32, cur_len: *mut u32) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut u32, *mut u32) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(buffer, 3)) };
    unsafe { f(buffer, data, max_len, cur_len) }
}

unsafe fn buffer_unlock(buffer: *mut c_void) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(buffer, 4)) };
    unsafe { f(buffer) }
}

unsafe fn reader_set_stream_selection(reader: *mut c_void, index: u32, selected: i32) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32, i32) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 4)) };
    unsafe { f(reader, index, selected) }
}

unsafe fn reader_get_native_media_type(reader: *mut c_void, index: u32, type_index: u32, out: *mut *mut c_void) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 5)) };
    unsafe { f(reader, index, type_index, out) }
}

unsafe fn reader_get_current_media_type(reader: *mut c_void, index: u32, out: *mut *mut c_void) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 6)) };
    unsafe { f(reader, index, out) }
}

unsafe fn reader_set_current_media_type(
    reader: *mut c_void,
    index: u32,
    reserved: *mut u32,
    media_type: *mut c_void,
) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32, *mut u32, *mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 7)) };
    unsafe { f(reader, index, reserved, media_type) }
}

unsafe fn reader_set_current_position(reader: *mut c_void, time_format: *const Guid, pos: *const PropVariant) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, *const Guid, *const PropVariant) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 8)) };
    unsafe { f(reader, time_format, pos) }
}

unsafe fn reader_read_sample(
    reader: *mut c_void,
    stream_index: u32,
    control_flags: u32,
    actual_index: *mut u32,
    stream_flags: *mut u32,
    timestamp: *mut i64,
    sample: *mut *mut c_void,
) -> i32 {
    type Fn =
        unsafe extern "system" fn(*mut c_void, u32, u32, *mut u32, *mut u32, *mut i64, *mut *mut c_void) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 9)) };
    unsafe { f(reader, stream_index, control_flags, actual_index, stream_flags, timestamp, sample) }
}

unsafe fn reader_flush(reader: *mut c_void, stream_index: u32) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 10)) };
    unsafe { f(reader, stream_index) }
}

unsafe fn reader_get_presentation_attribute(
    reader: *mut c_void,
    stream_index: u32,
    guid: *const Guid,
    value: *mut PropVariant,
) -> i32 {
    type Fn = unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut PropVariant) -> i32;
    let f: Fn = unsafe { std::mem::transmute(vtable_entry(reader, 11)) };
    unsafe { f(reader, stream_index, guid, value) }
}

struct ComPtr(*mut c_void);

impl ComPtr {
    fn from_nullable(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { com_release(self.0) };
        }
    }
}

struct MfSession;

impl Drop for MfSession {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

struct BufferLock(*mut c_void);

impl Drop for BufferLock {
    fn drop(&mut self) {
        unsafe {
            let _ = buffer_unlock(self.0);
        }
    }
}

fn check(hr: i32) -> Result<(), String> {
    if hr < 0 { Err(format!("Media Foundation error 0x{:08x}", hr as u32)) } else { Ok(()) }
}

fn read_rotation(reader: *mut c_void) -> i32 {
    let mut ptr = ptr::null_mut();
    let native_hr = unsafe { reader_get_native_media_type(reader, MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, &mut ptr) };
    let media_type = if native_hr >= 0 {
        ComPtr::from_nullable(ptr)
    } else {
        ptr = ptr::null_mut();
        if unsafe { reader_get_current_media_type(reader, MF_SOURCE_READER_FIRST_VIDEO_STREAM, &mut ptr) } >= 0 {
            ComPtr::from_nullable(ptr)
        } else {
            None
        }
    };
    let Some(media_type) = media_type else {
        return 0;
    };
    let mut mf_rot = 0u32;
    if unsafe { attrs_get_u32(media_type.0, &MF_MT_VIDEO_ROTATION, &mut mf_rot) } < 0 {
        return 0;
    }
    match mf_rot {
        90 => 270,
        180 => 180,
        270 => 90,
        _ => 0,
    }
}

pub(crate) struct WindowsDecoder {
    reader: ComPtr,
    metadata: Metadata,
    stride: usize,
    flipped: bool,
    _mf: MfSession,
}

unsafe impl Send for WindowsDecoder {}

impl WindowsDecoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let co_hr = unsafe { CoInitializeEx(ptr::null(), 0) };
        if co_hr < 0 && co_hr != RPC_E_CHANGED_MODE {
            return Err(format!("Media Foundation error 0x{:08x}", co_hr as u32));
        }
        check(unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) })?;
        let mf = MfSession;

        let mut attrs_ptr = ptr::null_mut();
        check(unsafe { MFCreateAttributes(&mut attrs_ptr, 1) })?;
        let attrs = ComPtr::from_nullable(attrs_ptr).ok_or_else(|| "null Media Foundation attributes".to_string())?;
        check(unsafe { attrs_set_u32(attrs.0, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) })?;

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut reader_ptr = ptr::null_mut();
        check(unsafe { MFCreateSourceReaderFromURL(wide.as_ptr(), attrs.0, &mut reader_ptr) })?;
        let reader = ComPtr::from_nullable(reader_ptr).ok_or_else(|| "null Media Foundation reader".to_string())?;

        check(unsafe { reader_set_stream_selection(reader.0, MF_SOURCE_READER_ALL_STREAMS, 0) })?;
        check(unsafe { reader_set_stream_selection(reader.0, MF_SOURCE_READER_FIRST_VIDEO_STREAM, 1) })?;

        let rotation = read_rotation(reader.0);

        let mut target_ptr = ptr::null_mut();
        check(unsafe { MFCreateMediaType(&mut target_ptr) })?;
        let target = ComPtr::from_nullable(target_ptr).ok_or_else(|| "null Media Foundation media type".to_string())?;
        check(unsafe { attrs_set_guid(target.0, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO) })?;
        check(unsafe { attrs_set_guid(target.0, &MF_MT_SUBTYPE, &MF_VIDEO_FORMAT_RGB32) })?;
        check(unsafe {
            reader_set_current_media_type(reader.0, MF_SOURCE_READER_FIRST_VIDEO_STREAM, ptr::null_mut(), target.0)
        })?;

        let mut duration_prop = PropVariant::empty();
        let dur_hr = unsafe {
            reader_get_presentation_attribute(
                reader.0,
                MF_SOURCE_READER_MEDIASOURCE,
                &MF_PD_DURATION,
                &mut duration_prop,
            )
        };
        let duration_ms = if dur_hr >= 0 {
            match duration_prop.vt {
                VT_UI8 => duration_prop.val as f64 / 10_000.0,
                VT_I8 => (duration_prop.val as i64).max(0) as f64 / 10_000.0,
                _ => 0.0,
            }
        } else {
            0.0
        };

        let mut decoder = Self {
            reader,
            metadata: Metadata { width: 0, height: 0, duration_ms, framerate: 0.0, rotation },
            stride: 0,
            flipped: false,
            _mf: mf,
        };
        decoder.refresh_format()?;
        Ok(decoder)
    }

    fn refresh_format(&mut self) -> Result<(), String> {
        let mut media_ptr = ptr::null_mut();
        let hr = unsafe {
            reader_get_current_media_type(self.reader.0, MF_SOURCE_READER_FIRST_VIDEO_STREAM, &mut media_ptr)
        };
        check(hr)?;
        let media = ComPtr::from_nullable(media_ptr).ok_or_else(|| "null current media type".to_string())?;

        let mut frame_size = 0u64;
        check(unsafe { attrs_get_u64(media.0, &MF_MT_FRAME_SIZE, &mut frame_size) })?;
        let width = (frame_size >> 32) as u32;
        let height = frame_size as u32;
        let w = usize::try_from(width).map_err(|_| "invalid video width".to_string())?;
        let h = usize::try_from(height).map_err(|_| "invalid video height".to_string())?;
        self.metadata.width = i32::try_from(width).map_err(|_| "video width overflow".to_string())?;
        self.metadata.height = i32::try_from(height).map_err(|_| "video height overflow".to_string())?;
        if w == 0 || h == 0 {
            return Err("video dimensions are empty".to_string());
        }

        let mut rate = 0u64;
        if unsafe { attrs_get_u64(media.0, &MF_MT_FRAME_RATE, &mut rate) } >= 0 {
            let num = (rate >> 32) as u32;
            let den = rate as u32;
            if den > 0 {
                self.metadata.framerate = f64::from(num) / f64::from(den);
            }
        }

        let mut raw_stride = 0u32;
        let (stride, flipped) = if unsafe { attrs_get_u32(media.0, &MF_MT_DEFAULT_STRIDE, &mut raw_stride) } >= 0 {
            let signed = raw_stride as i32;
            if signed < 0 {
                (signed.unsigned_abs() as usize, true)
            } else if signed > 0 {
                (signed as usize, false)
            } else {
                (w * 4, false)
            }
        } else {
            (w * 4, false)
        };
        self.stride = stride;
        self.flipped = flipped;
        Ok(())
    }
}

impl Decoder for WindowsDecoder {
    fn metadata(&self) -> Metadata {
        self.metadata
    }

    fn read_next(&mut self) -> Result<Option<Frame>, String> {
        loop {
            let mut actual_index = 0u32;
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample_ptr = ptr::null_mut();
            check(unsafe {
                reader_read_sample(
                    self.reader.0,
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM,
                    0,
                    &mut actual_index,
                    &mut flags,
                    &mut timestamp,
                    &mut sample_ptr,
                )
            })?;
            let sample = ComPtr::from_nullable(sample_ptr);
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED != 0 {
                self.refresh_format()?;
            }
            let Some(sample) = sample else {
                if flags & MF_SOURCE_READERF_ENDOFSTREAM != 0 {
                    return Ok(None);
                }
                continue;
            };
            let mut buf_ptr = ptr::null_mut();
            check(unsafe { sample_to_contiguous_buffer(sample.0, &mut buf_ptr) })?;
            let buffer = ComPtr::from_nullable(buf_ptr).ok_or_else(|| "null video buffer".to_string())?;
            let mut data = ptr::null_mut();
            let mut current_len = 0u32;
            check(unsafe { buffer_lock(buffer.0, &mut data, ptr::null_mut(), &mut current_len) })?;
            let _unlock = BufferLock(buffer.0);
            if data.is_null() {
                return Err("locked video buffer returned null".to_string());
            }
            let w = usize::try_from(self.metadata.width).map_err(|_| "invalid video width".to_string())?;
            let h = usize::try_from(self.metadata.height).map_err(|_| "invalid video height".to_string())?;
            let bytes = unsafe { std::slice::from_raw_parts(data, current_len as usize) };
            let image = if self.flipped {
                convert::raster_flipped(bytes, w, h, self.stride, ColorType::BGRA8888)
            } else {
                convert::raster(bytes, w, h, self.stride, ColorType::BGRA8888)
            }
            .ok_or_else(|| "failed to rasterize video frame".to_string())?;
            return Ok(Some(Frame { image, pts_ms: timestamp.max(0) as f64 / 10_000.0 }));
        }
    }

    fn seek(&mut self, ms: f64) -> Result<(), String> {
        check(unsafe { reader_flush(self.reader.0, MF_SOURCE_READER_FIRST_VIDEO_STREAM) })?;
        let pos = PropVariant::i8((ms.max(0.0) * 10_000.0) as i64);
        check(unsafe { reader_set_current_position(self.reader.0, &GUID_NULL, &pos) })
    }
}
