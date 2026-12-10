use nsh_core::{JsonValue, element::JsError, prelude::*};

// JavaScript finds these by their name and brand (`tsx/errors.ts`), as react-native-skia's worklets do.
fn named(name: &str, message: impl Into<String>) -> JsError {
    JsError::Error(message.into()).with("name", name).with("__rnskiaError", true)
}

pub(crate) fn decode(format: &str, message: impl Into<String>) -> JsError {
    named("SkiaDecodeError", message).with("format", format)
}

pub(crate) fn validation(message: impl Into<String>) -> JsError {
    named("SkiaValidationError", message)
}

pub(crate) fn out_of_memory(message: impl Into<String>) -> JsError {
    named("SkiaOutOfMemoryError", message)
}

pub(crate) fn internal(message: impl Into<String>) -> JsError {
    named("SkiaInternalError", message)
}

/// Skia's text is `error: LINE: MESSAGE`, then the source's line and one with carets under the mistake.
pub(crate) fn compilation(text: &str) -> JsError {
    let lines: Vec<&str> = text.lines().collect();
    let mut found: Vec<(u32, usize, &str)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(rest) = line.strip_prefix("error: ") else { continue };
        let numbered = rest.split_once(": ").and_then(|(n, message)| Some((n.parse().ok()?, message)));
        let (number, message) = numbered.unwrap_or((0, rest));
        let caret = lines.get(i + 2).filter(|l| l.trim_start().starts_with('^')).and_then(|l| l.find('^'));
        found.push((number, caret.map_or(0, |at| at + 1), message));
    }
    if found.is_empty() {
        found.push((0, 0, text.trim()));
    }
    let summary: Vec<String> = found
        .iter()
        .map(|(number, _, message)| if *number > 0 { format!("{number}: {message}") } else { (*message).to_owned() })
        .collect();
    let messages: Vec<JsonValue> = found
        .iter()
        .map(|(number, position, message)| {
            JsonValue::from_iter([
                ("type", JsonValue::from("error")),
                ("message", JsonValue::from(*message)),
                ("lineNum", JsonValue::from(*number)),
                ("linePos", JsonValue::from(*position)),
            ])
        })
        .collect();
    named("SkSLCompilationError", format!("SkSL compilation failed:\n{}", summary.join("\n")))
        .with("messages", messages)
}

pub(crate) async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, JsError> + Send + 'static,
) -> Result<T, JsError> {
    blocking(work).await.unwrap_or_else(|e| Err(internal(e.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sksl_errors_have_their_line_and_position() {
        let text = "error: 2: unknown identifier 'nothing'\n  return nothing;\n         ^^^^^^^\n1 error\n";
        let JsError::Fields(error) = compilation(text) else { panic!("no fields") };
        assert_eq!(error.message, "SkSL compilation failed:\n2: unknown identifier 'nothing'");
        let (_, messages) = error.fields.iter().find(|(key, _)| *key == "messages").unwrap();
        assert_eq!(messages[0]["lineNum"], 2);
        assert_eq!(messages[0]["linePos"], 10);
        assert_eq!(messages[0]["message"], "unknown identifier 'nothing'");
    }
}
