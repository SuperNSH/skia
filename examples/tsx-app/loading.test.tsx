import { expect, test } from "nsh/test";
import { drawAsImage, Fill, LoadSkiaWeb, Skia, SkPaint } from "nsh-skia";

test("a native app draws before and after LoadSkiaWeb", async () => {
  const red = () => Array.from(drawAsImage(Fill({ color: "red" }), { width: 1, height: 1 }).pixels()).join(",");
  expect(red()).toBe("255,0,0,255");
  await LoadSkiaWeb();
  expect(red()).toBe("255,0,0,255");
  expect(Skia.Paint() instanceof SkPaint).toBe(true);
});
