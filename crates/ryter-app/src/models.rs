//! Choosing a model, the same in both screens: an id typed by hand, for
//! one the list doesn't carry (an OpenRouter `:nitro` variant, a model
//! just released).

/// The longest id taken by hand.
pub const MAX_TYPED_ID: usize = 200;

/// A model id typed into either screen's picker, trimmed at the ends
/// only: spaces inside are kept as typed, since local runtimes and some
/// providers name models with them ("Qwen 3 8B Instruct"). No longer than
/// [`MAX_TYPED_ID`], printable characters only. `Err` says why not, in the
/// words both screens show.
pub fn typed_model_id(text: &str) -> Result<String, String> {
    let id = text.trim();
    if id.is_empty() {
        return Err("type a model id".into());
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
    fn a_typed_id_is_trimmed_at_the_ends_only() {
        assert_eq!(
            typed_model_id("  x-ai/grok-4.7:nitro "),
            Ok("x-ai/grok-4.7:nitro".into())
        );
        assert!(typed_model_id("").is_err());
        assert!(typed_model_id("   ").is_err());
        assert_eq!(
            typed_model_id("  Qwen 3 8B Instruct  "),
            Ok("Qwen 3 8B Instruct".into())
        );
        // Inner runs of spaces are the id's own: nothing is collapsed.
        assert_eq!(
            typed_model_id("lmstudio-community/Meta Llama 3.1  8B"),
            Ok("lmstudio-community/Meta Llama 3.1  8B".into())
        );
        assert!(typed_model_id("two\twords").is_err());
        assert!(typed_model_id("two\nlines").is_err());
        assert!(typed_model_id(&"x".repeat(MAX_TYPED_ID + 1)).is_err());
        assert!(typed_model_id(&"x".repeat(MAX_TYPED_ID)).is_ok());
    }
}
