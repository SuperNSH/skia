const NAMED: Readonly<Record<string, number>> = {
  aliceblue: 0xf0f8ffff,
  antiquewhite: 0xfaebd7ff,
  aqua: 0x00ffffff,
  aquamarine: 0x7fffd4ff,
  azure: 0xf0ffffff,
  beige: 0xf5f5dcff,
  bisque: 0xffe4c4ff,
  black: 0x000000ff,
  blanchedalmond: 0xffebcdff,
  blue: 0x0000ffff,
  blueviolet: 0x8a2be2ff,
  brown: 0xa52a2aff,
  burlywood: 0xdeb887ff,
  cadetblue: 0x5f9ea0ff,
  chartreuse: 0x7fff00ff,
  chocolate: 0xd2691eff,
  coral: 0xff7f50ff,
  cornflowerblue: 0x6495edff,
  cornsilk: 0xfff8dcff,
  crimson: 0xdc143cff,
  cyan: 0x00ffffff,
  darkblue: 0x00008bff,
  darkcyan: 0x008b8bff,
  darkgoldenrod: 0xb8860bff,
  darkgray: 0xa9a9a9ff,
  darkgreen: 0x006400ff,
  darkgrey: 0xa9a9a9ff,
  darkkhaki: 0xbdb76bff,
  darkmagenta: 0x8b008bff,
  darkolivegreen: 0x556b2fff,
  darkorange: 0xff8c00ff,
  darkorchid: 0x9932ccff,
  darkred: 0x8b0000ff,
  darksalmon: 0xe9967aff,
  darkseagreen: 0x8fbc8fff,
  darkslateblue: 0x483d8bff,
  darkslategray: 0x2f4f4fff,
  darkslategrey: 0x2f4f4fff,
  darkturquoise: 0x00ced1ff,
  darkviolet: 0x9400d3ff,
  deeppink: 0xff1493ff,
  deepskyblue: 0x00bfffff,
  dimgray: 0x696969ff,
  dimgrey: 0x696969ff,
  dodgerblue: 0x1e90ffff,
  firebrick: 0xb22222ff,
  floralwhite: 0xfffaf0ff,
  forestgreen: 0x228b22ff,
  fuchsia: 0xff00ffff,
  gainsboro: 0xdcdcdcff,
  ghostwhite: 0xf8f8ffff,
  gold: 0xffd700ff,
  goldenrod: 0xdaa520ff,
  gray: 0x808080ff,
  green: 0x008000ff,
  greenyellow: 0xadff2fff,
  grey: 0x808080ff,
  honeydew: 0xf0fff0ff,
  hotpink: 0xff69b4ff,
  indianred: 0xcd5c5cff,
  indigo: 0x4b0082ff,
  ivory: 0xfffff0ff,
  khaki: 0xf0e68cff,
  lavender: 0xe6e6faff,
  lavenderblush: 0xfff0f5ff,
  lawngreen: 0x7cfc00ff,
  lemonchiffon: 0xfffacdff,
  lightblue: 0xadd8e6ff,
  lightcoral: 0xf08080ff,
  lightcyan: 0xe0ffffff,
  lightgoldenrodyellow: 0xfafad2ff,
  lightgray: 0xd3d3d3ff,
  lightgreen: 0x90ee90ff,
  lightgrey: 0xd3d3d3ff,
  lightpink: 0xffb6c1ff,
  lightsalmon: 0xffa07aff,
  lightseagreen: 0x20b2aaff,
  lightskyblue: 0x87cefaff,
  lightslategray: 0x778899ff,
  lightslategrey: 0x778899ff,
  lightsteelblue: 0xb0c4deff,
  lightyellow: 0xffffe0ff,
  lime: 0x00ff00ff,
  limegreen: 0x32cd32ff,
  linen: 0xfaf0e6ff,
  magenta: 0xff00ffff,
  maroon: 0x800000ff,
  mediumaquamarine: 0x66cdaaff,
  mediumblue: 0x0000cdff,
  mediumorchid: 0xba55d3ff,
  mediumpurple: 0x9370dbff,
  mediumseagreen: 0x3cb371ff,
  mediumslateblue: 0x7b68eeff,
  mediumspringgreen: 0x00fa9aff,
  mediumturquoise: 0x48d1ccff,
  mediumvioletred: 0xc71585ff,
  midnightblue: 0x191970ff,
  mintcream: 0xf5fffaff,
  mistyrose: 0xffe4e1ff,
  moccasin: 0xffe4b5ff,
  navajowhite: 0xffdeadff,
  navy: 0x000080ff,
  oldlace: 0xfdf5e6ff,
  olive: 0x808000ff,
  olivedrab: 0x6b8e23ff,
  orange: 0xffa500ff,
  orangered: 0xff4500ff,
  orchid: 0xda70d6ff,
  palegoldenrod: 0xeee8aaff,
  palegreen: 0x98fb98ff,
  paleturquoise: 0xafeeeeff,
  palevioletred: 0xdb7093ff,
  papayawhip: 0xffefd5ff,
  peachpuff: 0xffdab9ff,
  peru: 0xcd853fff,
  pink: 0xffc0cbff,
  plum: 0xdda0ddff,
  powderblue: 0xb0e0e6ff,
  purple: 0x800080ff,
  rebeccapurple: 0x663399ff,
  red: 0xff0000ff,
  rosybrown: 0xbc8f8fff,
  royalblue: 0x4169e1ff,
  saddlebrown: 0x8b4513ff,
  salmon: 0xfa8072ff,
  sandybrown: 0xf4a460ff,
  seagreen: 0x2e8b57ff,
  seashell: 0xfff5eeff,
  sienna: 0xa0522dff,
  silver: 0xc0c0c0ff,
  skyblue: 0x87ceebff,
  slateblue: 0x6a5acdff,
  slategray: 0x708090ff,
  slategrey: 0x708090ff,
  snow: 0xfffafaff,
  springgreen: 0x00ff7fff,
  steelblue: 0x4682b4ff,
  tan: 0xd2b48cff,
  teal: 0x008080ff,
  thistle: 0xd8bfd8ff,
  tomato: 0xff6347ff,
  turquoise: 0x40e0d0ff,
  violet: 0xee82eeff,
  wheat: 0xf5deb3ff,
  white: 0xffffffff,
  whitesmoke: 0xf5f5f5ff,
  yellow: 0xffff00ff,
  yellowgreen: 0x9acd32ff,
};

const f32 = Math.fround;
const BY_255 = f32(1 / 255);
const DEGREES_PER_RADIAN = f32(180 / Math.PI);
const GRADIANS = f32(0.9);
const PRINTABLE = /^[\x20-\x7e]*$/;
const NUMBER = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;
const HEX = /^[0-9a-fA-F]*$/;

type Rgba = [number, number, number, number];

const number = (s: string): number | null => {
  const t = s.trim();
  if (!NUMBER.test(t)) return null;
  const n = f32(Number(t));
  return Number.isFinite(n) ? n : null;
};

const amount = (s: string): number | null => {
  const t = s.trim();
  if (t.endsWith("%")) {
    const p = number(t.slice(0, -1));
    return p === null ? null : f32(p / 100);
  }
  return number(t);
};

const angle = (s: string): number | null => {
  const t = s.trim();
  const of = (suffix: string, scale: (n: number) => number) => {
    const n = number(t.slice(0, -suffix.length));
    return n === null ? null : scale(n);
  };
  if (t.endsWith("deg")) return of("deg", (n) => n);
  if (t.endsWith("grad")) return of("grad", (n) => f32(n * GRADIANS));
  if (t.endsWith("rad")) return of("rad", (n) => f32(n * DEGREES_PER_RADIAN));
  if (t.endsWith("turn")) return of("turn", (n) => f32(n * 360));
  const n = number(t);
  return n === 0 ? n : null;
};

const clampUnit = (v: number) => (v < 0 ? 0 : v > 1 ? 1 : v);

const byte = (v: number): number => {
  const x = f32(clampUnit(v) * 255);
  return Number.isNaN(x) ? 0 : Math.floor(x + 0.5);
};

const fromUnit = (r: number, g: number, b: number, a: number): Rgba => [byte(r), byte(g), byte(b), byte(a)];

const channels = (args: string): [string[], number] | null => {
  const slash = args.indexOf("/");
  const main = slash < 0 ? args : args.slice(0, slash);
  let alpha = slash < 0 ? null : args.slice(slash + 1).trim();
  const parts = main.includes(",") ? main.split(",").map((p) => p.trim()) : main.split(" ").filter((p) => p !== "");
  if (parts.length === 4 && alpha === null) alpha = parts.pop()!;
  if (parts.length !== 3) return null;
  if (alpha === null) return [parts, 1];
  const a = amount(alpha);
  return a === null ? null : [parts, clampUnit(a)];
};

const rgb = (args: string): Rgba | null => {
  const found = channels(args);
  if (!found) return null;
  const channel = (s: string) => {
    if (s.endsWith("%")) {
      const p = number(s.slice(0, -1));
      return p === null ? null : f32(p / 100);
    }
    const n = number(s);
    return n === null ? null : f32(n / 255);
  };
  const [r, g, b] = found[0].map(channel);
  return r === null || g === null || b === null ? null : fromUnit(r, g, b, found[1]);
};

const hsl = (args: string): Rgba | null => {
  const found = channels(args);
  if (!found) return null;
  const [c0, c1, c2] = found[0];
  let h = angle(c0) ?? number(c0);
  if (h === null) return null;
  h = h % 360;
  if (h < 0) h = f32(h + 360);
  const pct = (s: string) => {
    const n = number(s.endsWith("%") ? s.slice(0, -1) : s);
    return n === null ? null : clampUnit(f32(n / 100));
  };
  const s = pct(c1);
  const l = pct(c2);
  if (s === null || l === null) return null;
  const hue = f32(h / 30);
  const q = f32(s * Math.min(l, f32(1 - l)));
  const at = (n: number) => {
    const k = f32(f32(n + hue) % 12);
    const t = Math.max(-1, Math.min(1, Math.min(f32(k - 3), f32(9 - k))));
    return f32(l - f32(q * t));
  };
  return fromUnit(at(0), at(8), at(4), found[1]);
};

const hex = (digits: string): Rgba | null => {
  if (!HEX.test(digits)) return null;
  const v = digits.length > 0 ? parseInt(digits, 16) : 0;
  const nibble = (shift: number) => ((v >>> shift) & 0xf) * 0x11;
  switch (digits.length) {
    case 3:
      return [nibble(8), nibble(4), nibble(0), 0xff];
    case 4:
      return [nibble(12), nibble(8), nibble(4), nibble(0)];
    case 6:
      return [(v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff, 0xff];
    case 8:
      return [v >>> 24, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff];
    default:
      return null;
  }
};

const css = (text: string): Rgba | null => {
  const s = text.trim();
  if (s.startsWith("#")) return hex(s.slice(1));
  const open = s.indexOf("(");
  if (open >= 0) {
    if (!s.endsWith(")")) return null;
    const name = s.slice(0, open).trim().toLowerCase();
    const args = s.slice(open + 1, -1);
    if (name === "rgb" || name === "rgba") return rgb(args);
    if (name === "hsl" || name === "hsla") return hsl(args);
    return null;
  }
  const name = s.toLowerCase();
  if (name === "transparent") return [0, 0, 0, 0];
  const packed = Object.prototype.hasOwnProperty.call(NAMED, name) ? NAMED[name] : undefined;
  return packed === undefined ? null : [packed >>> 24, (packed >>> 16) & 0xff, (packed >>> 8) & 0xff, packed & 0xff];
};

const color = (r: number, g: number, b: number, a: number): Float32Array => {
  const out = new Float32Array(4);
  out[0] = r;
  out[1] = g;
  out[2] = b;
  out[3] = a > 0 ? Math.min(a, 1) : 0;
  return out;
};

const packed = (n: number): Float32Array => {
  let bits: number;
  if (Number.isNaN(n)) bits = 0;
  else if (n >= 2 ** 63) bits = 0xffffffff;
  else if (n <= -(2 ** 63)) bits = 0;
  else bits = ((Math.trunc(n) % 2 ** 32) + 2 ** 32) % 2 ** 32;
  const part = (shift: number) => f32(Math.floor(bits / 2 ** shift) % 256 * BY_255);
  return color(part(16), part(8), part(0), part(24));
};

const numbers = (list: readonly unknown[]): number[] | null => {
  const out: number[] = [];
  for (let i = 0; i < list.length; i++) {
    const n = list[i];
    if (typeof n !== "number") return null;
    out.push(n);
  }
  return out;
};

const FLOAT_VIEWS = [Float32Array, Float64Array, Uint16Array, Uint32Array, Int32Array];

export const parseColor = (value: unknown): Float32Array | null => {
  if (typeof value === "number") return packed(value);
  if (typeof value === "string") {
    if (!PRINTABLE.test(value)) return null;
    const rgba = css(value);
    return rgba && color(f32(rgba[0] / 255), f32(rgba[1] / 255), f32(rgba[2] / 255), f32(rgba[3] / 255));
  }
  const list = Array.isArray(value)
    ? numbers(value)
    : FLOAT_VIEWS.some((view) => value instanceof view)
      ? Array.from(value as ArrayLike<number>)
      : null;
  if (!list || (list.length !== 3 && list.length !== 4)) return null;
  return color(f32(list[0]), f32(list[1]), f32(list[2]), list.length === 4 ? f32(list[3]) : 1);
};
