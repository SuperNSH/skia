import { FontSlant, FontWeight, FontWidth } from "../types";
import { HostObject } from "./Host";
import { JsiSkTypeface } from "./JsiSkTypeface";
export class JsiSkFontMgr extends HostObject {
  constructor(CanvasKit, ref) {
    super(CanvasKit, ref, "FontMgr");
  }
  dispose() {
    this[Symbol.dispose]();
  }
  countFamilies() {
    return this.ref.countFamilies();
  }
  getFamilyName(index) {
    return this.ref.getFamilyName(index);
  }
  matchFamilyStyle(name, style) {
    var _style$weight, _style$width, _style$slant;
    if (!name || !style) {
      throw new Error("matchFamilyStyle requires a name and a style");
    }
    const fontStyle = {
      weight: (_style$weight = style.weight) !== null && _style$weight !== void 0 ? _style$weight : FontWeight.Normal,
      width: (_style$width = style.width) !== null && _style$width !== void 0 ? _style$width : FontWidth.Normal,
      slant: (_style$slant = style.slant) !== null && _style$slant !== void 0 ? _style$slant : FontSlant.Upright
    };
    const typeface = this.ref.matchFamilyStyle(name, fontStyle);
    if (!typeface) {
      throw new Error(`Could not find font family ${name}`);
    }
    return new JsiSkTypeface(this.CanvasKit, typeface);
  }
}
//# sourceMappingURL=JsiSkFontMgr.js.map