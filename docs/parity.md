# What is here, and what is not

Against [react-native-skia v3.14.0, `f2d621a1`](https://github.com/wcandillon/react-native-skia/tree/f2d621a1/packages/skia).

## Components

All of them. `<Skottie>` draws only where `Skia.Skottie.Make` works (below). Differences:

| | |
|---|---|
| Shared values as props | Signals: an expression that reads one, or the accessor itself |
| `<Repeat>` | Added: `<Each>` for more than 32 rows |
| `<Group layer>` with a `<Paint>` | Read once, when the group is made |
| `blendMode` | Skia's 29, `plusDarker` and `plusLighter`. `<Blend>` and `<BlendColor>` do not take `plusDarker`: their filters take Skia's modes |
| A prop's value that cannot be drawn | The node is left out with a warning; react-native-skia keeps the last one that could |
| `<Canvas>` | `ref` (`makeImageSnapshot`, `makePicture`, `redraw`, `getSize`), `onSize`, and `deviceIndependentFonts` (defaults to `false`; enables Ganesh distance-field fonts). Not `colorSpace`, `androidWarmup`, `__destroyWebGLContextAfterRender` |

## `Skia`

Here: `Point`, `XYWHRect`, `RRectXY`, `RSXform`, `RSXformFromRadians`, `Color`, `Paint`, `Matrix`, `PictureRecorder`, `Picture`, `Path`, `PathBuilder`, `PathEffect`, `ContourMeasureIter`, `Shader`, `ColorFilter`, `MaskFilter`, `ImageFilter` (below), `RuntimeEffect`, `RuntimeShaderBuilder`, `MakeVertices`, `Data`, `Image`, `AnimatedImage`, `SVG`, `Font`, `FontMgr`, `Typeface`, `TypefaceFontProvider`, `ParagraphBuilder`, `TextBlob`, `Surface`, `Skottie` (below), `Video` (below), `getNativeDevice` (below).

Not here:

| Left out | Why |
|---|---|
| `Skottie` outside Linux | rust-skia publishes Skottie binaries for Linux only. `Skia.Skottie.Make` throws elsewhere, and on Linux without the crate's `skottie` feature |
| Skottie's properties (`getColorProps` and the rest) | They need bindings skia-safe has not. An animation has `duration`, `fps`, `version`, `size`, `seekFrame` and `render` |
| `ShapeBlob`, `drawShapes` | react-native-skia's own; not ported |
| `Recorder`, `gpu` (budgets, purging, device loss, feature level), `MakeFromGPUTexture`, `MakeGPUTextureFromImage` | Dawn's and Graphite's. A Rust app passes wgpu textures with `nsh_skia::interop` |
| `MakeFromNativeBuffer` | Not in skia-safe |
| `ImageFilter.MakeRuntimeShaderWithChildren` | skia-safe's `runtime_shader` takes one child |
| `readPixels` in color types other than `RGBA_8888` and `BGRA_8888` | Rust gives JavaScript bytes, not a `Float32Array` |

Other differences:

- Added: `SkImage.encode()` and `pixels()`, which are synchronous, and `FontMgr.matchFamilyStyleNumbers(name, weight, width, slant)`.
- Rust throws an `Error` with the name and fields of one of react-native-skia's; `instanceof SkiaError` and its subclasses, and `isSkiaError()`, go by those. The errors of its GPU are not here.
- `getNativeDevice()` gives `{ backend }`, `"metal"` or `"vulkan"`, not a WebGPU device. While one is alive on the JS thread, `Surface.MakeOffscreen` and `makeTextureImage` make Ganesh objects on the GPU; with none, or no GPU, they are in memory. A `<Canvas>` draws a GPU image read back to memory.
- `SkSVG` is `SkSvg`.
- `Skia.Video` / `useVideo` decode video frames into raster `SkImage`s (AVFoundation on macOS/iOS, GStreamer on Linux, Media Foundation on Windows, MediaCodec on Android); audio tracks are not played (`setVolume` / `volume` are accepted and clamped), and `useVideo` returns NSH accessors (`currentFrame`, `currentTime`, `duration`, `framerate`, `size`, `rotation`, `isPlaying`).
- Every object has `dispose()`, and goes when it is collected.

## Web

The web runs react-native-skia's own renderer on CanvasKit. Not run in CI yet. Differences from the other platforms:

| | |
|---|---|
| Loading | `Skia.*`, `usePathValue`, `drawAsImage` and `drawAsPicture` throw until `LoadSkiaWeb()` resolves. `Point`, `XYWHRect`, `RRectXY`, `RSXform`, `RSXformFromRadians` and `Color` do not need it. `<Canvas>`, `useTexture` and the hooks that load data wait by themselves |
| The `Sk*` classes | `undefined` as values, so no `new SkPaint()` or `instanceof SkImage`: use the `Skia` factories. As types they work |
| Not in CanvasKit | `RuntimeShaderBuilder`, `getNativeDevice`, `PathEffect.MakeCompose` and `MakeSum`, `Path.MakeFromText`, `Paragraph.getPath` and `extendedVisit`, and `ImageFilter`'s `MakeArithmetic`, `MakeCrop`, `MakeEmpty`, `MakeImage`, `MakeMagnifier`, `MakeMatrixConvolution`, `MakeMatrixTransform`, `MakeMerge`, `MakePicture`, `MakeRuntimeShader`, `MakeTile` and lighting filters. They throw an error named `NotSupportedError`. So do nested path effects and `<RuntimeShader>` |
| `Skia.Video`, `useVideo` | Not supported: the same error |
| Fonts | No system fonts. `matchFont` without a loaded family gives a font that draws nothing |
| SVG | The browser draws it. `width`, `height`, a font manager and assets are ignored |
| `cropRect` of an image filter | Ignored |
| A node that cannot be drawn | Ends its frame, where the other platforms leave out that node. `<Canvas>` warns with the first error |
| Offscreen surfaces | In memory |
| `deviceIndependentFonts` | Ignored |
| Memory | Not every CanvasKit object goes when it is collected: call `dispose()` on what the app makes often |
| Content-Security-Policy | A site with its own `script-src` must allow `blob:` and `'wasm-unsafe-eval'` |
| Rust apps | None: only TSX draws on the web |

## Hooks

Here: `useClock`, `useFrameCallback`, `useData`, `useImage`, `useAnimatedImage`, `useAnimatedImageValue`, `useSVG`, `useFont`, `useFonts`, `useTypeface`, `loadVideo`, `useVideo`, `usePathValue`, `usePathInterpolation`, `useVectorInterpolation`. They give accessors, and take them where react-native-skia takes a shared value. `interpolate`, `interpolateColors`, `interpolateVector`, `interpolatePaths` and `mixColors` are functions to call in a `computed`; `Extrapolate` is Reanimated's `Extrapolation`.

Not here: `useSharedValue` and the rest of Reanimated (NSH's signals are in their place; there are no worklets, so a blocked JS thread stops the animation), `useRectBuffer` and the other buffers, `useTexture`, `useCanvasRef` (a `ref` is a function that takes the canvas), `useCanvasSize` (use `onSize`).
