import { isSharedValueSelector } from "../utils";
export let CommandType = /*#__PURE__*/function (CommandType) {
  // Context
  CommandType[CommandType["Group"] = 0] = "Group";
  CommandType[CommandType["SavePaint"] = 1] = "SavePaint";
  CommandType[CommandType["RestorePaint"] = 2] = "RestorePaint";
  CommandType[CommandType["SaveCTM"] = 3] = "SaveCTM";
  CommandType[CommandType["RestoreCTM"] = 4] = "RestoreCTM";
  CommandType[CommandType["PushColorFilter"] = 5] = "PushColorFilter";
  CommandType[CommandType["PushBlurMaskFilter"] = 6] = "PushBlurMaskFilter";
  CommandType[CommandType["PushImageFilter"] = 7] = "PushImageFilter";
  CommandType[CommandType["PushPathEffect"] = 8] = "PushPathEffect";
  CommandType[CommandType["PushShader"] = 9] = "PushShader";
  CommandType[CommandType["ComposeColorFilter"] = 10] = "ComposeColorFilter";
  CommandType[CommandType["ComposeImageFilter"] = 11] = "ComposeImageFilter";
  CommandType[CommandType["ComposePathEffect"] = 12] = "ComposePathEffect";
  CommandType[CommandType["MaterializePaint"] = 13] = "MaterializePaint";
  CommandType[CommandType["SaveBackdropFilter"] = 14] = "SaveBackdropFilter";
  CommandType[CommandType["SaveLayer"] = 15] = "SaveLayer";
  CommandType[CommandType["RestorePaintDeclaration"] = 16] = "RestorePaintDeclaration";
  // Drawing
  CommandType[CommandType["DrawBox"] = 17] = "DrawBox";
  CommandType[CommandType["DrawImage"] = 18] = "DrawImage";
  CommandType[CommandType["DrawCircle"] = 19] = "DrawCircle";
  CommandType[CommandType["DrawPaint"] = 20] = "DrawPaint";
  CommandType[CommandType["DrawPoints"] = 21] = "DrawPoints";
  CommandType[CommandType["DrawPath"] = 22] = "DrawPath";
  CommandType[CommandType["DrawRect"] = 23] = "DrawRect";
  CommandType[CommandType["DrawRRect"] = 24] = "DrawRRect";
  CommandType[CommandType["DrawOval"] = 25] = "DrawOval";
  CommandType[CommandType["DrawLine"] = 26] = "DrawLine";
  CommandType[CommandType["DrawPatch"] = 27] = "DrawPatch";
  CommandType[CommandType["DrawVertices"] = 28] = "DrawVertices";
  CommandType[CommandType["DrawDiffRect"] = 29] = "DrawDiffRect";
  CommandType[CommandType["DrawText"] = 30] = "DrawText";
  CommandType[CommandType["DrawTextPath"] = 31] = "DrawTextPath";
  CommandType[CommandType["DrawTextBlob"] = 32] = "DrawTextBlob";
  CommandType[CommandType["DrawGlyphs"] = 33] = "DrawGlyphs";
  CommandType[CommandType["DrawPicture"] = 34] = "DrawPicture";
  CommandType[CommandType["DrawImageSVG"] = 35] = "DrawImageSVG";
  CommandType[CommandType["DrawParagraph"] = 36] = "DrawParagraph";
  CommandType[CommandType["DrawAtlas"] = 37] = "DrawAtlas";
  CommandType[CommandType["DrawSkottie"] = 38] = "DrawSkottie";
  return CommandType;
}({});
/**
 * The command with the current values of its animated props. A command with
 * none is returned as is: its props were converted when it was recorded
 * (Convertor.ts) and the player only reads them.
 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const materializeCommand = command => {
  "worklet";

  if (!command.animatedProps) {
    return command;
  }
  const newProps = {
    ...command.props
  };
  for (const key in command.animatedProps) {
    const entry = command.animatedProps[key];
    if (isSharedValueSelector(entry)) {
      const group = entry.__sv.value;
      newProps[key] = group && typeof group === "object" ? group[entry.__key] : undefined;
    } else {
      newProps[key] = entry.value;
    }
  }
  return {
    ...command,
    props: newProps
  };
};
export const isCommand = (command, type) => {
  "worklet";

  return command.type === type;
};
export const isGroup = command => {
  "worklet";

  return command.type === CommandType.Group;
};
export const isDrawCommand = (command, type) => {
  "worklet";

  return command.type === type;
};
//# sourceMappingURL=Core.js.map