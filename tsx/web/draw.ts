import type { SkCanvas, SkPicture } from "../native";
import type { SkiaApi } from "../Skia";
import { ClipOp, type SkRect } from "../types";
import type { Size, Snapshot } from "./load";
import type { WebNode } from "./node";
import { createDrawingContext, disposeRecording, Recorder, replay, visit } from "./renderer";

export const pixels = (points: number, scale: number): number => Math.max(1, Math.round(points * scale));

export const paint = (skia: SkiaApi, root: WebNode, canvas: SkCanvas): Error | null => {
  const recorder = new Recorder(skia);
  const recording = recorder.getRecording();
  const context = createDrawingContext(skia, recording.paintPool, canvas);
  const saves = canvas.getSaveCount();
  try {
    visit(recorder, [root]);
    replay(context, recording.commands);
    return null;
  } catch (thrown) {
    return thrown instanceof Error ? thrown : new Error(String(thrown));
  } finally {
    canvas.restoreToCount(saves);
    context.dispose();
    disposeRecording(recording);
  }
};

export const picture = (skia: SkiaApi, root: WebNode, size: Size): SkPicture => {
  const recorder = skia.PictureRecorder();
  const error = paint(skia, root, recorder.beginRecording({ x: 0, y: 0, ...size }));
  const drawn = recorder.finishRecordingAsPicture();
  recorder.dispose();
  if (!error) return drawn;
  drawn.dispose();
  throw error;
};

export const snapshot = (skia: SkiaApi, root: WebNode, size: Size, scale: number, rect: SkRect): Snapshot => {
  const surface = skia.Surface.Make(pixels(rect.width, scale), pixels(rect.height, scale));
  const canvas = surface.getCanvas();
  canvas.scale(scale, scale);
  canvas.translate(-rect.x, -rect.y);
  canvas.clipRect({ x: 0, y: 0, ...size }, ClipOp.Intersect, false);
  const error = paint(skia, root, canvas);
  const image = surface.makeImageSnapshot();
  surface.dispose();
  return { image, error };
};
