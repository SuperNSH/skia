export interface Context2d {
  globalCompositeOperation: string;
  putImageData(image: object, x: number, y: number): void;
}

export interface PageCanvas {
  width: number;
  height: number;
  readonly style: Record<string, string>;
  getContext(kind: "2d"): Context2d | null;
  remove(): void;
}

interface PageScript {
  src: string;
  onload: (() => void) | null;
  onerror: (() => void) | null;
}

interface PageElement {
  appendChild(child: PageCanvas | PageScript): void;
}

interface PageDocument {
  readonly head: PageElement;
  createElement(tag: "canvas"): PageCanvas;
  createElement(tag: "script"): PageScript;
  querySelector(selector: string): PageElement | null;
}

interface Realm {
  readonly document: PageDocument;
  readonly parent: Realm;
  readonly ImageData: new (pixels: Uint8ClampedArray, width: number, height: number) => object;
}

export const realm = globalThis as unknown as Realm;

// why: NSH runs an app's code in a hidden iframe and draws its views in the page around it.
export const page = (): PageDocument => realm.parent.document;
