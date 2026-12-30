# nsh-skia

[Skia](https://skia.org) for Native Shell (NSH) apps: [react-native-skia](https://github.com/wcandillon/react-native-skia)'s API on [skia-safe](https://github.com/rust-skia/rust-skia).

The same names: `<Canvas>` and its components (`<Circle>`, `<Path>`, `<LinearGradient>`, `<Blur>`, `<Mask>`, ...), and the imperative `Skia` object (`Skia.Path`, `Skia.Paint()`, `Skia.RuntimeEffect`, ...). NSH is not React, so there is no reconciler: each component makes a node kept in Rust when it runs, a signal changes one prop of one node, and Rust records the frame.

## Status

**0.1.1, on crates.io. macOS and Linux.** It needs NSH 0.11.1.

| Platform | Canvas | Checked |
|---|---|---|
| macOS | Ganesh on Metal, on a thread of its own | Headless tests; the demo in a window on Apple silicon |
| Linux | Ganesh on GL, in a `GtkGLArea` | Headless tests; the demo in a window on X11 and on Wayland (weston), arm64, with a software GPU (llvmpipe) |
| iOS | Ganesh on Metal, in a `UIView` backed by a `CAMetalLayer`, on a thread of its own | Checked for the device and the simulator in CI; packaged for the simulator; not run |
| Android | Ganesh on Vulkan, in a `TextureView`, on a thread of its own; in memory when there is no Vulkan | Checked and packaged in CI; not run |
| Windows | Ganesh on Vulkan, in a child window, on a thread of its own; in memory when there is no Vulkan | Clippy and tests in CI; packaged; not run |
| Web | react-native-skia's own renderer on CanvasKit 0.41.1: WebGL, or in memory without it | A CI job is written (`scripts/check-web.sh`); not run yet |

The same 48 scenes are drawn by nsh-skia and by react-native-skia itself (on CanvasKit, in Node) and compared: the 46 its web build can draw differ by at most 2 of 255 in any channel of any pixel (`docs/evidence/parity`).

Not covered: text in that comparison (system fonts differ), a real Linux GPU, x86-64 Linux in a window, resizing under load, leaks over long runs. What of react-native-skia's API is left out is in [docs/parity.md](docs/parity.md).

## Demo

`examples/demo` draws eight canvases in one window. Every push to `master` packages it for macOS, Linux, Windows, the iOS simulator and Android, and replaces the `latest` release:

| Platform | Download |
|---|---|
| macOS, Apple silicon | [skia-demo-macos-arm64.zip](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-macos-arm64.zip) |
| macOS, Intel | [skia-demo-macos-x86_64.zip](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-macos-x86_64.zip) |
| Linux, x86-64 | [skia-demo-linux-x86_64.tar.gz](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-linux-x86_64.tar.gz) |
| Linux, arm64 | [skia-demo-linux-arm64.tar.gz](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-linux-arm64.tar.gz) |
| Windows, x86-64 | [skia-demo-windows-x86_64.zip](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-windows-x86_64.zip) |
| Windows, arm64 | [skia-demo-windows-arm64.zip](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-windows-arm64.zip) |
| iOS simulator | [skia-demo-ios-simulator.zip](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-ios-simulator.zip) |
| Android, arm64 | [skia-demo-android.apk](https://github.com/SuperNSH/skia/releases/latest/download/skia-demo-android.apk) |

The demo is not packaged for the web. The builds are unsigned; macOS and Windows warn before opening them, and the iOS build runs only in the simulator.

## Install

Rust, and NSH 0.11.1. Then, in the app's directory:

```sh
nsh add github:SuperNSH/skia
# or, from a clone
nsh add --path ../skia
```

Skia comes prebuilt from rust-skia's releases (18 MB on macOS, 26 MB on Linux) when the crate is built (`vendor/` holds its two crates, for one change: see docs/architecture.md; they are published as `nsh-skia-bindings` and `nsh-skia-safe`); it adds about 17 to 20 MB to an app. On Linux the build needs `libgl-dev libegl-dev libgles-dev libwayland-dev libx11-dev libfontconfig1-dev libfreetype-dev` beside NSH's own packages, `gstreamer1.0-plugins-good gstreamer1.0-libav` for video decoding, and glibc 2.35 or newer.

## Use

```tsx
import { computed, mount } from "nsh";
import { BlurMask, Canvas, Circle, Fill, Group, LinearGradient, useClock, vec } from "nsh-skia";

function App() {
  const clock = useClock();
  const r = computed(() => 60 + 20 * Math.sin(clock() / 500));
  return (
    <Canvas style={{ width: 256, height: 256 }}>
      <Fill>
        <LinearGradient start={vec(0, 0)} end={vec(256, 256)} colors={["#0ea5e9", "#a855f7"]} />
      </Fill>
      <Circle cx={128} cy={128} r={r()} color="white">
        <BlurMask blur={8} style="solid" />
      </Circle>
    </Canvas>
  );
}

mount(App);
```

A prop follows what its expression reads (`r={r()}`), and takes an accessor too (`r={r}`). Where react-native-skia takes a Reanimated shared value, use a signal or a `computed`.

Conditions (`{on() ? <A /> : null}`, `<If>`) and `<Each>` work inside a `<Canvas>`. For more than 32 rows use `<Repeat>`, which takes the same props: NSH renders an `<Each>`'s rows past the 32nd when they come on screen, which a scene's never do.

```tsx
import { Skia, rect } from "nsh-skia";

const surface = Skia.Surface.MakeOffscreen(256, 256);
const paint = Skia.Paint();
paint.setColor(Skia.Color("tomato"));
surface.getCanvas().drawRRect({ rect: rect(16, 16, 224, 224), rx: 32, ry: 32 }, paint);
const png = surface.makeImageSnapshot().encode();
```

### On the web

`<Canvas>` and the hooks load CanvasKit by themselves. Code that calls `Skia.*` directly waits for it first; elsewhere `LoadSkiaWeb()` resolves at once:

```tsx
import { LoadSkiaWeb, Skia } from "nsh-skia";

await LoadSkiaWeb();
const paint = Skia.Paint();
```

The first build downloads CanvasKit from npm, checks its checksum and keeps it in `~/.nsh/npm-cache`. Its 8.1 MB of WebAssembly goes into web builds only. A browser gives Skia no system fonts, so load the app's own with `useFont` or `useFonts`. What differs there is in [docs/parity.md](docs/parity.md#web).

## Layout

- `src/`: the engine. `objects.rs`, `paint.rs`, `path.rs`, `canvas.rs`, `paragraph.rs`: Skia's objects as NSH classes. `scene.rs`: the declarative scene. `view/`: the canvas view of each platform.
- `tsx/`: the API apps import. `tsx/web/`: the web's renderer, with react-native-skia's in `tsx/web/vendor`.
- `tests/web`: the app and test that `scripts/check-web.sh` runs in Chrome.
- `examples/demo`: eight canvases in a window. `examples/tsx-app`: the tests. `examples/parity` with `tools/parity`: the comparison with react-native-skia.
- [docs/architecture.md](docs/architecture.md), [docs/parity.md](docs/parity.md), `docs/evidence/`.

## Checks

```sh
just gates
```

Format and Clippy, then `nsh check`, `nsh build` and `nsh test` in `examples/tsx-app` and `examples/parity`. `just compare <react-native-skia checkout>` runs the comparison.

## Licence

MIT. [NOTICE.md](NOTICE.md) lists what is ported from react-native-skia (MIT) and what is linked.
