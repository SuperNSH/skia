function _defineProperty(e, r, t) { return (r = _toPropertyKey(r)) in e ? Object.defineProperty(e, r, { value: t, enumerable: !0, configurable: !0, writable: !0 }) : e[r] = t, e; }
function _toPropertyKey(t) { var i = _toPrimitive(t, "string"); return "symbol" == typeof i ? i : i + ""; }
function _toPrimitive(t, r) { if ("object" != typeof t || !t) return t; var e = t[Symbol.toPrimitive]; if (void 0 !== e) { var i = e.call(t, r || "default"); if ("object" != typeof i) return i; throw new TypeError("@@toPrimitive must return a primitive value."); } return ("string" === r ? String : Number)(t); }
/**
 * The errors React Native Skia throws and rejects with.
 *
 * A factory never returns null to say it failed: it throws one of these, and
 * a promise rejects with one. `null` is kept for "no result" (a path
 * operation with an empty outcome, the end of an iteration), never for a
 * failure.
 *
 * `error.name` identifies an error on every runtime. `instanceof` holds on
 * the runtime that loaded the package (the React Native runtime, or the page
 * on the web); a worklet runtime gets plain errors that keep their `name`,
 * so code that may run in a worklet checks `name`, or uses
 * {@link isSkiaError}.
 */

/** The names of the errors below. */

/**
 * The non-enumerable property, set to `true`, that marks an error React
 * Native Skia raised, on every runtime: the classes below set it, and so does
 * native code when it builds an error on a runtime without them (a worklet
 * runtime, see cpp/jsi/NamedError.h). Unlike the name, it does not match a
 * DOMException of the same name (the `AbortError` of an aborted fetch).
 */
export const SkiaErrorBrand = "__rnskiaError";

/** The base class of the errors React Native Skia raises. */
export class SkiaError extends Error {
  constructor(message, name = "SkiaError") {
    super(message);
    this.name = name;
    Object.defineProperty(this, SkiaErrorBrand, {
      value: true
    });
    // Transpiled classes extending Error lose their prototype.
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/** What a {@link SkiaDecodeError} was decoding. */

/**
 * Bytes or text that cannot be decoded or parsed: an image, an SVG, a font,
 * a Lottie file, a serialized picture, an SVG path string.
 */
export class SkiaDecodeError extends SkiaError {
  constructor(message, format) {
    super(message, "SkiaDecodeError");
    _defineProperty(this, "format", void 0);
    this.format = format;
  }
}

/** One diagnostic of an SkSL compilation, like WebGPU's GPUCompilationMessage. */

/** SkSL that fails to compile, with its diagnostics. */
export class SkSLCompilationError extends SkiaError {
  constructor(message, messages) {
    super(message, "SkSLCompilationError");
    _defineProperty(this, "messages", void 0);
    this.messages = messages;
  }
}

/**
 * Invalid use the types cannot catch: a surface of size zero, pixel data
 * shorter than its image info, a texture without the usage it needs.
 */
export class SkiaValidationError extends SkiaError {
  constructor(message) {
    super(message, "SkiaValidationError");
  }
}

/** An allocation failed, on the GPU or the CPU. */
export class SkiaOutOfMemoryError extends SkiaError {
  constructor(message) {
    super(message, "SkiaOutOfMemoryError");
  }
}

/**
 * The device has no GPU Skia can render with (see `Skia.gpu`): the message
 * is `Skia.gpu.error`.
 */
export class SkiaGPUUnavailableError extends SkiaError {
  constructor(message) {
    super(message, "SkiaGPUUnavailableError");
  }
}

/** What a {@link SkiaSurfaceUnavailableError} could not get. */

/**
 * The browser would not give a drawing surface to render or present with:
 * no WebGL context (WebGL disabled or blocked, too many contexts on the
 * page), no graphics context on top of it, or no 2D context to present the
 * frame through. On the web only, where a view can fall back to an empty
 * state. Identify it by its class or name, never by its message, which may
 * change.
 */
export class SkiaSurfaceUnavailableError extends SkiaError {
  constructor(message, context) {
    super(message, "SkiaSurfaceUnavailableError");
    _defineProperty(this, "context", void 0);
    this.context = context;
  }
}

/** Skia or the graphics driver failed on its own. */
export class SkiaInternalError extends SkiaError {
  constructor(message) {
    super(message, "SkiaInternalError");
  }
}

/**
 * Whether `error` is one React Native Skia raised, optionally of the given
 * name. Works on every runtime, worklets included, as it reads the
 * {@link SkiaErrorBrand} rather than the class.
 */
export const isSkiaError = (error, name) => {
  "worklet";

  if (typeof error !== "object" || error === null || error[SkiaErrorBrand] !== true) {
    return false;
  }
  return name === undefined || error.name === name;
};

/**
 * The constructors native code builds its errors with, on the runtime that
 * loaded the package: `instanceof` then holds there. Each takes the message
 * and, for the errors that carry more, the extra field.
 */
export const SkiaErrorConstructors = {
  SkiaError: (message, name) => new SkiaError(message, name),
  SkiaDecodeError: (message, format) => new SkiaDecodeError(message, format),
  SkSLCompilationError: (message, messages) => new SkSLCompilationError(message, messages),
  SkiaValidationError: message => new SkiaValidationError(message),
  SkiaOutOfMemoryError: message => new SkiaOutOfMemoryError(message),
  SkiaGPUUnavailableError: message => new SkiaGPUUnavailableError(message),
  SkiaSurfaceUnavailableError: (message, context) => new SkiaSurfaceUnavailableError(message, context),
  SkiaInternalError: message => new SkiaInternalError(message)
};
//# sourceMappingURL=Errors.js.map