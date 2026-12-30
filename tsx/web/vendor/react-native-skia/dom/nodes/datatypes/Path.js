import { isPath } from "../../../skia/types";
export const processPath = (Skia, rawPath) => {
  "worklet";

  // An invalid SVG path string throws a SkiaDecodeError.
  return typeof rawPath === "string" ? Skia.Path.MakeFromSVGString(rawPath) : rawPath;
};

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const isPathDef = def => {
  "worklet";

  return typeof def === "string" || isPath(def);
};
//# sourceMappingURL=Path.js.map