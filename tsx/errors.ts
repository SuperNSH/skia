export type SkiaErrorName =
  | "SkiaError"
  | "SkiaDecodeError"
  | "SkSLCompilationError"
  | "SkiaValidationError"
  | "SkiaOutOfMemoryError"
  | "SkiaInternalError"
  | "NotFoundError"
  | "NotSupportedError"
  | "SkiaSurfaceUnavailableError";

export const SkiaErrorBrand = "__rnskiaError";

export const isSkiaError = (error: unknown, name?: SkiaErrorName): error is SkiaError => {
  if (typeof error !== "object" || error === null) return false;
  const { [SkiaErrorBrand]: brand, name: own } = error as Record<string, unknown>;
  return brand === true && (name === undefined || own === name);
};

export class SkiaError extends Error {
  static readonly errorName: SkiaErrorName | undefined = undefined;

  // why: Rust can throw only a plain Error, which carries the name and the brand but is not of this class.
  static [Symbol.hasInstance](value: unknown): boolean {
    return isSkiaError(value, this.errorName);
  }

  constructor(message?: string, name: SkiaErrorName = "SkiaError") {
    super(message);
    this.name = name;
    Object.defineProperty(this, SkiaErrorBrand, { value: true });
  }
}

export type SkiaDecodeFormat = "image" | "animated-image" | "svg" | "typeface" | "picture" | "path" | "video" | "skottie";

export class SkiaDecodeError extends SkiaError {
  static override readonly errorName = "SkiaDecodeError";
  readonly format: SkiaDecodeFormat;

  constructor(message: string, format: SkiaDecodeFormat) {
    super(message, "SkiaDecodeError");
    this.format = format;
  }
}

type CountedFromOne = number;
type Unknown = 0;

export interface SkSLCompilationMessage {
  readonly type: "error" | "warning" | "info";
  readonly message: string;
  readonly lineNum: CountedFromOne | Unknown;
  readonly linePos: CountedFromOne | Unknown;
}

export class SkSLCompilationError extends SkiaError {
  static override readonly errorName = "SkSLCompilationError";
  readonly messages: readonly SkSLCompilationMessage[];

  constructor(message: string, messages: readonly SkSLCompilationMessage[]) {
    super(message, "SkSLCompilationError");
    this.messages = messages;
  }
}

export class SkiaValidationError extends SkiaError {
  static override readonly errorName = "SkiaValidationError";

  constructor(message: string) {
    super(message, "SkiaValidationError");
  }
}

export class SkiaOutOfMemoryError extends SkiaError {
  static override readonly errorName = "SkiaOutOfMemoryError";

  constructor(message: string) {
    super(message, "SkiaOutOfMemoryError");
  }
}

export class SkiaInternalError extends SkiaError {
  static override readonly errorName = "SkiaInternalError";

  constructor(message: string) {
    super(message, "SkiaInternalError");
  }
}
