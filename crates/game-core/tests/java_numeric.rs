use rustcraft_core::java_compat::{
    JavaArithmeticError, java_f32_max, java_f32_min, java_f32_to_i32, java_f64_max, java_f64_min,
    java_f64_to_i64, java_i32_add, java_i32_div, java_i32_mul, java_i32_neg, java_i32_rem,
    java_i32_shl, java_i32_shr, java_i32_sub, java_i32_ushr, java_i64_add, java_i64_div,
    java_i64_mul, java_i64_neg, java_i64_rem, java_i64_shl, java_i64_shr, java_i64_sub,
    java_i64_ushr,
};

#[test]
fn java_integer_arithmetic_wraps_and_masks_shift_counts() {
    assert_eq!(java_i32_add(i32::MAX, 1), i32::MIN);
    assert_eq!(java_i32_sub(i32::MIN, 1), i32::MAX);
    assert_eq!(java_i32_mul(i32::MAX, 2), -2);
    assert_eq!(java_i32_neg(i32::MIN), i32::MIN);
    assert_eq!(java_i32_shl(1, 32), 1);
    assert_eq!(java_i32_shl(1, -1), i32::MIN);
    assert_eq!(java_i32_shr(-8, 34), -2);
    assert_eq!(java_i32_ushr(-1, 32), -1);

    assert_eq!(java_i64_add(i64::MAX, 1), i64::MIN);
    assert_eq!(java_i64_sub(i64::MIN, 1), i64::MAX);
    assert_eq!(java_i64_mul(i64::MAX, 2), -2);
    assert_eq!(java_i64_neg(i64::MIN), i64::MIN);
    assert_eq!(java_i64_shl(1, 64), 1);
    assert_eq!(java_i64_shl(1, -1), i64::MIN);
    assert_eq!(java_i64_shr(-8, 66), -2);
    assert_eq!(java_i64_ushr(-1, 64), -1);
}

#[test]
fn java_integer_division_and_remainder_cover_sign_and_overflow_cases() {
    assert_eq!(java_i32_div(-7, 3), Ok(-2));
    assert_eq!(java_i32_rem(-7, 3), Ok(-1));
    assert_eq!(java_i32_div(i32::MIN, -1), Ok(i32::MIN));
    assert_eq!(java_i32_rem(i32::MIN, -1), Ok(0));
    assert_eq!(java_i32_div(1, 0), Err(JavaArithmeticError::DivideByZero));
    assert_eq!(java_i32_rem(1, 0), Err(JavaArithmeticError::DivideByZero));

    assert_eq!(java_i64_div(-7, 3), Ok(-2));
    assert_eq!(java_i64_rem(-7, 3), Ok(-1));
    assert_eq!(java_i64_div(i64::MIN, -1), Ok(i64::MIN));
    assert_eq!(java_i64_rem(i64::MIN, -1), Ok(0));
    assert_eq!(java_i64_div(1, 0), Err(JavaArithmeticError::DivideByZero));
    assert_eq!(java_i64_rem(1, 0), Err(JavaArithmeticError::DivideByZero));
}

#[test]
fn java_float_cast_and_min_max_preserve_language_edge_cases() {
    assert_eq!(java_f32_to_i32(f32::NAN), 0);
    assert_eq!(java_f32_to_i32(f32::INFINITY), i32::MAX);
    assert_eq!(java_f32_to_i32(f32::NEG_INFINITY), i32::MIN);
    assert_eq!(java_f32_to_i32(1.9), 1);
    assert_eq!(java_f32_to_i32(-1.9), -1);
    assert_eq!(java_f64_to_i64(f64::NAN), 0);
    assert_eq!(java_f64_to_i64(f64::INFINITY), i64::MAX);
    assert_eq!(java_f64_to_i64(f64::NEG_INFINITY), i64::MIN);
    assert_eq!(java_f64_to_i64(-1.9), -1);

    assert!(java_f32_min(f32::NAN, 1.0).is_nan());
    assert!(java_f32_max(1.0, f32::NAN).is_nan());
    assert!(java_f64_min(f64::NAN, 1.0).is_nan());
    assert!(java_f64_max(1.0, f64::NAN).is_nan());
    assert_eq!(java_f32_min(0.0, -0.0).to_bits(), (-0.0f32).to_bits());
    assert_eq!(java_f32_max(0.0, -0.0).to_bits(), 0.0f32.to_bits());
    assert_eq!(java_f64_min(0.0, -0.0).to_bits(), (-0.0f64).to_bits());
    assert_eq!(java_f64_max(0.0, -0.0).to_bits(), 0.0f64.to_bits());
}
