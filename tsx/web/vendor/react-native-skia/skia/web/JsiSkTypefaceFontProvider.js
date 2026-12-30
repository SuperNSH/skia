import { FontSlant, FontWeight, FontWidth } from "../types";
import { HostObject } from "./Host";
import { JsiSkTypeface } from "./JsiSkTypeface";
export class JsiSkTypefaceFontProvider extends HostObject {
  constructor(CanvasKit, ref) {
    super(CanvasKit, ref, "FontMgr");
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
  countFamilies() {
    return this.ref.countFamilies();
  }
  getFamilyName(index) {
    return this.ref.getFamilyName(index);
  }
  registerFont(typeface, familyName) {
    const strLen = lengthBytesUTF8(familyName) + 1;

    // eslint-disable-next-line @typescript-eslint/ban-ts-comment
    // @ts-expect-error
    const strPtr = this.CanvasKit._malloc(strLen);
    stringToUTF8(this.CanvasKit, familyName, strPtr, strLen);

    // eslint-disable-next-line @typescript-eslint/ban-ts-comment
    // @ts-expect-error
    this.ref._registerFont(typeface.ref, strPtr);
  }
}
const lengthBytesUTF8 = str => {
  // TextEncoder will give us the byte length in UTF8 form
  const encoder = new TextEncoder();
  const utf8 = encoder.encode(str);
  return utf8.length;
};
const stringToUTF8 = (CanvasKit, str, outPtr, maxBytesToWrite) => {
  // TextEncoder will give us the byte array in UTF8 form
  const encoder = new TextEncoder();
  const utf8 = encoder.encode(str);
  // eslint-disable-next-line @typescript-eslint/ban-ts-comment
  // @ts-expect-error
  const heap = CanvasKit.HEAPU8;

  // Check if there's enough space
  if (utf8.length > maxBytesToWrite) {
    throw new Error("Not enough space to write UTF8 encoded string");
  }

  // Copy the bytes
  for (let i = 0; i < utf8.length; i++) {
    heap[outPtr + i] = utf8[i];
  }

  // Null terminate
  if (utf8.length < maxBytesToWrite) {
    heap[outPtr + utf8.length] = 0;
  }
};
//# sourceMappingURL=JsiSkTypefaceFontProvider.js.map