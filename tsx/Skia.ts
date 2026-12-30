import {
  SkAnimatedImage,
  SkCanvas,
  SkColorFilter,
  SkContourMeasureIter,
  SkData,
  SkFont,
  SkFontMgr,
  SkImage,
  SkImageFilter,
  SkMaskFilter,
  SkMatrix,
  SkNativeDevice,
  SkPaint,
  SkParagraphBuilder,
  SkPath,
  SkPathBuilder,
  SkPathEffect,
  SkPicture,
  SkPictureRecorder,
  SkRuntimeEffect,
  SkRuntimeShaderBuilder,
  SkShader,
  SkShapeBlob,
  SkSkottie,
  SkSurface,
  SkSvg,
  SkTextBlob,
  SkTypeface,
  SkTypefaceFontProvider,
  SkVertices,
  SkVideo,
} from "./native";
import { parseColor } from "./color";
import { SkiaError, SkiaValidationError } from "./errors";
import type {
  Color,
  FontSlant,
  FontStyle,
  ImageInfo,
  InputRRect,
  PathOp,
  SkColor,
  SkParagraphStyle,
  SkPoint,
  SkRect,
  SkRRect,
  SkRSXform,
  ShapeBlobOptions,
  StrokeOpts,
  VertexMode,
} from "./types";
import { ColorType } from "./types";
import { isWeb, web } from "./web/load";

type Pixels = { readPixels: (...args: unknown[]) => Promise<Uint8Array> };
// why: Rust can give JavaScript bytes only, and react-native-skia gives float pixels as a Float32Array.
for (const { prototype } of (isWeb ? [] : [SkImage, SkCanvas]) as unknown as { prototype: Pixels }[]) {
  const read = prototype.readPixels;
  prototype.readPixels = function (this: Pixels, ...args: unknown[]) {
    const pixels = read.apply(this, args);
    if ((args[2] as ImageInfo | undefined)?.colorType !== ColorType.RGBA_F32) return pixels;
    return pixels.then((b) => new Float32Array(b.buffer, b.byteOffset, b.byteLength / 4) as unknown as Uint8Array);
  };
}

const colorPaint = () => (paint ??= new SkPaint());
let paint: SkPaint | undefined;

const decoded = (base64: string): string => {
  try {
    return atob(base64);
  } catch {
    throw new SkiaValidationError("fromBase64: invalid base64 string");
  }
};

type Fonts = SkFontMgr | SkTypefaceFontProvider;
type Assets = Readonly<Record<string, SkData | null>>;

const isFileSource = (source: string): boolean =>
  source.startsWith("file://") || source.startsWith("/") || /^[A-Za-z]:[\\/]/.test(source);

export const bytesFromBase64 = (base64: string): Uint8Array => {
  const text = decoded(base64);
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out;
};

export const fetchBytes = async (uri: string): Promise<Uint8Array> => {
  const response = await fetch(uri).catch((e: unknown) => {
    throw new TypeError(`fromURI: could not load ${uri}: ${e instanceof Error ? e.message : String(e)}`);
  });
  if (response.status === 404 || response.status === 410) {
    throw new SkiaError(`fromURI: no resource at ${uri}`, "NotFoundError");
  }
  if (!response.ok) throw new TypeError(`fromURI: could not load ${uri}: ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
};

export const toColor = (color: Color): SkColor => {
  const parsed = parseColor(color);
  if (parsed) return parsed;
  if (isWeb) throw new SkiaValidationError(`not a color: ${String(color)}`);
  const p = colorPaint();
  p.setColor(color);
  return new Float32Array(p.getColor());
};

const plain = {
  Point: (x: number, y: number): SkPoint => ({ x, y }),
  XYWHRect: (x: number, y: number, width: number, height: number): SkRect => ({ x, y, width, height }),
  RRectXY: (rect: SkRect, rx: number, ry: number): SkRRect => ({ rect, rx, ry }),
  RSXform: (scos: number, ssin: number, tx: number, ty: number): SkRSXform => ({ scos, ssin, tx, ty }),
  RSXformFromRadians: (scale: number, radians: number, tx: number, ty: number, px: number, py: number): SkRSXform => {
    const ssin = Math.sin(radians) * scale;
    const scos = Math.cos(radians) * scale;
    return { scos, ssin, tx: tx - scos * px + ssin * py, ty: ty - ssin * px - scos * py };
  },
  Color: toColor,
};

const nativeSkia = () => ({
  ...plain,
  Paint: () => new SkPaint(),
  Matrix: (matrix?: readonly number[]) => new SkMatrix(matrix),
  PictureRecorder: () => new SkPictureRecorder(),
  ContourMeasureIter: (path: SkPath, forceClosed: boolean, resScale: number) =>
    new SkContourMeasureIter(path, forceClosed, resScale),
  RuntimeShaderBuilder: (effect: SkRuntimeEffect) => new SkRuntimeShaderBuilder(effect),
  MakeVertices: (
    mode: VertexMode,
    positions: readonly SkPoint[] | Float32Array,
    textures?: readonly SkPoint[] | Float32Array | null,
    colors?: readonly Color[] | null,
    indices?: readonly number[] | null,
  ) => SkVertices.make(mode, positions, textures, colors, indices),
  Font: (typeface?: SkTypeface | null, size?: number) => new SkFont(typeface, size),
  ShapeBlob: (_options?: ShapeBlobOptions) => new SkShapeBlob(),
  Path: {
    Make: () => SkPath.make(),
    MakeFromSVGString: (svg: string) => SkPath.fromSvg(svg),
    MakeFromOp: (one: SkPath, two: SkPath, op: PathOp) => SkPath.fromOp(one, two, op),
    MakeFromCmds: (cmds: readonly (readonly number[])[]) => SkPath.fromCmds(cmds),
    MakeFromText: (text: string, x: number, y: number, font: SkFont) => SkPath.fromText(text, x, y, font),
    Rect: (rect: SkRect, isCCW?: boolean) => SkPath.rect(rect, isCCW),
    Oval: (rect: SkRect, isCCW?: boolean, startIndex?: number) => SkPath.oval(rect, isCCW, startIndex),
    Circle: (x: number, y: number, r: number) => SkPath.circle(x, y, r),
    RRect: (rrect: InputRRect, isCCW?: boolean) => SkPath.rRect(rrect, isCCW),
    Line: (p1: SkPoint, p2: SkPoint) => SkPath.line(p1, p2),
    Polygon: (points: readonly SkPoint[], close: boolean) => SkPath.polygon(points, close),
    Stroke: (path: SkPath, opts: StrokeOpts = {}) =>
      SkPath.stroke(path, opts.width, opts.miter_limit, opts.precision, opts.join, opts.cap),
    Trim: (path: SkPath, start: number, end: number, isComplement: boolean) =>
      SkPath.trim(path, start, end, isComplement),
    Simplify: (path: SkPath) => SkPath.simplify(path),
    Dash: (path: SkPath, on: number, off: number, phase: number) => SkPath.dash(path, on, off, phase),
    AsWinding: (path: SkPath) => SkPath.asWinding(path),
    Interpolate: (start: SkPath, end: SkPath, weight: number) => SkPath.interpolateBetween(start, end, weight),
  },
  PathBuilder: {
    Make: () => new SkPathBuilder(),
    MakeFromPath: (path: SkPath) => new SkPathBuilder(path),
  },
  PathEffect: {
    MakeCorner: SkPathEffect.makeCorner,
    MakeDash: SkPathEffect.makeDash,
    MakeDiscrete: SkPathEffect.makeDiscrete,
    MakeCompose: SkPathEffect.makeCompose,
    MakeSum: SkPathEffect.makeSum,
    MakeLine2D: SkPathEffect.makeLine2d,
    MakePath1D: SkPathEffect.makePath1d,
    MakePath2D: SkPathEffect.makePath2d,
  },
  Shader: {
    MakeColor: SkShader.makeColor,
    MakeLinearGradient: SkShader.makeLinearGradient,
    MakeRadialGradient: SkShader.makeRadialGradient,
    MakeSweepGradient: SkShader.makeSweepGradient,
    MakeTwoPointConicalGradient: SkShader.makeTwoPointConicalGradient,
    MakeTurbulence: SkShader.makeTurbulence,
    MakeFractalNoise: SkShader.makeFractalNoise,
    MakeBlend: SkShader.makeBlend,
  },
  ColorFilter: {
    MakeMatrix: SkColorFilter.makeMatrix,
    MakeBlend: SkColorFilter.makeBlend,
    MakeCompose: SkColorFilter.makeCompose,
    MakeLerp: SkColorFilter.makeLerp,
    MakeLinearToSRGBGamma: SkColorFilter.makeLinearToSrgbGamma,
    MakeSRGBToLinearGamma: SkColorFilter.makeSrgbToLinearGamma,
    MakeLuma: SkColorFilter.makeLuma,
  },
  MaskFilter: { MakeBlur: SkMaskFilter.makeBlur },
  ImageFilter: {
    MakeOffset: SkImageFilter.makeOffset,
    MakeDisplacementMap: SkImageFilter.makeDisplacementMap,
    MakeShader: SkImageFilter.makeShader,
    MakeBlur: SkImageFilter.makeBlur,
    MakeColorFilter: SkImageFilter.makeColorFilter,
    MakeCompose: SkImageFilter.makeCompose,
    MakeDropShadow: SkImageFilter.makeDropShadow,
    MakeDropShadowOnly: SkImageFilter.makeDropShadowOnly,
    MakeErode: SkImageFilter.makeErode,
    MakeDilate: SkImageFilter.makeDilate,
    MakeBlend: SkImageFilter.makeBlend,
    MakeEmpty: SkImageFilter.makeEmpty,
    MakeCrop: SkImageFilter.makeCrop,
    MakeArithmetic: SkImageFilter.makeArithmetic,
    MakeRuntimeShader: SkImageFilter.makeRuntimeShader,
    MakeImage: SkImageFilter.makeImage,
    MakeMagnifier: SkImageFilter.makeMagnifier,
    MakeMatrixConvolution: SkImageFilter.makeMatrixConvolution,
    MakeMatrixTransform: SkImageFilter.makeMatrixTransform,
    MakeMerge: SkImageFilter.makeMerge,
    MakePicture: SkImageFilter.makePicture,
    MakeTile: SkImageFilter.makeTile,
    MakeDistantLitDiffuse: SkImageFilter.makeDistantLitDiffuse,
    MakePointLitDiffuse: SkImageFilter.makePointLitDiffuse,
    MakeSpotLitDiffuse: SkImageFilter.makeSpotLitDiffuse,
    MakeDistantLitSpecular: SkImageFilter.makeDistantLitSpecular,
    MakePointLitSpecular: SkImageFilter.makePointLitSpecular,
    MakeSpotLitSpecular: SkImageFilter.makeSpotLitSpecular,
  },
  RuntimeEffect: {
    Make: (sksl: string) => SkRuntimeEffect.make(sksl),
  },
  Data: {
    fromBytes: (bytes: Uint8Array | ArrayBuffer) => SkData.fromBytes(bytes),
    fromBase64: (base64: string) => SkData.fromBytes(bytesFromBase64(base64)),
    fromURI: async (uri: string) => SkData.fromBytes(await fetchBytes(uri)),
  },
  Image: {
    MakeFromEncoded: (data: SkData) => SkImage.fromEncoded(data),
    MakeFromEncodedAsync: (data: SkData) => SkImage.fromEncodedAsync(data),
    MakeRaster: (info: ImageInfo, data: SkData, bytesPerRow: number) =>
      SkImage.fromPixels(
        info.width,
        info.height,
        info.colorType === ColorType.BGRA_8888,
        info.alphaType,
        data,
        bytesPerRow,
      ),
  },
  AnimatedImage: {
    MakeFromEncoded: (data: SkData) => SkAnimatedImage.fromEncoded(data),
    MakeFromEncodedAsync: (data: SkData) => SkAnimatedImage.fromEncodedAsync(data),
  },
  SVG: {
    MakeFromString: (svg: string, fontMgr?: Fonts | null, assets?: Assets) => SkSvg.fromText(svg, fontMgr, assets),
    MakeFromData: (data: SkData, fontMgr?: Fonts | null, assets?: Assets) => SkSvg.fromData(data, fontMgr, assets),
  },
  Typeface: { MakeFromData: (data: SkData) => SkTypeface.fromData(data) },
  FontMgr: { System: () => SkFontMgr.system() },
  TypefaceFontProvider: { Make: () => SkTypefaceFontProvider.make() },
  ParagraphBuilder: {
    Make: (style: SkParagraphStyle = {}, provider?: SkTypefaceFontProvider) => new SkParagraphBuilder(style, provider),
  },
  TextBlob: {
    MakeFromText: (text: string, font: SkFont) => SkTextBlob.fromText(text, font),
    MakeFromGlyphs: (glyphs: readonly number[], font: SkFont) => SkTextBlob.fromGlyphs(glyphs, font),
    MakeFromRSXform: (text: string, transforms: readonly SkRSXform[], font: SkFont) =>
      SkTextBlob.fromRsXform(text, transforms, font),
    MakeFromRSXformGlyphs: (glyphs: readonly number[], transforms: readonly SkRSXform[], font: SkFont) =>
      SkTextBlob.fromRsXformGlyphs(glyphs, transforms, font),
  },
  Picture: {
    Make: (data: SkData | Uint8Array | ArrayBuffer) =>
      data instanceof SkData ? SkPicture.fromData(data) : SkPicture.fromBytes(data),
    MakeEmpty: () => SkPicture.makeEmpty(),
  },
  Surface: {
    Make: (width: number, height: number) => SkSurface.make(width, height),
    MakeRaster: (width: number, height: number) => SkSurface.make(width, height),
    MakeOffscreen: (width: number, height: number) => SkSurface.makeOffscreen(width, height),
  },
  Skottie: {
    Make: (json: string, assets?: Assets) => SkSkottie.make(json, assets),
  },
  Video: async (source: string | SkData | Uint8Array | ArrayBuffer): Promise<SkVideo> => {
    if (typeof source === "string") {
      return isFileSource(source)
        ? SkVideo.fromUri(source)
        : SkVideo.fromData(SkData.fromBytes(await fetchBytes(source)));
    }
    return SkVideo.fromData(source instanceof SkData ? source : SkData.fromBytes(source));
  },
  getNativeDevice: () => SkNativeDevice.get(),
});

export type SkiaApi = ReturnType<typeof nativeSkia>;

const webSkia = (): SkiaApi =>
  new Proxy(plain as SkiaApi, {
    get: (target, name) => Reflect.get(name in target ? target : web().skia, name),
  });

export const Skia: SkiaApi = isWeb ? webSkia() : nativeSkia();

export const isData = (value: unknown): value is SkData =>
  isWeb ? (value as { __typename__?: unknown } | null | undefined)?.__typename__ === "Data" : value instanceof SkData;

const slants = { normal: 0, italic: 1, oblique: 2 };

const systemTypeface = (weight: number, width: number, slant: number): SkTypeface | null =>
  isWeb ? null : SkTypeface.system(weight, width, slant);

export const matchFont = (
  style: {
    fontFamily?: string;
    fontSize?: number;
    fontStyle?: "normal" | "italic" | "oblique" | FontSlant;
    fontWeight?: string | number;
  } = {},
  fontMgr: Fonts = Skia.FontMgr.System(),
): SkFont => {
  const { fontStyle = "normal", fontWeight = "normal" } = style;
  const slant = typeof fontStyle === "number" ? fontStyle : slants[fontStyle];
  const weight = fontWeight === "bold" ? 700 : Number(fontWeight) || 400;
  const face = style.fontFamily
    ? fontMgr.matchFamilyStyle(style.fontFamily, { weight, width: 5, slant })
    : systemTypeface(weight, 5, slant);
  return Skia.Font(face, style.fontSize ?? 14);
};

export const listFontFamilies = (fontMgr: Fonts = Skia.FontMgr.System()): string[] => [
  ...new Set(Array.from({ length: fontMgr.countFamilies() }, (_, i) => fontMgr.getFamilyName(i))),
];

export const matchTypeface = (family: string, style: FontStyle = {}): SkTypeface | null =>
  Skia.FontMgr.System().matchFamilyStyleNumbers(family, style.weight, style.width, style.slant);

export const createPicture = (draw: (canvas: ReturnType<SkPictureRecorder["beginRecording"]>) => void, bounds?: SkRect) => {
  const recorder = Skia.PictureRecorder();
  draw(recorder.beginRecording(bounds));
  return recorder.finishRecordingAsPicture();
};

export const Sksl = (strings: TemplateStringsArray, ...values: (string | number)[]): SkRuntimeEffect =>
  Skia.RuntimeEffect.Make(strings.reduce((out, s, i) => out + s + (i < values.length ? String(values[i]) : ""), ""));
