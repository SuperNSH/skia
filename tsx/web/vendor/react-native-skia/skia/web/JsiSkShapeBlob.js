function _defineProperty(e, r, t) { return (r = _toPropertyKey(r)) in e ? Object.defineProperty(e, r, { value: t, enumerable: !0, configurable: !0, writable: !0 }) : e[r] = t, e; }
function _toPropertyKey(t) { var i = _toPrimitive(t, "string"); return "symbol" == typeof i ? i : i + ""; }
function _toPrimitive(t, r) { if ("object" != typeof t || !t) return t; var e = t[Symbol.toPrimitive]; if (void 0 !== e) { var i = e.call(t, r || "default"); if ("object" != typeof i) return i; throw new TypeError("@@toPrimitive must return a primitive value."); } return ("string" === r ? String : Number)(t); }
import { Host } from "./Host";

// The web implementation of Skia.ShapeBlob, with the semantics of
// cpp/rnskia/RNSkShapeBlob.h: one white sprite per distinct shape in an atlas
// image, one textured quad (six vertices) per shape tinted by its vertex
// color, drawn with one drawVertices call in kModulate.

const Kind = {
  Rect: 0,
  RRect: 1,
  Circle: 2
};
const VERTICES_PER_SHAPE = 6;
const MIN_SCALE_RATIO = 0.75;
const MAX_SCALE_RATIO = 1.5;
const MAX_SPRITE_PIXELS = 2048;
const ATLAS_ROW_WIDTH = 2048;
/** The largest singular value of [a b; c d]: rotation does not change it. */
export const shapeBlobDeviceScale = (a, b, c, d) => {
  const s = a * a + b * b + c * c + d * d;
  const det = a * d - b * c;
  const disc = Math.max(0, s * s - 4 * det * det);
  return Math.sqrt((s + Math.sqrt(disc)) / 2);
};

/**
 * Coverage of the pixel (px, py) of a cell whose shape occupies
 * [mx, mx + w] x [my, my + h], as in RNSkShapeBlob.h.
 */
export const shapeBlobCoverage = (kind, w, h, rx, ry, mx, my, px, py) => {
  if (w <= 0 || h <= 0) {
    return 0;
  }
  if (kind === Kind.Rect || kind === Kind.RRect && (rx <= 0 || ry <= 0)) {
    const ox = Math.max(0, Math.min(px + 1, mx + w) - Math.max(px, mx));
    const oy = Math.max(0, Math.min(py + 1, my + h) - Math.max(py, my));
    return Math.min(1, ox * oy);
  }
  const dx = px + 0.5 - (mx + w / 2);
  const dy = py + 0.5 - (my + h / 2);
  let d;
  if (kind === Kind.Circle) {
    d = Math.sqrt(dx * dx + dy * dy) - w / 2;
  } else {
    const bx = w / 2;
    const by = h / 2;
    const rrx = Math.min(rx, bx);
    const rry = Math.min(ry, by);
    const ax = Math.abs(dx);
    const ay = Math.abs(dy);
    const kx = bx - rrx;
    const ky = by - rry;
    if (ax > kx && ay > ky) {
      const qx = ax - kx;
      const qy = ay - ky;
      if (rrx === rry) {
        d = Math.sqrt(qx * qx + qy * qy) - rrx;
      } else {
        const f = qx * qx / (rrx * rrx) + qy * qy / (rry * rry) - 1;
        const gx = 2 * qx / (rrx * rrx);
        const gy = 2 * qy / (rry * rry);
        const g = Math.sqrt(gx * gx + gy * gy);
        d = g > 0 ? f / g : -Math.min(rrx, rry);
      }
    } else {
      d = Math.max(ax - bx, ay - by);
    }
  }
  return Math.min(1, Math.max(0, 0.5 - d));
};

// SkColor (unpremultiplied ARGB) from a color in [0, 1], truncated like
// SkColorSetARGB(a * 255, ...) on native.
const colorToInt = color => ((color[3] * 255 & 0xff) << 24 | (color[0] * 255 & 0xff) << 16 | (color[1] * 255 & 0xff) << 8 | color[2] * 255 & 0xff) >>> 0;
export class JsiSkShapeBlob extends Host {
  constructor(CanvasKit, options) {
    super(CanvasKit);
    _defineProperty(this, "__typename__", "ShapeBlob");
    _defineProperty(this, "fixedScale", void 0);
    _defineProperty(this, "sprites", []);
    _defineProperty(this, "spriteIds", new Map());
    _defineProperty(this, "n", 0);
    _defineProperty(this, "anchors", new Float32Array(0));
    _defineProperty(this, "spriteOf", new Uint32Array(0));
    _defineProperty(this, "positions", new Float32Array(0));
    _defineProperty(this, "texs", new Float32Array(0));
    _defineProperty(this, "colors", new Uint32Array(0));
    _defineProperty(this, "laidOut", false);
    _defineProperty(this, "requestedScale", 0);
    _defineProperty(this, "rasterScale", 0);
    _defineProperty(this, "verticesDirty", true);
    _defineProperty(this, "vertices", null);
    _defineProperty(this, "image", null);
    _defineProperty(this, "shader", null);
    const scale = options === null || options === void 0 ? void 0 : options.rasterScale;
    this.fixedScale = typeof scale === "number" && scale > 0 ? scale : 0;
  }
  get count() {
    return this.n;
  }
  addRect(rect, color) {
    const x = Math.min(rect.x, rect.x + rect.width);
    const y = Math.min(rect.y, rect.y + rect.height);
    return this.add(Kind.Rect, x, y, Math.abs(rect.width), Math.abs(rect.height), 0, 0, color);
  }
  addRRect(rrect, color) {
    const {
      rect
    } = rrect;
    const x = Math.min(rect.x, rect.x + rect.width);
    const y = Math.min(rect.y, rect.y + rect.height);
    return this.add(Kind.RRect, x, y, Math.abs(rect.width), Math.abs(rect.height), rrect.rx, rrect.ry, color);
  }
  addCircle(cx, cy, r, color) {
    const d = 2 * Math.max(0, r);
    return this.add(Kind.Circle, cx, cy, d, d, 0, 0, color);
  }
  setPosition(index, x, y) {
    this.checkIndex(index, "setPosition");
    this.anchors[index * 2] = x;
    this.anchors[index * 2 + 1] = y;
    if (this.laidOut) {
      this.writePositions(index);
    }
    this.verticesDirty = true;
  }
  setColor(index, color) {
    this.checkIndex(index, "setColor");
    const at = index * VERTICES_PER_SHAPE;
    this.colors.fill(colorToInt(color), at, at + VERTICES_PER_SHAPE);
    this.verticesDirty = true;
  }

  /** Draws every shape with one drawVertices call (canvas.drawShapes). */
  draw(canvas, paint) {
    if (this.n === 0) {
      return;
    }
    const m = canvas.getLocalToDevice();
    const perspective = m[12] !== 0 || m[13] !== 0 || m[15] !== 1;
    const deviceScale = perspective ? -1 : shapeBlobDeviceScale(m[0], m[1], m[4], m[5]);
    const scale = this.scaleToRasterize(deviceScale);
    if (scale > 0 || this.shader === null) {
      this.rasterize(scale > 0 ? scale : this.rasterScale || 1);
    }
    if (this.verticesDirty || this.vertices === null) {
      var _this$vertices;
      (_this$vertices = this.vertices) === null || _this$vertices === void 0 || _this$vertices.delete();
      const count = this.n * VERTICES_PER_SHAPE;
      this.vertices = this.CanvasKit.MakeVertices(this.CanvasKit.VertexMode.Triangles, this.positions.subarray(0, count * 2), this.texs.subarray(0, count * 2), this.colors.subarray(0, count));
      this.verticesDirty = false;
    }
    const p = paint ? paint.copy() : new this.CanvasKit.Paint();
    p.setStyle(this.CanvasKit.PaintStyle.Fill);
    p.setPathEffect(null);
    p.setMaskFilter(null);
    p.setShader(this.shader);
    canvas.drawVertices(this.vertices, this.CanvasKit.BlendMode.Modulate, p);
    p.delete();
  }
  dispose() {
    this[Symbol.dispose]();
  }
  [Symbol.dispose]() {
    var _this$vertices2, _this$shader, _this$image;
    (_this$vertices2 = this.vertices) === null || _this$vertices2 === void 0 || _this$vertices2.delete();
    (_this$shader = this.shader) === null || _this$shader === void 0 || _this$shader.delete();
    (_this$image = this.image) === null || _this$image === void 0 || _this$image.delete();
    this.vertices = null;
    this.shader = null;
    this.image = null;
    this.laidOut = false;
  }
  static fromValue(value) {
    return value;
  }
  checkIndex(index, method) {
    if (!(index >= 0 && index < this.n)) {
      throw new RangeError(`ShapeBlob.${method}: index ${index} is out of range`);
    }
  }
  add(kind, x, y, width, height, rx, ry, color) {
    const key = `${kind}:${width}:${height}:${rx}:${ry}`;
    let sprite = this.spriteIds.get(key);
    if (sprite === undefined) {
      sprite = this.sprites.length;
      this.sprites.push({
        kind,
        width,
        height,
        rx,
        ry,
        u: 0,
        v: 0,
        cw: 0,
        ch: 0,
        left: 0,
        top: 0,
        marginX: 0,
        marginY: 0
      });
      this.spriteIds.set(key, sprite);
      // A new sprite needs a new atlas.
      this.laidOut = false;
    }
    const index = this.n;
    this.reserve(index + 1);
    this.n++;
    this.anchors[index * 2] = x;
    this.anchors[index * 2 + 1] = y;
    this.spriteOf[index] = sprite;
    const at = index * VERTICES_PER_SHAPE;
    this.colors.fill(colorToInt(color), at, at + VERTICES_PER_SHAPE);
    if (this.laidOut) {
      this.writeQuad(index);
    }
    this.verticesDirty = true;
    return index;
  }
  reserve(count) {
    if (count <= this.spriteOf.length) {
      return;
    }
    const capacity = Math.max(count, this.spriteOf.length * 2, 16);
    const grow = (array, size, make) => {
      const next = make(size);
      next.set(array);
      return next;
    };
    const vertices = capacity * VERTICES_PER_SHAPE;
    this.anchors = grow(this.anchors, capacity * 2, s => new Float32Array(s));
    this.spriteOf = grow(this.spriteOf, capacity, s => new Uint32Array(s));
    this.positions = grow(this.positions, vertices * 2, s => new Float32Array(s));
    this.texs = grow(this.texs, vertices * 2, s => new Float32Array(s));
    this.colors = grow(this.colors, vertices, s => new Uint32Array(s));
  }
  scaleToRasterize(deviceScale) {
    let target = this.fixedScale > 0 ? this.fixedScale : deviceScale;
    if (!(target > 0) || !Number.isFinite(target)) {
      if (this.laidOut) {
        return 0;
      }
      target = 1;
    }
    if (!this.laidOut) {
      return target;
    }
    if (this.fixedScale > 0) {
      return 0;
    }
    if (target < this.requestedScale * MIN_SCALE_RATIO || target > this.requestedScale * MAX_SCALE_RATIO) {
      return target;
    }
    return 0;
  }
  rasterize(requestedScale) {
    var _this$shader2, _this$image2, _this$image$makeShade, _this$image3;
    let maxSide = 0;
    for (const s of this.sprites) {
      maxSide = Math.max(maxSide, s.width, s.height);
    }
    let scale = requestedScale;
    if (maxSide * scale > MAX_SPRITE_PIXELS) {
      scale = MAX_SPRITE_PIXELS / maxSide;
    }
    this.requestedScale = requestedScale;
    this.rasterScale = scale;
    // Shelf packing, in insertion order (Math.fround: the native layout is in
    // float).
    let x = 0;
    let y = 0;
    let rowHeight = 0;
    let width = 0;
    for (const s of this.sprites) {
      const w = Math.fround(s.width * scale);
      const h = Math.fround(s.height * scale);
      const cw = Math.ceil(w) + 2;
      const ch = Math.ceil(h) + 2;
      if (x > 0 && x + cw > ATLAS_ROW_WIDTH) {
        x = 0;
        y += rowHeight;
        rowHeight = 0;
      }
      s.u = x;
      s.v = y;
      s.cw = cw;
      s.ch = ch;
      s.marginX = (cw - w) / 2;
      s.marginY = (ch - h) / 2;
      s.left = s.kind === Kind.Circle ? -cw / 2 / scale : -s.marginX / scale;
      s.top = s.kind === Kind.Circle ? -ch / 2 / scale : -s.marginY / scale;
      x += cw;
      rowHeight = Math.max(rowHeight, ch);
      width = Math.max(width, x);
    }
    const atlasWidth = Math.max(width, 1);
    const atlasHeight = Math.max(y + rowHeight, 1);
    const pixels = new Uint8Array(atlasWidth * atlasHeight * 4);
    for (const s of this.sprites) {
      const w = Math.fround(s.width * scale);
      const h = Math.fround(s.height * scale);
      for (let py = 0; py < s.ch; py++) {
        for (let px = 0; px < s.cw; px++) {
          const cov = shapeBlobCoverage(s.kind, w, h, s.rx * scale, s.ry * scale, s.marginX, s.marginY, px, py);
          const value = Math.round(cov * 255);
          const at = ((s.v + py) * atlasWidth + s.u + px) * 4;
          pixels[at] = value;
          pixels[at + 1] = value;
          pixels[at + 2] = value;
          pixels[at + 3] = value;
        }
      }
    }
    (_this$shader2 = this.shader) === null || _this$shader2 === void 0 || _this$shader2.delete();
    (_this$image2 = this.image) === null || _this$image2 === void 0 || _this$image2.delete();
    this.image = this.CanvasKit.MakeImage({
      width: atlasWidth,
      height: atlasHeight,
      alphaType: this.CanvasKit.AlphaType.Premul,
      colorType: this.CanvasKit.ColorType.RGBA_8888,
      colorSpace: this.CanvasKit.ColorSpace.SRGB
    }, pixels, atlasWidth * 4);
    this.shader = (_this$image$makeShade = (_this$image3 = this.image) === null || _this$image3 === void 0 ? void 0 : _this$image3.makeShaderOptions(this.CanvasKit.TileMode.Clamp, this.CanvasKit.TileMode.Clamp, this.CanvasKit.FilterMode.Linear, this.CanvasKit.MipmapMode.None)) !== null && _this$image$makeShade !== void 0 ? _this$image$makeShade : null;
    this.laidOut = true;
    for (let i = 0; i < this.n; i++) {
      this.writeQuad(i);
    }
    this.verticesDirty = true;
  }

  // Direct writes: setPosition runs per frame and must not allocate.
  writePositions(index) {
    const s = this.sprites[this.spriteOf[index]];
    const l = this.anchors[index * 2] + s.left;
    const t = this.anchors[index * 2 + 1] + s.top;
    const r = l + s.cw / this.rasterScale;
    const b = t + s.ch / this.rasterScale;
    writeTriangles(this.positions, index * VERTICES_PER_SHAPE * 2, l, t, r, b);
  }
  writeQuad(index) {
    this.writePositions(index);
    const s = this.sprites[this.spriteOf[index]];
    writeTriangles(this.texs, index * VERTICES_PER_SHAPE * 2, s.u, s.v, s.u + s.cw, s.v + s.ch);
  }
}

// The quad (l, t, r, b) as the triangles (0, 1, 2) and (0, 2, 3).
const writeTriangles = (out, at, l, t, r, b) => {
  out[at] = l;
  out[at + 1] = t;
  out[at + 2] = r;
  out[at + 3] = t;
  out[at + 4] = r;
  out[at + 5] = b;
  out[at + 6] = l;
  out[at + 7] = t;
  out[at + 8] = r;
  out[at + 9] = b;
  out[at + 10] = l;
  out[at + 11] = b;
};
//# sourceMappingURL=JsiSkShapeBlob.js.map