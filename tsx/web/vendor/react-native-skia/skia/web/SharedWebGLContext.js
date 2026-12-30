function _defineProperty(e, r, t) { return (r = _toPropertyKey(r)) in e ? Object.defineProperty(e, r, { value: t, enumerable: !0, configurable: !0, writable: !0 }) : e[r] = t, e; }
function _toPropertyKey(t) { var i = _toPrimitive(t, "string"); return "symbol" == typeof i ? i : i + ""; }
function _toPrimitive(t, r) { if ("object" != typeof t || !t) return t; var e = t[Symbol.toPrimitive]; if (void 0 !== e) { var i = e.call(t, r || "default"); if ("object" != typeof i) return i; throw new TypeError("@@toPrimitive must return a primitive value."); } return ("string" === r ? String : Number)(t); }
/* global OffscreenCanvas */

import { SkiaSurfaceUnavailableError } from "../types/Errors";
import { JsiSkSurface } from "./JsiSkSurface";

// One WebGL context per CanvasKit instance, shared by every <Canvas> on the
// page (SkiaWebRenderer) and every offscreen surface (JsiSkSurfaceFactory).
//
// Browsers cap the number of live WebGL contexts per page (16 in Chrome,
// which then evicts the oldest one, visible or not), and a context per
// <canvas> element and per offscreen surface used to run into that cap. The
// shared context lives on a canvas of its own that is never shown: a view
// draws its frame on that canvas's drawing buffer and copies it onto its own
// element (present()), an offscreen surface is a texture. Sharing also lets
// the snapshot of any surface be drawn on any other, which a texture from
// another context can't be.
//
// The drawing buffer only ever grows, to the largest view so far, and a view
// draws in its bottom-left corner: resizing the buffer reallocates it, which
// costs about 0.7 ms. Copying a corner out of it takes the JS thread about
// 0.01 ms where the 2D canvas is GPU accelerated; the rest of the cost is in
// the browser's GPU process. Where it is not accelerated, the copy can wait
// for the GPU: 0.5 ms each with ten views (measured on Chrome, Apple M5 Max).
//
// What is left to lose the context is a GPU reset (or WEBGL_lose_context, in
// tests). The browser restores it once it can, provided the loss was
// acknowledged (preventDefault on webglcontextlost). Everything built on the
// context is gone by then and gets rebuilt: the views repaint through
// onRestored(), and an offscreen surface the app kept reports itself dead
// (see JsiSkSurface).

/**
 * Tells whether the context a surface was built on is still the live one.
 */

// Unregisters a context from CanvasKit's registry, which otherwise retains
// the canvas (and, for an element, its detached DOM tree) forever (#3924).
export const deleteContextHandle = (CanvasKit, handle) => {
  CanvasKit.deleteContext(handle);
  // Making the now-deleted handle current clears CanvasKit's current-context
  // globals (GLctx/Module.ctx), which would otherwise keep referencing the
  // context until another one becomes current. With a deleted handle this is
  // a no-op that returns null without creating anything.
  CanvasKit.MakeWebGLContext(handle);
};

// A render target is a texture of its own and a view's frame is handed over
// right after it is drawn: the canvas only has to exist, its size is set by
// whatever is being drawn.
const makeSharedCanvas = () => {
  if (typeof OffscreenCanvas !== "undefined") {
    return new OffscreenCanvas(1, 1);
  }
  if (typeof document !== "undefined") {
    return document.createElement("canvas");
  }
  return null;
};

// The WebGL context getters of the two canvas kinds are the same.
const getGL = canvas => {
  var _element$getContext;
  const element = canvas;
  return (_element$getContext = element.getContext("webgl2")) !== null && _element$getContext !== void 0 ? _element$getContext : element.getContext("webgl");
};

// Surfaces on the drawing buffer are kept per size: a page that animates views
// of different sizes reuses them every frame. Building one blocks the JS thread
// for about 0.45 ms, and views that draw in turn miss on every draw once there
// are more sizes than this, so it is well above what a page animates at once.
// The surfaces wrap the drawing buffer: they own no pixels.
const MAX_SCREENS = 64;
export class SharedWebGLContext {
  constructor(CanvasKit, canvas) {
    this.CanvasKit = CanvasKit;
    this.canvas = canvas;
    _defineProperty(this, "gl", void 0);
    _defineProperty(this, "handle", 0);
    _defineProperty(this, "grContext", null);
    // Counts the GrDirectContexts built so far: a surface built on an earlier
    // one is dead.
    _defineProperty(this, "generation", 0);
    // The surfaces wrapping the drawing buffer, by "width x height", least
    // recently used first.
    _defineProperty(this, "screens", new Map());
    _defineProperty(this, "restoreListeners", new Set());
    // A failing surface fails on every frame: say so once.
    _defineProperty(this, "warnedAboutSurface", false);
    const handle = this.createHandle();
    // CanvasKit just created the context (with the attributes it wants);
    // asking for it again hands back the same object.
    const gl = getGL(canvas);
    if (!gl) {
      deleteContextHandle(CanvasKit, handle);
      throw new SkiaSurfaceUnavailableError("Could not create a WebGL context", "webgl");
    }
    this.gl = gl;
    this.build(handle);
    const target = canvas;
    target.addEventListener("webglcontextlost", event => {
      // Browsers only restore a lost context if the page asked for it by
      // cancelling the event.
      event.preventDefault();
      this.release();
    });
    target.addEventListener("webglcontextrestored", () => {
      this.build(this.createHandle());
      this.restoreListeners.forEach(listener => listener());
    });
  }

  // Registers the canvas's context with CanvasKit, creating the context the
  // first time. Emscripten enables the extensions and caches their objects
  // per registration, and a context loss invalidates both: a restored
  // context is registered anew.
  createHandle() {
    const handle = this.CanvasKit.GetWebGLContext(this.canvas);
    if (!handle) {
      throw new SkiaSurfaceUnavailableError("Could not create a WebGL context", "webgl");
    }
    return handle;
  }
  build(handle) {
    let grContext = null;
    try {
      grContext = this.CanvasKit.MakeWebGLContext(handle);
    } finally {
      if (!grContext) {
        // Whether it returned null or threw, don't leave the registry
        // holding on to the canvas.
        deleteContextHandle(this.CanvasKit, handle);
      }
    }
    if (!grContext) {
      throw new SkiaSurfaceUnavailableError("Could not create a graphics context", "graphics");
    }
    this.handle = handle;
    this.grContext = grContext;
    this.generation++;
    // Wide gamut where the display has it. Surfaces stay tagged sRGB, so
    // their colors land in the buffer as they are and the display shows its
    // own primaries for them.
    this.gl.drawingBufferColorSpace = "display-p3";
  }

  // Frees everything built on the context. The GL objects are already gone
  // when the browser took the context away; what is released here is what
  // CanvasKit and Skia hold.
  release() {
    if (this.grContext) {
      this.grContext.releaseResourcesAndAbandonContext();
    }
    this.deleteScreens();
    if (this.grContext) {
      this.grContext.delete();
      this.grContext = null;
    }
    if (this.handle) {
      deleteContextHandle(this.CanvasKit, this.handle);
      this.handle = 0;
    }
  }

  /**
   * The graphics context to build surfaces on, or null while the WebGL
   * context is lost (the browser restores it, see onRestored()).
   */
  getGrContext() {
    // Between the loss and its event, the context is gone but not released
    // yet: nothing can be built on it either way.
    if (!this.grContext || this.gl.isContextLost()) {
      return null;
    }
    return this.grContext;
  }
  deleteScreens() {
    this.screens.forEach(screen => screen.ref.delete());
    this.screens.clear();
  }

  /**
   * A surface of the given size on the canvas's drawing buffer, in its
   * bottom-left corner. The buffer holds one frame at a time: draw, flush,
   * then present() it before the next draw.
   *
   * Null when there is nothing to draw on: the context is lost, or it can't
   * make a surface of that size (larger than the GPU allows, say).
   */
  acquireScreen(width, height) {
    const grContext = this.getGrContext();
    if (!grContext) {
      return null;
    }
    const {
      canvas,
      screens
    } = this;
    if (canvas.width < width || canvas.height < height) {
      // Sizing the canvas reallocates the buffer: the surfaces on it are
      // rebuilt.
      this.deleteScreens();
      canvas.width = Math.max(canvas.width, width);
      canvas.height = Math.max(canvas.height, height);
    }
    const key = `${width}x${height}`;
    const known = screens.get(key);
    if (known) {
      // Back to the end of the map: the sizes in use outlive the ones a resize
      // went through.
      screens.delete(key);
      screens.set(key, known);
      return known;
    }
    const surface = this.CanvasKit.MakeOnScreenGLSurface(grContext, width, height, this.CanvasKit.ColorSpace.SRGB);
    if (!surface) {
      // Not thrown: a view draws from a microtask or a ResizeObserver
      // callback, where an error reaches neither the app's code nor a React
      // error boundary. The view keeps its frame, like it does while the
      // context is lost, and tries again on its next draw.
      if (!this.warnedAboutSurface) {
        this.warnedAboutSurface = true;
        console.warn(`[react-native-skia] Could not create a ${width}x${height} surface on the WebGL context: the canvas stays blank.`);
      }
      return null;
    }
    if (screens.size === MAX_SCREENS) {
      const leastRecent = screens.keys().next().value;
      screens.get(leastRecent).ref.delete();
      screens.delete(leastRecent);
    }
    const screen = new JsiSkSurface(this.CanvasKit, surface);
    screens.set(key, screen);
    return screen;
  }

  /**
   * Copies the frame just drawn on a surface of that size onto a view's
   * element.
   */
  present(ctx, width, height) {
    const {
      canvas
    } = this;
    ctx.drawImage(canvas, 0, canvas.height - height, width, height, 0, 0, width, height);
  }

  /**
   * A lease on the current context, for a surface built on it now.
   */
  lease() {
    const {
      generation
    } = this;
    return {
      isAlive: () => generation === this.generation && this.getGrContext() !== null
    };
  }

  /**
   * Calls the listener each time the context was lost and is back, with
   * everything built on the old one gone. Returns the unsubscribe function.
   */
  onRestored(listener) {
    this.restoreListeners.add(listener);
    return () => {
      this.restoreListeners.delete(listener);
    };
  }
}
const contexts = new WeakMap();

/**
 * The context shared by the page, created on first use. Null where no canvas
 * can be made (Node), throws where WebGL is unavailable.
 */
export const getSharedWebGLContext = CanvasKit => {
  let shared = contexts.get(CanvasKit);
  if (!shared) {
    const canvas = makeSharedCanvas();
    if (!canvas) {
      return null;
    }
    shared = new SharedWebGLContext(CanvasKit, canvas);
    contexts.set(CanvasKit, shared);
  }
  return shared;
};

/**
 * The shared context if the page has made one already (test hook).
 */
export const peekSharedWebGLContext = CanvasKit => {
  var _contexts$get;
  return (_contexts$get = contexts.get(CanvasKit)) !== null && _contexts$get !== void 0 ? _contexts$get : null;
};
//# sourceMappingURL=SharedWebGLContext.js.map