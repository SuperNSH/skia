---
title: Rust Interop
summary: Use Skia on your own wgpu device, and pass textures between the two.
---

## Setup

The `nsh_skia::interop` module is for Rust code in the same app that draws with wgpu on Metal or Vulkan. Your code needs the crate, `wgpu`, and the same Skia crate that `nsh-skia` uses:

```bash
cargo add nsh-skia
cargo add wgpu@30
cargo add nsh-skia-safe --rename skia-safe
```

Add the TSX package with `nsh add nsh-skia`, so the app and your code use the same crate from crates.io. A copy from GitHub brings a second Skia, and the build fails.

Match the `wgpu` and `nsh-skia-safe` versions in the crate's [Cargo.toml](https://github.com/SuperNSH/skia/blob/master/Cargo.toml). An app can hold one copy of `skia-bindings`, so it cannot also depend on rust-skia from crates.io.

## Make a context

```rust
use nsh_skia::interop::GpuContext;

pub fn skia_on(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuContext> {
    GpuContext::new(device, queue)
}
```

`GpuContext::new` returns `None` when the device is not one Skia can use. `context()` gives the Skia `DirectContext`.

## Pass textures

```rust
use nsh_skia::interop::{GpuContext, borrow_wgpu_texture};
use skia_safe::{AlphaType, ColorType, Image};

pub fn borrow(skia: &mut GpuContext, texture: &wgpu::Texture) -> Option<Image> {
    borrow_wgpu_texture(skia.context(), texture, ColorType::RGBA8888, AlphaType::Premul)
}
```

`export_image_to_wgpu_texture` draws an image into a new `Rgba8Unorm` texture. Neither call copies through CPU memory.

On Vulkan, a borrowed texture must be in the shader read layout, which means last used as a `TEXTURE_BINDING`.
