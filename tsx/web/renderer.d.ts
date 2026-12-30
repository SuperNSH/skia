import type { SkCanvas, SkPaint, SkSurface } from "../native";
import type { SkiaApi } from "../Skia";
import type { Context2d } from "./dom";
import type { WebNode } from "./node";

export type CanvasKit = object;
type Commands = readonly object[];

interface Recording {
  readonly commands: Commands;
  readonly paintPool: SkPaint[];
}
export declare class Recorder {
  constructor(skia: SkiaApi);
  getRecording(): Recording;
}
interface DrawingContext {
  dispose(): void;
}
export declare function visit(recorder: Recorder, root: readonly WebNode[]): void;
export declare function createDrawingContext(skia: SkiaApi, paintPool: SkPaint[], canvas: SkCanvas): DrawingContext;
export declare function replay(context: DrawingContext, commands: Commands): void;
export declare function disposeRecording(recording: Recording): void;

export interface SharedWebGLContext {
  readonly gl: { drawingBufferColorSpace: string };
  getGrContext(): object | null;
  acquireScreen(width: number, height: number): SkSurface | null;
  present(context: Context2d, width: number, height: number): void;
  onRestored(listener: () => void): () => void;
}
export declare function getSharedWebGLContext(canvasKit: CanvasKit): SharedWebGLContext | null;

export type Method = (this: any, ...args: any[]) => any;
export type Methods = Record<string, Method>;
interface Wrapper {
  readonly prototype: any;
}
export type VendoredSkia = Record<string, any>;
export declare function JsiSkApi(canvasKit: CanvasKit): VendoredSkia;
export declare const JsiSkCanvas: Wrapper;
export declare const JsiSkData: Wrapper;
export declare const JsiSkFont: Wrapper;
export declare const JsiSkFontMgr: Wrapper;
export declare const JsiSkImage: Wrapper;
export declare const JsiSkMatrix: Wrapper;
export declare const JsiSkottieAnimation: Wrapper;
export declare const JsiSkPaint: Wrapper;
export declare const JsiSkParagraphBuilder: Wrapper;
export declare const JsiSkPathBuilder: Wrapper;
export declare const JsiSkPicture: Wrapper;
export declare const JsiSkRuntimeEffect: Wrapper;
export declare const JsiSkShapeBlob: Wrapper;
export declare const JsiSkSurface: Wrapper;
export declare const JsiSkTypeface: new (canvasKit: CanvasKit, ref: object) => any;
export declare const JsiSkTypefaceFontProvider: Wrapper;
