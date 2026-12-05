#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextError {
    EmDash,
    AiAttribution(String),
}

/// The house rules for authored project text: no em dashes, no AI attribution.
pub fn authored_text_ok(_text: &str) -> Result<(), TextError> {
    todo!()
}
