import { type Accessor, type Signal, cleanup, computed, effect, resource, signal, untracked } from "nsh";
import {
  type SkAnimatedImage,
  type SkData,
  type SkFont,
  type SkImage,
  type SkPath,
  type SkPathBuilder,
  type SkPicture,
  type SkSvg,
  type SkTypeface,
  type SkTypefaceFontProvider,
  type SkVideo,
} from "./native";
import { type ExtrapolationType, interpolatePaths, interpolateVector } from "./animation";
import type { SkSize } from "./Canvas";
import { isData, Skia } from "./Skia";
import type { SkColor, SkPoint, SkRect, SkRSXform, Vector, VideoRotation } from "./types";
import { isWeb, LoadSkiaWeb } from "./web/load";

type ClockListener = (time: number) => void;

const clockListeners = new Set<ClockListener>();
let clockFrame = 0;
let clockRetry = 0;
let clockStarted = false;

const stopClock = () => {
  cancelAnimationFrame(clockFrame);
  clearTimeout(clockRetry);
  clockFrame = 0;
  clockRetry = 0;
  clockStarted = false;
};

const tickClock = (time: number) => {
  if (clockListeners.size === 0) {
    stopClock();
    return;
  }
  if (!clockStarted) {
    clockStarted = true;
    clearTimeout(clockRetry);
    clockRetry = 0;
  }
  for (const listener of [...clockListeners]) {
    if (clockListeners.has(listener)) listener(time);
  }
  if (clockListeners.size > 0) clockFrame = requestAnimationFrame(tickClock);
  else stopClock();
};

const askClock = () => {
  if (clockStarted || clockListeners.size === 0) return;
  cancelAnimationFrame(clockFrame);
  clockFrame = requestAnimationFrame(tickClock);
  if (!clockStarted && clockListeners.size > 0) clockRetry = setTimeout(askClock, 250);
};

const subscribeClock = (listener: ClockListener): (() => void) => {
  const wasEmpty = clockListeners.size === 0;
  clockListeners.add(listener);
  if (wasEmpty) askClock();
  return () => {
    if (!clockListeners.delete(listener)) return;
    if (clockListeners.size === 0) stopClock();
  };
};

export function useClock(): Accessor<number> {
  const clock = signal(0);
  let start: number | null = null;
  const unsubscribe = subscribeClock((time) => {
    start ??= time;
    clock.set(time - start);
  });
  cleanup(unsubscribe);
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
  if (isWeb) await LoadSkiaWeb();
  if (isData(source)) return source;
  if (typeof source === "string") return Skia.Data.fromURI(source);
  return Skia.Data.fromBytes(source);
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

export const loadVideo = async (source: DataSource): Promise<SkVideo | null> => {
  if (source === null || source === undefined) return null;
  if (isWeb) await LoadSkiaWeb();
  return Skia.Video(source);
};

export type MaybeAccessor<T> = T | Accessor<T>;

export interface VideoOptions {
  paused?: MaybeAccessor<boolean>;
  looping?: MaybeAccessor<boolean>;
  volume?: MaybeAccessor<number>;
  seek?: Signal<number | null> | MaybeAccessor<number | null>;
  onError?: OnError;
}

export interface VideoResult {
  currentFrame: Accessor<SkImage | null>;
  currentTime: Accessor<number>;
  duration: Accessor<number>;
  framerate: Accessor<number>;
  size: Accessor<SkSize>;
  rotation: Accessor<VideoRotation>;
  isPlaying: Accessor<boolean>;
}

const readMaybe = <T>(value: MaybeAccessor<T> | undefined, fallback: T): T => {
  if (value === undefined) return fallback;
  return typeof value === "function" ? (value as Accessor<T>)() : value;
};

const isWritableSignal = <T>(value: unknown): value is Signal<T> =>
  typeof value === "function" && typeof (value as { set?: unknown }).set === "function";

const toRotation = (value: number): VideoRotation => (value === 90 || value === 180 || value === 270 ? value : 0);

export function useVideo(source: Source, options: VideoOptions = {}): VideoResult {
  const currentFrame = signal<SkImage | null>(null);
  const currentTime = signal(0);
  const duration = signal(0);
  const framerate = signal(0);
  const size = signal<SkSize>({ width: 0, height: 0 });
  const rotation = signal<VideoRotation>(0);
  const isPlaying = signal(false);
  const active = signal<SkVideo | null>(null);

  let disposed = false;
  let generation = 0;
  let currentVideo: SkVideo | null = null;

  const reset = () => {
    currentFrame.set(null);
    currentTime.set(0);
    duration.set(0);
    framerate.set(0);
    size.set({ width: 0, height: 0 });
    rotation.set(0);
    isPlaying.set(false);
  };

  const release = (video: SkVideo | null) => {
    if (!video) return;
    if (currentVideo === video) currentVideo = null;
    video.pause();
    video.dispose();
  };

  effect(() => {
    const src = typeof source === "function" ? source() : source;
    const myGen = ++generation;
    untracked(() => {
      const prev = currentVideo;
      active.set(null);
      reset();
      release(prev);
    });
    if (src === null || src === undefined) return;
    let cancelled = false;
    void Skia.Video(src).then(
      (video) => {
        if (disposed || cancelled || myGen !== generation) {
          video.dispose();
          return;
        }
        currentVideo = video;
        duration.set(video.duration());
        framerate.set(video.framerate());
        size.set(video.size());
        rotation.set(toRotation(video.rotation()));
        currentTime.set(video.currentTime());
        currentFrame.set(video.nextImage());
        isPlaying.set(video.isPlaying());
        active.set(video);
      },
      (e) => {
        if (disposed || cancelled || myGen !== generation) return;
        report(e, options.onError);
      },
    );
    return () => {
      cancelled = true;
    };
  });

  effect(() => {
    const video = active();
    const looping = readMaybe(options.looping, false);
    if (!video) return;
    untracked(() => video.setLooping(looping));
  });

  effect(() => {
    const video = active();
    const volume = readMaybe(options.volume, 1);
    if (!video) return;
    untracked(() => video.setVolume(volume));
  });

  effect(() => {
    const video = active();
    const seekOption = options.seek;
    const target = seekOption === undefined ? null : typeof seekOption === "function" ? seekOption() : seekOption;
    if (!video || target === null) return;
    untracked(() => {
      video.seek(target);
      const frame = video.nextImage();
      if (frame) currentFrame.set(frame);
      currentTime.set(video.currentTime());
      if (isWritableSignal<number | null>(seekOption)) seekOption.set(null);
    });
  });

  effect(() => {
    const video = active();
    const paused = readMaybe(options.paused, false);
    if (!video) return;
    if (paused) {
      untracked(() => {
        video.pause();
        isPlaying.set(false);
      });
      return;
    }
    const playing = untracked(() => {
      video.play();
      const nowPlaying = video.isPlaying();
      isPlaying.set(nowPlaying);
      return nowPlaying;
    });
    if (!playing) return;
    let unsubscribe: (() => void) | undefined;
    unsubscribe = subscribeClock(() => {
      if (disposed || currentVideo !== video) {
        unsubscribe?.();
        return;
      }
      const frame = video.nextImage();
      if (frame) currentFrame.set(frame);
      currentTime.set(video.currentTime());
      const nowPlaying = video.isPlaying();
      isPlaying.set(nowPlaying);
      if (!nowPlaying) unsubscribe?.();
    });
    return () => {
      unsubscribe?.();
      if (currentVideo === video) {
        video.pause();
        isPlaying.set(false);
      }
    };
  });

  cleanup(() => {
    disposed = true;
    generation++;
    const prev = currentVideo;
    active.set(null);
    release(prev);
  });

  return { currentFrame, currentTime, duration, framerate, size, rotation, isPlaying };
}

export const useImageAsTexture = (source: Source, onError?: OnError): Accessor<SkImage | null> => {
  const image = useImage(source, onError);
  return computed(() => image()?.makeTextureImage() ?? null);
};

export const usePictureAsTexture = (
  picture: SkPicture | null | (() => SkPicture | null),
  size: { readonly width: number; readonly height: number },
): Accessor<SkImage | null> =>
  computed(() => {
    const source = typeof picture === "function" ? picture() : picture;
    if (!source) return null;
    const surface = Skia.Surface.MakeOffscreen(size.width, size.height);
    surface.getCanvas().drawPicture(source);
    return surface.makeImageSnapshot();
  });

type WebSvg = { readonly ref: { decode(): Promise<void> } };
type Mutable<T> = { -readonly [K in keyof T]: T[K] };

const useBuffer = <T>(size: number, make: () => T, modifier: (value: T, index: number) => void): Accessor<readonly T[]> => {
  const values = Array.from({ length: size }, make);
  return computed(() => {
    values.forEach(modifier);
    return values.slice();
  });
};

export const useRectBuffer = (size: number, modifier: (rect: Mutable<SkRect>, index: number) => void) =>
  useBuffer<Mutable<SkRect>>(size, () => Skia.XYWHRect(0, 0, 0, 0), modifier);

export const useRSXformBuffer = (size: number, modifier: (transform: Mutable<SkRSXform>, index: number) => void) =>
  useBuffer<Mutable<SkRSXform>>(size, () => Skia.RSXform(1, 0, 0, 0), modifier);

export const usePointBuffer = (size: number, modifier: (point: Mutable<SkPoint>, index: number) => void) =>
  useBuffer<Mutable<SkPoint>>(size, () => Skia.Point(0, 0), modifier);

export const useColorBuffer = (size: number, modifier: (color: SkColor, index: number) => void) =>
  useBuffer(size, () => Skia.Color("black"), modifier);

export const useData = (source: Source, onError?: OnError) => load<SkData>(source, (data) => data, onError);

export const useImage = (source: Source, onError?: OnError) =>
  load<SkImage>(source, (data) => Skia.Image.MakeFromEncodedAsync(data), onError);

export const useAnimatedImage = (source: Source, onError?: OnError) =>
  load<SkAnimatedImage>(source, (data) => Skia.AnimatedImage.MakeFromEncodedAsync(data), onError);

const makeSvg = async (data: SkData): Promise<SkSvg> => {
  const svg = Skia.SVG.MakeFromData(data);
  if (isWeb) await (svg as unknown as WebSvg).ref.decode();
  return svg;
};

export const useSVG = (source: Source, onError?: OnError) =>
  load<SkSvg>(source, (data) => makeSvg(data), onError);

export const useTypeface = (source: Source, onError?: OnError) =>
  load<SkTypeface>(source, (data) => Skia.Typeface.MakeFromData(data), onError);

export const useFont = (source: Source, size = 14, onError?: OnError) =>
  load<SkFont>(source, (data) => Skia.Font(Skia.Typeface.MakeFromData(data), size), onError);

export function useFonts(
  sources: Readonly<Record<string, readonly Exclude<DataSource, null | undefined>[]>>,
  onError?: (error: Error, familyName: string) => void,
): Accessor<SkTypefaceFontProvider | null> {
  const loaded = resource(
    () => sources,
    async (families) => {
      if (isWeb) await LoadSkiaWeb();
      const provider = Skia.TypefaceFontProvider.Make();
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
  let since: number | null = null;
  effect(() => {
    const image = animated();
    if (image !== shown) {
      shown = image;
      since = null;
      untracked(() => frame.set(image ? image.getCurrentFrame() : null));
    }
    if (!image || paused() || image.currentFrameDuration() < 0) return;
    since = null;
    let unsubscribe: (() => void) | undefined;
    unsubscribe = subscribeClock((now) => {
      if (since === null) {
        since = now;
        return;
      }
      const duration = image.currentFrameDuration();
      if (duration < 0) {
        unsubscribe?.();
        return;
      }
      if (now - since < (duration || DEFAULT_FRAME_DURATION)) return;
      since = now;
      const nextDuration = image.decodeNextFrame();
      frame.set(image.getCurrentFrame());
      if (nextDuration < 0) unsubscribe?.();
    });
    return unsubscribe;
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
