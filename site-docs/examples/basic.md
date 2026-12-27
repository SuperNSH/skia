---
title: Animated Gradient
summary: A gradient fill with a pulsing blurred circle.
---

## The screen

```tsx
import { computed, mount } from "nsh";
import { BlurMask, Canvas, Circle, Fill, LinearGradient, useClock, vec } from "nsh-skia";

function App() {
  const clock = useClock();
  const r = computed(() => 60 + 20 * Math.sin(clock() / 500));
  return (
    <Canvas style={{ width: 256, height: 256 }}>
      <Fill>
        <LinearGradient start={vec(0, 0)} end={vec(256, 256)} colors={["#0ea5e9", "#a855f7"]} />
      </Fill>
      <Circle cx={128} cy={128} r={r()} color="white">
        <BlurMask blur={8} style="solid" />
      </Circle>
    </Canvas>
  );
}

mount(App);
```

## More

[examples/demo](https://github.com/SuperNSH/skia/blob/master/examples/demo/App.tsx) draws eight canvases in one window.
