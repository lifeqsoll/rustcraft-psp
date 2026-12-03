use rustcraft_core::java_compat::{
    JavaSeedResolution, java_parse_long, java_seed_from_text, java_string_hash_utf16,
};

#[test]
fn java_long_parse_matches_signed_limits_and_character_digits() {
    assert_eq!(java_parse_long("9223372036854775807"), Ok(i64::MAX));
    assert_eq!(java_parse_long("-9223372036854775808"), Ok(i64::MIN));
    assert_eq!(java_parse_long("+42"), Ok(42));
    assert_eq!(java_parse_long("١"), Ok(1));
    assert_eq!(java_parse_long("１"), Ok(1));
    assert!(java_parse_long("9223372036854775808").is_err());
    assert!(java_parse_long("-9223372036854775809").is_err());
    assert!(java_parse_long("42 ").is_err());
    assert!(java_parse_long("").is_err());
    assert!(java_parse_long("+").is_err());
}

#[test]
fn java_string_hash_uses_utf16_code_units_and_wrapping_i32() {
    assert_eq!(java_string_hash_utf16("RustCraft seed"), 1_963_287_445);
    assert_eq!(java_string_hash_utf16("seed-😀"), 1_973_323_327);
    assert_eq!(java_string_hash_utf16("42 "), 51_554);
    assert_eq!(java_string_hash_utf16("\u{1f600}"), 1_772_899);
}

#[test]
fn seed_resolution_matches_152_world_creation_observations() {
    assert_eq!(java_seed_from_text(""), JavaSeedResolution::Random);
    assert_eq!(java_seed_from_text("0"), JavaSeedResolution::Random);
    assert_eq!(java_seed_from_text("1"), JavaSeedResolution::Fixed(1));
    assert_eq!(java_seed_from_text("-1"), JavaSeedResolution::Fixed(-1));
    assert_eq!(
        java_seed_from_text("-9223372036854775808"),
        JavaSeedResolution::Fixed(i64::MIN)
    );
    assert_eq!(
        java_seed_from_text("9223372036854775807"),
        JavaSeedResolution::Fixed(i64::MAX)
    );
    assert_eq!(
        java_seed_from_text("9223372036854775808"),
        JavaSeedResolution::Fixed(-1_773_151_197)
    );
    assert_eq!(
        java_seed_from_text("-9223372036854775809"),
        JavaSeedResolution::Fixed(1_304_595_159)
    );
    assert_eq!(
        java_seed_from_text("RustCraft seed"),
        JavaSeedResolution::Fixed(1_963_287_445)
    );
    assert_eq!(
        java_seed_from_text("seed-😀"),
        JavaSeedResolution::Fixed(1_973_323_327)
    );
    assert_eq!(java_seed_from_text("١"), JavaSeedResolution::Fixed(1));
    assert_eq!(java_seed_from_text("+42"), JavaSeedResolution::Fixed(42));
    assert_eq!(
        java_seed_from_text("42 "),
        JavaSeedResolution::Fixed(51_554)
    );
}
