use std::{cell::Cell, rc::Rc};

use nsh_core::{JsonValue, prelude::*};
use nsh_platform_macos::{ComponentContext, Components, NativeComponent};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Allocated, Retained},
    sel,
};
use objc2_app_kit::{NSResponder, NSView, NSWindowDidChangeOcclusionStateNotification, NSWindowOcclusionState};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSRect, NSSize};
use objc2_quartz_core::CAMetalLayer;

use super::apple;

#[derive(Default)]
struct Ivars {
    id: Cell<u32>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NshSkiaCanvasView"]
    #[ivars = Ivars]
    struct CanvasView;

    unsafe impl NSObjectProtocol for CanvasView {}

    impl CanvasView {
        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: NSView's own.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.changed();
        }
        #[unsafe(method(viewDidMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: NSView's own.
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: this view's method, which takes a notification; the center forgets a view that goes.
            unsafe {
                let name = NSWindowDidChangeOcclusionStateNotification;
                center.removeObserver_name_object(self, Some(name), None);
                if let Some(window) = self.window() {
                    center.addObserver_selector_name_object(
                        self,
                        sel!(occlusionChanged:),
                        Some(name),
                        Some(&window),
                    );
                }
            }
            self.changed();
        }
        #[unsafe(method(occlusionChanged:))]
        fn occlusion_changed(&self, _: &NSNotification) {
            self.changed();
        }
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing(&self) {
            // SAFETY: NSView's own.
            let _: () = unsafe { msg_send![super(self), viewDidChangeBackingProperties] };
            self.changed();
        }
    }
);

impl CanvasView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc(mtm);
        let this = this.set_ivars(Ivars::default());
        // SAFETY: NSView's designated initializer.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        let layer = CAMetalLayer::new();
        apple::prepare(&layer);
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        view
    }

    fn changed(&self) {
        let Some(layer) = self.layer().and_then(|l| l.downcast::<CAMetalLayer>().ok()) else { return };
        let id = self.ivars().id.get();
        let size = self.frame().size;
        let window = self.window();
        let visible = window.as_ref().is_some_and(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible));
        let shown = id != 0 && visible && size.width >= 1.0 && size.height >= 1.0;
        if !shown {
            apple::forget(id);
            return;
        }
        apple::show(id, layer, size, window.map_or(1.0, |w| w.backingScaleFactor()));
    }

    fn set_id(&self, id: u32) {
        let old = self.ivars().id.replace(id);
        if old != id {
            apple::forget(old);
            self.changed();
        }
    }
}

struct CanvasComponent(Retained<CanvasView>);

impl NativeComponent for CanvasComponent {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "canvas" {
            self.0.set_id(value.and_then(JsonValue::as_u64).unwrap_or(0) as u32);
        }
    }
}

impl Drop for CanvasComponent {
    fn drop(&mut self) {
        apple::forget(self.0.ivars().id.get());
    }
}

#[native_components(macos)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|_: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(CanvasComponent(CanvasView::new(MainThreadMarker::new().expect("main thread"))))
        }),
    );
}
