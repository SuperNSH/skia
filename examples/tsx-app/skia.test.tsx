import { mount, signal, View } from "nsh";
import { expect, open, test } from "nsh/test";
import {
  AlphaType, BackdropBlur, BlendColor, BlendMode, Blur, BlurMask, BlurStyle, Box, BoxShadow, Canvas, type CanvasRef, Circle, ColorType, CornerPathEffect, createPicture, DashPathEffect, DisplacementMap, drawAsImage,
  drawAsPicture, Fill, FillType, FitBox, Group, Image, ImageFormat, ImageSVG, interpolate, interpolateColors, interpolatePaths,
  interpolateVector, isSkiaError, Line, listFontFamilies, loadAnimatedImage, loadImage, LinearGradient, Mask, matchFont, mixColors, Paint, Paragraph, Path,
  PathOp, point, Points, Rect, rect, RoundedRect, rrect, Shader, Shadow, Skia, SkiaDecodeError, SkiaError,
  SkiaValidationError, SkSLCompilationError, Sksl, type SkImage, type SkPoint, Text, TileMode, useClock, usePathValue, vec,
} from "nsh-skia";
import { SkiaHost, SkNode } from "nsh-skia/native";

const pixel = (image: SkImage, x: number, y: number) => {
  const i = (y * image.width() + x) * 4;
  return Array.from(image.pixels().slice(i, i + 4)).join(",");
};
const size = { width: 100, height: 100 };
const draw = (element: any) => drawAsImage(element, size);
const RED = "255,0,0,255";
const WHITE = "255,255,255,255";
const BLUE = "0,0,255,255";
const CLEAR = "0,0,0,0";
const bytes = (...list: number[]) => Skia.Data.fromBytes(new Uint8Array(list));
const thrown = (f: () => unknown): any => {
  try {
    f();
  } catch (e) {
    return e;
  }
  throw new Error("it did not throw");
};
const rejected = (promise: Promise<unknown>): Promise<any> =>
  promise.then(() => Promise.reject(new Error("it did not reject")), (e) => e);
const redBlue = () =>
  Skia.Image.MakeRaster({ width: 2, height: 1, colorType: ColorType.RGBA_8888, alphaType: AlphaType.Unpremul }, bytes(255, 0, 0, 255, 0, 0, 255, 255), 8);

test("a paragraph's heightMultiplier sets its line height", () => {
  const height = (style: object) => {
    const paragraph = Skia.ParagraphBuilder.Make(style).addText("one\ntwo").build();
    paragraph.layout(500);
    return paragraph.getHeight();
  };
  expect(height({ heightMultiplier: 3 }) > height({}) * 2).toBe(true);
});

test("the imperative API draws", () => {
  const surface = Skia.Surface.MakeOffscreen(100, 100)!;
  const canvas = surface.getCanvas();
  const paint = Skia.Paint();
  paint.setColor(Skia.Color("red"));
  canvas.clear("white");
  canvas.drawCircle(50, 50, 20, paint);
  const image = surface.makeImageSnapshot();
  expect(pixel(image, 50, 50)).toBe(RED);
  expect(pixel(image, 5, 5)).toBe(WHITE);
  const again = Skia.Image.MakeFromEncoded(Skia.Data.fromBytes(image.encode(ImageFormat.PNG)));
  expect(pixel(again, 50, 50)).toBe(RED);
  expect(pixel(surface.asImage(), 50, 50)).toBe(RED);
});

test("colors are react-native-skia's", () => {
  expect(Array.from(Skia.Color("#ff000080")).map((n) => Math.round(n * 255)).join()).toBe("255,0,0,128");
  expect(Array.from(Skia.Color(0xff00ff00)).join()).toBe("0,1,0,1");
  expect(Array.from(Skia.Color([0, 0, 1, 0.5])).join()).toBe("0,0,1,0.5");
  for (const name of ["cyan", "lightblue", "rebeccapurple", "rgba(1, 2, 3, 0.5)", "hsl(120, 100%, 50%)", "transparent"]) Skia.Color(name);
  expect(() => Skia.Color("no color")).toThrow();
});

test("Skia.Color reads every color as the native parser does", () => {
  const native = (color: any) => {
    const paint = Skia.Paint();
    paint.setColor(color);
    return Array.from(new Float32Array(paint.getColor())).join();
  };
  const colors: any[] = [
    "red", "Red", " RED ", "transparent", "rebeccapurple", "#f00", "#F00A", "#ff000080", "#12345678",
    "rgb(255, 0, 0)", "rgba(1, 2, 3, 0.5)", "rgb(1 2 3 / 50%)", "rgb(10%, 20%, 30%)", "rgb(100.5, 254.5, 0.5)",
    "RGB (1,2,3)", "rgb(-10, 300, 1e2)", "rgb(.5, 1., +3)", "rgba(0,0,0,150%)", "hsl(120, 100%, 50%)",
    "hsl(120deg 100% 50%)", "hsl(0.5turn, 50%, 50%)", "hsl(1rad, 30%, 70%)", "hsl(200grad, 40%, 60%)",
    "hsla(-30, 100%, 50%, 0.3)", "hsl(400, 100%, 25%)", "hsl(45, 120%, -5%)", "hsl(10 20% 30% / 40%)",
    "oklch(0.7 0.1 200)", "color-mix(in srgb, red, blue)", 0, 0xff00ff00, 0x80123456, -1, 2 ** 40, 1.5, 2 ** 64,
    [0, 0, 1, 0.5], [0.1, 0.2, 0.3], [1, 2, 3, 4], [0, 0, 0, -1], new Float32Array([0.25, 0.5, 0.75, 1]),
    new Uint32Array([1, 0, 0, 1]),
  ];
  for (let i = 0; i <= 255; i++) {
    const hex = i.toString(16).padStart(2, "0");
    colors.push(`rgb(${i}, ${255 - i}, ${i / 2})`, `hsl(${i * 1.41}, ${i / 2.55}%, ${100 - i / 2.55}%)`, `#${hex.repeat(3)}`);
  }
  for (const color of colors) expect(Array.from(Skia.Color(color)).join()).toBe(native(color));
  for (const color of ["no color", "#12", "rgb(1,2)", "hsl(abc, 1%, 1%)"]) expect(() => Skia.Color(color)).toThrow();
});

test("paths: builder, SVG, operations, measure", () => {
  const p = Skia.PathBuilder.Make().moveTo(0, 0).lineTo(10, 0).lineTo(10, 10).close().build();
  expect(p.toSVGString()).toBe("M0 0L10 0L10 10L0 0Z");
  expect(JSON.stringify(p.toCmds())).toBe(JSON.stringify([[0, 0, 0], [1, 10, 0], [1, 10, 10], [1, 0, 0], [5]]));
  const both = Skia.Path.MakeFromOp(Skia.Path.Rect(rect(0, 0, 10, 10)), Skia.Path.Rect(rect(5, 0, 10, 10)), PathOp.Intersect)!;
  expect(JSON.stringify(both.getBounds())).toBe(JSON.stringify(rect(5, 0, 5, 10)));
  const line = Skia.Path.Line(vec(0, 0), vec(100, 0));
  const measure = Skia.ContourMeasureIter(line, false, 1).next()!;
  expect(measure.length()).toBe(100);
  expect(JSON.stringify(measure.getPosTan(25))).toBe(JSON.stringify([vec(25, 0), vec(1, 0)]));
  expect(Skia.Path.Trim(line, 0.25, 0.75, false)!.getBounds().width).toBe(50);
  expect(Skia.Path.Stroke(line, { width: 10 })!.getBounds().height).toBe(10);
  const conic = Skia.PathBuilder.Make().moveTo(0, 0).conicTo(5, 5, 10, 0, 0.5).build();
  expect(JSON.stringify(conic.toCmds()[1])).toBe("[3,5,5,10,0,0.5]");
  expect(Skia.Path.MakeFromCmds(conic.toCmds())!.toSVGString()).toBe(conic.toSVGString());
  const from = Skia.Path.Circle(0, 0, 10);
  const to = Skia.Path.Circle(0, 0, 20);
  expect(Skia.Path.Interpolate(from, to, 0)!.getBounds().width).toBe(20);
  expect(Skia.Path.Interpolate(from, to, 1)!.getBounds().width).toBe(40);
  expect(from.interpolate(line, 0.5)).toBe(null);
});

test("matrices concatenate and read back", () => {
  const m = Skia.Matrix().translate(10, 20).scale(2);
  expect(m.get().join()).toBe("2,0,10,0,2,20,0,0,1");
  expect(Skia.Matrix().concat(m).postTranslate(1, 1).get().join()).toBe("2,0,11,0,2,21,0,0,1");
});

test("SkSL: shaders, uniforms by name, the compiler's errors", () => {
  const source = Sksl`uniform float2 size; uniform float4 tint; half4 main(float2 p) { return half4(tint * (p.x / size.x < 0.5 ? 1 : 0)); }`;
  const image = draw(<Fill><Shader source={source} uniforms={{ size: vec(100, 100), tint: [1, 0, 0, 1] }} /></Fill>);
  expect(pixel(image, 10, 50)).toBe(RED);
  expect(pixel(image, 90, 50)).toBe(CLEAR);
  const error = thrown(() => Skia.RuntimeEffect.Make("half4 main(float2 p) {\n  return nothing;\n}"));
  expect(error instanceof SkSLCompilationError).toBe(true);
  expect(error.message.startsWith("SkSL compilation failed:\n2: ")).toBe(true);
  expect(error.messages[0].type).toBe("error");
  expect(error.messages[0].lineNum).toBe(2);
  expect(error.messages[0].linePos).toBe(10);
  expect(() => drawAsPicture(<Fill><Shader source={source} uniforms={{ size: vec(1, 1) }} /></Fill>, size)).toThrow("tint");
});

test("shapes, strokes and groups", () => {
  const image = draw(
    <Group>
      <Fill color="white" />
      <Rect x={0} y={0} width={10} height={10} color="red" />
      <RoundedRect x={20} y={0} width={20} height={20} r={10} color="red" />
      <Line p1={vec(0, 50)} p2={vec(100, 50)} color="red" strokeWidth={4} style="stroke" />
      <Path path="M 60 0 L 80 0 L 80 20 L 60 20 Z" color="red" style="stroke" strokeWidth={4} />
      <Points points={[vec(0, 90), vec(100, 90)]} mode="lines" color="red" style="stroke" strokeWidth={4} />
      <Group transform={[{ translateX: 50 }, { translateY: 70 }, { rotate: Math.PI / 2 }]} color="red">
        <Rect x={0} y={-5} width={10} height={10} />
      </Group>
    </Group>,
  );
  expect(pixel(image, 5, 5)).toBe(RED);
  expect(pixel(image, 20, 0)).toBe(WHITE);
  expect(pixel(image, 30, 10)).toBe(RED);
  expect(pixel(image, 50, 50)).toBe(RED);
  expect(pixel(image, 70, 10)).toBe(WHITE);
  expect(pixel(image, 60, 10)).toBe(RED);
  expect(pixel(image, 30, 90)).toBe(RED);
  expect(pixel(image, 50, 75)).toBe(RED);
  expect(pixel(image, 57, 72)).toBe(WHITE);
});

test("opacity multiplies down, a color replaces a shader", () => {
  const image = draw(
    <Group opacity={0.5}>
      <Group opacity={0.5}><Rect x={0} y={0} width={50} height={100} color="red" /></Group>
      <Group>
        <LinearGradient start={vec(0, 0)} end={vec(100, 0)} colors={["blue", "blue"]} />
        <Rect x={50} y={0} width={25} height={100} />
        <Rect x={75} y={0} width={25} height={100} color="red" />
      </Group>
    </Group>,
  );
  expect(pixel(image, 10, 10).split(",")[3]).toBe("64");
  expect(pixel(image, 60, 10)).toBe("0,0,255,128");
  expect(pixel(image, 90, 10)).toBe("255,0,0,128");
});

test("zIndex orders siblings", () => {
  const image = draw(
    <Group>
      <Group zIndex={1}><Fill color="red" /></Group>
      <Fill color="blue" />
    </Group>,
  );
  expect(pixel(image, 50, 50)).toBe(RED);
});

test("clips: rectangles, rounded rectangles, paths, inverted", () => {
  const of = (clip: any, invertClip = false) => draw(<Group clip={clip} invertClip={invertClip}><Fill color="red" /></Group>);
  expect(pixel(of(rect(0, 0, 50, 50)), 60, 60)).toBe(CLEAR);
  expect(pixel(of(rect(0, 0, 50, 50)), 25, 25)).toBe(RED);
  expect(pixel(of(rrect(rect(0, 0, 100, 100), 50, 50)), 2, 2)).toBe(CLEAR);
  expect(pixel(of("M 0 0 L 100 0 L 0 100 Z"), 90, 90)).toBe(CLEAR);
  expect(pixel(of(rect(0, 0, 50, 50), true), 25, 25)).toBe(CLEAR);
});

test("masks, layers, paints and backdrops", () => {
  const masked = draw(
    <Mask mask={<Circle cx={50} cy={50} r={20} color="black" />}><Fill color="red" /></Mask>,
  );
  expect(pixel(masked, 50, 50)).toBe(RED);
  expect(pixel(masked, 5, 5)).toBe(CLEAR);
  const luma = draw(
    <Mask mode="luminance" mask={<Group><Fill color="black" /><Rect x={0} y={0} width={50} height={100} color="white" /></Group>}>
      <Fill color="red" />
    </Mask>,
  );
  expect(pixel(luma, 25, 50)).toBe(RED);
  expect(pixel(luma, 75, 50)).toBe(CLEAR);
  const layer = draw(<Group layer={<Paint><BlendColor color="red" mode="srcIn" /></Paint>}><Fill color="blue" /></Group>);
  expect(pixel(layer, 50, 50)).toBe(RED);
  const twice = draw(
    <Circle cx={50} cy={50} r={30} color="red"><Paint color="blue" style="stroke" strokeWidth={10} /></Circle>,
  );
  expect(pixel(twice, 50, 50)).toBe(RED);
  expect(pixel(twice, 80, 50)).toBe("0,0,255,255");
  const backdrop = draw(
    <Group>
      <Fill color="white" />
      <Rect x={0} y={0} width={50} height={100} color="black" />
      <BackdropBlur blur={10} clip={rect(0, 0, 100, 50)} />
    </Group>,
  );
  const gray = Number(pixel(backdrop, 50, 25).split(",")[0]);
  expect(gray > 60 && gray < 200).toBe(true);
  expect(pixel(backdrop, 30, 75)).toBe("0,0,0,255");
  expect(pixel(backdrop, 70, 75)).toBe(WHITE);
});

test("filters and effects", () => {
  const blurred = draw(<Rect x={25} y={25} width={50} height={50} color="red"><Blur blur={5} /></Rect>);
  const edge = Number(pixel(blurred, 25, 50).split(",")[3]);
  expect(edge > 80 && edge < 180).toBe(true);
  const mask = draw(<Rect x={25} y={25} width={50} height={50} color="red"><BlurMask blur={5} style="solid" /></Rect>);
  expect(pixel(mask, 26, 50)).toBe(RED);
  expect(Number(pixel(mask, 20, 50).split(",")[3]) > 0).toBe(true);
  const shadow = draw(<Rect x={0} y={0} width={50} height={50} color="red"><Shadow dx={40} dy={40} blur={0} color="blue" /></Rect>);
  expect(pixel(shadow, 80, 80)).toBe("0,0,255,255");
  expect(pixel(shadow, 25, 25)).toBe(RED);
  const inner = draw(<Rect x={0} y={0} width={100} height={100} color="white"><Shadow inner dx={20} dy={0} blur={1} color="red" /></Rect>);
  expect(pixel(inner, 5, 50)).toBe(RED);
  expect(pixel(inner, 60, 50)).toBe(WHITE);
  const dashed = draw(<Line p1={vec(0, 50)} p2={vec(100, 50)} color="red" style="stroke" strokeWidth={10}><DashPathEffect intervals={[20, 20]} /></Line>);
  expect(pixel(dashed, 10, 50)).toBe(RED);
  expect(pixel(dashed, 30, 50)).toBe(CLEAR);
  const box = draw(
    <Box box={rrect(rect(25, 25, 50, 50), 5, 5)} color="white"><BoxShadow dx={20} dy={20} blur={0.1} color="red" /></Box>,
  );
  expect(pixel(box, 85, 85)).toBe(RED);
  expect(pixel(box, 50, 50)).toBe(WHITE);
});

test("images: pixels, fits, SVG documents, pictures", () => {
  const data = Skia.Data.fromBytes(new Uint8Array([255, 0, 0, 255, 0, 0, 255, 255]));
  const info = { width: 2, height: 1, colorType: ColorType.RGBA_8888, alphaType: AlphaType.Unpremul };
  const image = Skia.Image.MakeRaster(info, data, 8)!;
  const contained = draw(<Image image={image} x={0} y={0} width={100} height={100} sampling={{ filter: 0 }} />);
  expect(pixel(contained, 25, 50)).toBe(RED);
  expect(pixel(contained, 75, 50)).toBe("0,0,255,255");
  expect(pixel(contained, 25, 10)).toBe(CLEAR);
  const covered = draw(<Image image={image} fit="cover" x={0} y={0} width={100} height={100} sampling={{ filter: 0 }} />);
  expect(pixel(covered, 25, 10)).toBe(RED);
  const svg = Skia.SVG.MakeFromString(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>`)!;
  expect(pixel(draw(<ImageSVG svg={svg} x={50} y={50} width={50} height={50} />), 95, 95)).toBe(RED);
  const picture = createPicture((c) => { const p = Skia.Paint(); p.setColor("red"); c.drawRect(rect(0, 0, 100, 100), p); });
  const surface = Skia.Surface.MakeOffscreen(10, 10)!;
  surface.getCanvas().drawPicture(picture);
  expect(pixel(surface.makeImageSnapshot(), 5, 5)).toBe(RED);
  const boxed = draw(<FitBox src={rect(0, 0, 10, 10)} dst={rect(0, 0, 100, 100)}><Rect x={5} y={5} width={5} height={5} color="red" /></FitBox>);
  expect(pixel(boxed, 75, 75)).toBe(RED);
  expect(pixel(boxed, 25, 25)).toBe(CLEAR);
});

test("text and paragraphs draw with the system's fonts", () => {
  const ink = (image: SkImage) => image.pixels().filter((_, i) => i % 4 === 3).reduce((n, a) => n + (a > 0 ? 1 : 0), 0);
  const font = matchFont({ fontSize: 30, fontWeight: "bold" });
  expect(font.getTextWidth("Skia") > 20).toBe(true);
  expect(ink(draw(<Text x={5} y={50} text="Skia" font={font} color="black" />)) > 100).toBe(true);
  expect(ink(draw(<Text x={5} y={50} text="Skia" font={null} color="black" />))).toBe(0);
  const paragraph = Skia.ParagraphBuilder.Make({ maxLines: 2, ellipsis: "…" })
    .pushStyle({ fontSize: 20, color: "red" })
    .addText("one two three four five six seven")
    .pop()
    .build();
  expect(ink(draw(<Paragraph paragraph={paragraph} x={0} y={0} width={90} />)) > 100).toBe(true);
  expect(paragraph.getLineMetrics().length).toBe(2);
  expect(paragraph.getLongestLine() <= 90).toBe(true);
});

test("factories throw Skia's errors", async () => {
  const bad = bytes(1, 2, 3);
  const decodes: [() => unknown, string][] = [
    [() => Skia.Image.MakeFromEncoded(bad), "image"],
    [() => Skia.AnimatedImage.MakeFromEncoded(bad), "animated-image"],
    [() => Skia.SVG.MakeFromString("not an svg"), "svg"],
    [() => Skia.SVG.MakeFromData(bad), "svg"],
    [() => Skia.Typeface.MakeFromData(bad), "typeface"],
    [() => Skia.Picture.Make(bad), "picture"],
    [() => Skia.Path.MakeFromSVGString("not a path"), "path"],
  ];
  for (const [make, format] of decodes) {
    const error = thrown(make);
    expect(error instanceof Error && error instanceof SkiaError && error instanceof SkiaDecodeError).toBe(true);
    expect(error instanceof SkiaValidationError).toBe(false);
    expect(error.format).toBe(format);
  }
  for (const make of [
    () => Skia.Surface.MakeOffscreen(0, 10),
    () => Skia.Image.MakeRaster({ width: 2, height: 2, colorType: ColorType.RGBA_8888, alphaType: AlphaType.Opaque }, bad, 8),
    () => Skia.PathEffect.MakeDash([1, 2, 3]),
    () => Skia.PathEffect.MakeLine2D(1, [0, 0, 0, 0, 0, 0, 0, 0, 0]),
    () => Skia.Surface.MakeOffscreen(10, 10).makeImageSnapshot(rect(20, 20, 5, 5)),
    () => Skia.Data.fromBase64("*"),
  ]) {
    expect(thrown(make) instanceof SkiaValidationError).toBe(true);
  }
  const cmds = thrown(() => Skia.Path.MakeFromCmds([[0, 1]]));
  expect(cmds instanceof TypeError).toBe(true);
  expect(cmds.message).toBe("MakeFromCmds: command 0 (move) needs 2 numbers, got 1");
  expect(isSkiaError(await rejected(Skia.Image.MakeFromEncodedAsync(bad)), "SkiaDecodeError")).toBe(true);
  expect(await rejected(redBlue().encodeToBytes(99)) instanceof SkiaValidationError).toBe(true);
  const own = new SkiaDecodeError("no", "svg");
  expect(own instanceof SkiaError && own instanceof SkiaDecodeError && own.name).toBe("SkiaDecodeError");
  expect(new Error("no") instanceof SkiaError).toBe(false);
});

test("images load, encode and read back in promises", async () => {
  const image = redBlue();
  const encoded = await image.encodeToBytes(ImageFormat.PNG);
  expect(pixel((await loadImage(encoded))!, 1, 0)).toBe(BLUE);
  expect(await loadImage(null)).toBe(null);
  const text = await image.encodeToBase64();
  expect(pixel(Skia.Image.MakeFromEncoded(Skia.Data.fromBase64(text)), 0, 0)).toBe(RED);
  expect(pixel(await image.makeRasterImage(), 0, 0)).toBe(RED);
  expect(Array.from(await image.readPixels()).join()).toBe(`${RED},${BLUE}`);
  const info = (colorType: number, width = 1) => ({ width, height: 1, colorType, alphaType: AlphaType.Premul });
  expect(Array.from(await image.readPixels(0, 0, info(ColorType.BGRA_8888))).join()).toBe(BLUE);
  expect(Array.from(await image.readPixels(1, 0, info(ColorType.RGBA_8888, 2))).join()).toBe(`${BLUE},${CLEAR}`);
  expect(Array.from(await image.readPixels(9, 9, info(ColorType.RGBA_8888))).join()).toBe(CLEAR);
  expect(await rejected(image.readPixels(0, 0, info(0))) instanceof SkiaValidationError).toBe(true);
  const surface = Skia.Surface.MakeOffscreen(10, 10);
  surface.getCanvas().clear("red");
  const pixels = surface.getCanvas().readPixels(2, 2, info(ColorType.RGBA_8888));
  surface.getCanvas().clear("blue");
  expect(Array.from(await pixels).join()).toBe(RED);
  const recording = Skia.PictureRecorder().beginRecording();
  expect(await rejected(Promise.resolve().then(() => recording.readPixels(0, 0, info(ColorType.RGBA_8888)))) instanceof SkiaValidationError).toBe(true);
});

const LOOPING_RED_100MS_THEN_BLUE_200MS_GIF = bytes(
  0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 1, 0, 1, 0, 0x80, 0, 0, 255, 0, 0, 0, 0, 255,
  0x21, 0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30, 3, 1, 0, 0, 0,
  0x21, 0xf9, 4, 0, 10, 0, 0, 0, 0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0,
  0x21, 0xf9, 4, 0, 20, 0, 0, 0, 0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4c, 1, 0, 0x3b,
);

test("animated images go through their frames", async () => {
  for (const image of [
    Skia.AnimatedImage.MakeFromEncoded(LOOPING_RED_100MS_THEN_BLUE_200MS_GIF),
    (await loadAnimatedImage(LOOPING_RED_100MS_THEN_BLUE_200MS_GIF))!,
  ]) {
    expect(image.getFrameCount()).toBe(2);
    expect(pixel(image.getCurrentFrame(), 0, 0)).toBe(RED);
    expect(image.currentFrameDuration()).toBe(100);
    expect(image.decodeNextFrame()).toBe(200);
    expect(pixel(image.getCurrentFrame(), 0, 0)).toBe(BLUE);
    expect(image.decodeNextFrame()).toBe(100);
    expect(pixel(image.getCurrentFrame(), 0, 0)).toBe(RED);
  }
  const still = Skia.AnimatedImage.MakeFromEncoded(Skia.Data.fromBytes(redBlue().encode()));
  expect(still.getFrameCount()).toBe(1);
  expect(still.decodeNextFrame()).toBe(-1);
  expect(pixel(still.getCurrentFrame(), 1, 0)).toBe(BLUE);
});

test("image filters of the imperative API draw", () => {
  const filtered = (filter: any) => {
    const surface = Skia.Surface.MakeOffscreen(100, 100);
    const paint = Skia.Paint();
    paint.setColor(Skia.Color("red"));
    paint.setImageFilter(filter);
    surface.getCanvas().drawRect(rect(0, 0, 50, 50), paint);
    return surface.makeImageSnapshot();
  };
  const { ImageFilter } = Skia;
  const image = filtered(ImageFilter.MakeImage(redBlue(), null, rect(0, 0, 100, 100)));
  expect(pixel(image, 10, 50)).toBe(RED);
  expect(pixel(image, 90, 50)).toBe(BLUE);
  expect(pixel(filtered(ImageFilter.MakeMatrixTransform([1, 0, 40, 0, 1, 40, 0, 0, 1])), 80, 80)).toBe(RED);
  const merged = filtered(ImageFilter.MakeMerge([null, ImageFilter.MakeOffset(50, 50)]));
  expect(pixel(merged, 10, 10)).toBe(RED);
  expect(pixel(merged, 90, 90)).toBe(RED);
  const picture = createPicture((c) => c.clear("blue"), rect(0, 0, 100, 100));
  expect(pixel(filtered(ImageFilter.MakePicture(picture, rect(0, 0, 100, 100))), 90, 90)).toBe(BLUE);
  expect(pixel(filtered(ImageFilter.MakeTile(rect(0, 0, 50, 50), rect(0, 0, 100, 100))), 90, 90)).toBe(RED);
  const same = [0, 0, 0, 0, 1, 0, 0, 0, 0];
  expect(pixel(filtered(ImageFilter.MakeMatrixConvolution(3, 3, same, 1, 0, 1, 1, TileMode.Decal, true)), 25, 25)).toBe(RED);
  expect(() => ImageFilter.MakeMatrixConvolution(3, 3, [1], 1, 0, 1, 1, TileMode.Decal, true)).toThrow("3x3");
  const magnified = filtered(ImageFilter.MakeMagnifier(rect(0, 0, 60, 60), 2, 1));
  expect(pixel(magnified, 55, 55)).toBe(RED);
  const [up, at, white] = [{ x: 0, y: 0, z: 1 }, { x: 25, y: 25, z: 20 }, Skia.Color("white")];
  expect(pixel(filtered(ImageFilter.MakeDistantLitDiffuse(up, white, 1, 1)), 25, 25)).toBe(WHITE);
  for (const lit of [
    ImageFilter.MakePointLitDiffuse(at, white, 1, 1),
    ImageFilter.MakeSpotLitDiffuse(at, { x: 25, y: 25, z: 0 }, 1, 90, white, 1, 1),
    ImageFilter.MakeDistantLitSpecular(up, white, 1, 1, 1),
    ImageFilter.MakePointLitSpecular(at, white, 1, 1, 1),
    ImageFilter.MakeSpotLitSpecular(at, { x: 25, y: 25, z: 0 }, 1, 90, white, 1, 1, 1),
  ]) {
    expect(pixel(filtered(lit), 25, 25)).not.toBe(RED);
  }
});

test("plusLighter and plusDarker", () => {
  const over = (below: string, above: string, blendMode: any) =>
    draw(<Group><Fill color={below} /><Fill color={above} blendMode={blendMode} /></Group>);
  const channel = (image: SkImage) => Number(pixel(image, 50, 50).split(",")[0]);
  const near = (n: number, wanted: number) => expect(Math.abs(n - wanted) <= 1).toBe(true);
  near(channel(over("#333333", "rgba(255,255,255,0.4)", "plusLighter")), 153);
  near(channel(over("#999999", "rgba(0,0,0,0.4)", "plusDarker")), 51);
  near(channel(over("#999999", "transparent", "plusDarker")), 153);
  const surface = Skia.Surface.MakeOffscreen(100, 100);
  const paint = Skia.Paint();
  paint.setColor(Skia.Color("rgba(0,0,0,0.4)"));
  paint.setBlendMode(BlendMode.PlusDarker);
  surface.getCanvas().clear("#999999");
  surface.getCanvas().drawPaint(paint);
  near(channel(surface.makeImageSnapshot()), 51);
});

test("effects with nothing to do leave the drawing as it is", () => {
  const image = draw(
    <Group>
      <Rect x={0} y={0} width={20} height={20} color="red"><CornerPathEffect r={0} /></Rect>
      <Rect x={50} y={50} width={20} height={20} color="red"><DisplacementMap channelX="r" channelY="g" scale={5} /></Rect>
    </Group>,
  );
  expect(pixel(image, 1, 1)).toBe(RED);
  expect(pixel(image, 60, 60)).toBe(RED);
});

test("an SVG's images come from its assets, its text from a font manager", () => {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><image xlink:href="picture.png" width="100" height="100" preserveAspectRatio="none"/></svg>`;
  const assets = { "picture.png": Skia.Data.fromBytes(redBlue().encode()), none: null };
  expect(pixel(draw(<ImageSVG svg={Skia.SVG.MakeFromString(svg, null, assets)} x={0} y={0} width={100} height={100} />), 5, 50)).toBe(RED);
  const data = Skia.Data.fromBytes(new Uint8Array(Array.from(svg, (c) => c.charCodeAt(0))));
  expect(pixel(draw(<ImageSVG svg={Skia.SVG.MakeFromData(data, Skia.FontMgr.System(), assets)} x={0} y={0} width={100} height={100} />), 95, 50)).toBe(BLUE);
  expect(pixel(draw(<ImageSVG svg={Skia.SVG.MakeFromString(svg, Skia.TypefaceFontProvider.Make())} x={0} y={0} width={100} height={100} />), 5, 50)).toBe(CLEAR);
});

test("fonts are matched by name and style, and glyphs measured", () => {
  const families = listFontFamilies();
  expect(families.length > 0).toBe(true);
  expect(Skia.FontMgr.System().matchFamilyStyle("a\0b", { weight: 400 })).toBe(null);
  const font = matchFont({ fontSize: 40, fontWeight: 700 });
  const provider = Skia.TypefaceFontProvider.Make();
  provider.registerFont(font.getTypeface()!, "Mine");
  expect(listFontFamilies(provider).join()).toBe("Mine");
  expect(provider.matchFamilyStyle("Mine", { weight: 700 })).not.toBe(null);
  expect(matchFont({ fontFamily: "Mine", fontSize: 12 }, provider).getSize()).toBe(12);
  const ids = font.getGlyphIDs("l");
  expect(font.getGlyphIntercepts(ids, [vec(0, 0)], -20, -10).length).toBe(2);
  expect(() => font.getGlyphIntercepts(ids, [], -20, -10)).toThrow("position");
});

test("paragraphs give their outlines and runs of glyphs", () => {
  const paragraph = Skia.ParagraphBuilder.Make()
    .pushStyle({ fontSize: 20, fontVariations: [{ axis: "wght", value: 700 }, { axis: "no axis", value: 1 }] })
    .addText("ab\ncd")
    .build();
  paragraph.layout(90);
  const [first, second] = [paragraph.getPath(0)!, paragraph.getPath(1)!];
  expect(first.getBounds().width > 5).toBe(true);
  expect(second.getBounds().y > first.getBounds().y).toBe(true);
  expect(paragraph.getPath(2)).toBe(null);
  expect(paragraph.getPath(-1)).toBe(null);
  const ends: number[] = [];
  let glyphs = 0;
  paragraph.extendedVisit((line, run) => {
    if (run) expect(run.positions.length === run.glyphs.length && run.bounds.length === run.glyphs.length && run.font.getSize() === 20).toBe(true);
    if (run) glyphs += run.glyphs.length;
    else ends.push(line);
  });
  expect(ends.join()).toBe("0,1");
  expect(glyphs >= 4).toBe(true);
});

test("pictures: empty, and from their data", () => {
  expect(Skia.Picture.MakeEmpty().serialize().length > 0).toBe(true);
  const picture = createPicture((c) => c.clear("red"));
  const again = Skia.Picture.Make(Skia.Data.fromBytes(picture.serialize()));
  const surface = Skia.Surface.MakeOffscreen(10, 10);
  surface.getCanvas().drawPicture(again);
  expect(pixel(surface.makeImageSnapshot(), 5, 5)).toBe(RED);
});

test("interpolation", () => {
  expect(interpolate(5, [0, 10], [0, 100])).toBe(50);
  expect(interpolate(15, [0, 10, 20], [0, 100, 0])).toBe(50);
  expect(interpolate(30, [0, 10], [0, 100])).toBe(300);
  expect(interpolate(30, [0, 10], [0, 100], "clamp")).toBe(100);
  expect(interpolate(-1, [0, 10], [100, 0], { extrapolateLeft: "clamp" })).toBe(100);
  expect(interpolate(-1, [0, 10], [5, 100], "identity")).toBe(-1);
  expect(interpolateColors(0.5, [0, 1], ["black", "red"]).join()).toBe("0.5,0,0,1");
  expect(JSON.stringify(interpolateVector(0.5, [0, 1], [vec(0, 0), vec(10, 20)]))).toBe(JSON.stringify(vec(5, 10)));
  const [small, large] = [Skia.Path.Circle(0, 0, 10), Skia.Path.Circle(0, 0, 20)];
  const width = (x: number, how?: string) => interpolatePaths(x, [0, 1], [small, large], how).getBounds().width;
  expect(width(0)).toBe(20);
  expect(width(0.5)).toBe(30);
  expect(width(2)).toBe(60);
  expect(width(2, "clamp")).toBe(40);
  expect(() => width(2, "identity")).toThrow("Identity");
});

test("a composited canvas is laid out and draws", async () => {
  const holder: { current: CanvasRef | null } = { current: null };
  const dispose = mount(() => (
    <Canvas composited ref={(c) => (holder.current = c)} style={{ width: 10, height: 10 }}>
      <Fill color="red" />
    </Canvas>
  ));
  try {
    await waitFor(() => holder.current!.getSize().width > 0, "layout");
    expect(pixel(holder.current!.makeImageSnapshot(), 5, 5)).toBe(RED);
  } finally {
    dispose();
  }
});

test("usePathValue follows what it reads", () => {
  const x = signal(10);
  const path = usePathValue((p) => p.lineTo(x(), 0), Skia.Path.Rect(rect(0, 0, 5, 5)));
  expect(path().getBounds().width).toBe(10);
  x.set(30);
  expect(path().getBounds().width).toBe(30);
});

test("a canvas of a finished recording refuses to draw", () => {
  const recorder = Skia.PictureRecorder();
  const canvas = recorder.beginRecording();
  recorder.finishRecordingAsPicture();
  expect(() => canvas.clear("red")).toThrow("finished");
  expect(() => recorder.finishRecordingAsPicture()).toThrow("nothing");
});

test("a node that cannot be drawn is named, and its siblings draw", () => {
  const bad: any = <Group><Circle cx={0} cy={0} {...({ r: "big" } as any)} color="red" /></Group>;
  expect(() => drawAsPicture(bad, size)).toThrow("<Circle>: `r` must be a number");
  const image = draw(<Group><Rect {...({} as any)} color="red" /><Circle cx={50} cy={50} r={10} color="red" /></Group>);
  expect(pixel(image, 50, 50)).toBe(RED);
  expect(() => draw(<Circle cx={0} cy={0} r={1} color="no color" />)).toThrow("color");
});

test("a prop set by id is the prop of that name", () => {
  const names = SkNode.propNames();
  expect(new Set(names).size).toBe(names.length);
  const id = (name: string) => names.indexOf(name);
  const rect = new SkNode("Rect");
  rect.setId(id("width"), 100);
  rect.setId(id("height"), 100);
  rect.setId(id("color"), "red");
  const root = new SkNode("Group");
  root.setChildren([rect]);
  expect(pixel(root.snapshot(100, 100, 1), 50, 50)).toBe(RED);
  expect(() => rect.setId(names.length, 1)).toThrow("there is no prop");
});

test("accessors are props", () => {
  const r = signal(10);
  expect(pixel(draw(<Circle cx={50} cy={50} r={r} color="red" />), 50, 50)).toBe(RED);
});

const flush = () => Promise.resolve();

const observe = (el: unknown) => {
  const target = el as { setById: (id: number | undefined, name: string, value: unknown) => void };
  const calls: [string, unknown][] = [];
  const orig = target.setById.bind(target);
  target.setById = (id, name, value) => {
    calls.push([name, value]);
    orig(id, name, value);
  };
  return calls;
};

test("reactive props skip node.set for equal fresh values", async () => {
  const r = signal(rect(1, 2, 3, 4), { equals: false });
  const c = signal(point(5, 6), { equals: false });
  const rr = signal(rrect(rect(1, 2, 3, 4), 5, 6), { equals: false });
  const t = signal([{ translateX: 10 }, { rotate: 1 }], { equals: false });
  const source = Sksl`half4 main(float2 p) { return half4(1, 0, 0, 1); }`;
  const u = signal<Record<string, unknown>>({ a: { b: { c: { d: 1 } } } }, { equals: false });
  const nan = signal(NaN, { equals: false });
  const nullable = signal<null | undefined>(null, { equals: false });
  const undef = signal<undefined>(undefined, { equals: false });
  const exact = signal(Array.from({ length: 64 }, (_, i) => vec(i, 0)), { equals: false });
  const bigArr = Array.from({ length: 65 }, (_, i) => vec(i, 0));
  const big = signal(bigArr, { equals: false });
  const red = Skia.Color("red");
  const color = signal(red, { equals: false });

  const calls = [
    observe(<Rect rect={r} />),
    observe(<Circle c={c} r={10} />),
    observe(<RoundedRect rect={rr} />),
    observe(<Group transform={t} />),
    observe(<Shader source={source} uniforms={u as any} />),
    observe(<Circle cx={50} cy={50} r={nan} />),
    observe(<Group {...({ probe: nullable } as any)} />),
    observe(<Group {...({ probe: undef } as any)} />),
    observe(<Points points={exact} />),
    observe(<Points points={big} />),
    observe(<Fill color={color} />),
  ];
  await flush();

  r.set(rect(1, 2, 3, 4));
  c.set(vec(5, 6));
  rr.set(rrect(rect(1, 2, 3, 4), 5, 6));
  t.set([{ translateX: 10 }, { rotate: 1 }]);
  u.set({ a: { b: { c: { d: 1 } } } });
  nan.set(NaN);
  nullable.set(null);
  undef.set(undefined);
  exact.set(Array.from({ length: 64 }, (_, i) => vec(i, 0)));
  big.set(bigArr);
  color.set(red);
  await flush();

  expect(calls.every((list) => list.length === 0)).toBe(true);
});

test("reactive props call node.set on mutation, bounds, keys, and non-plain objects", async () => {
  const pts = [{ x: 0, y: 0 }, { x: 10, y: 10 }];
  const points = signal(pts, { equals: false });
  const pointCalls = observe(<Points points={points} />);

  const nested = { x: 1 };
  const probe = signal<unknown>({ a: nested }, { equals: false });
  const probeCalls = observe(<Group {...({ probe } as any)} />);

  const bigArr = Array.from({ length: 65 }, (_, i) => vec(i, 0));
  const big = signal(bigArr, { equals: false });
  const bigCalls = observe(<Points points={big} />);

  const shared = { e: 1 };
  const deep = signal<unknown>({ a: { b: { c: { d: shared } } } }, { equals: false });
  const deepCalls = observe(<Group {...({ probe: deep } as any)} />);

  const color = signal(Skia.Color("red"), { equals: false });
  const colorCalls = observe(<Fill color={color} />);

  const num = signal(0, { equals: false });
  const numCalls = observe(<Circle cx={50} cy={50} r={num} />);

  await flush();

  pts[0].x = 10;
  const nextPoints = [...pts];
  points.set(nextPoints);
  await flush();
  expect(pointCalls.length).toBe(1);
  expect(pointCalls[0][0]).toBe("points");
  expect(pointCalls[0][1]).toBe(nextPoints);

  nested.x = 2;
  const nextWrapper = { a: nested };
  probe.set(nextWrapper);
  await flush();
  expect(probeCalls.length).toBe(1);
  expect(probeCalls[0][1]).toBe(nextWrapper);

  probe.set({ x: 1 });
  await flush();
  expect(probeCalls.length).toBe(2);
  probe.set({ x: 1, y: undefined });
  await flush();
  expect(probeCalls.length).toBe(3);
  probe.set({ x: 1 });
  await flush();
  expect(probeCalls.length).toBe(4);
  probe.set({});
  await flush();
  expect(probeCalls.length).toBe(5);
  probe.set({ toString: undefined });
  await flush();
  expect(probeCalls.length).toBe(6);
  probe.set(null);
  await flush();
  expect(probeCalls.length).toBe(7);
  probe.set({ x: 2 });
  await flush();
  expect(probeCalls.length).toBe(8);
  probe.set(undefined);
  await flush();
  expect(probeCalls.length).toBe(9);

  const nextBig = [...bigArr];
  big.set(nextBig);
  await flush();
  expect(bigCalls.length).toBe(1);
  expect(bigCalls[0][1]).toBe(nextBig);

  const nextDeep = { a: { b: { c: { d: shared } } } };
  deep.set(nextDeep);
  await flush();
  expect(deepCalls.length).toBe(1);
  expect(deepCalls[0][1]).toBe(nextDeep);

  const nextColor = Skia.Color("red");
  color.set(nextColor);
  await flush();
  expect(colorCalls.length).toBe(1);
  expect(colorCalls[0][1]).toBe(nextColor);

  num.set(-0);
  await flush();
  expect(numCalls.length).toBe(1);
  expect(Object.is(numCalls[0][1], -0)).toBe(true);
});

type HostCall =
  | ["allocate", number]
  | ["setDeviceIndependentFonts", number, boolean]
  | ["present", number, number, number]
  | ["release", number];

const waitFor = async (condition: () => boolean, label: string) => {
  const deadline = Date.now() + 2000;
  while (!condition()) {
    if (Date.now() >= deadline) throw new Error(`timed out waiting for ${label}`);
    await new Promise<void>((resolve) => setTimeout(resolve, 5));
  }
};

const callsFor = (calls: HostCall[], id: number) => calls.filter((c) => c[1] === id);

const fontFlags = (calls: HostCall[], id: number) =>
  calls
    .filter((c): c is ["setDeviceIndependentFonts", number, boolean] => c[0] === "setDeviceIndependentFonts" && c[1] === id)
    .map((c) => c[2]);

const presentsFor = (calls: HostCall[], id: number) =>
  calls.filter((c): c is ["present", number, number, number] => c[0] === "present" && c[1] === id);

const allocatedId = (calls: HostCall[]) => {
  const found = calls.find((c): c is ["allocate", number] => c[0] === "allocate");
  expect(found !== undefined).toBe(true);
  return found![1];
};

const spyCanvasHost = async (run: (calls: HostCall[]) => Promise<void>) => {
  const calls: HostCall[] = [];
  const origAllocate = SkiaHost.allocate;
  const origSet = SkiaHost.setDeviceIndependentFonts;
  const origRelease = SkiaHost.release;
  const origPresent = SkNode.prototype.present;
  SkiaHost.allocate = () => {
    const id = origAllocate.call(SkiaHost);
    calls.push(["allocate", id]);
    return id;
  };
  SkiaHost.setDeviceIndependentFonts = (id, enabled) => {
    calls.push(["setDeviceIndependentFonts", id, enabled]);
    origSet.call(SkiaHost, id, enabled);
  };
  SkiaHost.release = (id) => {
    calls.push(["release", id]);
    origRelease.call(SkiaHost, id);
  };
  SkNode.prototype.present = function (this: SkNode, id: number, width: number, height: number) {
    calls.push(["present", id, width, height]);
    return origPresent.call(this, id, width, height);
  };
  try {
    await run(calls);
  } finally {
    SkiaHost.allocate = origAllocate;
    SkiaHost.setDeviceIndependentFonts = origSet;
    SkiaHost.release = origRelease;
    SkNode.prototype.present = origPresent;
  }
};

test("<Canvas> defaults deviceIndependentFonts to false before first frame and releases on unmount", async () => {
  await spyCanvasHost(async (calls) => {
    const holder: { current: CanvasRef | null } = { current: null };
    let dispose: (() => void) | null = mount(() => (
      <Canvas ref={(c) => (holder.current = c)} style={{ width: 100, height: 100 }}>
        <Fill color="white" />
      </Canvas>
    ));
    try {
      const id = allocatedId(calls);
      await waitFor(() => presentsFor(calls, id).length >= 1, "first present");
      const own = callsFor(calls, id);
      const firstFont = own.findIndex((c) => c[0] === "setDeviceIndependentFonts" && c[2] === false);
      const firstPresent = own.findIndex((c) => c[0] === "present");
      expect(firstFont >= 0 && firstFont < firstPresent).toBe(true);
      expect(fontFlags(calls, id).join()).toBe("false");
      expect(holder.current !== null).toBe(true);
      expect(pixel(holder.current!.makeImageSnapshot(), 50, 50)).toBe(WHITE);
      dispose();
      dispose = null;
      const after = callsFor(calls, id);
      expect(after[after.length - 1][0]).toBe("release");
      expect(after[after.length - 1][1]).toBe(id);
    } finally {
      dispose?.();
    }
  });
});

test("<Canvas deviceIndependentFonts={true}> enables flag before first frame", async () => {
  await spyCanvasHost(async (calls) => {
    const holder: { current: CanvasRef | null } = { current: null };
    let dispose: (() => void) | null = mount(() => (
      <Canvas ref={(c) => (holder.current = c)} style={{ width: 100, height: 100 }} deviceIndependentFonts={true}>
        <Fill color="white" />
      </Canvas>
    ));
    try {
      const id = allocatedId(calls);
      await waitFor(() => presentsFor(calls, id).length >= 1, "first present");
      const own = callsFor(calls, id);
      const firstFont = own.findIndex((c) => c[0] === "setDeviceIndependentFonts" && c[2] === true);
      const firstPresent = own.findIndex((c) => c[0] === "present");
      expect(firstFont >= 0 && firstFont < firstPresent).toBe(true);
      expect(fontFlags(calls, id).join()).toBe("true");
      expect(holder.current !== null).toBe(true);
      expect(pixel(holder.current!.makeImageSnapshot(), 50, 50)).toBe(WHITE);
      dispose();
      dispose = null;
      const after = callsFor(calls, id);
      expect(after[after.length - 1][0]).toBe("release");
      expect(after[after.length - 1][1]).toBe(id);
    } finally {
      dispose?.();
    }
  });
});

test("<Canvas> updates deviceIndependentFonts reactively and stops after unmount", async () => {
  await spyCanvasHost(async (calls) => {
    const flag = signal(false);
    let dispose: (() => void) | null = mount(() => (
      <Canvas style={{ width: 100, height: 100 }} deviceIndependentFonts={flag()}>
        <Fill color="white" />
      </Canvas>
    ));
    try {
      const id = allocatedId(calls);
      await waitFor(() => presentsFor(calls, id).length >= 1, "first present");
      expect(fontFlags(calls, id).join()).toBe("false");

      const beforeTrue = presentsFor(calls, id).length;
      flag.set(true);
      await waitFor(() => presentsFor(calls, id).length > beforeTrue, "redraw after enabling");
      expect(fontFlags(calls, id).join()).toBe("false,true");

      const beforeFalse = presentsFor(calls, id).length;
      flag.set(false);
      await waitFor(() => presentsFor(calls, id).length > beforeFalse, "redraw after disabling");
      expect(fontFlags(calls, id).join()).toBe("false,true,false");

      dispose();
      dispose = null;
      const after = callsFor(calls, id);
      expect(after[after.length - 1][0]).toBe("release");
      expect(after[after.length - 1][1]).toBe(id);

      flag.set(true);
      await flush();
      expect(fontFlags(calls, id).join()).toBe("false,true,false");
    } finally {
      dispose?.();
    }
  });
});

test("SkNode.present returns null without errors and string[] on error", () => {
  const id = SkiaHost.allocate();
  try {
    const cleanRoot = new SkNode("Group");
    const ok = new SkNode("Rect");
    ok.set("width", 10);
    ok.set("height", 10);
    ok.set("color", "red");
    cleanRoot.setChildren([ok]);
    expect(cleanRoot.present(id, 10, 10)).toBe(null);

    const badRoot = new SkNode("Group");
    const bad = new SkNode("Rect");
    bad.set("color", "red");
    badRoot.setChildren([bad]);
    const errors = badRoot.present(id, 10, 10);
    expect(Array.isArray(errors) && errors.length > 0).toBe(true);
  } finally {
    SkiaHost.release(id);
  }
});

test("interpolateColors returns Float32Array and handles descending, clamp, and flat input ranges", () => {
  const mid = interpolateColors(0.5, [0, 1], ["black", "red"]);
  expect(mid instanceof Float32Array).toBe(true);
  expect(mid.join()).toBe("0.5,0,0,1");

  const descMid = interpolateColors(0.5, [0, 1], ["white", "black"]);
  expect(descMid instanceof Float32Array).toBe(true);
  expect(descMid.join()).toBe("0.5,0.5,0.5,1");

  expect(interpolateColors(-1, [0, 1], ["white", "black"]).join()).toBe("1,1,1,1");
  expect(interpolateColors(2, [0, 1], ["white", "black"]).join()).toBe("0,0,0,1");
  expect(interpolateColors(-1, [0, 1], ["black", "red"]).join()).toBe("0,0,0,1");
  expect(interpolateColors(2, [0, 1], ["black", "red"]).join()).toBe("1,0,0,1");

  const flat = interpolateColors(0, [1, 1], ["red", "blue"]);
  expect(flat instanceof Float32Array).toBe(true);
  expect(flat.join()).toBe("1,0,0,1");
});

test("mixColors returns Float32Array", () => {
  const mixed = mixColors(0.5, "red", "blue");
  expect(mixed instanceof Float32Array).toBe(true);
  expect(mixed.join()).toBe("0.5,0,0.5,1");
  expect(mixColors(0, "red", "blue").join()).toBe("1,0,0,1");
  expect(mixColors(1, "red", "blue").join()).toBe("0,0,1,1");
});

test("frozen prop equality skips redundant set and still detects mutated nested children", async () => {
  const deepFrozen = Object.freeze({ a: Object.freeze({ b: 1 }) });
  const frozenObj = signal<unknown>(deepFrozen, { equals: false });
  const frozenObjCalls = observe(<Group {...({ probe: frozenObj } as any)} />);

  const deepFrozenArr = Object.freeze([Object.freeze({ x: 1, y: 2 })]);
  const frozenArr = signal<readonly SkPoint[]>(deepFrozenArr, { equals: false });
  const frozenArrCalls = observe(<Points points={frozenArr} />);

  const inner = { x: 1 };
  const shallowFrozen = Object.freeze({ a: inner });
  const shallowObj = signal<unknown>(shallowFrozen, { equals: false });
  const shallowObjCalls = observe(<Group {...({ probe: shallowObj } as any)} />);

  const mutablePoint = { x: 0, y: 0 };
  const shallowFrozenArr = Object.freeze([mutablePoint]);
  const shallowArr = signal<readonly SkPoint[]>(shallowFrozenArr, { equals: false });
  const shallowArrCalls = observe(<Points points={shallowArr} />);

  await flush();

  frozenObj.set(deepFrozen);
  frozenArr.set(deepFrozenArr);
  await flush();
  frozenObj.set(Object.freeze({ a: Object.freeze({ b: 1 }) }));
  frozenArr.set(Object.freeze([Object.freeze({ x: 1, y: 2 })]));
  await flush();
  expect(frozenObjCalls.length).toBe(0);
  expect(frozenArrCalls.length).toBe(0);

  inner.x = 2;
  shallowObj.set(shallowFrozen);
  mutablePoint.x = 10;
  shallowArr.set(shallowFrozenArr);
  await flush();
  expect(shallowObjCalls.length).toBe(1);
  expect(shallowObjCalls[0][1]).toBe(shallowFrozen);
  expect(shallowArrCalls.length).toBe(1);
  expect(shallowArrCalls[0][1]).toBe(shallowFrozenArr);
});

test("useClock shares one rAF across subscribers and cancels rAF and retry timer on cleanup", async () => {
  const origRaf = globalThis.requestAnimationFrame;
  const origCancelRaf = globalThis.cancelAnimationFrame;
  const origSetTimeout = globalThis.setTimeout;
  const origClearTimeout = globalThis.clearTimeout;
  let nextRaf = 1;
  let nextTimer = 1;
  const rafs = new Map<number, (time: number) => void>();
  const timers = new Map<number, () => void>();
  const canceledRafs: (number | undefined)[] = [];
  const clearedTimers: (number | undefined)[] = [];
  let rafRequests = 0;

  globalThis.requestAnimationFrame = (cb) => {
    const id = nextRaf++;
    rafRequests++;
    rafs.set(id, cb);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    canceledRafs.push(id);
    if (id !== undefined) rafs.delete(id);
  };
  globalThis.setTimeout = ((cb: () => void) => {
    const id = nextTimer++;
    timers.set(id, cb);
    return id;
  }) as typeof setTimeout;
  globalThis.clearTimeout = (id) => {
    clearedTimers.push(id);
    if (id !== undefined) timers.delete(id);
  };

  let dispose: (() => void) | null = null;
  try {
    const show1 = signal(true);
    const show2 = signal(true);
    const show3 = signal(false);
    let clock1!: () => number;
    let clock2!: () => number;
    let clock3!: () => number;
    const Clock1 = () => {
      clock1 = useClock();
      return null;
    };
    const Clock2 = () => {
      clock2 = useClock();
      return null;
    };
    const Clock3 = () => {
      clock3 = useClock();
      return null;
    };
    dispose = mount(() => (
      <View>
        <If when={show1()}><Clock1 /></If>
        <If when={show2()}><Clock2 /></If>
        <If when={show3()}><Clock3 /></If>
      </View>
    ));

    expect(rafRequests).toBe(1);
    expect(rafs.size).toBe(1);
    expect(timers.size).toBe(1);

    const [[firstRafId, firstTick]] = Array.from(rafs.entries());
    rafs.delete(firstRafId);
    firstTick(100);
    expect(clock1()).toBe(0);
    expect(clock2()).toBe(0);
    expect(timers.size).toBe(0);
    expect(rafs.size).toBe(1);

    show3.set(true);
    await flush();
    expect(rafRequests).toBe(2);

    const [[secondRafId, secondTick]] = Array.from(rafs.entries());
    rafs.delete(secondRafId);
    secondTick(116);
    expect(clock1()).toBe(16);
    expect(clock2()).toBe(16);
    expect(clock3()).toBe(0);
    expect(rafs.size).toBe(1);

    show1.set(false);
    show2.set(false);
    await flush();
    expect(rafs.size).toBe(1);

    const activeRafId = Array.from(rafs.keys())[0];
    show3.set(false);
    await flush();
    expect(rafs.size).toBe(0);
    expect(canceledRafs.includes(activeRafId)).toBe(true);

    dispose();
    dispose = null;

    dispose = mount(() => {
      useClock();
      return null;
    });
    expect(rafs.size).toBe(1);
    expect(timers.size).toBe(1);
    const pendingRafId = Array.from(rafs.keys())[0];
    const pendingTimerId = Array.from(timers.keys())[0];
    dispose();
    dispose = null;
    expect(rafs.size).toBe(0);
    expect(timers.size).toBe(0);
    expect(canceledRafs.includes(pendingRafId)).toBe(true);
    expect(clearedTimers.includes(pendingTimerId)).toBe(true);
  } finally {
    dispose?.();
    globalThis.requestAnimationFrame = origRaf;
    globalThis.cancelAnimationFrame = origCancelRaf;
    globalThis.setTimeout = origSetTimeout;
    globalThis.clearTimeout = origClearTimeout;
  }
});

test("a <Canvas> lays out, follows its signals, and snapshots", async () => {
  const app = await open("./App.tsx");
  await app.waitUntil(() => app.texts().some((t) => t.startsWith("100x100")));
  const info = () => app.texts().find((t) => t.startsWith("100x100"));
  expect(info()).toBe(`100x100 50,50=${RED} 85,50=${WHITE} 10,10=${WHITE} only=${RED} many=6000`);
  await app.press("text:Grow");
  await app.waitUntil(() => info()!.includes(`85,50=${RED}`));
  await app.press("text:Show");
  await app.waitUntil(() => info()!.includes("10,10=0,0,255,255"));
  expect(info()!.split(" only=")[1]).toBe("0,0,255,255 many=400");
});

void [BlurStyle, FillType, TileMode];
