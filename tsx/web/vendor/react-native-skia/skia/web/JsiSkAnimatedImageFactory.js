import { SkiaDecodeError } from "../types/Errors";
import { Host } from "./Host";
import { JsiSkData } from "./JsiSkData";
import { JsiSkAnimatedImage } from "./JsiSkAnimatedImage";
export class JsiSkAnimatedImageFactory extends Host {
  constructor(CanvasKit) {
    super(CanvasKit);
  }
  MakeFromEncoded(encoded) {
    const image = this.CanvasKit.MakeAnimatedImageFromEncoded(JsiSkData.fromValue(encoded));
    if (image === null) {
      throw new SkiaDecodeError("AnimatedImage.MakeFromEncoded: the data is not an image format Skia can decode", "animated-image");
    }
    return new JsiSkAnimatedImage(this.CanvasKit, image);
  }

  // CanvasKit decodes on the calling thread: the promise is settled with
  // what it decodes, and rejects with the error the native backend uses.
  MakeFromEncodedAsync(encoded) {
    return new Promise((resolve, reject) => {
      const image = this.CanvasKit.MakeAnimatedImageFromEncoded(JsiSkData.fromValue(encoded));
      if (image === null) {
        reject(new SkiaDecodeError("Could not decode the animated image", "animated-image"));
      } else {
        resolve(new JsiSkAnimatedImage(this.CanvasKit, image));
      }
    });
  }
}
//# sourceMappingURL=JsiSkAnimatedImageFactory.js.map