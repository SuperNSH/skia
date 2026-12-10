import { type Accessor, cleanup, computed, effect, resource, signal, untracked } from "nsh";
import {
  type SkAnimatedImage,
  SkData,
  SkFont,
  type SkImage,
  type SkPath,
  type SkPathBuilder,
  type SkSvg,
  type SkTypeface,
  SkTypefaceFontProvider,
} from "nsh-skia/native";
import { type ExtrapolationType, interpolatePaths, interpolateVector } from "./animation";
import { Skia } from "./Skia";
import type { Vector } from "./types";

export function useClock(): Accessor<number> {
  const clock = signal(0);
  let start: number | null = null;
  let frame = 0;
  let retry = 0;
  const tick = (time: number) => {
    start ??= time;
    clock.set(time - start);
    frame = requestAnimationFrame(tick);
  };
  const ask = () => {
    if (start !== null) return;
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(tick);
    retry = setTimeout(ask, 250);
  };
  ask();
  cleanup(() => {
    cancelAnimationFrame(frame);
    clearTimeout(retry);
  });
  return clock;
}

export function useFrameCallback(callback: (info: { timeSinceFirstFrame: number }) => void): void {
  const clock = useClock();
  effect(() => {
    const timeSinceFirstFrame = clock();
    untracked(() => callback({ timeSinceFirstFrame }));
  });
}

export type DataSource = Uint8Array | ArrayBuffer | SkData | string | null | undefined;

export async function loadData(source: Exclude<DataSource, null | undefined>): Promise<SkData> {
  if (source instanceof SkData) return source;
  if (typeof source === "string") return Skia.Data.fromURI(source);
  return SkData.fromBytes(source);
}

type Source = DataSource | (() => DataSource);
type OnError = (error: Error) => void;

const report = (thrown: unknown, onError?: OnError): void => {
  const error = thrown instanceof Error ? thrown : new Error(String(thrown));
  if (onError) onError(error);
  else console.error(`nsh-skia: ${error.message}`);
};

const load = <T>(source: Source, make: (data: SkData) => T | Promise<T>, onError?: OnError): Accessor<T | null> => {
  const from = typeof source === "function" ? source : () => source;
  const loaded = resource(from, async (s) => {
    try {
      return await make(await loadData(s as Exclude<DataSource, null | undefined>));
    } catch (e) {
      report(e, onError);
      return null;
    }
  });
  return () => loaded() ?? null;
};

export const loadImage = async (source: DataSource): Promise<SkImage | null> =>
  source === null || source === undefined ? null : Skia.Image.MakeFromEncodedAsync(await loadData(source));

export const loadAnimatedImage = async (source: DataSource): Promise<SkAnimatedImage | null> =>
  source === null || source === undefined ? null : Skia.AnimatedImage.MakeFromEncodedAsync(await loadData(source));

export const useData = (source: Source, onError?: OnError) => load<SkData>(source, (data) => data, onError);

export const useImage = (source: Source, onError?: OnError) =>
  load<SkImage>(source, Skia.Image.MakeFromEncodedAsync, onError);

export const useAnimatedImage = (source: Source, onError?: OnError) =>
  load<SkAnimatedImage>(source, Skia.AnimatedImage.MakeFromEncodedAsync, onError);

export const useSVG = (source: Source, onError?: OnError) =>
  load<SkSvg>(source, (data) => Skia.SVG.MakeFromData(data), onError);

export const useTypeface = (source: Source, onError?: OnError) =>
  load<SkTypeface>(source, Skia.Typeface.MakeFromData, onError);

export const useFont = (source: Source, size = 14, onError?: OnError) =>
  load<SkFont>(source, (data) => new SkFont(Skia.Typeface.MakeFromData(data), size), onError);

export function useFonts(
  sources: Readonly<Record<string, readonly Exclude<DataSource, null | undefined>[]>>,
  onError?: (error: Error, familyName: string) => void,
): Accessor<SkTypefaceFontProvider | null> {
  const loaded = resource(
    () => sources,
    async (families) => {
      const provider = SkTypefaceFontProvider.make();
      const register = async (familyName: string, source: Exclude<DataSource, null | undefined>) => {
        try {
          const typeface = Skia.Typeface.MakeFromData(await loadData(source));
          return () => provider.registerFont(typeface, familyName);
        } catch (e) {
          return () => report(e, onError && ((error) => onError(error, familyName)));
        }
      };
      const each = Object.entries(families).flatMap(([name, list]) => list.map((source) => register(name, source)));
      for (const done of await Promise.all(each)) done();
      return provider;
    },
  );
  return () => loaded() ?? null;
}

const DEFAULT_FRAME_DURATION = 60;

export function useAnimatedImageValue(source: Source, paused: () => boolean = () => false): Accessor<SkImage | null> {
  const animated = useAnimatedImage(source);
  const frame = signal<SkImage | null>(null);
  let shown: SkAnimatedImage | null = null;
  let since = 0;
  useFrameCallback(({ timeSinceFirstFrame: now }) => {
    const image = animated();
    if (image !== shown) {
      shown = image;
      since = now;
      frame.set(image ? image.getCurrentFrame() : null);
    }
    if (!image || paused()) return;
    const duration = image.currentFrameDuration();
    if (duration < 0 || now - since < (duration || DEFAULT_FRAME_DURATION)) return;
    since = now;
    image.decodeNextFrame();
    frame.set(image.getCurrentFrame());
  });
  return frame;
}

export const usePathValue = (
  build: (builder: SkPathBuilder) => void,
  init?: SkPath,
  transform?: (path: SkPath) => SkPath,
): Accessor<SkPath> =>
  computed(() => {
    const builder = Skia.PathBuilder.Make();
    if (init) builder.addPath(init);
    build(builder);
    const path = builder.build();
    return transform ? transform(path) : path;
  });

export function usePathInterpolation(
  value: () => number,
  input: readonly number[],
  outputRange: readonly SkPath[],
  options?: ExtrapolationType,
): Accessor<SkPath> {
  if (!outputRange.slice(1).every((path) => outputRange[0].isInterpolatable(path))) {
    throw new Error("Not all paths in the output range are interpolable.");
  }
  return computed(() => interpolatePaths(value(), input, outputRange, options));
}

export const useVectorInterpolation = (
  value: () => number,
  input: readonly number[],
  outputRange: readonly Vector[],
  options?: ExtrapolationType,
): Accessor<Vector> => computed(() => interpolateVector(value(), input, outputRange, options));
