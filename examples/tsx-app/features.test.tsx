import { signal } from "nsh";
import { expect, test } from "nsh/test";
import {
  AlphaType, ColorType, Rect, rect, rrect, Skia, type SkCanvas, type SkImage, useColorBuffer, usePictureAsTexture, usePointBuffer,
  useRectBuffer, useRSXformBuffer, useTexture, createPicture,
} from "nsh-skia";

const RED = "255,0,0,255";
const BLUE = "0,0,255,255";
const CLEAR = "0,0,0,0";
const pixel = (image: SkImage, x: number, y: number) => {
  const i = (y * image.width() + x) * 4;
  return Array.from(image.pixels().slice(i, i + 4)).join(",");
};

test("float pixels come as a Float32Array", async () => {
  const surface = Skia.Surface.Make(2, 1);
  surface.getCanvas().clear("red");
  const info = { width: 1, height: 1, colorType: ColorType.RGBA_F32, alphaType: AlphaType.Premul };
  const fromCanvas: any = await surface.getCanvas().readPixels(0, 0, info);
  const fromImage: any = await surface.makeImageSnapshot().readPixels(0, 0, info);
  for (const pixels of [fromCanvas, fromImage]) {
    expect(pixels instanceof Float32Array).toBe(true);
    expect(Array.from(pixels).join()).toBe("1,0,0,1");
  }
});

test("a shape blob draws its shapes and changes them", () => {
  const blob = Skia.ShapeBlob();
  const first = blob.addRect(rect(0, 0, 2, 2), Skia.Color("red"));
  blob.addRRect(rrect(rect(4, 4, 4, 4), 1, 1), Skia.Color("red"));
  blob.addCircle(2, 6, 2, Skia.Color("red"));
  expect(blob.count).toBe(3);
  const draw = () => {
    const surface = Skia.Surface.Make(8, 8);
    surface.getCanvas().drawShapes(blob);
    return surface.makeImageSnapshot();
  };
  expect(pixel(draw(), 1, 1)).toBe(RED);
  expect(pixel(draw(), 6, 6)).toBe(RED);
  blob.setPosition(first, 6, 0);
  blob.setColor(first, Skia.Color("blue"));
  expect(pixel(draw(), 1, 1)).toBe(CLEAR);
  expect(pixel(draw(), 7, 1)).toBe(BLUE);
  expect(() => blob.setPosition(3, 0, 0)).toThrow("no shape 3");
});

test("the buffer hooks follow what their modifiers read", () => {
  const x = signal(1);
  const rects = useRectBuffer(2, (r, i) => {
    r.x = x() + i;
    r.width = 2;
  });
  const points = usePointBuffer(1, (p) => (p.x = x()));
  const transforms = useRSXformBuffer(1, (t) => (t.tx = x()));
  const colors = useColorBuffer(1, (c) => (c[0] = x() / 10));
  expect(rects().map((r) => r.x).join()).toBe("1,2");
  const before = rects();
  x.set(5);
  expect(rects() === before).toBe(false);
  expect(rects().map((r) => r.x).join()).toBe("5,6");
  expect(points()[0].x).toBe(5);
  expect(transforms()[0].tx).toBe(5);
  expect(colors()[0][0]).toBe(0.5);
});

test("an element and a picture become textures", async () => {
  const r = signal(2);
  const texture = useTexture(<Rect x={0} y={0} width={r()} height={8} color="red" />, { width: 8, height: 8 });
  expect(pixel(texture()!, 1, 1)).toBe(RED);
  expect(pixel(texture()!, 6, 1)).toBe(CLEAR);
  r.set(8);
  await new Promise((done) => setTimeout(done, 20));
  expect(pixel(texture()!, 6, 1)).toBe(RED);
  const paint = Skia.Paint();
  paint.setColor(Skia.Color("blue"));
  const picture = createPicture((canvas) => canvas.drawRect(rect(0, 0, 4, 4), paint));
  const shown = usePictureAsTexture(picture, { width: 4, height: 4 });
  expect(pixel(shown()!, 1, 1)).toBe(BLUE);
});

test("image draws and layers take no paint", () => {
  const source = Skia.Surface.Make(4, 4);
  source.getCanvas().clear("red");
  const image = source.makeImageSnapshot();
  const all = rect(0, 0, 4, 4);
  const draws: ((canvas: SkCanvas) => void)[] = [
    (canvas) => canvas.drawImage(image, 0, 0),
    (canvas) => canvas.drawImageOptions(image, 0, 0, 0, 0),
    (canvas) => canvas.drawImageCubic(image, 0, 0, 0, 0),
    (canvas) => canvas.drawImageRectOptions(image, all, all, 0, 0),
    (canvas) => canvas.drawImageRectCubic(image, all, all, 0, 0),
    (canvas) => canvas.drawImageNine(image, rect(1, 1, 2, 2), all, 0),
    (canvas) => {
      canvas.saveLayer();
      canvas.drawImage(image, 0, 0);
      canvas.restore();
    },
  ];
  for (const draw of draws) {
    const surface = Skia.Surface.Make(4, 4);
    draw(surface.getCanvas());
    expect(pixel(surface.makeImageSnapshot(), 1, 1)).toBe(RED);
  }
});
