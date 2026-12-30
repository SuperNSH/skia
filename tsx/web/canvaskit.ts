import { SkiaError } from "../errors";
import { realm } from "./dom";
import type { CanvasKit } from "./renderer";

const ASSETS = "asset:/@nsh-skia";

type Init = (options: { locateFile: (file: string) => string }) => Promise<CanvasKit>;

const runScript = (url: string): Promise<void> =>
  new Promise((resolve, reject) => {
    const script = realm.document.createElement("script");
    script.onload = () => resolve();
    script.onerror = () =>
      reject(new SkiaError("CanvasKit's script did not run: a Content-Security-Policy must allow blob: in script-src"));
    script.src = url;
    realm.document.head.appendChild(script);
  });

export const loadCanvasKit = async (): Promise<CanvasKit> => {
  const response = await fetch(`${ASSETS}/canvaskit.js`);
  if (!response.ok) throw new SkiaError(`CanvasKit's script is not in the app: ${response.status}`, "NotFoundError");
  // why: a browser does not know asset: URLs, so a script tag cannot load one.
  const url = URL.createObjectURL(new Blob([await response.text()], { type: "text/javascript" }));
  try {
    await runScript(url);
  } finally {
    URL.revokeObjectURL(url);
  }
  const { CanvasKitInit } = globalThis as unknown as { CanvasKitInit: Init };
  return CanvasKitInit({ locateFile: (file) => `${ASSETS}/${file}` });
};
