import { mount, signal } from "nsh";
import { expect, test } from "nsh/test";
import {
  drawAsImage,
  Image,
  isSkiaError,
  loadVideo,
  Skia,
  type SkiaDecodeError,
  type SkImage,
  SkVideo,
  useVideo,
  type VideoResult,
} from "nsh-skia";
import redBlue from "./assets/red-blue.mp4";
import rotated from "./assets/rotated.mp4";

const centerPixel = (image: SkImage): [number, number, number, number] => {
  const x = Math.floor(image.width() / 2);
  const y = Math.floor(image.height() / 2);
  const offset = (y * image.width() + x) * 4;
  const pixels = image.pixels();
  return [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]];
};

const isRed = (image: SkImage): boolean => {
  const [r, g, b, a] = centerPixel(image);
  return r > 200 && g < 40 && b < 40 && a === 255;
};

const isBlue = (image: SkImage): boolean => {
  const [r, g, b, a] = centerPixel(image);
  return r < 40 && g < 40 && b > 200 && a === 255;
};

const rejected = (promise: Promise<unknown>): Promise<unknown> =>
  promise.then(
    () => Promise.reject(new Error("it did not reject")),
    (error) => error,
  );

const waitFor = async (predicate: () => boolean, timeoutMs = 5000): Promise<void> => {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() >= deadline) throw new Error("timed out waiting for condition");
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
};

test("Skia.Video loads red-blue.mp4 and seeks between frames", async () => {
  expect(await loadVideo(null)).toBeNull();
  const video = await Skia.Video(redBlue);
  try {
    expect(video.size()).toEqual({ width: 128, height: 96 });
    expect(Math.abs(video.duration() - 2000)).toBeLessThan(150);
    expect(Math.abs(video.framerate() - 10)).toBeLessThan(1);
    expect(video.rotation()).toBe(0);
    expect(video.isPlaying()).toBe(false);

    const initial = video.nextImage();
    expect(initial).not.toBeNull();
    expect(isRed(initial!)).toBe(true);

    video.seek(1500);
    const blue = video.nextImage();
    expect(blue).not.toBeNull();
    expect(isBlue(blue!)).toBe(true);

    video.seek(0);
    const back = video.nextImage();
    expect(back).not.toBeNull();
    expect(isRed(back!)).toBe(true);

    video.setVolume(0.5);
    video.setLooping(true);
    video.play();
    expect(video.isPlaying()).toBe(true);
    video.pause();
    expect(video.isPlaying()).toBe(false);
  } finally {
    video.dispose();
  }
});

test("Skia.Video reads rotation metadata from rotated.mp4", async () => {
  const video = await Skia.Video(rotated);
  try {
    expect(video.size()).toEqual({ width: 128, height: 96 });
    expect(video.rotation()).toBe(90);
    expect(Math.abs(video.duration() - 1000)).toBeLessThan(150);
    expect(video.nextImage()).not.toBeNull();
  } finally {
    video.dispose();
  }
});

test("Skia.Video and SkVideo.fromUri report decode and validation errors", async () => {
  const decodeError = await rejected(Skia.Video(new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7])));
  expect(isSkiaError(decodeError, "SkiaDecodeError")).toBe(true);
  expect((decodeError as SkiaDecodeError).format).toBe("video");

  const validationError = await rejected(SkVideo.fromUri(""));
  expect(isSkiaError(validationError, "SkiaValidationError")).toBe(true);
});

test("useVideo exposes metadata, renders frames, and handles seek", async () => {
  const paused = signal(true);
  const seek = signal<number | null>(null);
  let video!: VideoResult;
  const dispose = mount(() => {
    video = useVideo(redBlue, { paused, seek, looping: true });
    return null;
  });
  try {
    await waitFor(() => video.currentFrame() !== null);
    expect(video.size()).toEqual({ width: 128, height: 96 });
    expect(video.rotation()).toBe(0);
    expect(video.isPlaying()).toBe(false);

    const redRendered = drawAsImage(
      <Image image={video.currentFrame()} x={0} y={0} width={128} height={96} />,
      { width: 128, height: 96 },
    );
    expect(isRed(redRendered)).toBe(true);

    seek.set(1500);
    await waitFor(() => seek() === null);

    const blueFrame = video.currentFrame();
    expect(blueFrame).not.toBeNull();
    expect(isBlue(blueFrame!)).toBe(true);

    const blueRendered = drawAsImage(
      <Image image={blueFrame} x={0} y={0} width={128} height={96} />,
      { width: 128, height: 96 },
    );
    expect(isBlue(blueRendered)).toBe(true);
  } finally {
    dispose();
  }
});

test("useVideo calls onError for invalid bytes", async () => {
  const errors: Error[] = [];
  const dispose = mount(() => {
    useVideo(new Uint8Array([1, 2, 3, 4]), {
      onError: (error) => {
        errors.push(error);
      },
    });
    return null;
  });
  try {
    await waitFor(() => errors.length > 0);
    const error = errors[0];
    expect(isSkiaError(error, "SkiaDecodeError")).toBe(true);
    expect((error as SkiaDecodeError).format).toBe("video");
  } finally {
    dispose();
  }
});
