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

const findSegment = (x: number, input: readonly number[]): number => {
  for (let i = 1; i < input.length; i++) {
    if (x <= input[i]) return i;
  }
  return input.length - 1;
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
  const i = findSegment(x, input);
  const x0 = input[i - 1];
  const x1 = input[i];
  const y0 = output[i - 1];
  const y1 = output[i];
  if (x1 === x0) return y0;
  const value = y0 + ((x - x0) / (x1 - x0)) * (y1 - y0);
  const rise = y1 >= y0 ? 1 : -1;
  if (rise * value < rise * y0) return left === "identity" ? x : left === "clamp" ? y0 : value;
  if (rise * value > rise * y1) return right === "identity" ? x : right === "clamp" ? y1 : value;
  return value;
}

export const interpolateColors = (
  value: number,
  inputRange: readonly number[],
  outputRange: readonly Color[],
): Float32Array => {
  if (inputRange.length < 2 || outputRange.length < 2) {
    throw new Error("Interpolation input and output should contain at least two values.");
  }
  const i = findSegment(value, inputRange);
  const x0 = inputRange[i - 1];
  const x1 = inputRange[i];
  const from = Skia.Color(outputRange[i - 1]);
  const to = Skia.Color(outputRange[i]);
  const out = new Float32Array(4);
  if (x1 === x0) {
    for (let part = 0; part < 4; part++) out[part] = from[part];
    return out;
  }
  const t = (value - x0) / (x1 - x0);
  for (let part = 0; part < 4; part++) {
    const y0 = from[part];
    const y1 = to[part];
    const interpolated = y0 + t * (y1 - y0);
    const rise = y1 >= y0 ? 1 : -1;
    if (rise * interpolated < rise * y0) out[part] = y0;
    else if (rise * interpolated > rise * y1) out[part] = y1;
    else out[part] = interpolated;
  }
  return out;
};

export const mixColors = (value: number, x: Color, y: Color): Float32Array => {
  const out = Skia.Color(x);
  const to = Skia.Color(y);
  for (let i = 0; i < 4; i++) out[i] = mix(value, out[i], to[i]);
  return out;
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
