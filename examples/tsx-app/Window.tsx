import { mount, View } from "nsh";
import { Canvas, Fill } from "nsh-skia";
import { SkiaHost } from "nsh-skia/native";

setInterval(() => console.log(`skia frames: ${SkiaHost.frames()}`), 1000);

mount(() => (
  <View style={{ width: 200, height: 200 }}>
    <Canvas style={{ width: 100, height: 100 }}>
      <Fill color="red" />
    </Canvas>
  </View>
));
