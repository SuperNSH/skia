# Upstream work to retire

What `nsh-skia` carries because upstream has not released it yet, and what to delete once it has. Check each item when its project tags a release.

## rust-skia

`vendor/skia-bindings` and `vendor/skia-safe` (published as `nsh-skia-bindings` 0.158.0 and `nsh-skia-safe` 0.158.1) exist for two changes:

| PR | State | What it brings | Here until then |
|---|---|---|---|
| [rust-skia#1405](https://github.com/rust-skia/rust-skia/pull/1405) | open | `FlushInfo`'s finished and submitted procs | `vendor/skia-safe/src/gpu/ganesh/types.rs`; `SkSurface::flush_async` (`src/canvas.rs`) uses them |
| [rust-skia#1406](https://github.com/rust-skia/rust-skia/pull/1406) | open | An opt-in feature that renames Skia's HarfBuzz and libwebp symbols in the Linux archives | `vendor/skia-bindings/build_support/private_symbols.rs` |

When a rust-skia release has both:

1. Depend on `skia-safe` from crates.io at that release in `Cargo.toml`, with #1406's feature on Linux. Check the release's binary assets for each feature set first (AGENTS.md).
2. Delete `vendor/` and the `VENDORED` list in `scripts/publish-crates.sh`.
3. Update `docs/architecture.md` ("Engine"), `NOTICE.md` ("rust-skia") and AGENTS.md, which describe the vendored crates.
4. Run the Linux demo in a window: the symbol clash only shows when text is first measured, and headless tests do not link GTK.

## NSH

| PR | State | What it brings | Here until then |
|---|---|---|---|
| [longbridge/nsh#5772](https://github.com/longbridge/nsh/pull/5772) | merged, not in a release | Linux frame ticking resumes when a window maps or unmaps | `useClock` (`tsx/hooks.ts`) asks for a frame again every 250 ms until one comes; `docs/architecture.md` "Linux" |
| [longbridge/nsh#5775](https://github.com/longbridge/nsh/pull/5775) | merged, not in a release | wgpu and naga 30 | NSH 0.9.0 is on wgpu 29 and `nsh-skia` on wgpu 30, so an app links both and cannot hand NSH's device to `interop::GpuContext` |

When an NSH release has them, move every `nsh-*` pin to it together (docs/architecture.md "Pins"), then drop the retry in `useClock` and check that a Linux canvas still animates when it mounts before its window shows.
