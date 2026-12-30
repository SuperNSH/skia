import { JsiSkVertices } from "./JsiSkVertices";
import { getEnum } from "./Host";
const concat = (...arrays) => {
  let totalLength = 0;
  for (const arr of arrays) {
    totalLength += arr.length;
  }
  const result = new Float32Array(totalLength);
  let offset = 0;
  for (const arr of arrays) {
    result.set(arr, offset);
    offset += arr.length;
  }
  return result;
};
const flatten = points => points instanceof Float32Array ? points : points.flatMap(({
  x,
  y
}) => [x, y]);
export const MakeVertices = (CanvasKit, mode, positions, textureCoordinates, colors, indices, isVolatile) => new JsiSkVertices(CanvasKit, CanvasKit.MakeVertices(getEnum(CanvasKit, "VertexMode", mode), flatten(positions), flatten(textureCoordinates || []), !colors ? null : colors.reduce((a, c) => concat(a, c)), indices, isVolatile));
//# sourceMappingURL=JsiSkVerticesFactory.js.map