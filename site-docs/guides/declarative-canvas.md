---
title: Canvas & Animation
summary: Draw with components and animate them with signals.
---

## Components and props

Put drawing components inside a `<Canvas>`. A prop follows the signals its expression reads, and also accepts an accessor. Where react-native-skia takes a Reanimated shared value, use a signal or a `computed`.

```tsx
import { signal, View } from "nsh";
import { Canvas, Circle, Group, Rect } from "nsh-skia";

const radius = signal(30);

export function Shapes() {
  return (
    <View onPress={() => radius.update((r) => r + 5)}>
      <Canvas style={{ width: 200, height: 200 }}>
        <Group opacity={0.8}>
          <Rect x={20} y={20} width={160} height={160} color="#1e293b" />
          <Circle cx={100} cy={100} r={radius()} color="#f97316" />
        </Group>
      </Canvas>
    </View>
  );
}
```

## Animation

`useClock()` returns the time in milliseconds since its first frame. `useFrameCallback` runs a function on each frame.

```tsx
import { computed } from "nsh";
import { Canvas, Circle, interpolate, useClock } from "nsh-skia";

export function Breathing() {
  const clock = useClock();
  const r = computed(() => interpolate(Math.sin(clock() / 500), [-1, 1], [20, 80]));
  return (
    <Canvas style={{ width: 200, height: 200 }}>
      <Circle cx={100} cy={100} r={r()} color="#22c55e" />
    </Canvas>
  );
}
```

## Lists

Conditions, `<If>` and `<Each>` work inside a canvas. For more than 32 rows use `<Repeat>`, which takes the same props.

## The canvas ref

`ref` receives an object with `makeImageSnapshot`, `makePicture`, `redraw` and `getSize`. `onSize` reports layout changes.

## Drawing errors

A node that cannot be drawn is left out with a warning. Its siblings still draw.
