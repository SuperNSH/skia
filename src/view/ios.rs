use std::{cell::Cell, rc::Rc};

use nsh_core::{JsonValue, prelude::*};
use nsh_platform_ios::{ComponentContext, Components, NativeComponent};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, Sel},
    sel,
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSNotificationName, NSObject, NSObjectProtocol};
use objc2_quartz_core::CAMetalLayer;
use objc2_ui_kit::{
    UIApplicationDidEnterBackgroundNotification, UIApplicationWillEnterForegroundNotification, UIResponder,
    UITraitEnvironment, UIView,
};

use super::apple;

#[derive(Default)]
struct Ivars {
    id: Cell<u32>,
    background: Cell<bool>,
}

define_class!(
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NshSkiaCanvasView"]
    #[ivars = Ivars]
    struct CanvasView;

    unsafe impl NSObjectProtocol for CanvasView {}

    impl CanvasView {
        #[unsafe(method(layerClass))]
        fn layer_class() -> &'static AnyClass {
            CAMetalLayer::class()
        }
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            // SAFETY: UIView's own.
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            self.changed();
        }
        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: UIView's own.
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            self.changed();
        }
        #[unsafe(method(enteredBackground:))]
        fn entered_background(&self, _: &NSNotification) {
            self.ivars().background.set(true);
            self.changed();
        }
        #[unsafe(method(enteringForeground:))]
        fn entering_foreground(&self, _: &NSNotification) {
            self.ivars().background.set(false);
            self.changed();
        }
    }
);

impl CanvasView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc(mtm);
        let this = this.set_ivars(Ivars::default());
        // SAFETY: UIView's designated initializer.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] };
        view.setUserInteractionEnabled(false);
        view.setOpaque(false);
        if let Some(layer) = view.metal_layer() {
            apple::prepare(&layer);
        }
        // SAFETY: UIKit's own names, which live as long as the process.
        let names: [(&NSNotificationName, Sel); 2] = unsafe {
            [
                (UIApplicationDidEnterBackgroundNotification, sel!(enteredBackground:)),
                (UIApplicationWillEnterForegroundNotification, sel!(enteringForeground:)),
            ]
        };
        let center = NSNotificationCenter::defaultCenter();
        for (name, selector) in names {
            // SAFETY: this view's methods, which take a notification; CanvasComponent's drop removes the observer.
            unsafe { center.addObserver_selector_name_object(&view, selector, Some(name), None) };
        }
        view
    }

    fn metal_layer(&self) -> Option<Retained<CAMetalLayer>> {
        self.layer().downcast::<CAMetalLayer>().ok()
    }

    fn changed(&self) {
        let id = self.ivars().id.get();
        let size = self.bounds().size;
        let shown = id != 0
            && !self.ivars().background.get()
            && self.window().is_some()
            && size.width >= 1.0
            && size.height >= 1.0;
        let layer = self.metal_layer();
        let (Some(layer), true) = (layer, shown) else {
            apple::forget(id);
            return;
        };
        // SAFETY: a plain getter of the view's trait collection.
        let scale = unsafe { self.traitCollection().displayScale() };
        let scale = if scale > 0.0 { scale } else { 1.0 };
        self.setContentScaleFactor(scale);
        apple::show(id, layer, size, scale);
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
    fn view(&self) -> &UIView {
        &self.0
    }
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "canvas" {
            self.0.set_id(value.and_then(JsonValue::as_u64).unwrap_or(0) as u32);
        }
    }
}

impl Drop for CanvasComponent {
    fn drop(&mut self) {
        // SAFETY: the view was added as an observer in CanvasView::new; UIKit may keep the view after this.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.0) };
        let id = self.0.ivars().id.replace(0);
        apple::forget(id);
    }
}

#[native_components(ios)]
fn components(components: &Components) {
    components.register(
        "skia.canvas",
        Rc::new(|_: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(CanvasComponent(CanvasView::new(MainThreadMarker::new().expect("main thread"))))
        }),
    );
}
