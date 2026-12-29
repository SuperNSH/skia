use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;

use skia_safe::ColorType;

use crate::video::{Decoder, Frame, Metadata, convert};

const GST_STATE_NULL: i32 = 1;
const GST_STATE_PLAYING: i32 = 4;
const GST_STATE_CHANGE_FAILURE: i32 = 0;
const GST_FORMAT_TIME: i32 = 3;
const GST_SEEK_FLAG_FLUSH: i32 = 1;
const GST_SEEK_FLAG_KEY_UNIT: i32 = 4;
const GST_MESSAGE_ERROR: u32 = 1 << 1;
const GST_MESSAGE_TAG: u32 = 1 << 4;
const GST_EVENT_TAG: u32 = (80 << 8) | 2 | 4 | 8 | 16;
const GST_MAP_READ: u32 = 1;
const GST_SECOND: u64 = 1_000_000_000;
const GST_CLOCK_TIME_NONE: u64 = u64::MAX;

#[repr(C)]
struct GError {
    _domain: u32,
    _code: i32,
    message: *mut c_char,
}

#[repr(C)]
struct GstMiniObject {
    _gtype: usize,
    _refcount: i32,
    _lockstate: i32,
    _flags: u32,
    _copy: *const c_void,
    _dispose: *const c_void,
    _free: *const c_void,
    _priv_uint: u32,
    _priv_pointer: *mut c_void,
}

#[repr(C)]
struct GstBuffer {
    _mini_object: GstMiniObject,
    _pool: *mut c_void,
    pts: u64,
    _dts: u64,
    _duration: u64,
    _offset: u64,
    _offset_end: u64,
}

#[repr(C)]
struct GstMapInfo {
    _memory: *mut c_void,
    _flags: u32,
    data: *mut u8,
    size: usize,
    _maxsize: usize,
    _user_data: [*mut c_void; 4],
    _gst_reserved: [*mut c_void; 4],
}

impl GstMapInfo {
    fn zeroed() -> Self {
        Self {
            _memory: ptr::null_mut(),
            _flags: 0,
            data: ptr::null_mut(),
            size: 0,
            _maxsize: 0,
            _user_data: [ptr::null_mut(); 4],
            _gst_reserved: [ptr::null_mut(); 4],
        }
    }
}

#[link(name = "gstreamer-1.0")]
#[link(name = "gstapp-1.0")]
#[link(name = "gobject-2.0")]
#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn gst_init_check(argc: *mut i32, argv: *mut *mut *mut c_char, err: *mut *mut GError) -> i32;
    fn gst_pipeline_new(name: *const c_char) -> *mut c_void;
    fn gst_element_factory_make(factoryname: *const c_char, name: *const c_char) -> *mut c_void;
    fn gst_bin_add(bin: *mut c_void, element: *mut c_void) -> i32;
    fn gst_element_link(src: *mut c_void, dest: *mut c_void) -> i32;
    fn gst_element_get_static_pad(element: *mut c_void, name: *const c_char) -> *mut c_void;
    fn gst_element_set_state(element: *mut c_void, state: i32) -> i32;
    fn gst_element_get_state(element: *mut c_void, state: *mut i32, pending: *mut i32, timeout: u64) -> i32;
    fn gst_element_get_bus(element: *mut c_void) -> *mut c_void;
    fn gst_element_query_duration(element: *mut c_void, format: i32, duration: *mut i64) -> i32;
    fn gst_element_seek_simple(element: *mut c_void, format: i32, seek_flags: i32, seek_pos: i64) -> i32;
    fn gst_bus_pop_filtered(bus: *mut c_void, types: u32) -> *mut c_void;
    fn gst_message_parse_error(message: *mut c_void, gerror: *mut *mut GError, debug: *mut *mut c_char);
    fn gst_message_parse_tag(message: *mut c_void, tag_list: *mut *mut c_void);
    fn gst_tag_list_get_string(list: *const c_void, tag: *const c_char, value: *mut *mut c_char) -> i32;
    fn gst_pad_is_linked(pad: *mut c_void) -> i32;
    fn gst_pad_get_current_caps(pad: *mut c_void) -> *mut c_void;
    fn gst_pad_get_sticky_event(pad: *mut c_void, event_type: u32, idx: u32) -> *mut c_void;
    fn gst_event_parse_tag(event: *mut c_void, taglist: *mut *mut c_void);
    fn gst_pad_query_caps(pad: *mut c_void, filter: *mut c_void) -> *mut c_void;
    fn gst_pad_link(srcpad: *mut c_void, sinkpad: *mut c_void) -> i32;
    fn gst_caps_from_string(string: *const c_char) -> *mut c_void;
    fn gst_caps_get_size(caps: *const c_void) -> u32;
    fn gst_caps_get_structure(caps: *const c_void, index: u32) -> *const c_void;
    fn gst_structure_get_name(structure: *const c_void) -> *const c_char;
    fn gst_structure_get_int(structure: *const c_void, fieldname: *const c_char, value: *mut i32) -> i32;
    fn gst_structure_get_fraction(
        structure: *const c_void,
        fieldname: *const c_char,
        value_numerator: *mut i32,
        value_denominator: *mut i32,
    ) -> i32;
    fn gst_app_sink_set_caps(appsink: *mut c_void, caps: *const c_void);
    fn gst_app_sink_set_max_buffers(appsink: *mut c_void, max: u32);
    fn gst_app_sink_set_drop(appsink: *mut c_void, drop: i32);
    fn gst_app_sink_try_pull_sample(appsink: *mut c_void, timeout: u64) -> *mut c_void;
    fn gst_app_sink_is_eos(appsink: *mut c_void) -> i32;
    fn gst_sample_get_buffer(sample: *mut c_void) -> *mut GstBuffer;
    fn gst_sample_get_caps(sample: *mut c_void) -> *mut c_void;
    fn gst_buffer_map(buffer: *mut GstBuffer, info: *mut GstMapInfo, flags: u32) -> i32;
    fn gst_buffer_unmap(buffer: *mut GstBuffer, info: *mut GstMapInfo);
    fn gst_mini_object_unref(mini_object: *mut c_void);
    fn gst_object_ref(object: *mut c_void) -> *mut c_void;
    fn gst_object_unref(object: *mut c_void);
    fn g_object_set(object: *mut c_void, first_property_name: *const c_char, ...);
    fn g_signal_connect_data(
        instance: *mut c_void,
        detailed_signal: *const c_char,
        c_handler: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void)>,
        data: *mut c_void,
        destroy_data: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        connect_flags: u32,
    ) -> usize;
    fn g_filename_to_uri(filename: *const c_char, hostname: *const c_char, error: *mut *mut GError) -> *mut c_char;
    fn g_error_free(error: *mut GError);
    fn g_free(mem: *mut c_void);
}

struct ObjectGuard(*mut c_void);

impl ObjectGuard {
    fn into_raw(mut self) -> *mut c_void {
        let raw = self.0;
        self.0 = ptr::null_mut();
        raw
    }
}

impl Drop for ObjectGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { gst_object_unref(self.0) };
        }
    }
}

struct MiniObjectGuard(*mut c_void);

impl Drop for MiniObjectGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { gst_mini_object_unref(self.0) };
        }
    }
}

struct PipelineGuard(*mut c_void);

impl PipelineGuard {
    fn into_raw(mut self) -> *mut c_void {
        let raw = self.0;
        self.0 = ptr::null_mut();
        raw
    }
}

impl Drop for PipelineGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                gst_element_set_state(self.0, GST_STATE_NULL);
                gst_object_unref(self.0);
            }
        }
    }
}

struct GlibStr(*mut c_char);

impl Drop for GlibStr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { g_free(self.0.cast()) };
        }
    }
}

struct GErrorGuard(*mut GError);

impl GErrorGuard {
    fn message(&self) -> String {
        if self.0.is_null() {
            return "unknown GStreamer error".to_string();
        }
        let msg = unsafe { (*self.0).message };
        if msg.is_null() {
            "unknown GStreamer error".to_string()
        } else {
            unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned()
        }
    }
}

impl Drop for GErrorGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { g_error_free(self.0) };
        }
    }
}

struct BufferMap<'a> {
    buf: *mut GstBuffer,
    info: &'a mut GstMapInfo,
}

impl Drop for BufferMap<'_> {
    fn drop(&mut self) {
        unsafe { gst_buffer_unmap(self.buf, self.info) };
    }
}

fn ensure_gst_init() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let mut err = ptr::null_mut();
        let ok = unsafe { gst_init_check(ptr::null_mut(), ptr::null_mut(), &mut err) };
        let err = GErrorGuard(err);
        if ok == 0 { Err(err.message()) } else { Ok(()) }
    })
    .clone()
}

fn take_bus_error(bus: *mut c_void) -> Option<String> {
    let msg = unsafe { gst_bus_pop_filtered(bus, GST_MESSAGE_ERROR) };
    if msg.is_null() {
        return None;
    }
    let _msg = MiniObjectGuard(msg);
    let mut err = ptr::null_mut();
    let mut debug = ptr::null_mut();
    unsafe { gst_message_parse_error(msg, &mut err, &mut debug) };
    let err = GErrorGuard(err);
    let _debug = GlibStr(debug);
    Some(err.message())
}

fn apply_rotation_tag(tag_list: *const c_void, metadata: &mut Metadata) {
    let mut value = ptr::null_mut();
    if unsafe { gst_tag_list_get_string(tag_list, c"image-orientation".as_ptr(), &mut value) } != 0
        && !value.is_null()
    {
        let _value = GlibStr(value);
        let orientation = unsafe { CStr::from_ptr(value) }.to_string_lossy();
        metadata.rotation = match orientation.as_ref() {
            "rotate-90" => 90,
            "rotate-180" => 180,
            "rotate-270" => 270,
            _ => 0,
        };
    }
}

fn drain_rotation(bus: *mut c_void, sink: *mut c_void, metadata: &mut Metadata) {
    loop {
        let msg = unsafe { gst_bus_pop_filtered(bus, GST_MESSAGE_TAG) };
        if msg.is_null() {
            break;
        }
        let _msg = MiniObjectGuard(msg);
        let mut tag_list = ptr::null_mut();
        unsafe { gst_message_parse_tag(msg, &mut tag_list) };
        if !tag_list.is_null() {
            let _tag_list = MiniObjectGuard(tag_list);
            apply_rotation_tag(tag_list, metadata);
        }
    }
    let pad = ObjectGuard(unsafe { gst_element_get_static_pad(sink, c"sink".as_ptr()) });
    if pad.0.is_null() {
        return;
    }
    let mut idx = 0u32;
    loop {
        let event = unsafe { gst_pad_get_sticky_event(pad.0, GST_EVENT_TAG, idx) };
        if event.is_null() {
            break;
        }
        let _event = MiniObjectGuard(event);
        let mut tag_list = ptr::null_mut();
        unsafe { gst_event_parse_tag(event, &mut tag_list) };
        if !tag_list.is_null() {
            apply_rotation_tag(tag_list, metadata);
        }
        idx += 1;
    }
}

fn query_duration_ms(pipeline: *mut c_void) -> Option<f64> {
    let mut dur_ns = -1i64;
    if unsafe { gst_element_query_duration(pipeline, GST_FORMAT_TIME, &mut dur_ns) } != 0 && dur_ns >= 0 {
        Some(dur_ns as f64 / 1_000_000.0)
    } else {
        None
    }
}

fn read_sample(sample: *mut c_void, metadata: &mut Metadata) -> Result<Frame, String> {
    let caps = unsafe { gst_sample_get_caps(sample) };
    if !caps.is_null() && unsafe { gst_caps_get_size(caps) } > 0 {
        let structure = unsafe { gst_caps_get_structure(caps, 0) };
        if !structure.is_null() {
            let mut width = 0i32;
            let mut height = 0i32;
            if unsafe { gst_structure_get_int(structure, c"width".as_ptr(), &mut width) } != 0 && width > 0 {
                metadata.width = width;
            }
            if unsafe { gst_structure_get_int(structure, c"height".as_ptr(), &mut height) } != 0 && height > 0 {
                metadata.height = height;
            }
            let mut num = 0i32;
            let mut den = 0i32;
            if unsafe { gst_structure_get_fraction(structure, c"framerate".as_ptr(), &mut num, &mut den) } != 0
                && den > 0
            {
                metadata.framerate = f64::from(num) / f64::from(den);
            }
        }
    }
    let buf = unsafe { gst_sample_get_buffer(sample) };
    if buf.is_null() {
        return Err("video sample has no buffer".to_string());
    }
    let mut map = GstMapInfo::zeroed();
    if unsafe { gst_buffer_map(buf, &mut map, GST_MAP_READ) } == 0 {
        return Err("failed to map video buffer".to_string());
    }
    let mapped = BufferMap { buf, info: &mut map };
    let w = usize::try_from(metadata.width).map_err(|_| "invalid video width".to_string())?;
    let h = usize::try_from(metadata.height).map_err(|_| "invalid video height".to_string())?;
    let min_size =
        w.checked_mul(h).and_then(|px| px.checked_mul(4)).ok_or_else(|| "video frame size overflow".to_string())?;
    if w == 0 || h == 0 || mapped.info.data.is_null() || mapped.info.size < min_size {
        return Err("video buffer smaller than frame".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(mapped.info.data, mapped.info.size) };
    let row = if mapped.info.size.is_multiple_of(h) { mapped.info.size / h } else { w * 4 };
    let image = convert::raster(bytes, w, h, row, ColorType::RGBA8888)
        .ok_or_else(|| "failed to rasterize video frame".to_string())?;
    let pts = unsafe { (*buf).pts };
    let pts_ms = if pts == GST_CLOCK_TIME_NONE { 0.0 } else { pts as f64 / 1_000_000.0 };
    Ok(Frame { image, pts_ms })
}

unsafe extern "C" fn on_pad_added(_element: *mut c_void, new_pad: *mut c_void, sink_pad: *mut c_void) {
    if unsafe { gst_pad_is_linked(sink_pad) } != 0 {
        return;
    }
    let mut caps = unsafe { gst_pad_get_current_caps(new_pad) };
    if caps.is_null() {
        caps = unsafe { gst_pad_query_caps(new_pad, ptr::null_mut()) };
    }
    if caps.is_null() {
        return;
    }
    let _caps = MiniObjectGuard(caps);
    if unsafe { gst_caps_get_size(caps) } > 0 {
        let structure = unsafe { gst_caps_get_structure(caps, 0) };
        if !structure.is_null() {
            let name = unsafe { gst_structure_get_name(structure) };
            if !name.is_null() && unsafe { CStr::from_ptr(name) }.to_bytes().starts_with(b"video/") {
                let _ = unsafe { gst_pad_link(new_pad, sink_pad) };
            }
        }
    }
}

unsafe extern "C" fn unref_pad(data: *mut c_void, _closure: *mut c_void) {
    if !data.is_null() {
        unsafe { gst_object_unref(data) };
    }
}

pub(crate) struct LinuxDecoder {
    pipeline: *mut c_void,
    sink: *mut c_void,
    metadata: Metadata,
    first: Option<Frame>,
}

unsafe impl Send for LinuxDecoder {}

impl LinuxDecoder {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        ensure_gst_init()?;
        let abs = std::path::absolute(path).map_err(|err| format!("invalid video path: {err}"))?;
        let filename =
            CString::new(abs.as_os_str().as_bytes()).map_err(|_| "video path contains null byte".to_string())?;
        let mut err = ptr::null_mut();
        let uri_ptr = unsafe { g_filename_to_uri(filename.as_ptr(), ptr::null(), &mut err) };
        let uri_err = GErrorGuard(err);
        if uri_ptr.is_null() {
            return Err(uri_err.message());
        }
        let uri = GlibStr(uri_ptr);

        let pipeline = unsafe { gst_pipeline_new(ptr::null()) };
        if pipeline.is_null() {
            return Err("failed to create GStreamer pipeline".to_string());
        }
        let pipeline = PipelineGuard(pipeline);

        let decodebin = ObjectGuard(unsafe { gst_element_factory_make(c"uridecodebin".as_ptr(), ptr::null()) });
        let convert = ObjectGuard(unsafe { gst_element_factory_make(c"videoconvert".as_ptr(), ptr::null()) });
        let sink = ObjectGuard(unsafe { gst_element_factory_make(c"appsink".as_ptr(), ptr::null()) });
        if decodebin.0.is_null() || convert.0.is_null() || sink.0.is_null() {
            return Err("missing GStreamer elements".to_string());
        }

        let caps = MiniObjectGuard(unsafe { gst_caps_from_string(c"video/x-raw,format=RGBA".as_ptr()) });
        if caps.0.is_null() {
            return Err("failed to create GStreamer RGBA caps".to_string());
        }
        unsafe {
            g_object_set(decodebin.0, c"uri".as_ptr(), uri.0, ptr::null::<c_void>());
            g_object_set(sink.0, c"sync".as_ptr(), 0i32, ptr::null::<c_void>());
            gst_app_sink_set_caps(sink.0, caps.0);
            gst_app_sink_set_max_buffers(sink.0, 1);
            gst_app_sink_set_drop(sink.0, 0);
        }

        let sink_ref = ObjectGuard(unsafe { gst_object_ref(sink.0) });
        if unsafe { gst_bin_add(pipeline.0, decodebin.0) } == 0 {
            return Err("failed to add uridecodebin to pipeline".to_string());
        }
        let decodebin_raw = decodebin.into_raw();

        if unsafe { gst_bin_add(pipeline.0, convert.0) } == 0 {
            return Err("failed to add videoconvert to pipeline".to_string());
        }
        let convert_raw = convert.into_raw();

        if unsafe { gst_bin_add(pipeline.0, sink.0) } == 0 {
            return Err("failed to add appsink to pipeline".to_string());
        }
        let sink_raw = sink.into_raw();

        if unsafe { gst_element_link(convert_raw, sink_raw) } == 0 {
            return Err("failed to link videoconvert to appsink".to_string());
        }

        let conv_sink_pad = unsafe { gst_element_get_static_pad(convert_raw, c"sink".as_ptr()) };
        if conv_sink_pad.is_null() {
            return Err("failed to get videoconvert sink pad".to_string());
        }
        let connected = unsafe {
            g_signal_connect_data(
                decodebin_raw,
                c"pad-added".as_ptr(),
                Some(on_pad_added),
                conv_sink_pad,
                Some(unref_pad),
                0,
            )
        };
        if connected == 0 {
            unsafe { gst_object_unref(conv_sink_pad) };
            return Err("failed to connect uridecodebin pad-added signal".to_string());
        }

        let bus = ObjectGuard(unsafe { gst_element_get_bus(pipeline.0) });
        if bus.0.is_null() {
            return Err("failed to get GStreamer bus".to_string());
        }

        if unsafe { gst_element_set_state(pipeline.0, GST_STATE_PLAYING) } == GST_STATE_CHANGE_FAILURE {
            return Err(take_bus_error(bus.0).unwrap_or_else(|| "failed to start GStreamer pipeline".to_string()));
        }
        let mut state = 0i32;
        let mut pending = 0i32;
        let change = unsafe { gst_element_get_state(pipeline.0, &mut state, &mut pending, 5 * GST_SECOND) };
        if let Some(err) = take_bus_error(bus.0) {
            return Err(err);
        }
        if change == GST_STATE_CHANGE_FAILURE {
            return Err("GStreamer pipeline failed to preroll".to_string());
        }

        let mut metadata = Metadata { width: 0, height: 0, duration_ms: 0.0, framerate: 0.0, rotation: 0 };
        drain_rotation(bus.0, sink_raw, &mut metadata);
        if let Some(dur) = query_duration_ms(pipeline.0) {
            metadata.duration_ms = dur;
        }

        let sample = unsafe { gst_app_sink_try_pull_sample(sink_raw, 5 * GST_SECOND) };
        if sample.is_null() {
            return Err(take_bus_error(bus.0).unwrap_or_else(|| "timed out reading first video frame".to_string()));
        }
        let sample = MiniObjectGuard(sample);
        let first = read_sample(sample.0, &mut metadata)?;

        drain_rotation(bus.0, sink_raw, &mut metadata);
        if metadata.rotation == 0
            && std::fs::metadata(path).is_ok_and(|m| m.len() <= 64 * 1024 * 1024)
            && let Ok(bytes) = std::fs::read(path)
            && let Some(angle) = convert::mp4_rotation(&bytes)
        {
            metadata.rotation = angle;
        }
        if metadata.duration_ms <= 0.0
            && let Some(dur) = query_duration_ms(pipeline.0)
        {
            metadata.duration_ms = dur;
        }

        Ok(Self { pipeline: pipeline.into_raw(), sink: sink_ref.into_raw(), metadata, first: Some(first) })
    }
}

impl Decoder for LinuxDecoder {
    fn metadata(&self) -> Metadata {
        self.metadata
    }

    fn read_next(&mut self) -> Result<Option<Frame>, String> {
        if let Some(frame) = self.first.take() {
            return Ok(Some(frame));
        }
        let sample = unsafe { gst_app_sink_try_pull_sample(self.sink, 2 * GST_SECOND) };
        if sample.is_null() {
            if unsafe { gst_app_sink_is_eos(self.sink) } != 0 {
                return Ok(None);
            }
            let bus = ObjectGuard(unsafe { gst_element_get_bus(self.pipeline) });
            if !bus.0.is_null()
                && let Some(err) = take_bus_error(bus.0)
            {
                return Err(err);
            }
            return Ok(None);
        }
        let sample = MiniObjectGuard(sample);
        read_sample(sample.0, &mut self.metadata).map(Some)
    }

    fn seek(&mut self, ms: f64) -> Result<(), String> {
        self.first = None;
        let ns = (ms.max(0.0) * 1_000_000.0) as i64;
        let flags = GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_KEY_UNIT;
        if unsafe { gst_element_seek_simple(self.pipeline, GST_FORMAT_TIME, flags, ns) } == 0 {
            return Err("GStreamer seek failed".to_string());
        }
        Ok(())
    }
}

impl Drop for LinuxDecoder {
    fn drop(&mut self) {
        unsafe {
            gst_element_set_state(self.pipeline, GST_STATE_NULL);
            gst_object_unref(self.sink);
            gst_object_unref(self.pipeline);
        }
    }
}
