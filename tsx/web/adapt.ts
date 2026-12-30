import { SkiaError } from "../errors";
import { bytesFromBase64, fetchBytes, type SkiaApi, toColor } from "../Skia";
import {
  AlphaType,
  type Color,
  ColorType,
  FilterMode,
  FontEdging,
  FontSlant,
  type FontStyle,
  FontWeight,
  FontWidth,
  ImageFormat,
  MipmapMode,
  type SkParagraphStyle,
  type SkPoint,
  type SkRect,
  type SkTextStyle,
} from "../types";
import {
  type CanvasKit,
  JsiSkApi,
  JsiSkCanvas,
  JsiSkData,
  JsiSkFont,
  JsiSkFontMgr,
  JsiSkImage,
  JsiSkMatrix,
  JsiSkottieAnimation,
  JsiSkPaint,
  JsiSkParagraphBuilder,
  JsiSkPathBuilder,
  JsiSkPicture,
  JsiSkRuntimeEffect,
  JsiSkShapeBlob,
  JsiSkSurface,
  JsiSkTypeface,
  JsiSkTypefaceFontProvider,
  type Methods,
  type VendoredSkia,
} from "./renderer";

type Convert = (value: any) => unknown;

const DEFAULT_FONT_SIZE = 14;
const BEST_QUALITY = 100;
const UNPREMULTIPLIED = { colorType: ColorType.RGBA_8888, alphaType: AlphaType.Unpremul };

const convertArguments = (target: Methods, name: string, converts: Readonly<Record<number, Convert>>): void => {
  const original = target[name];
  target[name] = function (...args) {
    for (const [index, convert] of Object.entries(converts)) args[Number(index)] = convert(args[Number(index)]);
    return original.apply(this, args);
  };
};

const orDefault =
  <T>(fallback: T): Convert =>
  (value: T | null | undefined) =>
    value ?? fallback;
const omitNull: Convert = (value) => value ?? undefined;

const color: Convert = (value: Color) => (value instanceof Float32Array && value.length === 4 ? value : toColor(value));
const colors: Convert = (value: readonly Color[] | null | undefined) => (value ? Array.from(value, color) : value);

const points: Convert = (value: readonly SkPoint[] | Float32Array | null | undefined) =>
  value instanceof Float32Array
    ? Array.from({ length: value.length / 2 }, (_, i) => ({ x: value[i * 2], y: value[i * 2 + 1] }))
    : value;

const roundedRect: Convert = (value: object) => {
  if ("rx" in value || "topLeft" in value) return value;
  return { rect: "rect" in value ? value.rect : value, rx: 0, ry: 0 };
};

const matrix3 = (values: ArrayLike<number>): number[] => {
  const m = Array.from(values);
  return m.length === 16 ? [m[0], m[1], m[3], m[4], m[5], m[7], m[12], m[13], m[15]] : m;
};
const plainArray: Convert = (value) => (value instanceof Float32Array ? Array.from(value) : value);
const isNumbers = (value: unknown): value is readonly number[] | Float32Array =>
  Array.isArray(value) || value instanceof Float32Array;

const textStyle = (style: SkTextStyle): SkTextStyle => {
  const out: Record<string, unknown> = { ...style };
  for (const key of ["backgroundColor", "color", "decorationColor", "foregroundColor"] as const) {
    if (style[key] !== undefined) out[key] = color(style[key]);
  }
  if (style.shadows) {
    out.shadows = style.shadows.map((shadow) => ({ ...shadow, color: color(shadow.color ?? "black") }));
  }
  return out;
};

const adaptMatrices = (skia: VendoredSkia): void => {
  const makeMatrix = skia.Matrix;
  skia.Matrix = (values?: ArrayLike<number> | null) => makeMatrix(values ? matrix3(values) : undefined);
  const matrix: Convert = (value) => (isNumbers(value) ? skia.Matrix(value) : (value ?? undefined));

  convertArguments(skia.Shader, "MakeLinearGradient", { 2: colors, 5: matrix });
  convertArguments(skia.Shader, "MakeRadialGradient", { 2: colors, 5: matrix });
  convertArguments(skia.Shader, "MakeTwoPointConicalGradient", { 4: colors, 7: matrix });
  convertArguments(skia.Shader, "MakeSweepGradient", { 2: colors, 5: matrix });
  convertArguments(skia.PathEffect, "MakeLine2D", { 1: matrix });
  convertArguments(skia.PathEffect, "MakePath2D", { 0: matrix });
  convertArguments(JsiSkCanvas.prototype, "concat", { 0: plainArray });
  convertArguments(JsiSkImage.prototype, "makeShaderCubic", { 4: matrix });
  convertArguments(JsiSkImage.prototype, "makeShaderOptions", {
    2: orDefault(FilterMode.Linear),
    3: orDefault(MipmapMode.None),
    4: matrix,
  });
  convertArguments(JsiSkMatrix.prototype, "concat", { 0: plainArray });
  convertArguments(JsiSkPathBuilder.prototype, "addPath", { 1: matrix });
  convertArguments(JsiSkPathBuilder.prototype, "transform", { 0: matrix });
  convertArguments(JsiSkPicture.prototype, "makeShader", { 3: matrix });
  convertArguments(JsiSkRuntimeEffect.prototype, "makeShader", { 1: matrix });
  convertArguments(JsiSkRuntimeEffect.prototype, "makeShaderWithChildren", { 2: matrix });
};

const adaptColors = (skia: VendoredSkia): void => {
  convertArguments(skia, "MakeVertices", { 3: colors });
  convertArguments(skia.Shader, "MakeColor", { 0: color });
  convertArguments(skia.ColorFilter, "MakeBlend", { 0: color });
  convertArguments(skia.ImageFilter, "MakeDropShadow", { 4: color });
  convertArguments(skia.ImageFilter, "MakeDropShadowOnly", { 4: color });
  convertArguments(JsiSkPaint.prototype, "setColor", { 0: color });
  convertArguments(JsiSkCanvas.prototype, "clear", { 0: color });
  convertArguments(JsiSkCanvas.prototype, "drawColor", { 0: color, 1: omitNull });
  convertArguments(JsiSkCanvas.prototype, "drawPatch", { 0: points, 1: colors, 2: points });
  convertArguments(JsiSkCanvas.prototype, "drawAtlas", { 5: colors });
  convertArguments(JsiSkShapeBlob.prototype, "addRect", { 1: color });
  convertArguments(JsiSkShapeBlob.prototype, "addRRect", { 1: color });
  convertArguments(JsiSkShapeBlob.prototype, "addCircle", { 3: color });
  convertArguments(JsiSkShapeBlob.prototype, "setColor", { 1: color });
  convertArguments(JsiSkParagraphBuilder.prototype, "pushStyle", { 0: textStyle });
};

const adaptShapes = (skia: VendoredSkia): void => {
  convertArguments(skia.Path, "Polygon", { 0: points });
  convertArguments(skia.Path, "RRect", { 0: roundedRect });
  convertArguments(JsiSkPathBuilder.prototype, "addPoly", { 0: points });
  convertArguments(JsiSkPathBuilder.prototype, "addRRect", { 0: roundedRect });
  convertArguments(JsiSkCanvas.prototype, "drawPoints", { 1: points });
  convertArguments(JsiSkCanvas.prototype, "drawGlyphs", { 1: points });
  convertArguments(JsiSkCanvas.prototype, "drawRRect", { 0: roundedRect });
  convertArguments(JsiSkCanvas.prototype, "drawDRRect", { 0: roundedRect, 1: roundedRect });
  convertArguments(JsiSkCanvas.prototype, "clipRRect", { 0: roundedRect });
  convertArguments(JsiSkFont.prototype, "getGlyphIntercepts", { 1: points });
  convertArguments(skia.ImageFilter, "MakeShader", { 1: omitNull });
};

const addMethods = (skia: VendoredSkia): void => {
  JsiSkCanvas.prototype.getSaveCount = function () {
    return this.ref.getSaveCount();
  };
  const { drawSvg } = JsiSkCanvas.prototype;
  JsiSkCanvas.prototype.drawSvg = function (svg: object | null | undefined) {
    if (svg) drawSvg.call(this, svg);
  };
  JsiSkData.prototype.bytes = function () {
    return new Uint8Array(this.ref);
  };
  convertArguments(JsiSkottieAnimation.prototype, "render", {
    1: (rect?: SkRect | null) => (rect ? skia.XYWHRect(rect.x, rect.y, rect.width, rect.height) : undefined),
  });

  const { encode } = JsiSkImage.prototype;
  JsiSkImage.prototype.encode = function (...args: unknown[]) {
    const isVendoredCall = typeof args[0] === "string";
    if (isVendoredCall) return encode.apply(this, args);
    const [format, quality] = args;
    return encode.call(this, "encode", format ?? ImageFormat.PNG, quality ?? BEST_QUALITY);
  };
  const encoding = { 0: orDefault(ImageFormat.PNG), 1: orDefault(BEST_QUALITY) };
  convertArguments(JsiSkImage.prototype, "encodeToBytes", encoding);
  convertArguments(JsiSkImage.prototype, "encodeToBase64", encoding);
  JsiSkImage.prototype.pixels = function () {
    return this.readPixelsSync(0, 0, { ...UNPREMULTIPLIED, width: this.width(), height: this.height() });
  };
  JsiSkSurface.prototype.pixels = function () {
    const image = this.makeImageSnapshot();
    const pixels = image.pixels();
    image.dispose();
    return pixels;
  };

  for (const { prototype } of [JsiSkFontMgr, JsiSkTypefaceFontProvider]) {
    prototype.matchFamilyStyle = function (name: string, style?: FontStyle | null) {
      const match = this.ref.matchFamilyStyle(name, {
        weight: { value: style?.weight ?? FontWeight.Normal },
        width: { value: style?.width ?? FontWidth.Normal },
        slant: { value: style?.slant ?? FontSlant.Upright },
      });
      return match ? new JsiSkTypeface(this.CanvasKit, match) : null;
    };
    prototype.matchFamilyStyleNumbers = function (
      name: string,
      weight?: FontWeight,
      width?: FontWidth,
      slant?: FontSlant,
    ) {
      return this.matchFamilyStyle(name, { weight, width, slant });
    };
  }
};

const copyBytes = (bytes: ArrayBuffer | ArrayBufferView): Uint8Array =>
  ArrayBuffer.isView(bytes)
    ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength).slice()
    : new Uint8Array(bytes).slice();

export const adaptSkia = (canvasKit: CanvasKit): SkiaApi => {
  const skia = JsiSkApi(canvasKit);
  adaptMatrices(skia);
  adaptColors(skia);
  adaptShapes(skia);
  addMethods(skia);
  const makeSurface = (width: number, height: number) => skia.Surface.MakeRaster(width, height);
  const fromBytes = (bytes: ArrayBuffer | ArrayBufferView) => skia.Data.fromBytes(copyBytes(bytes));
  return {
    ...skia,
    Color: toColor,
    Data: {
      fromBytes,
      fromBase64: (base64: string) => fromBytes(bytesFromBase64(base64)),
      fromURI: async (uri: string) => fromBytes(await fetchBytes(uri)),
    },
    Font: (typeface?: object | null, size?: number | null) => {
      const font = skia.Font(typeface ?? undefined, size ?? DEFAULT_FONT_SIZE);
      font.setEdging(FontEdging.AntiAlias);
      font.setSubpixel(true);
      return font;
    },
    ParagraphBuilder: {
      Make: (style: SkParagraphStyle = {}, provider?: object | null) =>
        skia.ParagraphBuilder.Make(
          { ...style, textStyle: style.textStyle && textStyle(style.textStyle) },
          provider ?? skia.TypefaceFontProvider.Make(),
        ),
    },
    Surface: { Make: makeSurface, MakeRaster: makeSurface, MakeOffscreen: makeSurface },
    Video: async () => {
      throw new SkiaError("Skia.Video is not supported on the web", "NotSupportedError");
    },
  } as unknown as SkiaApi;
};
