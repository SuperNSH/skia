import * as Sk from "nsh-skia";

export type SceneTree = [string, Record<string, unknown>, ...unknown[]];

const isTree = (value: unknown): value is SceneTree =>
  Array.isArray(value) && typeof value[0] === "string" && typeof value[1] === "object";

export const buildScene = ([name, props, ...children]: SceneTree): any => {
  const all: Record<string, unknown> = {};
  for (const key in props) {
    const value = props[key];
    all[key] = isTree(value) ? buildScene(value) : value;
  }
  if (children.length > 0) all.children = children.map((child) => buildScene(child as SceneTree));
  return (Sk as any)[name](all);
};
