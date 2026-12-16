//! HomeKit QR setup payload (`X-HM://…`) built from the stored PIN, a stored
//! Setup ID and the HAP accessory category.
//!
//! Layout follows Apple's HAPAccessorySetupGetSetupPayload:
//! `X-HM://` + 9 base-36 chars + 4-char Setup ID, where the 45-bit code is
//! version 0, reserved 0, category (8 bits), BLE 0, IP 1, paired 0 and the
//! 8-digit setup code (27 bits). The setup code itself is always displayed as
//! `XXX-XX-XXX` (8 digits): the 11-digit `XXXX-XXX-XXXX` format is Matter and
//! is not accepted by Apple Home for a HAP accessory.

use std::fmt;

const ALPHABET: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const PAYLOAD_CHARS: usize = 9;
const SETUP_ID_CHARS: usize = 4;
const IP_FLAG_BIT: u64 = 1 << 28;
const CATEGORY_SHIFT: u64 = 31;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupUriError {
    InvalidSetupCode,
    InvalidSetupId,
    InvalidCategory,
}

impl fmt::Display for SetupUriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupUriError::InvalidSetupCode => {
                f.write_str("setup code must contain exactly 8 digits (XXX-XX-XXX)")
            }
            SetupUriError::InvalidSetupId => f.write_str("setup id must be 4 characters in 0-9A-Z"),
            SetupUriError::InvalidCategory => f.write_str("accessory category must be non-zero"),
        }
    }
}

impl std::error::Error for SetupUriError {}

pub fn validate_setup_id(setup_id: &str) -> Result<(), SetupUriError> {
    if setup_id.len() != SETUP_ID_CHARS
        || !setup_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
    {
        return Err(SetupUriError::InvalidSetupId);
    }
    Ok(())
}

/// Maps 4 random bytes onto a Setup ID from `0-9A-Z`.
pub fn setup_id_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.len() < SETUP_ID_CHARS {
        return None;
    }
    let setup_id: String = bytes
        .iter()
        .take(SETUP_ID_CHARS)
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect();
    Some(setup_id)
}

/// Builds the `X-HM://…` string (20 characters) for the HomeKit setup QR code.
pub fn setup_uri(setup_code: &str, setup_id: &str, category: u8) -> Result<String, SetupUriError> {
    validate_setup_id(setup_id)?;
    if category == 0 {
        return Err(SetupUriError::InvalidCategory);
    }
    let digits: String = setup_code
        .chars()
        .filter(|character| *character != '-')
        .collect();
    let formatted = setup_code.len() == 10
        && setup_code.as_bytes()[3] == b'-'
        && setup_code.as_bytes()[6] == b'-';
    let plain = setup_code.len() == 8;
    if (digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_digit()))
        || !(formatted || plain)
    {
        return Err(SetupUriError::InvalidSetupCode);
    }
    let code_number: u64 = digits
        .parse()
        .map_err(|_| SetupUriError::InvalidSetupCode)?;

    let mut value = (u64::from(category) << CATEGORY_SHIFT) | IP_FLAG_BIT | code_number;
    let mut payload = [b'0'; PAYLOAD_CHARS];
    for slot in payload.iter_mut().rev() {
        *slot = ALPHABET[(value % 36) as usize];
        value /= 36;
    }
    if value != 0 {
        return Err(SetupUriError::InvalidSetupCode);
    }

    Ok(format!(
        "X-HM://{}{setup_id}",
        String::from_utf8_lossy(&payload)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_known_setup_uris() {
        // Reference vectors computed from Apple's HAPAccessorySetup bit layout.
        assert_eq!(
            setup_uri("111-22-333", "ABCD", 2).expect("valid uri"),
            "X-HM://0023NJY59ABCD"
        );
        assert_eq!(
            setup_uri("000-00-000", "0000", 2).expect("valid uri"),
            "X-HM://0023GXK3K0000"
        );
        assert_eq!(
            setup_uri("123-45-678", "HSPN", 2).expect("valid uri"),
            "X-HM://0023OA632HSPN"
        );
        assert_eq!(
            setup_uri("987-65-432", "Z9Q1", 8).expect("valid uri"),
            "X-HM://008272LX4Z9Q1"
        );
        for uri in [
            setup_uri("111-22-333", "ABCD", 2).expect("valid uri"),
            setup_uri("987-65-432", "Z9Q1", 8).expect("valid uri"),
        ] {
            assert_eq!(uri.len(), 20);
            assert!(uri.starts_with("X-HM://002") || uri.starts_with("X-HM://008"));
        }
    }

    #[test]
    fn validates_setup_id_and_maps_random_bytes() {
        assert_eq!(validate_setup_id("ABCD"), Ok(()));
        assert_eq!(validate_setup_id("A9Z0"), Ok(()));
        assert_eq!(
            validate_setup_id("abc1"),
            Err(SetupUriError::InvalidSetupId)
        );
        assert_eq!(validate_setup_id("ABC"), Err(SetupUriError::InvalidSetupId));
        assert_eq!(
            validate_setup_id("ABC-"),
            Err(SetupUriError::InvalidSetupId)
        );

        // 0 -> '0', 1 -> '1', 35 -> 'Z', 36 -> '0'
        assert_eq!(
            setup_id_from_bytes(&[0, 1, 35, 36]).as_deref(),
            Some("01Z0")
        );
        assert_eq!(setup_id_from_bytes(&[1, 2, 3]), None);
    }

    #[test]
    fn rejects_invalid_codes_and_categories() {
        assert_eq!(
            setup_uri("111-22-33", "ABCD", 2),
            Err(SetupUriError::InvalidSetupCode)
        );
        assert_eq!(
            setup_uri("1112-2-333", "ABCD", 2),
            Err(SetupUriError::InvalidSetupCode)
        );
        assert_eq!(
            setup_uri("111-22-33A", "ABCD", 2),
            Err(SetupUriError::InvalidSetupCode)
        );
        assert_eq!(
            setup_uri("111-22-333", "ABCD", 0),
            Err(SetupUriError::InvalidCategory)
        );
        assert_eq!(
            setup_uri("111-22-333", "AB", 2),
            Err(SetupUriError::InvalidSetupId)
        );
    }

    #[test]
    fn setup_code_can_be_supplied_without_dashes() {
        assert_eq!(
            setup_uri("11122333", "ABCD", 2),
            setup_uri("111-22-333", "ABCD", 2)
        );
    }
}
