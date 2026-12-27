---
title: Imperative Drawing & Assets
summary: Draw offscreen with the Skia object, load images and fonts, and handle errors.
---

## Offscreen drawing

```tsx
import { Skia, rect } from "nsh-skia";

export function card(): Uint8Array {
  const surface = Skia.Surface.MakeOffscreen(256, 256);
  const paint = Skia.Paint();
  paint.setColor(Skia.Color("tomato"));
  surface.getCanvas().drawRRect({ rect: rect(16, 16, 224, 224), rx: 32, ry: 32 }, paint);
  return surface.makeImageSnapshot().encode();
}
```

`encode` writes PNG, JPEG or WebP.

`drawAsImage(element, size)` and `drawAsPicture(element, size)` render components without a mounted canvas.

## Images and fonts

`useImage`, `useSVG`, `useFont`, `useTypeface`, `useData` and `useAnimatedImage` return accessors that are `null` until loaded. A string source is fetched as a URI. If your app's `nsh.json` has a `capabilities` block, add the image's host under `capabilities.network.hosts`.

```tsx
import { Canvas, Image, useImage } from "nsh-skia";

export function Photo() {
  const image = useImage("https://example.com/photo.png", (error) => console.error(error.message));
  return (
    <Canvas style={{ width: 256, height: 256 }}>
      <Image image={image()} x={0} y={0} width={256} height={256} fit="cover" />
    </Canvas>
  );
}
```

## Errors

Failed decodes and compiles throw, they do not return `null`. Test them with `instanceof` or `isSkiaError`. The classes are `SkiaError`, `SkiaDecodeError`, `SkSLCompilationError`, `SkiaValidationError`, `SkiaOutOfMemoryError` and `SkiaInternalError`.

```tsx
import { isSkiaError, Skia } from "nsh-skia";

export function compile(source: string) {
  try {
    return Skia.RuntimeEffect.Make(source);
  } catch (error) {
    if (isSkiaError(error, "SkSLCompilationError")) console.error(error.message);
    return null;
  }
}
```

## GPU offscreen surfaces

`Skia.getNativeDevice()` makes a GPU context for the JS thread, on Metal for Apple platforms and Vulkan elsewhere. While it is alive, `Surface.MakeOffscreen` renders on the GPU. Without it surfaces are in memory.
