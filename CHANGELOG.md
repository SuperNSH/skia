# Changelog

## [0.5.2] - 2026-12-30

### Changed

- Updated NSH dependencies to 0.12.0.

## [0.5.1] - 2026-12-29

### Added

- `SkVideo`, `Skia.Video()`, `loadVideo()`, and `useVideo()` for decoding video frames into raster `SkImage`s using AVFoundation on macOS/iOS, GStreamer on Linux, Media Foundation on Windows, and MediaNDK on Android. Audio tracks are not played (`volume` / `setVolume` are accepted and clamped).
- `"video"` format in `SkiaDecodeError` (`SkiaDecodeFormat`), plus `VideoRotation`, `MaybeAccessor`, `VideoOptions`, and `VideoResult` exports.
- Linux CI installs `gstreamer1.0-plugins-good` and `gstreamer1.0-libav` for MP4/H.264 decoding.

## [0.5.0] - 2026-12-28

### Added

- `Skia.ShapeBlob()` and `canvas.drawShapes(blob, paint)`.
- `useRectBuffer`, `useRSXformBuffer`, `usePointBuffer`, `useColorBuffer`, `useTexture`, `usePictureAsTexture` and `useImageAsTexture`.
- `ColorType.RGBA_F32` in `readPixels`, which gives a `Float32Array`.
- `<Canvas composited>`: on Windows the canvas is drawn in memory, so NSH content can be drawn over it.

### Changed

- Skottie works on Linux without the `skottie` cargo feature. The feature still exists and does nothing.

### Fixed

- Canvases no longer stay empty on Android phones whose ROM pairs an Adreno 5xx Vulkan driver with a shader compiler library of another version. They draw on the CPU, `getNativeDevice()` reports no device there and `GpuContext::new` returns `None`. If either version cannot be read, drivers 512.331 and older are treated this way.
- Canvases and the JavaScript thread's GPU context recover from a lost Vulkan device on Android and Windows.
- GPU images drawn onto a raster surface or into a picture, or used in an image shader or image filter, are read back first instead of drawing nothing.
- `canvas.readPixels()` works on GPU surfaces.
- `SkSurface.pixels()`, GPU canvas draws and the end of a Vulkan context take the shared Vulkan queue's lock.
- An out-of-date swapchain redraws the frame instead of dropping it.
- On Linux, `getNativeDevice()` before the first canvas no longer turns GPU hand-off off.
- The Linux GLArea fallback and the in-memory view draw frames that hold GPU images.
- `ParagraphStyle.heightMultiplier` sets the line height.
- The shader cache persists on iOS and Android.

## [0.4.0] - 2026-12-27

- Require NSH 0.11.1.

## [0.3.1] - 2026-12-27

- Publish `nsh-skia-bindings` 0.158.1 and `nsh-skia-safe` 0.158.2 with `PersistentCache` / `PersistentCacheHandle` and `ContextOptions::set_persistent_cache`.
- Persist compiled Skia Ganesh shader caches to disk across Metal, Vulkan, and Linux GL contexts.

## [0.3.0] - 2026-12-24

- Require NSH 0.11.0.

## [0.2.0] - 2026-12-11

Brought up to react-native-skia v3.14.0 (`f2d621a1`) and rust-skia 0.158.0 (Skia m158).

Breaking:

- These now throw where they gave `null` (or, the last one, logged): `Image.MakeFromEncoded`, `Image.MakeRaster`, `SVG.MakeFromString`, `Typeface.MakeFromData`, `Picture.Make`, `Path.MakeFromSVGString`, `Path.MakeFromCmds`, `PathEffect.MakeLine2D` and `MakePath1D`, `Surface.MakeRaster` and `MakeOffscreen`, `RuntimeEffect.Make`. To migrate, put a `try` in place of a test for `null`, and tell errors apart with `isSkiaError(error, "SkiaDecodeError")` or `instanceof`.
- `encode()` throws for a format that is not PNG, JPEG or WEBP, which it took for PNG.

Added:

- `SkiaError`, `SkiaDecodeError`, `SkSLCompilationError` (with the line and position of each message), `SkiaValidationError`, `SkiaOutOfMemoryError`, `SkiaInternalError`, `isSkiaError`.
- `AnimatedImage`, `loadAnimatedImage`, `useAnimatedImage`, `useAnimatedImageValue`.
- `Image.MakeFromEncodedAsync`, `loadImage`; `SkImage.encodeToBytes`, `encodeToBase64`, `readPixels`, `makeRasterImage`, `getImageInfo`; `SkCanvas.readPixels`; `SkSurface.asImage`, `flushAsync`. `useImage` decodes off the JavaScript thread.
- `ImageFilter`: `MakeImage`, `MakeMagnifier`, `MakeMatrixConvolution`, `MakeMatrixTransform`, `MakeMerge`, `MakePicture`, `MakeTile`, and the six lit ones.
- `blendMode` `plusDarker` and `plusLighter`, and `BlendMode.PlusDarker` and `PlusLighter`.
- `SVG.MakeFromData`, and an SVG's fonts and assets; `useSVG`.
- `FontMgr.matchFamilyStyle`, `listFontFamilies`, `useFonts`; `matchFont` takes a font manager or a `TypefaceFontProvider`.
- `Font.getGlyphIntercepts`, `Paragraph.getPath`, `Paragraph.extendedVisit`, `fontVariations`.
- `Picture.MakeEmpty`; `Picture.Make` takes an `SkData`.
- `useData`, `usePathValue`, `usePathInterpolation`, `useVectorInterpolation`, `interpolate`, `interpolateColors`, `interpolateVector`, `interpolatePaths`, `mixColors`.

Changed:

- `<CornerPathEffect r={0}>` and a `<DisplacementMap>` without a shader leave the drawing as it is, in place of an error.
- CI run [48637093589](https://github.com/SuperNSH/skia/actions/runs/48637093589) was green on every job. Not covered by a test: `useImage`, `useFonts`, `useSVG`, `useAnimatedImage` and `useAnimatedImageValue`.

## [0.1.1] - 2026-12-10

- First release on crates.io, with `nsh-skia-bindings` and `nsh-skia-safe` 0.157.1: rust-skia 0.157.0 with this repository's change, and with rust-skia's commit and release pinned in the build script, so the crate downloads rust-skia 0.157.0's prebuilt binaries wherever it is packaged.
- 0.1.0 was tagged but is not on crates.io: crates.io refused `nsh-skia-safe` for the `.cargo_vcs_info.json` it still carried from rust-skia's package. `nsh-skia-bindings` 0.157.0 went out before that and looks for its binaries under this repository's commit, so it builds Skia from source; use 0.157.1.
- CI run [48496376528](https://github.com/SuperNSH/skia/actions/runs/48496376528) passed every Linux, Windows, Android and web job, including packaging both vendored crates.

## [0.1.0] - 2026-12-10

- The imperative `Skia` API and the declarative components of react-native-skia, on skia-safe 0.157.
- `<Canvas>` on macOS (Metal) and Linux (GL, in a `GtkGLArea`); drawn in memory elsewhere.
- Signals as props; `<Repeat>` for long lists; `useClock`, `useFrameCallback`, `useImage`, `useFont`, `useTypeface`.

### Since

- Publish to crates.io: `vendor/` as `nsh-skia-bindings` and `nsh-skia-safe` 0.157.0, then `nsh-skia`, from the Changelog Release and Publish workflows; CI packages them.
- NSH 0.9.0.
- The examples are `examples/demo` (eight canvases in a window) and `examples/tsx-app` (the tests).
- CI run [48484986473](https://github.com/SuperNSH/skia/actions/runs/48484986473) passed every Linux, Windows, Android and web job, including packaging the crate.
