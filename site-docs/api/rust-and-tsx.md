---
title: TSX & Rust API
summary: The public exports of nsh-skia.
---

## TSX: canvas and components

- **Canvas**: `Canvas`, `drawAsImage`, `drawAsPicture`.
- **Structure**: `Group`, `Paint`, `Mask`, `BackdropFilter`, `BackdropBlur`, `FitBox`, `Repeat`.
- **Shapes**: `Fill`, `Circle`, `Rect`, `RoundedRect`, `DiffRect`, `Oval`, `Line`, `Points`, `Path`, `Vertices`, `Patch`, `Atlas`, `Box`, `BoxShadow`.
- **Text and images**: `Text`, `TextPath`, `TextBlob`, `Glyphs`, `Paragraph`, `Image`, `ImageSVG`, `Picture`, `Skottie`.
- **Shaders**: `Shader`, `ImageShader`, `ColorShader`, `Turbulence`, `FractalNoise`, `LinearGradient`, `RadialGradient`, `SweepGradient`, `TwoPointConicalGradient`, `Blend`.
- **Filters**: `BlurMask`, `Blur`, `Offset`, `Morphology`, `Shadow`, `DisplacementMap`, `RuntimeShader`, `ImageFilter`, `ColorMatrix`, `BlendColor`, `Lerp`, `LinearToSRGBGamma`, `SRGBToLinearGamma`, `LumaColorFilter`.
- **Path effects**: `CornerPathEffect`, `DashPathEffect`, `DiscretePathEffect`, `Path1DPathEffect`, `Path2DPathEffect`, `Line2DPathEffect`, `SumPathEffect`.

## TSX: objects, hooks and helpers

- **Skia**: `Skia`, `Sksl`, `createPicture`, `matchFont`, `matchTypeface`, `listFontFamilies`.
- **Hooks**: `useClock`, `useFrameCallback`, `useData`, `useImage`, `useAnimatedImage`, `useAnimatedImageValue`, `useSVG`, `useFont`, `useFonts`, `useTypeface`, `usePathValue`, `usePathInterpolation`, `useVectorInterpolation`, plus `loadData`, `loadImage`, `loadAnimatedImage`.
- **Animation**: `interpolate`, `interpolateColors`, `interpolateVector`, `interpolatePaths`, `mixColors`, `Extrapolate`.
- **Errors**: `SkiaError`, `SkiaDecodeError`, `SkSLCompilationError`, `SkiaValidationError`, `SkiaOutOfMemoryError`, `SkiaInternalError`, `isSkiaError`.
- **Geometry**: `vec`, `point`, `rect`, `rrect`, `add`, `sub`, `dist`, `mix`, `clamp` and others in [types.ts](https://github.com/SuperNSH/skia/blob/master/tsx/types.ts).
- **Native classes**: `SkCanvas`, `SkSurface`, `SkImage`, `SkPaint`, `SkPath`, `SkPathBuilder`, `SkShader`, `SkFont`, `SkParagraph` and the other `Sk*` classes listed in [index.tsx](https://github.com/SuperNSH/skia/blob/master/tsx/index.tsx).

## Rust: `nsh_skia::interop`

Not available on wasm.

- `GpuContext` with `new` and `context`.
- `borrow_wgpu_texture`, `export_image_to_wgpu_texture`.
- `Backend` (`Metal`, `Vulkan`) with `name`.
- `activate`, `release`, `with_context`, `raster`: the context shared by the current thread.

```rust
impl GpuContext {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self>
    pub fn context(&mut self) -> &mut skia_safe::gpu::DirectContext
}
```

The crate also re-exports the platform view module for the current target, which the native layer uses.

## Cargo features

| Feature | Default | Does |
|---|---|---|
| `skottie` | no | Turns on Skottie on Linux. |
