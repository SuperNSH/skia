# Changelog

## [Unreleased]

- Publish to crates.io: `vendor/` as `nsh-skia-bindings` and `nsh-skia-safe` 0.157.0, then `nsh-skia`, from the Changelog Release and Publish workflows; CI packages them.
- NSH 0.9.0.
- The examples are `examples/demo` (eight canvases in a window) and `examples/tsx-app` (the tests).

## 0.1.0 (unreleased)

- The imperative `Skia` API and the declarative components of react-native-skia, on skia-safe 0.157.
- `<Canvas>` on macOS (Metal) and Linux (GL, in a `GtkGLArea`); drawn in memory elsewhere.
- Signals as props; `<Repeat>` for long lists; `useClock`, `useFrameCallback`, `useImage`, `useFont`, `useTypeface`.
