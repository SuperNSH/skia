import { isPathDef, processPath, processTransformProps2 } from "../../../dom/nodes";
import { ClipOp, isMatrix, isRRect } from "../../../skia/types";
const computeClip = (Skia, clip) => {
  "worklet";

  if (clip) {
    if (isPathDef(clip)) {
      return {
        clipPath: processPath(Skia, clip)
      };
    } else if (isRRect(clip)) {
      return {
        clipRRect: clip
      };
    } else {
      return {
        clipRect: clip
      };
    }
  }
  return undefined;
};
export const saveCTM = (ctx, props) => {
  "worklet";

  const {
    canvas,
    Skia
  } = ctx;
  const {
    clip: rawClip,
    invertClip,
    matrix,
    transform,
    origin,
    layer
  } = props;
  const hasTransform = matrix !== undefined || transform !== undefined;
  const clip = computeClip(Skia, rawClip);
  const hasClip = clip !== undefined;
  const op = invertClip ? ClipOp.Difference : ClipOp.Intersect;
  // A matrix alone is concatenated as is: the recorder bakes static
  // transform props into one (Convertor.ts), and a matrix prop with no origin
  // concatenates the same way.
  const m3 = transform === undefined && origin === undefined && matrix !== undefined && isMatrix(matrix) ? matrix : processTransformProps2(Skia, {
    matrix,
    transform,
    origin
  });
  const shouldSave = hasTransform || hasClip || !!layer;
  if (shouldSave) {
    if (layer) {
      if (typeof layer === "boolean") {
        canvas.saveLayer();
      } else {
        canvas.saveLayer(layer);
      }
    } else {
      canvas.save();
    }
  }
  if (m3) {
    canvas.concat(m3);
  }
  if (clip) {
    if ("clipRect" in clip) {
      canvas.clipRect(clip.clipRect, op, true);
    } else if ("clipRRect" in clip) {
      canvas.clipRRect(clip.clipRRect, op, true);
    } else {
      canvas.clipPath(clip.clipPath, op, true);
    }
  }
};
//# sourceMappingURL=CTM.js.map