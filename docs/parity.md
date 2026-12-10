# What is here, and what is not

Against [react-native-skia v3.14.0, `f2d621a1`](https://github.com/wcandillon/react-native-skia/tree/f2d621a1/packages/skia).

## Components

All of them, except `<Skottie>`. Differences:

| | |
|---|---|
| Shared values as props | Signals: an expression that reads one, or the accessor itself |
| `<Repeat>` | Added: `<Each>` for more than 32 rows |
| `<Group layer>` with a `<Paint>` | Read once, when the group is made |
| `blendMode` | Skia's 29, `plusDarker` and `plusLighter`. `<Blend>` and `<BlendColor>` do not take `plusDarker`: their filters take Skia's modes |
| A prop's value that cannot be drawn | The node is left out with a warning; react-native-skia keeps the last one that could |
| `<Canvas>` | `ref` (`makeImageSnapshot`, `makePicture`, `redraw`, `getSize`) and `onSize`. Not `colorSpace`, `androidWarmup`, `__destroyWebGLContextAfterRender` |

## `Skia`

Here: `Point`, `XYWHRect`, `RRectXY`, `RSXform`, `RSXformFromRadians`, `Color`, `Paint`, `Matrix`, `PictureRecorder`, `Picture`, `Path`, `PathBuilder`, `PathEffect`, `ContourMeasureIter`, `Shader`, `ColorFilter`, `MaskFilter`, `ImageFilter` (below), `RuntimeEffect`, `RuntimeShaderBuilder`, `MakeVertices`, `Data`, `Image`, `AnimatedImage`, `SVG`, `Font`, `FontMgr`, `Typeface`, `TypefaceFontProvider`, `ParagraphBuilder`, `TextBlob`, `Surface`.

Not here:

| Left out | Why |
|---|---|
| `Skottie` | rust-skia publishes no Skottie binaries for Apple's platforms; its properties need bindings skia-safe has not |
| `ShapeBlob`, `drawShapes` | react-native-skia's own; not ported |
| `Recorder`, `getNativeDevice`, `gpu` (budgets, purging, device loss, feature level), `MakeFromGPUTexture`, `MakeGPUTextureFromImage`, `makeTextureImage` | Dawn's and Graphite's. To map on nsh-webgpu by a shared device |
| `MakeFromNativeBuffer` | Not in skia-safe |
| `ImageFilter.MakeRuntimeShaderWithChildren` | skia-safe's `runtime_shader` takes one child |
| `readPixels` in color types other than `RGBA_8888` and `BGRA_8888` | Rust gives JavaScript bytes, not a `Float32Array` |
| `Surface.MakeOffscreen` on the GPU | It is in memory |

Other differences:

- Added: `SkImage.encode()` and `pixels()`, which are synchronous, and `FontMgr.matchFamilyStyleNumbers(name, weight, width, slant)`.
- Rust throws an `Error` with the name and fields of one of react-native-skia's; `instanceof SkiaError` and its subclasses, and `isSkiaError()`, go by those. The errors of its GPU are not here.
- `SkSVG` is `SkSvg`.
- Every object has `dispose()`, and goes when it is collected.

## Hooks

Here: `useClock`, `useFrameCallback`, `useData`, `useImage`, `useAnimatedImage`, `useAnimatedImageValue`, `useSVG`, `useFont`, `useFonts`, `useTypeface`, `usePathValue`, `usePathInterpolation`, `useVectorInterpolation`. They give accessors, and take them where react-native-skia takes a shared value. `interpolate`, `interpolateColors`, `interpolateVector`, `interpolatePaths` and `mixColors` are functions to call in a `computed`; `Extrapolate` is Reanimated's `Extrapolation`.

Not here: `useSharedValue` and the rest of Reanimated (NSH's signals are in their place; there are no worklets, so a blocked JS thread stops the animation), `useRectBuffer` and the other buffers, `useTexture`, `useVideo`, `useCanvasRef` (a `ref` is a function that takes the canvas), `useCanvasSize` (use `onSize`).
