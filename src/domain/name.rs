//! Validation rules for user-editable HomeKit accessory names (pure domain).

use std::fmt;

/// HAP Name characteristic maxLen is 64 characters.
pub const MAX_HOMEKIT_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong { chars: usize, max: usize },
    ForbiddenCharacter { character: char },
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameError::Empty => f.write_str("name must not be empty"),
            NameError::TooLong { chars, max } => {
                write!(f, "name has {chars} characters; at most {max} are allowed")
            }
            NameError::ForbiddenCharacter { character } => write!(
                f,
                "name contains forbidden character '{}' (parentheses and control characters are not accepted by Apple Home)",
                character.escape_default()
            ),
        }
    }
}

impl std::error::Error for NameError {}

/// Trims and validates a name for the HAP Name characteristic.
/// Apple Home rejects names with parentheses or control characters.
pub fn normalize_homekit_name(raw: &str) -> Result<String, NameError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    let chars = name.chars().count();
    if chars > MAX_HOMEKIT_NAME_CHARS {
        return Err(NameError::TooLong {
            chars,
            max: MAX_HOMEKIT_NAME_CHARS,
        });
    }
    if let Some(character) = name
        .chars()
        .find(|character| character.is_control() || *character == '(' || *character == ')')
    {
        return Err(NameError::ForbiddenCharacter { character });
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_unicode_names() {
        assert_eq!(
            normalize_homekit_name("  Выключатель кухня Left ").expect("valid name"),
            "Выключатель кухня Left"
        );
    }

    #[test]
    fn rejects_empty_too_long_and_forbidden_characters() {
        assert_eq!(normalize_homekit_name("   "), Err(NameError::Empty));
        let long = "a".repeat(MAX_HOMEKIT_NAME_CHARS + 1);
        assert_eq!(
            normalize_homekit_name(&long),
            Err(NameError::TooLong {
                chars: MAX_HOMEKIT_NAME_CHARS + 1,
                max: MAX_HOMEKIT_NAME_CHARS
            })
        );
        assert_eq!(
            normalize_homekit_name("Lamp (Left)"),
            Err(NameError::ForbiddenCharacter { character: '(' })
        );
        assert_eq!(
            normalize_homekit_name("Lamp\nRight"),
            Err(NameError::ForbiddenCharacter { character: '\n' })
        );
        assert!(normalize_homekit_name(&"я".repeat(MAX_HOMEKIT_NAME_CHARS)).is_ok());
    }
}
