# Architecture

## A frame

1. A component inside a `<Canvas>` runs once, and makes a `SceneNode` (`tsx/scene.ts`): a `SkNode` kept in Rust, with its props converted once (`src/value.rs`). It returns the node where NSH expects an element, so only a `<Canvas>` can show it.
2. A prop whose JSX is an expression is a getter on `props`, as NSH compiles it. `bind` follows it with an effect that sets that one prop. Children that are functions (conditions, `<If>`, `<Each>`) are kept as computeds, so each makes its nodes once.
3. A change climbs to the canvas's root, which asks for one frame per turn (`queueMicrotask`).
4. `SkNode.present` walks the tree in Rust (`src/scene.rs`) into an `SkPicture`, and hands it to the platform's view by the canvas's id.
5. The view draws the last picture: on macOS, iOS, Android and Windows on the thread `nsh-skia` (`src/view/queue.rs` keeps the canvases to draw), on Linux on GTK's thread in the `GLArea`'s `render`.

A moving canvas costs one FFI call per changed prop and one `present`. Nothing is compared or walked in JS.

## Drawing

`scene.rs` is a port of react-native-skia's `Visitor`, `Player` and `DrawingContext`, as one recursive walk: each node's paint is its parent's copied and written to; `<Paint>` children are drawn with after it; opacity multiplies down; shaders, filters and effects are stacks composed from the last to the first. Two places are stricter than the reference: a shader with children, and `<Blend>`, take the shaders of their own children only (the reference takes them from the bottom of, or all of, a stack shared with their siblings).

What a node cannot draw (a missing prop, a program's missing uniform) is left out, and its siblings draw. `<Canvas>` warns once per message; `drawAsPicture` throws.

## Engine

`skia-safe` 0.158 (Skia m158), with feature sets rust-skia publishes binaries for (`Cargo.toml`): any other set builds Skia from source. Linux takes the full set because `GLArea` needs GL, and the smaller set with SVG, text and WebP has only Vulkan.

`vendor/skia-bindings` and `vendor/skia-safe` are 0.158.0 with three changes, published as `nsh-skia-bindings` 0.158.1 and `nsh-skia-safe` 0.158.2 (still downloading rust-skia 0.158.0 prebuilt binaries). `skia-safe` sets `FlushInfo`'s finished and submitted procs, so `Surface.flushAsync` resolves when the GPU is done (rust-skia#1405). `skia-bindings` (rust-skia#1406): rust-skia's Linux archives hold Skia's own HarfBuzz and libwebp under their public names. NSH's Linux text code calls HarfBuzz itself (`hb_ot_metrics_get_position`), so with Skia's `textlayout` linked those calls went to Skia's copy with a font of the system's HarfBuzz, and the app crashed when it first measured text. `vendor/skia-bindings/build_support/private_symbols.rs` renames them in the archives on Linux. `vendor/skia-bindings/src/persistent_cache.{h,cpp}` subclasses `GrContextOptions::PersistentCache` (compiled against Skia `m158.4`'s `include/` headers, unpacked into `OUT_DIR` on prebuilt builds with `-std=c++20` and `-fno-rtti` on non-MSVC targets, or `/std:c++20` and `/GR` on MSVC), and `skia-safe`'s `context_options` module wraps it in `PersistentCache` / `PersistentCacheHandle` with `catch_unwind` across the C++ boundary. `src/shader_cache.rs` persists entries to the platform cache directory (namespaced by Skia version, backend, device identity, and pointer width, capped at 32 MiB total / 8 MiB per entry, CRC32-checked, written atomically via temp file + rename) for Metal, Vulkan (`interop`, `linux_dmabuf`), and Linux GL (`src/view/linux.rs`), and calls `store_vk_pipeline_cache_data_with_max_size` when Vulkan reports new pipeline cache data in `linux_dmabuf`. `src/view/vulkan.rs` still calls `Vk::context()` without a persistent cache. An app can hold one copy of `skia-bindings` only (`links = "skia"`), so it cannot also depend on rust-skia from crates.io. rust-skia's `wgpu` features are left out for that reason: they take `skia-wgpu`, which depends on it.

nsh-webgpu's views are not used. Its Linux canvas reads every frame back through the CPU, and Skia's own GL draws straight into a `GLArea`. wgpu 30 is a dependency of its own instead (`src/interop.rs`): `GpuContext` makes Skia's context on wgpu's Metal or Vulkan device and queue (`as_hal`), `borrow_wgpu_texture` wraps a wgpu texture as an `SkImage`, and `export_image_to_wgpu_texture` draws an image into a new wgpu texture, all without a copy through memory. On Vulkan, wgpu does not say what layout a texture is in: a borrowed one must be in `SHADER_READ_ONLY_OPTIMAL` (last used as a `TEXTURE_BINDING`), and an exported one is handed back in `COLOR_ATTACHMENT_OPTIMAL`.

## GPU objects

`Skia.getNativeDevice()` makes a Ganesh context for the JS thread, on Metal on Apple's platforms and on a Vulkan device of its own elsewhere. The context then lives as long as the thread, since GPU surfaces and images may outlive the device object; dropping the last device object frees its caches. While a device object is alive, `Surface.MakeOffscreen` makes a render target and `makeTextureImage` uploads. Each view draws on its own thread with its own context, which cannot read another context's textures, so a GPU image is read back to memory when a view's scene, a snapshot, `readPixels` or `encode` takes it. `drawOn` a GPU surface of the same context draws it as it is.

## Platforms

- **macOS**: a `CAMetalLayer` tagged sRGB, not opaque. A canvas whose window is covered is not drawn: `nextDrawable` waits up to a second there. It is drawn again when the window shows.
- **iOS**: a `UIView` whose layer is a `CAMetalLayer`, set up as on macOS (`src/view/apple.rs`), at the trait collection's display scale. It takes no touches: the `View` around it does. It stops drawing while the app is in the background, where Metal work is not allowed.
- **Android**: a `TextureView`, so the canvas composes with the views around it and keeps its alpha. Its `SurfaceTexture` is followed by a `SurfaceTextureListener` and an `OnLayoutChangeListener` (Java proxies, `nsh::proxy`), so an idle canvas costs no frame callbacks, and its window becomes a Vulkan swapchain (`src/view/vulkan.rs`). Two frames can be in flight: each waits on its slot's fence, Skia waits on the acquired image's semaphore and signals one per swapchain image, which the present waits on.
- **Windows**: a child window that nsh moves and clips with the view, with a Vulkan swapchain as on Android. The swapchain is let go when the child window is hidden or empty, or when its top-level window is minimized, checked on the child's `WM_SIZE`, `WM_SHOWWINDOW` and `WM_WINDOWPOSCHANGED`. Win32 need not send the child any of these when only the top-level window is minimized; then the swapchain is kept until the child's next such message. It sits above whatever nsh draws, and its transparent pixels are black when the driver offers only opaque composition.
- **Android and Windows without Vulkan**: `SkiaHost.hasGpuView()` tries a Vulkan device with the swapchain extensions once, without a Skia context. When that fails, the canvas is drawn in memory as below.
- **Linux**: Skia's GL objects are released when the area is unrealized. `requestAnimationFrame` asked for before the window shows may never come (NSH nightly `2964346`), so `useClock` asks again until it does.
- **In memory**: `SkiaImage` draws the last picture at the screen's scale.
- **Web**: see below. The Rust half is empty on wasm: the vendored skia-bindings 0.158 supports `wasm32-unknown-emscripten` only. rust-skia 0.159 adds an experimental `wasm32-unknown-unknown` target without prebuilt binaries, not used here.

## Web

The web draws with CanvasKit, through react-native-skia 3.14.0's compiled web renderer, copied unmodified into `tsx/web/vendor/react-native-skia`. `scripts/check-web-vendor.sh` compares it with the npm package.

- **CanvasKit**: `build.rs` has nsh-native-deps download the npm package `canvaskit-wasm` (`[[package.metadata.nsh-npm-assets]]` in `Cargo.toml`), and `src/lib.rs` registers its two files as assets of the web only. `tsx/web/canvaskit.ts` runs the script from a `blob:` URL, since a browser cannot load an `asset:` URL.
- **Choosing a half**: `nsh-skia/native` has no exports on wasm, so `isWeb` (`tsx/web/load.ts`) is whether `SkNode` is missing. It is not `platform.os`, because a headless test can name any platform. `tsx/native.ts` is the only file that takes values from `nsh-skia/native`.
- **What is loaded when**: `Skia.ts`, `scene.ts` and `Canvas.tsx` hold the small static part (`tsx/web/{load,node,host}.ts`, `CanvasHost.tsx`). `import("nsh-skia/web")` brings the renderer. Native apps carry that chunk without running it.
- **The API**: `tsx/web/adapt.ts` makes the vendored `Skia` take what nsh-skia's takes (CSS colors, matrices as arrays, points as a `Float32Array`) and adds `encode()`, `pixels()` and `matchFamilyStyleNumbers`.
- **A frame**: a `WebNode` keeps the props a `SkNode` would. `tsx/web/draw.ts` records the tree with the vendored `Recorder` and replays it. `tsx/web/surface.ts` draws on the one WebGL context all canvases share and copies the frame to the canvas's own element. While that context is lost the last frame stays, and the canvas draws again when it is back. Without WebGL it draws in memory.

## Pins

What waits on upstream releases, and what to delete then: [upstream-todo.md](upstream-todo.md).

Every `nsh-*` crate is the same NSH release, and so must the CLI be: two copies of `nsh-core` do not type-check. Moving NSH moves them together (`Cargo.toml`, `examples/*/native/Cargo.toml`, AGENTS.md, CI).
