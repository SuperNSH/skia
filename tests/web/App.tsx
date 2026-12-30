import { mount, pixelRatio, signal, Text, untracked, View } from "nsh";
import * as Sk from "nsh-skia";
import { type SceneTree, buildScene } from "./build";
import { scenes, SIZE } from "./scenes";

const CANVAS_WIDTH = 120;
const NARROW_WIDTH = 60;
const CANVAS_HEIGHT = 80;
const PATIENCE_MS = 20000;
const FRAME_MS = 16;
const NOT_IN_CANVASKIT = ["pathCompose", "runtimeFilter"];
const RED = [255, 0, 0, 255];
const BLUE = [0, 0, 255, 255];
const LIME = [0, 255, 0, 255];

type Pixel = readonly number[];
interface GL {
  getExtension(name: "WEBGL_lose_context"): { loseContext(): void; restoreContext(): void } | null;
}
interface PageCanvas {
  readonly width: number;
  readonly height: number;
  getContext(kind: string, ...rest: unknown[]): unknown;
}
interface Context2d {
  getImageData(x: number, y: number, width: number, height: number): { data: Uint8ClampedArray };
}
interface Realm {
  readonly OffscreenCanvas: { prototype: PageCanvas };
  readonly parent: { document: { querySelector(selector: string): PageCanvas | null } };
}
const realm = globalThis as unknown as Realm;

let gl: GL | null = null;
const { prototype } = realm.OffscreenCanvas;
const { getContext } = prototype;
prototype.getContext = function (this: PageCanvas, kind: string, ...rest: unknown[]) {
  const context = getContext.call(this, kind, ...rest);
  if (kind.startsWith("webgl")) gl = context as GL | null;
  return context;
};

const lines = signal<string[]>([]);
const pictures = signal<string[]>([]);
const finished = signal(false);
const color = signal("red");
const width = signal(CANVAS_WIDTH);
let canvas: Sk.CanvasRef | null = null;

const errorName = (run: () => unknown): string => {
  try {
    run();
    return "none";
  } catch (error) {
    return error instanceof Error ? error.name : String(error);
  }
};
const errorBeforeLoading = errorName(() => Sk.Skia.Paint());

const expectEqual = (actual: unknown, expected: unknown): void => {
  const [a, b] = [JSON.stringify(actual), JSON.stringify(expected)];
  if (a !== b) throw new Error(`${a}, not ${b}`);
};

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const eventually = async (read: () => unknown, expected: unknown): Promise<void> => {
  const deadline = Date.now() + PATIENCE_MS;
  while (JSON.stringify(read()) !== JSON.stringify(expected) && Date.now() < deadline) await sleep(FRAME_MS);
  expectEqual(read(), expected);
};

const check = async (name: string, run: () => unknown): Promise<void> => {
  try {
    await run();
    lines.update((all) => [...all, `ok ${name}`]);
  } catch (error) {
    lines.update((all) => [...all, `FAIL ${name}: ${error instanceof Error ? error.message : String(error)}`]);
  }
};

const pageCanvas = () => realm.parent.document.querySelector('[data-testid^="nsh-skia-canvas-"] canvas');

const pixelOnPage = (): Pixel | null => {
  const shown = pageCanvas();
  if (!shown || shown.width === 0) return null;
  const context = shown.getContext("2d") as Context2d;
  return Array.from(context.getImageData(shown.width >> 1, shown.height >> 1, 1, 1).data);
};

const base64 = (bytes: Uint8Array): string => {
  let text = "";
  for (let i = 0; i < bytes.length; i += 4096) text += String.fromCharCode(...bytes.subarray(i, i + 4096));
  return btoa(text);
};

const drawScenes = async (): Promise<void> => {
  const size = { width: SIZE, height: SIZE };
  const all: Record<string, SceneTree> = scenes(Sk.Skia);
  for (const name in all) {
    const draw = () => {
      Sk.drawAsPicture(buildScene(all[name]), size).dispose();
      const image = Sk.drawAsImage(buildScene(all[name]), size);
      pictures.update((drawn) => [...drawn, `PNG ${name} ${base64(image.encode())}`]);
      image.dispose();
    };
    if (NOT_IN_CANVASKIT.includes(name)) {
      await check(`${name} is not supported`, () => expectEqual(errorName(draw), "NotSupportedError"));
    } else {
      await check(`${name} draws`, draw);
    }
    await sleep(0);
  }
};

const runChecks = async (): Promise<void> => {
  await check("a direct call before loading says so", () => expectEqual(errorBeforeLoading, "SkiaError"));
  await check("Skia loads", () => Sk.LoadSkiaWeb());
  await check("a canvas reaches the page", () => eventually(pixelOnPage, RED));
  await check(`the canvas uses ${gl ? "WebGL" : "software"}`, () => {});
  await check("a signal redraws", () => {
    color.set("blue");
    return eventually(pixelOnPage, BLUE);
  });
  await check("a canvas follows its size", () => {
    width.set(NARROW_WIDTH);
    return eventually(() => pageCanvas()?.width, Math.round(NARROW_WIDTH * untracked(pixelRatio)));
  });
  await check("a snapshot has the screen's scale", () => {
    const image = canvas?.makeImageSnapshot();
    expectEqual(image?.width(), Math.round(NARROW_WIDTH * untracked(pixelRatio)));
    expectEqual(Array.from(image?.pixels().subarray(0, 4) ?? []), BLUE);
  });
  const lost = (gl as GL | null)?.getExtension("WEBGL_lose_context");
  if (lost) {
    await check("a canvas comes back after its WebGL context is lost", async () => {
      lost.loseContext();
      await sleep(FRAME_MS * 4);
      color.set("lime");
      await sleep(FRAME_MS * 4);
      expectEqual(pixelOnPage(), BLUE);
      lost.restoreContext();
      await eventually(pixelOnPage, LIME);
    });
  }
  await check("an unknown family has no typeface", () => {
    expectEqual(Sk.matchTypeface("No Such Family"), null);
  });
  await check("a surface encodes and reads back", async () => {
    const surface = Sk.Skia.Surface.MakeOffscreen(2, 2);
    surface.getCanvas().clear(Sk.Skia.Color("lime"));
    expectEqual(Array.from(surface.pixels().subarray(0, 4)), LIME);
    const png = surface.makeImageSnapshot().encode();
    expectEqual(String.fromCharCode(...png.subarray(1, 4)), "PNG");
    const decoded = await Sk.loadImage(png);
    expectEqual(Array.from(decoded?.pixels().subarray(0, 4) ?? []), LIME);
  });
  await check("what CanvasKit has not is refused", () => {
    expectEqual(errorName(() => Sk.Skia.getNativeDevice()), "NotSupportedError");
  });
  await drawScenes();
};

runChecks().then(() => finished.set(true));

const failed = () => lines().filter((line) => line.startsWith("FAIL ")).length;

mount(() => (
  <View style={{ flex: 1, backgroundColor: "white" }}>
    <View style={{ width: width(), height: CANVAS_HEIGHT }}>
      <Sk.Canvas ref={(ref) => (canvas = ref)} style={{ flex: 1 }}>
        <Sk.Fill color={color()} />
      </Sk.Canvas>
    </View>
    {finished() ? <Text testID="finished">{`finished, ${failed()} failed`}</Text> : null}
    {[...lines(), ...pictures()].map((line) => (
      <Text style={{ numberOfLines: 1, fontSize: 3, lineHeight: 4, height: 4 }}>
        {line}
      </Text>
    ))}
  </View>
));
