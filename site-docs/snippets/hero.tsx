import { computed } from "nsh";
import { BlurMask, Canvas, Circle, Fill, LinearGradient, useClock, vec } from "nsh-skia";

export function Pulse() {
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
