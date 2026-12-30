import { pixelRatio, untracked } from "nsh";
import type { SkImage, SkPicture } from "../native";
import { surfaces } from "./host";
import { web } from "./load";

export class WebNode {
  readonly type: string;
  readonly props: Record<string, unknown> = {};
  children: readonly WebNode[] = [];
  errors: readonly string[] = [];

  constructor(kind: string) {
    this.type = `sk${kind}`;
  }

  set(name: string, value: unknown): void {
    if (value === null) delete this.props[name];
    else this.props[name] = value;
  }

  setChildren(children: readonly WebNode[]): void {
    this.children = children;
  }

  picture(width: number, height: number): SkPicture {
    return web().picture(this, { width, height });
  }

  snapshot(width: number, height: number, scale: number): SkImage {
    return this.snapshotRect(width, height, scale, 0, 0, width, height);
  }

  snapshotRect(
    width: number,
    height: number,
    scale: number,
    x: number,
    y: number,
    rectWidth: number,
    rectHeight: number,
  ): SkImage {
    const rect = { x, y, width: rectWidth, height: rectHeight };
    const { image, error } = web().snapshot(this, { width, height }, scale, rect);
    this.errors = error ? [error.message] : [];
    return image;
  }

  present(id: number, width: number, height: number): string[] | null {
    const error = surfaces.get(id)?.draw(this, { width, height }, untracked(pixelRatio));
    return error ? [error.message] : null;
  }
}
