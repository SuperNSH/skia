use nsh_skia::interop::GpuContext;

pub fn skia_on(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuContext> {
    GpuContext::new(device, queue)
}
