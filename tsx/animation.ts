import type { SkPath } from "nsh-skia/native";
import { Skia } from "./Skia";
import { type Color, mix, type Vector } from "./types";

export enum Extrapolate {
  IDENTITY = "identity",
  CLAMP = "clamp",
  EXTEND = "extend",
}

export interface ExtrapolationConfig {
  extrapolateLeft?: Extrapolate | string;
  extrapolateRight?: Extrapolate | string;
}

export type ExtrapolationType = ExtrapolationConfig | Extrapolate | string | undefined;

const EXTRAPOLATIONS: ReadonlySet<string> = new Set(Object.values(Extrapolate));

const extrapolations = (type: ExtrapolationType): { left: string; right: string } => {
  const config = typeof type === "string" ? { extrapolateLeft: type, extrapolateRight: type } : (type ?? {});
  const left = config.extrapolateLeft ?? Extrapolate.EXTEND;
  const right = config.extrapolateRight ?? Extrapolate.EXTEND;
  for (const one of [left, right]) {
    if (!EXTRAPOLATIONS.has(one)) {
      throw new Error(`no extrapolation "${one}": "extend", "clamp" or "identity"`);
    }
  }
  return { left, right };
};

export function interpolate(
  x: number,
  input: readonly number[],
  output: readonly number[],
  type?: ExtrapolationType,
): number {
  if (input.length < 2 || output.length < 2) {
    throw new Error("Interpolation input and output should contain at least two values.");
  }
  const { left, right } = extrapolations(type);
  let i = input.findIndex((edge, at) => at > 0 && x <= edge);
  if (i < 0) i = input.length - 1;
  const [x0, x1, y0, y1] = [input[i - 1], input[i], output[i - 1], output[i]];
  if (x1 === x0) return y0;
  const value = y0 + ((x - x0) / (x1 - x0)) * (y1 - y0);
  const outside = (how: string, edge: number) => (how === "identity" ? x : how === "clamp" ? edge : value);
  const rise = y1 >= y0 ? 1 : -1;
  if (rise * value < rise * y0) return outside(left, y0);
  if (rise * value > rise * y1) return outside(right, y1);
  return value;
}

export const interpolateColors = (value: number, inputRange: readonly number[], outputRange: readonly Color[]) => {
  const colors = outputRange.map((c) => Skia.Color(c));
  const channel = new Array<number>(colors.length);
  const out = new Array<number>(4);
  for (let part = 0; part < 4; part++) {
    for (let i = 0; i < colors.length; i++) channel[i] = colors[i][part];
    out[part] = interpolate(value, inputRange, channel, "clamp");
  }
  return out;
};

export const mixColors = (value: number, x: Color, y: Color): Float32Array => {
  const to = Skia.Color(y);
  return Skia.Color(x).map((part, i) => mix(value, part, to[i]));
};

export const interpolateVector = (
  value: number,
  inputRange: readonly number[],
  outputRange: readonly Vector[],
  options?: ExtrapolationType,
): Vector => {
  const of = (part: "x" | "y") =>
    interpolate(
      value,
      inputRange,
      outputRange.map((v) => v[part]),
      options,
    );
  return { x: of("x"), y: of("y") };
};

export const interpolatePaths = (
  value: number,
  input: readonly number[],
  outputRange: readonly SkPath[],
  options?: ExtrapolationType,
): SkPath => {
  const last = input.length - 1;
  if (last < 1 || input.length !== outputRange.length) {
    throw new Error(
      `interpolatePaths() requires input and outputRange to have the same length and at least 2 entries, received ${input.length} and ${outputRange.length}`,
    );
  }
  if (Number.isNaN(value)) throw new Error("interpolatePaths() received NaN as value");
  const { left, right } = extrapolations(options);
  const outside = value < input[0] ? left : value > input[last] ? right : null;
  if (outside === "identity") {
    throw new Error("Identity is not a supported extrapolation type for interpolatePaths()");
  }
  if (outside === "clamp") return outputRange[value < input[0] ? 0 : last];
  if (outside === "extend" && !Number.isFinite(value)) {
    throw new Error("interpolatePaths() cannot extend with an infinite value, use clamp extrapolation instead");
  }
  let i = input.findIndex((edge, at) => at > 0 && value <= edge);
  if (i < 0) i = last;
  const [from, to] = [input[i - 1], input[i]];
  if (from === to) return outputRange[i];
  const path = outputRange[i].interpolate(outputRange[i - 1], (value - from) / (to - from));
  if (!path) throw new Error("interpolatePaths() needs paths with the same verbs");
  return path;
};
