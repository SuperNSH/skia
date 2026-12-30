function _defineProperty(e, r, t) { return (r = _toPropertyKey(r)) in e ? Object.defineProperty(e, r, { value: t, enumerable: !0, configurable: !0, writable: !0 }) : e[r] = t, e; }
function _toPropertyKey(t) { var i = _toPrimitive(t, "string"); return "symbol" == typeof i ? i : i + ""; }
function _toPrimitive(t, r) { if ("object" != typeof t || !t) return t; var e = t[Symbol.toPrimitive]; if (void 0 !== e) { var i = e.call(t, r || "default"); if ("object" != typeof i) return i; throw new TypeError("@@toPrimitive must return a primitive value."); } return ("string" === r ? String : Number)(t); }
import { SkiaValidationError } from "../types/Errors";
import { HostObject } from "./Host";
import { JsiSkCanvas } from "./JsiSkCanvas";
import { JsiSkImage } from "./JsiSkImage";
import { JsiSkRect } from "./JsiSkRect";
export class JsiSkSurface extends HostObject {
  constructor(CanvasKit, ref,
  // The WebGL context a GPU surface was built on, if any: once the browser
  // took that context away, the surface is gone with it.
  lease) {
    super(CanvasKit, ref, "Surface");
    this.lease = lease;
    _defineProperty(this, "canvas", void 0);
  }
  assertAlive() {
    if (this.lease && !this.lease.isAlive()) {
      throw new Error("The WebGL context this surface was created on was lost: create a new surface.");
    }
  }
  [Symbol.dispose]() {
    this.ref.dispose();
  }
  flush(_sync) {
    this.assertAlive();
    // CanvasKit has no separate CPU sync; flush() is sufficient on the web backend.
    this.ref.flush();
  }
  flushAsync() {
    this.assertAlive();
    // CanvasKit reports no completion: the draws are with the browser.
    this.ref.flush();
    return Promise.resolve();
  }
  width() {
    return this.ref.width();
  }
  height() {
    return this.ref.height();
  }
  getCanvas() {
    this.assertAlive();
    // One wrapper per surface, as on native: every call hands back the same
    // canvas.
    if (!this.canvas) {
      this.canvas = new JsiSkCanvas(this.CanvasKit, this.ref.getCanvas());
    }
    return this.canvas;
  }
  asImage() {
    // CanvasKit has no image sharing the backing of a surface.
    return this.makeImageSnapshot();
  }
  makeImageSnapshot(bounds, outputImage) {
    this.assertAlive();
    const image = this.ref.makeImageSnapshot(bounds ? Array.from(JsiSkRect.fromValue(this.CanvasKit, bounds)) : undefined);
    // Typed as non-nullable, but null when Skia cannot make the snapshot
    // (bounds outside of the surface): outputImage then keeps its previous
    // content, as on native.
    if (!image) {
      throw new SkiaValidationError("makeImageSnapshot: the bounds lie outside of the surface");
    }
    if (outputImage) {
      outputImage.ref = image;
    }
    return new JsiSkImage(this.CanvasKit, image);
  }
}
//# sourceMappingURL=JsiSkSurface.js.map