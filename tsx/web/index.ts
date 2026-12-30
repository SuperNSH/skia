import { adaptSkia } from "./adapt";
import { loadCanvasKit } from "./canvaskit";
import { picture, snapshot } from "./draw";
import type { SkiaWeb } from "./load";
import { surfaceOpener } from "./surface";

export const start = async (): Promise<SkiaWeb> => {
  const canvasKit = await loadCanvasKit();
  const skia = adaptSkia(canvasKit);
  return {
    skia,
    picture: (root, size) => picture(skia, root, size),
    snapshot: (root, size, scale, rect) => snapshot(skia, root, size, scale, rect),
    openSurface: surfaceOpener(canvasKit, skia),
  };
};
