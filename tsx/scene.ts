import { computed, effect, type JSX, untracked } from "nsh";
import { SkNode } from "./native";
import { isWeb } from "./web/load";
import { WebNode } from "./web/node";

const PROP_IDS: ReadonlyMap<string, number> = new Map(
  (isWeb ? [] : SkNode.propNames()).map((name, id) => [name, id]),
);

export class SceneNode {
  readonly native: SkNode;
  parent: SceneNode | null = null;
  onChange: (() => void) | null = null;

  constructor(readonly kind: string) {
    this.native = isWeb ? (new WebNode(kind) as unknown as SkNode) : new SkNode(kind);
  }

  setById(id: number | undefined, name: string, value: unknown): void {
    const given = value === undefined ? null : value;
    if (id === undefined) this.native.set(name, given);
    else this.native.setId(id, given);
    this.changed();
  }

  set(name: string, value: unknown): void {
    this.setById(PROP_IDS.get(name), name, value);
  }

  setChildren(children: SceneNode[]): void {
    for (const child of children) child.parent = this;
    this.native.setChildren(children.map((c) => c.native));
    this.changed();
  }

  changed(): void {
    let node: SceneNode = this;
    while (node.parent) node = node.parent;
    node.onChange?.();
  }
}

type Tree = SceneNode | Tree[] | (() => Tree) | null;

const prepare = (children: unknown): Tree => {
  if (children === null || children === undefined || typeof children === "boolean") return null;
  if (children instanceof SceneNode) return children;
  if (Array.isArray(children)) return children.map(prepare);
  if (typeof children === "function") return computed(() => prepare((children as () => unknown)()));
  if (typeof children === "string" && children.trim() === "") return null;
  if (typeof children === "object") {
    throw new Error(
      "a <Canvas> holds Skia components only (<Circle>, <Group>, ...), not views; for more than 32 rows use <Repeat> in place of <Each>",
    );
  }
  throw new Error(`a <Canvas> holds Skia components only (<Circle>, <Group>, ...), not the ${typeof children} ${String(children)}`);
};

const flatten = (tree: Tree, out: SceneNode[] = []): SceneNode[] => {
  if (tree instanceof SceneNode) out.push(tree);
  else if (Array.isArray(tree)) for (const t of tree) flatten(t, out);
  else if (typeof tree === "function") flatten(tree(), out);
  return out;
};

const dynamic = (tree: Tree): boolean => typeof tree === "function" || (Array.isArray(tree) && tree.some(dynamic));

export function adopt(node: SceneNode, children: unknown): void {
  const tree = untracked(() => prepare(children));
  let last = untracked(() => flatten(tree));
  if (last.length > 0) node.setChildren(last);
  if (!dynamic(tree)) return;
  effect(() => {
    const now = flatten(tree);
    if (now.length === last.length && now.every((n, i) => n === last[i])) return;
    last = now;
    untracked(() => node.setChildren(now));
  });
}

type Props = Record<string, unknown>;

export const childrenOf = (props: object): unknown => {
  const field = Object.getOwnPropertyDescriptor(props, "children");
  if (field) return "value" in field ? field.value : () => (props as Props).children;
  return "children" in props ? () => (props as Props).children : undefined;
};

const read = (props: Props, key: string): unknown => {
  const value = props[key];
  return typeof value === "function" ? (value as () => unknown)() : value;
};

const MAX_LENGTH = 64;
const MAX_DEPTH = 3;
const hasOwn = Object.prototype.hasOwnProperty;

const isPlain = (value: object): value is Props => Object.getPrototypeOf(value) === Object.prototype;

const reusable = (copied: unknown, item: unknown, nextDepth: number): boolean => {
  if (!Object.is(copied, item)) return false;
  if (typeof item !== "object" || item === null) return true;
  if (nextDepth > MAX_DEPTH || !Object.isFrozen(item)) return false;
  return Array.isArray(item) ? item.length <= MAX_LENGTH : isPlain(item);
};

const copyValue = (value: unknown, depth: number): unknown => {
  if (typeof value !== "object" || value === null || depth > MAX_DEPTH) return value;
  const nextDepth = depth + 1;
  const frozen = Object.isFrozen(value);
  if (Array.isArray(value)) {
    if (value.length > MAX_LENGTH) return value;
    if (!frozen) return value.map((item) => copyValue(item, nextDepth));
    let copy: unknown[] | null = null;
    for (let i = 0; i < value.length; i++) {
      const item = value[i];
      const copied = copyValue(item, nextDepth);
      if (copy) {
        copy[i] = copied;
      } else if (!reusable(copied, item, nextDepth)) {
        copy = new Array(value.length);
        for (let j = 0; j < i; j++) copy[j] = value[j];
        copy[i] = copied;
      }
    }
    return copy ?? value;
  }
  if (!isPlain(value)) return value;
  if (!frozen) {
    const copy: Props = {};
    for (const key in value) if (hasOwn.call(value, key)) copy[key] = copyValue(value[key], nextDepth);
    return copy;
  }
  let copy: Props | null = null;
  for (const key in value) {
    if (!hasOwn.call(value, key)) continue;
    const item = value[key];
    const copied = copyValue(item, nextDepth);
    if (copy) {
      copy[key] = copied;
    } else if (!reusable(copied, item, nextDepth)) {
      copy = {};
      for (const prev in value) {
        if (prev === key) break;
        if (hasOwn.call(value, prev)) copy[prev] = value[prev];
      }
      copy[key] = copied;
    }
  }
  return copy ?? value;
};

const sameObject = (a: Props, b: Props, depth: number): boolean => {
  let count = 0;
  for (const key in a) {
    if (!hasOwn.call(a, key)) continue;
    if (!hasOwn.call(b, key) || !sameValue(a[key], b[key], depth)) return false;
    count++;
  }
  for (const key in b) if (hasOwn.call(b, key)) count--;
  return count === 0;
};

const sameValue = (a: unknown, b: unknown, depth: number): boolean => {
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return Object.is(a, b);
  if (a === b && depth === 0) return true;
  if (depth > MAX_DEPTH) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length || a.length > MAX_LENGTH) return false;
    for (let i = 0; i < a.length; i++) if (!sameValue(a[i], b[i], depth + 1)) return false;
    return true;
  }
  if (!isPlain(a) || Array.isArray(b) || !isPlain(b)) return false;
  return sameObject(a, b, depth + 1);
};

export function bind(node: SceneNode, name: string, get: () => unknown, isStatic: boolean): void {
  const id = PROP_IDS.get(name);
  const initial = untracked(get);
  if (initial !== undefined) node.setById(id, name, initial);
  if (isStatic) return;
  let last = copyValue(initial, 0);
  effect(() => {
    const now = get();
    if (sameValue(last, now, 0)) return;
    last = copyValue(now, 0);
    untracked(() => node.setById(id, name, now));
  });
}

export function node(
  kind: string,
  props: Props = {},
  defaults: Props = {},
  children?: unknown,
  skip: readonly string[] = [],
): SceneNode {
  const made = new SceneNode(kind);
  const visit = (key: string) => {
    if (key === "children" || key === "key" || key === "ref" || skip.includes(key)) return;
    const field = Object.getOwnPropertyDescriptor(props, key);
    const isStatic = field ? "value" in field && typeof field.value !== "function" : !(key in props);
    if (isStatic) {
      const value = field ? (field.value ?? defaults[key]) : defaults[key];
      if (value !== undefined) made.setById(PROP_IDS.get(key), key, value);
      return;
    }
    bind(made, key, () => read(props, key) ?? defaults[key], false);
  };
  for (const key of Object.keys(defaults)) visit(key);
  for (const key of Object.keys(props)) if (!Object.prototype.hasOwnProperty.call(defaults, key)) visit(key);
  adopt(made, children === undefined ? childrenOf(props) : children);
  return made;
}

export const element = (n: SceneNode): JSX.Element => n as unknown as JSX.Element;
