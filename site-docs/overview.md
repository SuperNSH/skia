---
title: Overview & Installation
summary: The react-native-skia API for Native Shell TSX apps, drawn by skia-safe.
---

## What it is

`nsh-skia` gives a Native Shell app [Skia](https://skia.org) drawing with the [react-native-skia](https://github.com/wcandillon/react-native-skia) API: a `<Canvas>` with components such as `<Circle>`, `<Path>` and `<LinearGradient>`, and the imperative `Skia` object. There is no React and no reconciler. Each component makes a node kept in Rust, a signal changes one prop of one node, and Rust records the frame.

## Installation

In the app directory:

```bash
nsh add nsh-skia
```

Rust code that uses [the interop module](/skia/latest/docs/guides/rust-interop/) also adds the crate:

```bash
cargo add nsh-skia
```

You need Rust. Skia is downloaded prebuilt from rust-skia when the crate builds. On Linux the build also needs these packages, beside the ones NSH needs:

```bash
sudo apt install libgl-dev libegl-dev libgles-dev libwayland-dev libx11-dev libfontconfig1-dev libfreetype-dev
```

Linux also needs glibc 2.35 or newer.

## Quick start

```tsx
import { mount } from "nsh";
import { Canvas, Circle, Fill } from "nsh-skia";

function App() {
  return (
    <Canvas style={{ width: 256, height: 256 }}>
      <Fill color="#0f172a" />
      <Circle cx={128} cy={128} r={64} color="#38bdf8" />
    </Canvas>
  );
}

mount(App);
```

## Platform support

| Platform | Canvas | Status |
|---|---|---|
| macOS | Ganesh on Metal | Run in a window on Apple silicon |
| Linux | Ganesh on GL | Run in a window on X11 and Wayland, arm64, with a software GPU |
| iOS | Ganesh on Metal | Built in CI, not run |
| Android | Ganesh on Vulkan, or in memory without Vulkan | Built in CI, not run |
| Windows | Ganesh on Vulkan, or in memory without Vulkan | Tested in CI, not run |

## Limits

- No web support. The crate builds empty on wasm.
- `Skottie` works on Linux only, and needs the crate's `skottie` feature. Elsewhere `Skia.Skottie.Make` throws. Turn the feature on with `nsh add nsh-skia --features skottie`.
- There are no worklets. A blocked JS thread stops the animation.
- `useVideo`, `useTexture`, `useCanvasRef` and `useCanvasSize` from react-native-skia are not here. Use a `ref` function and `onSize`.
- On Windows a canvas sits above whatever NSH draws.

The full comparison is in [parity.md](https://github.com/SuperNSH/skia/blob/master/docs/parity.md).
