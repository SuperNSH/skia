// TODO: suggest to rename SkPicture to Picture for consistency

import { SkiaInternalError } from "../types/Errors";
import { HostObject, getEnum } from "./Host";
import { JsiSkShader } from "./JsiSkShader";
import { JsiSkMatrix } from "./JsiSkMatrix";
import { JsiSkRect } from "./JsiSkRect";
export class JsiSkPicture extends HostObject {
  constructor(CanvasKit, ref) {
    super(CanvasKit, ref, "Picture");
  }
  makeShader(tmx, tmy, mode, localMatrix, tileRect) {
    return new JsiSkShader(this.CanvasKit, this.ref.makeShader(getEnum(this.CanvasKit, "TileMode", tmx), getEnum(this.CanvasKit, "TileMode", tmy), getEnum(this.CanvasKit, "FilterMode", mode), localMatrix ? JsiSkMatrix.fromValue(localMatrix) : undefined, tileRect ? JsiSkRect.fromValue(this.CanvasKit, tileRect) : undefined));
  }
  serialize() {
    const bytes = this.ref.serialize();
    if (bytes === null) {
      throw new SkiaInternalError("Picture.serialize: serialization failed");
    }
    return bytes;
  }
}
//# sourceMappingURL=JsiSkPicture.js.map