import { cleanup, effect, type JSX, pixelRatio, View } from "nsh";
import { page, type PageCanvas } from "./dom";
import { surfaces } from "./host";
import { LoadSkiaWeb, web } from "./load";

const FRAME_MS = 16;
const FRAMES_TO_WAIT = 60;

const makeCanvas = (): PageCanvas => {
  const canvas = page().createElement("canvas");
  Object.assign(canvas.style, {
    display: "block",
    position: "absolute",
    left: "0",
    top: "0",
    width: "100%",
    height: "100%",
    pointerEvents: "none",
  });
  return canvas;
};

export function CanvasHost(props: { id: number; redraw: () => void }): JSX.Element {
  const { id, redraw } = props;
  const name = `nsh-skia-canvas-${id}`;
  let looking = false;
  let gone = false;

  const open = async (canvas: PageCanvas) => {
    await LoadSkiaWeb();
    if (gone) return;
    surfaces.set(id, web().openSurface(canvas, redraw));
    redraw();
  };
  const look = (frames: number) => {
    if (gone) return;
    const view = page().querySelector(`[data-testid="${name}"]`);
    if (view) {
      const canvas = makeCanvas();
      view.appendChild(canvas);
      open(canvas).catch((error: unknown) => console.error("<Canvas>:", error));
    } else if (frames > 0) {
      setTimeout(() => look(frames - 1), FRAME_MS);
    } else {
      looking = false;
    }
  };

  effect(() => {
    pixelRatio();
    redraw();
  });
  cleanup(() => {
    gone = true;
  });

  return (
    <View
      testID={name}
      style={{ flex: 1, alignSelf: "stretch", overflow: "hidden" }}
      onLayout={() => {
        if (looking) return;
        looking = true;
        look(FRAMES_TO_WAIT);
      }}
    />
  );
}
