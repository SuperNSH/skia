import { platform } from "nsh";
import { expect, test } from "nsh/test";
import { AlphaType, ColorType, Skia, type SkImage } from "nsh-skia";

const RED = "255,0,0,255";
const pixel = (image: SkImage, x: number, y: number) => {
  const i = (y * image.width() + x) * 4;
  return Array.from(image.pixels().slice(i, i + 4)).join(",");
};

const gpuRed = () => {
  Skia.getNativeDevice();
  const surface = Skia.Surface.MakeOffscreen(4, 4);
  surface.getCanvas().clear("red");
  return surface.makeImageSnapshot();
};

test("a GPU image draws onto a CPU surface and into a picture", () => {
  const image = gpuRed();
  const surface = Skia.Surface.Make(4, 4);
  surface.getCanvas().drawImage(image, 0, 0);
  expect(pixel(surface.makeImageSnapshot(), 0, 0)).toBe(RED);
  const recorder = Skia.PictureRecorder();
  recorder.beginRecording().drawImage(image, 0, 0);
  const replayed = Skia.Surface.Make(4, 4);
  replayed.getCanvas().drawPicture(recorder.finishRecordingAsPicture());
  expect(pixel(replayed.makeImageSnapshot(), 0, 0)).toBe(RED);
});

test("canvas.readPixels reads a GPU surface", async () => {
  Skia.getNativeDevice();
  const surface = Skia.Surface.MakeOffscreen(4, 4);
  surface.getCanvas().clear("red");
  const info = { width: 1, height: 1, colorType: ColorType.RGBA_8888, alphaType: AlphaType.Premul };
  expect(Array.from(await surface.getCanvas().readPixels(0, 0, info)).join()).toBe(RED);
});

const LOTTIE = JSON.stringify({
  v: "5.7.0", fr: 30, ip: 0, op: 30, w: 4, h: 4,
  layers: [{ ty: 1, ind: 1, ip: 0, op: 30, st: 0, sc: "#ff0000", sw: 4, sh: 4, ks: {} }],
});

test("Skottie plays on Linux without a cargo feature", () => {
  if (platform.os !== "linux") return;
  const animation = Skia.Skottie.Make(LOTTIE);
  expect(animation.duration()).toBe(1);
  const surface = Skia.Surface.Make(4, 4);
  animation.seekFrame(0);
  animation.render(surface.getCanvas());
  expect(pixel(surface.makeImageSnapshot(), 1, 1)).toBe(RED);
});
