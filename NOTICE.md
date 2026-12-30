# Notices

nsh-skia is MIT (LICENSE). It ports and copies from:

## react-native-skia

https://github.com/wcandillon/react-native-skia at `f2d621a1` (v3.14.0). The scene renderer (`src/scene.rs`) is a port of its
recorder and player (`packages/skia/src/sksg/Recorder`); the API's names, component props and defaults, and several
small helpers (`tsx/types.ts`, `tsx/components.tsx`, `tsx/Skia.ts`, `tsx/errors.ts`, `tsx/animation.ts`, the `plusDarker` blender
in `src/paint.rs`) are copied or adapted from `packages/skia/src`.
`tsx/web/vendor/react-native-skia` holds 185 files of the npm package's compiled web renderer (`lib/module`), unmodified, with its `LICENSE.md`.
`examples/demo`'s Breathe demo follows its example of that name. Its licence:

> Copyright 2026-present, William Candillon
> Copyright 2021-2026, Shopify Inc.
> 
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
> 
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
> 
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## nsh-webgpu

https://github.com/SuperNSH/webgpu (MIT, by the same author). The Android canvas (`src/view/android.rs`: a `TextureView`
whose `Surface` is turned into an `ANativeWindow`) and the Windows canvas window
(`src/view/windows.rs`: the window class and its procedure) are adapted from its `src/surface/android.rs` and
`src/surface/windows.rs`; the iOS view (`src/view/ios.rs`) follows its `src/surface/ios.rs`.

## rust-skia

`vendor/skia-bindings` (0.158.2) and `vendor/skia-safe` (0.158.3) are [rust-skia](https://github.com/rust-skia/rust-skia) 0.158.0 (MIT), without their tests and
examples, with `build_support/private_symbols.rs` added, `src/persistent_cache.{h,cpp}` and `context_options.rs`'s `PersistentCache` wrapper added, `FlushInfo`'s callbacks (`src/gpu/ganesh/types.rs`, from rust-skia#1405), bindgen at 0.72, and no `wgpu` features. Their licence: `vendor/LICENSE-rust-skia`.

## Linked, not copied

- [CanvasKit](https://www.npmjs.com/package/canvaskit-wasm) 0.41.1, Skia's WebAssembly build, BSD-3-Clause. The build script downloads it from npm, and web builds of an app contain it.
- The [Skia](https://skia.org) library rust-skia builds or downloads, BSD-3-Clause, with the third-party libraries Skia carries
  (ICU, HarfBuzz, FreeType, libpng, libjpeg-turbo, libwebp, zlib, expat).
