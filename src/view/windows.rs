use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Once, OnceLock},
};

use ash::{khr, prelude::VkResult, vk};
use nsh_core::{JsonValue, prelude::*};
use nsh_platform_windows::{
    ComponentContext, Components, NativeComponent,
    windows::{
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
            System::{
                LibraryLoader::GetModuleHandleW,
                Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL},
            },
            UI::{
                HiDpi::GetDpiForWindow,
                WindowsAndMessaging::{
                    CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT, GWLP_USERDATA, GetAncestor, GetClientRect,
                    GetWindowLongPtrW, HTTRANSPARENT, IDC_ARROW, IsIconic, IsWindowVisible, LoadCursorW,
                    RegisterClassW, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOSIZE, SWP_SHOWWINDOW,
                    SetWindowLongPtrW, WINDOWPOS, WM_ERASEBKGND, WM_NCHITTEST, WM_SHOWWINDOW, WM_SIZE,
                    WM_WINDOWPOSCHANGED, WNDCLASSW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOPARENTNOTIFY, WS_POPUP,
                },
            },
        },
        core::w,
    },
};
use rustc_hash::FxHashMap;

use super::{
    queue::Queue,
    vulkan::{self, Target, Window},
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Hwnd(isize);

impl Window for Hwnd {
    const EXTENSION: &'static std::ffi::CStr = khr::win32_surface::NAME;
    fn surface(&self, entry: &ash::Entry, instance: &ash::Instance) -> VkResult<vk::SurfaceKHR> {
        // SAFETY: the module handle of this process.
        let module = unsafe { GetModuleHandleW(None) }.map_or(0, |m| m.0 as isize);
        let info = vk::Win32SurfaceCreateInfoKHR::default().hinstance(module).hwnd(self.0);
        // SAFETY: a window of ours, which lives until its component drops and forgets it.
        unsafe { khr::win32_surface::Instance::new(entry, instance).create_win32_surface(&info, None) }
    }
    fn can_present(entry: &ash::Entry, instance: &ash::Instance, physical: vk::PhysicalDevice, family: u32) -> bool {
        // SAFETY: a physical device and queue family of this instance.
        unsafe {
            khr::win32_surface::Instance::new(entry, instance)
                .get_physical_device_win32_presentation_support(physical, family)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShownState {
    id: u32,
    size: (u32, u32),
    scale_bits: u32,
    visible: bool,
}

impl ShownState {
    fn hidden(id: u32) -> Self {
        Self { id, size: (0, 0), scale_bits: 0, visible: false }
    }
    fn visible(id: u32, size: (u32, u32), scale: f32) -> Self {
        Self { id, size, scale_bits: scale.to_bits(), visible: true }
    }
}

thread_local! {
    static SHOWN: RefCell<FxHashMap<isize, ShownState>> = RefCell::default();
}

fn record_shown(map: &mut FxHashMap<isize, ShownState>, hwnd: isize, next: ShownState) -> bool {
    if map.get(&hwnd) == Some(&next) {
        return false;
    }
    map.insert(hwnd, next);
    true
}

fn should_update_on_pos_changed(flags: SET_WINDOW_POS_FLAGS) -> bool {
    !flags.contains(SWP_NOSIZE)
        || flags.contains(SWP_SHOWWINDOW)
        || flags.contains(SWP_HIDEWINDOW)
        || flags.contains(SWP_FRAMECHANGED)
}

fn work() -> &'static Queue<Target<Hwnd>> {
    static WORK: OnceLock<Queue<Target<Hwnd>>> = OnceLock::new();
    WORK.get_or_init(|| {
        std::thread::Builder::new()
            .name("nsh-skia".into())
            .spawn(|| {
                // SAFETY: adjusts the calling render thread's own scheduling priority.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                vulkan::render_loop::<vulkan::Gpu<Hwnd>>(work());
            })
            .expect("a thread");
        Queue::default()
    })
}

pub(crate) fn redraw(id: u32) {
    work().redraw(id);
}

pub(crate) fn device() -> Option<crate::vulkan::Vk> {
    vulkan::vk::<Hwnd>()
}

pub(crate) fn works() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(vulkan::works::<Hwnd>)
}

fn hide(hwnd: HWND, id: u32) {
    if id == 0 {
        return;
    }
    if SHOWN.with_borrow_mut(|shown| record_shown(shown, hwnd.0 as isize, ShownState::hidden(id))) {
        work().forget(id);
    }
}

fn show(hwnd: HWND, id: u32) {
    if id == 0 {
        return;
    }
    let mut rect = RECT::default();
    // SAFETY: plain calls on a live window of ours and its top-level window.
    let (iconic, visible, dpi) = unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
        // why: Win32 marks the top-level window iconic on minimize, never its child.
        let root = GetAncestor(hwnd, GA_ROOT);
        let root = if root.is_invalid() { hwnd } else { root };
        (IsIconic(root).as_bool(), IsWindowVisible(hwnd).as_bool(), GetDpiForWindow(hwnd))
    };
    let key = hwnd.0 as isize;
    if iconic || !visible || rect.right <= rect.left || rect.bottom <= rect.top {
        if SHOWN.with_borrow_mut(|shown| record_shown(shown, key, ShownState::hidden(id))) {
            work().forget(id);
        }
        return;
    }
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let size = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
    if SHOWN.with_borrow_mut(|shown| record_shown(shown, key, ShownState::visible(id, size, scale))) {
        work().show(id, Target { window: Hwnd(key), size, scale });
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: a plain call on the window this procedure serves.
    let id = || unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as u32;
    match msg {
        WM_SIZE => {
            show(hwnd, id());
            LRESULT(0)
        }
        WM_SHOWWINDOW => {
            let id = id();
            if wparam.0 == 0 {
                hide(hwnd, id);
            } else {
                show(hwnd, id);
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            // SAFETY: the default procedure, with what this one was given.
            let result = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            let pos = lparam.0 as *const WINDOWPOS;
            // SAFETY: Win32 passes a live WINDOWPOS pointer (or null) for WM_WINDOWPOSCHANGED.
            let flags = (!pos.is_null()).then(|| unsafe { (*pos).flags });
            if flags.is_some_and(should_update_on_pos_changed) {
                show(hwnd, id());
            }
            result
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: the default procedure, with what this one was given.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn make_window() -> Option<HWND> {
    static REGISTER: Once = Once::new();
    let class = w!("NshSkiaCanvas");
    // SAFETY: the module handle of this process.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.ok()?.into();
    REGISTER.call_once(|| {
        let wc = WNDCLASSW {
            style: Default::default(),
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            // SAFETY: a system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: the class name is static, so it outlives the class.
        if unsafe { RegisterClassW(&wc) } == 0 {
            log::error!("nsh-skia: cannot register the canvas window class");
        }
    });
    // SAFETY: a plain window of the class registered above; nsh makes it a child of the surface's window.
    unsafe {
        CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            class,
            w!(""),
            WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .ok()
}

struct CanvasComponent {
    hwnd: Option<HWND>,
    id: u32,
}

impl NativeComponent for CanvasComponent {
    fn window(&self) -> Option<HWND> {
        self.hwnd
    }
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name != "canvas" {
            return;
        }
        let id = value.and_then(JsonValue::as_u64).unwrap_or(0) as u32;
        let old = std::mem::replace(&mut self.id, id);
        if old == id {
            return;
        }
        work().forget(old);
        if let Some(hwnd) = self.hwnd {
            SHOWN.with_borrow_mut(|shown| {
                shown.remove(&(hwnd.0 as isize));
            });
            // SAFETY: a plain call on our live window.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, id as isize) };
            show(hwnd, id);
        }
    }
}

impl Drop for CanvasComponent {
    fn drop(&mut self) {
        work().forget(self.id);
        if let Some(hwnd) = self.hwnd.take() {
            SHOWN.with_borrow_mut(|shown| {
                shown.remove(&(hwnd.0 as isize));
            });
            // SAFETY: our window, on the UI thread that made it.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

#[native_components(windows)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|_: ComponentContext| -> Box<dyn NativeComponent> {
            let hwnd = make_window();
            if hwnd.is_none() {
                log::error!("nsh-skia: cannot create a canvas window");
            }
            Box::new(CanvasComponent { hwnd, id: 0 })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_state_deduplicates_unchanged_updates_per_hwnd() {
        let mut shown = FxHashMap::default();
        let initial = ShownState::visible(1, (800, 600), 1.0);
        assert!(record_shown(&mut shown, 10, initial));
        assert!(!record_shown(&mut shown, 10, initial));
        assert!(record_shown(&mut shown, 20, initial));
        assert!(record_shown(&mut shown, 10, ShownState::visible(1, (801, 600), 1.0)));
        assert!(record_shown(&mut shown, 10, ShownState::visible(1, (801, 600), 1.25)));
        assert!(record_shown(&mut shown, 10, ShownState::visible(2, (801, 600), 1.25)));
        assert!(record_shown(&mut shown, 10, ShownState::hidden(2)));
        assert!(!record_shown(&mut shown, 10, ShownState::hidden(2)));
        assert!(record_shown(&mut shown, 10, ShownState::visible(2, (801, 600), 1.25)));
    }

    #[test]
    fn pos_changed_ignores_pure_move_and_handles_size_visibility_and_frame_changes() {
        assert!(!should_update_on_pos_changed(SWP_NOSIZE));
        assert!(should_update_on_pos_changed(SET_WINDOW_POS_FLAGS(0)));
        assert!(should_update_on_pos_changed(SWP_NOSIZE | SWP_SHOWWINDOW));
        assert!(should_update_on_pos_changed(SWP_NOSIZE | SWP_HIDEWINDOW));
        assert!(should_update_on_pos_changed(SWP_NOSIZE | SWP_FRAMECHANGED));
    }
}
