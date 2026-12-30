import { SkiaError } from "../errors";
import type { SkSurface } from "../native";
import type { SkiaApi } from "../Skia";
import { type Context2d, type PageCanvas, realm } from "./dom";
import { paint, pixels } from "./draw";
import type { WebSurface } from "./load";
import { type CanvasKit, getSharedWebGLContext, type SharedWebGLContext } from "./renderer";

const webGL = (canvasKit: CanvasKit): SharedWebGLContext | null => {
  try {
    return getSharedWebGLContext(canvasKit);
  } catch {
    return null;
  }
};

const resize = (canvas: PageCanvas, width: number, height: number): void => {
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
};

const copyPixels = (surface: SkSurface, context: Context2d, width: number, height: number): void => {
  const { buffer, byteOffset, byteLength } = surface.pixels();
  const bytes = new Uint8ClampedArray(buffer, byteOffset, byteLength);
  context.putImageData(new realm.ImageData(bytes, width, height), 0, 0);
};

export const surfaceOpener = (canvasKit: CanvasKit, skia: SkiaApi) => {
  let shared: SharedWebGLContext | null | undefined;
  const gpuContext = () => {
    if (shared === undefined) shared = webGL(canvasKit);
    return shared;
  };

  return (canvas: PageCanvas, redraw: () => void): WebSurface => {
    const context = canvas.getContext("2d");
    if (!context) throw new SkiaError("Could not create a 2D context", "SkiaSurfaceUnavailableError");
    const unsubscribe = gpuContext()?.onRestored(redraw);

    return {
      draw(root, size, scale) {
        const gpu = gpuContext();
        const isContextLost = gpu !== null && gpu.getGrContext() === null;
        if (isContextLost) return null;
        const width = pixels(size.width, scale);
        const height = pixels(size.height, scale);
        resize(canvas, width, height);
        if (gpu) gpu.gl.drawingBufferColorSpace = "srgb";
        const screen = gpu?.acquireScreen(width, height) ?? null;
        const surface = screen ?? skia.Surface.Make(width, height);
        const target = surface.getCanvas();
        target.clear("transparent");
        target.save();
        target.scale(scale, scale);
        const error = paint(skia, root, target);
        target.restore();
        if (gpu && screen) {
          screen.flush();
          context.globalCompositeOperation = "copy";
          gpu.present(context, width, height);
        } else {
          copyPixels(surface, context, width, height);
          surface.dispose();
        }
        return error;
      },
      dispose() {
        unsubscribe?.();
        canvas.width = 0;
        canvas.height = 0;
        canvas.remove();
      },
    };
  };
};
