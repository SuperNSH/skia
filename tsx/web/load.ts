import { SkiaError } from "../errors";
import { type SkImage, SkNode, type SkPicture } from "../native";
import type { SkiaApi } from "../Skia";
import type { SkRect } from "../types";
import type { PageCanvas } from "./dom";
import type { WebNode } from "./node";

export interface Size {
  readonly width: number;
  readonly height: number;
}

export interface Snapshot {
  readonly image: SkImage;
  readonly error: Error | null;
}

export interface WebSurface {
  draw(root: WebNode, size: Size, scale: number): Error | null;
  dispose(): void;
}

export interface SkiaWeb {
  readonly skia: SkiaApi;
  picture(root: WebNode, size: Size): SkPicture;
  snapshot(root: WebNode, size: Size, scale: number, rect: SkRect): Snapshot;
  openSurface(canvas: PageCanvas, redraw: () => void): WebSurface;
}

export const isWeb = SkNode === undefined;

let started: SkiaWeb | null = null;
let starting: Promise<void> | null = null;

const start = async (): Promise<void> => {
  try {
    const half = await import("nsh-skia/web");
    started = await half.start();
  } catch (error) {
    starting = null;
    throw error;
  }
};

export const LoadSkiaWeb = (): Promise<void> => {
  if (!isWeb || started) return Promise.resolve();
  starting ??= start();
  return starting;
};

export const web = (): SkiaWeb => {
  if (!started) throw new SkiaError("Skia is still loading on the web: await LoadSkiaWeb() first");
  return started;
};

export const whenLoaded = (run: () => void): void => {
  if (!isWeb || started) run();
  else LoadSkiaWeb().then(run).catch((error: unknown) => console.error("nsh-skia:", error));
};
