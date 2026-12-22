use ril::prelude::*;
use ril::Error;

#[test]
fn test_hex_codes_reject_multi_byte_characters() {
    for hex in ["€", "€€", "#€€", "é00", "é0", "€€ab"] {
        assert!(matches!(Rgb::from_hex(hex), Err(Error::InvalidHexCode(_))));
        assert!(matches!(Rgba::from_hex(hex), Err(Error::InvalidHexCode(_))));
    }
}
