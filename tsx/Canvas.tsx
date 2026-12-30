import {
  type Accessor,
  cleanup,
  effect,
  type JSX,
  nativeComponent,
  pixelRatio,
  platform,
  signal,
  split,
  untracked,
  View,
  type ViewProps,
} from "nsh";
import { SkiaHost, SkiaImage, type SkImage, type SkPicture } from "./native";
import { adopt, childrenOf, SceneNode } from "./scene";
import type { SkRect } from "./types";
import { CanvasHost } from "./web/CanvasHost";
import { webHost } from "./web/host";
import { isWeb, whenLoaded } from "./web/load";

const host = isWeb ? webHost : SkiaHost;
const SkiaView = nativeComponent<{ canvas: number }>("skia.canvas", { props: ["canvas"] });

export interface SkSize {
  width: number;
  height: number;
}

export interface CanvasRef {
  makeImageSnapshot(rect?: SkRect): SkImage;
  makePicture(): SkPicture;
  redraw(): void;
  getSize(): SkSize;
}

export interface CanvasProps extends Omit<ViewProps, "ref" | "children" | "onLayout"> {
  children?: JSX.Element | JSX.Element[];
  ref?: CanvasRef | null | ((canvas: CanvasRef | null) => void) | { current: CanvasRef | null };
  onSize?: (size: SkSize) => void;
  deviceIndependentFonts?: boolean;
  composited?: boolean;
}

const setRef = (ref: CanvasProps["ref"], canvas: CanvasRef | null) => {
  if (typeof ref === "function") ref(canvas);
  else if (ref && "current" in ref) ref.current = canvas;
};

export function Canvas(props: CanvasProps): JSX.Element {
  const [own, rest] = split(props, ["children", "ref", "onSize", "deviceIndependentFonts", "composited"]);
  const id = host.allocate();
  const root = new SceneNode("Group");
  const size = signal<SkSize>({ width: 0, height: 0 });
  const frame = signal(0);
  const warned = new Set<string>();
  // why: the Windows GPU view is a child window, which covers everything NSH draws in its box.
  const covers = platform.os === "windows" && untracked(() => own.composited);
  const hasGpuView = host.hasGpuView() && !covers;
  let queued = false;
  let gone = false;

  const present = () => {
    queued = false;
    const { width, height } = untracked(size);
    if (gone || width <= 0 || height <= 0) return;
    const errors = root.native.present(id, width, height);
    if (errors) {
      for (const error of errors) {
        if (warned.has(error)) continue;
        warned.add(error);
        console.warn(`<Canvas>: ${error}`);
      }
    }
    if (!hasGpuView) frame.update((n) => n + 1);
  };
  const request = () => {
    if (queued || gone) return;
    queued = true;
    queueMicrotask(present);
  };

  const canvas: CanvasRef = {
    makeImageSnapshot: (rect) => {
      const { width, height } = untracked(size);
      const scale = untracked(pixelRatio);
      if (!rect) return root.native.snapshot(width, height, scale);
      return root.native.snapshotRect(width, height, scale, rect.x, rect.y, rect.width, rect.height);
    },
    makePicture: () => {
      const { width, height } = untracked(size);
      return root.native.picture(width, height);
    },
    redraw: request,
    getSize: () => untracked(size),
  };

  adopt(root, childrenOf(props));
  root.onChange = request;
  setRef(untracked(() => own.ref), canvas);
  effect(() => {
    if (gone) return;
    host.setDeviceIndependentFonts(id, Boolean(own.deviceIndependentFonts));
    request();
  });
  cleanup(() => {
    gone = true;
    root.onChange = null;
    setRef(untracked(() => own.ref), null);
    host.release(id);
  });

  return (
    <View {...rest}>
      <View
        style={{ flex: 1 }}
        onLayout={(e) => {
          const { width, height } = e.bounds.size;
          const last = untracked(size);
          if (gone || (last.width === width && last.height === height)) return;
          size.set({ width, height });
          own.onSize?.({ width, height });
          request();
        }}
      >
        {isWeb ? (
          <CanvasHost id={id} redraw={request} />
        ) : hasGpuView ? (
          <SkiaView canvas={id} style={{ flex: 1 }} />
        ) : (
          <SkiaImage canvas={id} frame={frame()} width={size().width} height={size().height} scale={pixelRatio()} />
        )}
      </View>
    </View>
  );
}

export function drawAsImage(element: JSX.Element, size: SkSize, scale = 1): SkImage {
  const root = new SceneNode("Group");
  adopt(root, element);
  const image = root.native.snapshot(size.width, size.height, scale);
  for (const error of root.native.errors) console.warn(`drawAsImage: ${error}`);
  return image;
}

export function useTexture(element: JSX.Element, size: SkSize): Accessor<SkImage | null> {
  const root = new SceneNode("Group");
  const texture = signal<SkImage | null>(null);
  let queued = false;
  let gone = false;
  const draw = () => {
    queued = false;
    if (gone) return;
    const image = root.native.snapshot(size.width, size.height, 1);
    for (const error of root.native.errors) console.warn(`useTexture: ${error}`);
    texture.set(image.makeTextureImage());
  };
  adopt(root, element);
  root.onChange = () => {
    if (queued || gone) return;
    queued = true;
    queueMicrotask(draw);
  };
  whenLoaded(draw);
  cleanup(() => {
    gone = true;
    root.onChange = null;
  });
  return texture;
}

export function drawAsPicture(element: JSX.Element, size: SkSize): SkPicture {
  const root = new SceneNode("Group");
  adopt(root, element);
  return root.native.picture(size.width, size.height);
}
