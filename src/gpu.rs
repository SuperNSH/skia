use nsh_core::{element::JsError, prelude::*};

use crate::{errors, interop};

#[class]
pub struct SkNativeDevice(interop::Backend);

#[class]
impl SkNativeDevice {
    pub fn get() -> Result<SkNativeDevice, JsError> {
        interop::activate()
            .map(SkNativeDevice)
            .ok_or_else(|| errors::internal("getNativeDevice: Skia made no Metal or Vulkan context on this device"))
    }
    #[getter]
    pub fn backend(&self) -> String {
        self.0.name().into()
    }
}

impl Drop for SkNativeDevice {
    fn drop(&mut self) {
        interop::release();
    }
}
