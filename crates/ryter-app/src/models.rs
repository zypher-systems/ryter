//! Choosing a model, the same in both screens: an id typed by hand, for
//! one the list doesn't carry (an OpenRouter `:nitro` variant, a model
//! just released).

/// The longest id taken by hand.
pub const MAX_TYPED_ID: usize = 200;

/// A model id typed into either screen's picker, trimmed: one word, no
/// longer than [`MAX_TYPED_ID`]. `Err` says why not, in the words both
/// screens show.
pub fn typed_model_id(text: &str) -> Result<String, String> {
    let id = text.trim();
    if id.is_empty() {
        return Err("type a model id".into());
    }
    if id.chars().any(char::is_whitespace) {
        return Err("a model id has no spaces".into());
    }
    if id.chars().count() > MAX_TYPED_ID {
        return Err(format!("a model id is at most {MAX_TYPED_ID} characters"));
    }
    if id.chars().any(char::is_control) {
        return Err("a model id is printable characters only".into());
    }
    Ok(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_id_is_one_trimmed_word() {
        assert_eq!(
            typed_model_id("  x-ai/grok-4.7:nitro "),
            Ok("x-ai/grok-4.7:nitro".into())
        );
        assert!(typed_model_id("").is_err());
        assert!(typed_model_id("   ").is_err());
        assert!(typed_model_id("two words").is_err());
        assert!(typed_model_id(&"x".repeat(MAX_TYPED_ID + 1)).is_err());
        assert!(typed_model_id(&"x".repeat(MAX_TYPED_ID)).is_ok());
    }
}
