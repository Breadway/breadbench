#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextError {
    EmDash,
    AiAttribution(String),
}

/// The house rules for authored project text: no em dashes, no AI attribution.
pub fn authored_text_ok(text: &str) -> Result<(), TextError> {
    if text.contains('\u{2014}') {
        return Err(TextError::EmDash);
    }
    for line in text.lines() {
        let lower = line.trim().to_ascii_lowercase();
        let bad = lower.starts_with("co-authored-by:")
            || lower.starts_with("generated with")
            || lower.starts_with("generated-by:")
            || lower.contains("claude-session")
            || lower.contains("@anthropic.com");
        if bad {
            return Err(TextError::AiAttribution(line.trim().to_string()));
        }
    }
    Ok(())
}
