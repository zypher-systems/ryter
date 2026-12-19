//! Choosing a model, the same in both screens: an id typed by hand, for
//! one the list doesn't carry (an OpenRouter `:nitro` variant, a model
//! just released).

/// The longest id taken by hand.
pub const MAX_TYPED_ID: usize = 200;

/// Unicode's format characters (general category Cf, Unicode 16): soft
/// hyphen, zero-width spaces and joiners, bidi marks and overrides, the
/// byte-order mark, tags. They draw as nothing, or turn the text around,
/// so an id holding one shows as another. The window's forms.js keeps the
/// same table (`FORMAT_CHARS`), and its test checks it against Node's
/// `\p{Cf}`.
pub const FORMAT_CHARS: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

/// Whether `c` is one of Unicode's format characters ([`FORMAT_CHARS`]).
pub fn is_format_char(c: char) -> bool {
    let c = c as u32;
    FORMAT_CHARS.iter().any(|&(lo, hi)| (lo..=hi).contains(&c))
}

/// A model id typed into either screen's picker, trimmed at the ends
/// only, of Unicode White_Space as `str::trim` takes it (U+0085 is
/// trimmed, U+FEFF is not): spaces inside are kept as typed, since local
/// runtimes and some providers name models with them ("Qwen 3 8B
/// Instruct"). No longer than [`MAX_TYPED_ID`], printable characters
/// only: no control characters and no format characters, so the id shown
/// is the id sent. `Err` says why not, in the words both screens show.
pub fn typed_model_id(text: &str) -> Result<String, String> {
    let id = text.trim();
    if id.is_empty() {
        return Err("type a model id".into());
    }
    if id.chars().count() > MAX_TYPED_ID {
        return Err(format!("a model id is at most {MAX_TYPED_ID} characters"));
    }
    if id.chars().any(|c| c.is_control() || is_format_char(c)) {
        return Err("a model id is printable characters only".into());
    }
    Ok(id.to_string())
}

/// Why a picker's filter isn't offered as a typed id, in the words both
/// screens show under the list: `None` while the filter is blank (it is
/// only a search then) or is an id [`typed_model_id`] takes. A pasted id
/// carrying a zero-width space or another character that draws as
/// nothing would otherwise just get no "use model id" row, with no reason.
pub fn typed_id_refusal(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    typed_model_id(text)
        .err()
        .map(|e| format!("can't use the filter as a model id: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_filter_says_why() {
        assert_eq!(typed_id_refusal(""), None);
        assert_eq!(typed_id_refusal("   "), None);
        assert_eq!(typed_id_refusal("gpt"), None);
        assert_eq!(typed_id_refusal("Qwen 3 8B"), None);
        // U+FEFF isn't White_Space: not blank, so refused, as in the window.
        assert!(typed_id_refusal("\u{FEFF}").is_some());
        assert_eq!(
            typed_id_refusal("openai/gpt-5\u{200B}").as_deref(),
            Some("can't use the filter as a model id: a model id is printable characters only")
        );
        assert!(
            typed_id_refusal(&"x".repeat(MAX_TYPED_ID + 1))
                .unwrap()
                .contains("at most 200")
        );
    }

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

    #[test]
    fn format_characters_are_refused_and_the_ends_trim_as_str_trim() {
        let printable = Err("a model id is printable characters only".to_string());
        // Zero-width space, bidi override, soft hyphen, byte-order mark,
        // a tag character: inside or at the ends, refused.
        for c in [
            '\u{200B}',
            '\u{202E}',
            '\u{00AD}',
            '\u{FEFF}',
            '\u{E0041}',
            '\u{061C}',
        ] {
            assert_eq!(typed_model_id(&format!("gpt{c}5")), printable, "{c:?}");
            assert_eq!(typed_model_id(&format!("{c}gpt-5")), printable, "{c:?}");
            assert_eq!(typed_model_id(&format!("gpt-5{c}")), printable, "{c:?}");
        }
        // U+0085 is White_Space: trimmed at the ends, a control inside.
        assert_eq!(typed_model_id("\u{85}gpt-5\u{85}"), Ok("gpt-5".into()));
        assert_eq!(typed_model_id("gpt\u{85}5"), printable);
        // A no-break space at the end is trimmed, as in the window.
        assert_eq!(typed_model_id("Qwen 3 8B\u{A0}"), Ok("Qwen 3 8B".into()));
        assert_eq!(typed_model_id(" Qwen 3 8B "), Ok("Qwen 3 8B".into()));
        // Every format character in the table is refused.
        for &(lo, hi) in FORMAT_CHARS {
            for n in [lo, hi] {
                let c = char::from_u32(n).unwrap();
                assert!(is_format_char(c));
                assert_eq!(typed_model_id(&format!("a{c}b")), printable, "{n:X}");
            }
        }
        assert!(!is_format_char('a') && !is_format_char(' ') && !is_format_char('é'));
    }
}
