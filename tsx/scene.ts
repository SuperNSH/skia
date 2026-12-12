import { computed, effect, type JSX, untracked } from "nsh";
import { SkNode } from "nsh-skia/native";

const PROP_IDS: ReadonlyMap<string, number> = new Map(SkNode.propNames().map((name, id) => [name, id]));

export class SceneNode {
  readonly native: SkNode;
  parent: SceneNode | null = null;
  onChange: (() => void) | null = null;

  constructor(readonly kind: string) {
    this.native = new SkNode(kind);
  }

  set(name: string, value: unknown): void {
    const id = PROP_IDS.get(name);
    const given = value === undefined ? null : value;
    if (id === undefined) this.native.set(name, given);
    else this.native.setId(id, given);
    this.changed();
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

export function bind(node: SceneNode, name: string, get: () => unknown, isStatic: boolean): void {
  let last = untracked(get);
  if (last !== undefined) node.set(name, last);
  if (isStatic) return;
  effect(() => {
    const now = get();
    if (Object.is(now, last)) return;
    last = now;
    untracked(() => node.set(name, now));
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
    bind(made, key, () => read(props, key) ?? defaults[key], isStatic);
  };
  for (const key of Object.keys(defaults)) visit(key);
  for (const key of Object.keys(props)) if (!Object.prototype.hasOwnProperty.call(defaults, key)) visit(key);
  adopt(made, children === undefined ? childrenOf(props) : children);
  return made;
}

export const element = (n: SceneNode): JSX.Element => n as unknown as JSX.Element;
