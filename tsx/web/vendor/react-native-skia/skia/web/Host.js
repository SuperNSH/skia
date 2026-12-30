function _defineProperty(e, r, t) { return (r = _toPropertyKey(r)) in e ? Object.defineProperty(e, r, { value: t, enumerable: !0, configurable: !0, writable: !0 }) : e[r] = t, e; }
function _toPropertyKey(t) { var i = _toPrimitive(t, "string"); return "symbol" == typeof i ? i : i + ""; }
function _toPrimitive(t, r) { if ("object" != typeof t || !t) return t; var e = t[Symbol.toPrimitive]; if (void 0 !== e) { var i = e.call(t, r || "default"); if ("object" != typeof i) return i; throw new TypeError("@@toPrimitive must return a primitive value."); } return ("string" === r ? String : Number)(t); }
import { SkiaError } from "../types/Errors";
export const throwNotImplementedOnRNWeb = () => {
  if (typeof jest !== "undefined") {
    return jest.fn();
  }
  throw new SkiaError("Not implemented on React Native Web", "NotSupportedError");
};
export class Host {
  constructor(CanvasKit) {
    _defineProperty(this, "CanvasKit", void 0);
    this.CanvasKit = CanvasKit;
    // React's development build enumerates the properties of a changed prop,
    // and CanvasKit carries views of the whole WebAssembly heap.
    Object.defineProperty(this, "CanvasKit", {
      enumerable: false
    });
  }
}
export class BaseHostObject extends Host {
  constructor(CanvasKit, ref, typename) {
    super(CanvasKit);
    _defineProperty(this, "__typename__", void 0);
    _defineProperty(this, "ref", void 0);
    this.ref = ref;
    this.__typename__ = typename;
  }
  dispose() {
    this[Symbol.dispose]();
  }
  [Symbol.dispose]() {
    if (this.ref !== null && typeof this.ref === "object" && "delete" in this.ref && typeof this.ref.delete === "function") {
      // Renderer-owned and user-owned disposal can overlap (and emscripten
      // throws on double delete) — make disposing an already-deleted object
      // a no-op.
      const ref = this.ref;
      if (typeof ref.isDeleted === "function" && ref.isDeleted()) {
        return;
      }
      this.ref.delete();
    }
  }
}
export class HostObject extends BaseHostObject {
  static fromValue(value) {
    return value.ref;
  }
}
export const getEnum = (CanvasKit, name, v) => {
  const e = CanvasKit[name];
  if (typeof e !== "function") {
    throw new Error(`${name} is not an number`);
  }
  const result = Object.values(e).find(entry => entry !== null && typeof entry === "object" && "value" in entry && entry.value === v);
  if (!result) {
    throw new Error(`Enum ${name} does not have value ${v} on React Native Web`);
  }
  return result;
};
export const optEnum = (CanvasKit, name, v) => {
  return v === undefined ? undefined : getEnum(CanvasKit, name, v);
};
//# sourceMappingURL=Host.js.map