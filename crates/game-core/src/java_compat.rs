//! Java 8 arithmetic and random-number compatibility primitives.
//!
//! These helpers keep version-specific wrapping, shifts, conversions, and
//! `java.util.Random` state transitions explicit in the no-std game core.

const RANDOM_MULTIPLIER: u64 = 0x5DEECE66D;
const RANDOM_ADDEND: u64 = 0xB;
const RANDOM_MASK: u64 = (1_u64 << 48) - 1;
const LN2_HI: f64 = f64::from_bits(0x3FE6_2E42_FEE0_0000);
const LN2_LO: f64 = f64::from_bits(0x3DEA_39EF_3579_3C76);
const LG1: f64 = f64::from_bits(0x3FE5_5555_5555_5593);
const LG2: f64 = f64::from_bits(0x3FD9_9999_9997_FA04);
const LG3: f64 = f64::from_bits(0x3FD2_4924_9422_9359);
const LG4: f64 = f64::from_bits(0x3FCC_71C5_1D8E_78AF);
const LG5: f64 = f64::from_bits(0x3FC7_4664_96CB_03DE);
const LG6: f64 = f64::from_bits(0x3FC3_9A09_D078_C69F);
const LG7: f64 = f64::from_bits(0x3FC2_F112_DF3E_5244);
const JAVA8_DECIMAL_DIGIT_RANGES: [(u16, u16); 35] = [
    (0x0030, 0x0039),
    (0x0660, 0x0669),
    (0x06F0, 0x06F9),
    (0x07C0, 0x07C9),
    (0x0966, 0x096F),
    (0x09E6, 0x09EF),
    (0x0A66, 0x0A6F),
    (0x0AE6, 0x0AEF),
    (0x0B66, 0x0B6F),
    (0x0BE6, 0x0BEF),
    (0x0C66, 0x0C6F),
    (0x0CE6, 0x0CEF),
    (0x0D66, 0x0D6F),
    (0x0E50, 0x0E59),
    (0x0ED0, 0x0ED9),
    (0x0F20, 0x0F29),
    (0x1040, 0x1049),
    (0x1090, 0x1099),
    (0x17E0, 0x17E9),
    (0x1810, 0x1819),
    (0x1946, 0x194F),
    (0x19D0, 0x19D9),
    (0x1A80, 0x1A89),
    (0x1A90, 0x1A99),
    (0x1B50, 0x1B59),
    (0x1BB0, 0x1BB9),
    (0x1C40, 0x1C49),
    (0x1C50, 0x1C59),
    (0xA620, 0xA629),
    (0xA8D0, 0xA8D9),
    (0xA900, 0xA909),
    (0xA9D0, 0xA9D9),
    (0xAA50, 0xAA59),
    (0xABF0, 0xABF9),
    (0xFF10, 0xFF19),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JavaArithmeticError {
    DivideByZero,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JavaRandomError {
    InvalidBound,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JavaParseLongError {
    Empty,
    InvalidDigit,
    Overflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JavaSeedResolution {
    Random,
    Fixed(i64),
}

/// Java's 48-bit linear-congruential generator and cached Gaussian stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JavaRandom {
    state: u64,
    next_gaussian: Option<f64>,
}

/// Java `String.hashCode`, operating on UTF-16 code units with i32 wrapping.
pub fn java_string_hash_utf16(input: &str) -> i32 {
    input.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// Parses a signed base-10 long using Java 8 `Long.parseLong` digit and
/// overflow behavior, including BMP decimal digits recognized by that JDK.
pub fn java_parse_long(input: &str) -> Result<i64, JavaParseLongError> {
    let mut units = input.encode_utf16().peekable();
    let negative = match units.peek().copied() {
        Some(0x002D) => {
            units.next();
            true
        }
        Some(0x002B) => {
            units.next();
            false
        }
        Some(_) => false,
        None => return Err(JavaParseLongError::Empty),
    };

    let limit = if negative { i64::MIN } else { -i64::MAX };
    let multiply_limit = limit / 10;
    let mut result = 0_i64;
    let mut found_digit = false;

    for unit in units {
        found_digit = true;
        let digit = i64::from(java_decimal_digit(unit).ok_or(JavaParseLongError::InvalidDigit)?);
        if result < multiply_limit {
            return Err(JavaParseLongError::Overflow);
        }
        result *= 10;
        if result < limit + digit {
            return Err(JavaParseLongError::Overflow);
        }
        result -= digit;
    }

    if !found_digit {
        return Err(JavaParseLongError::Empty);
    }
    Ok(if negative { result } else { -result })
}

/// Applies the observed Java 1.5.2 server seed-string rules: blank and numeric
/// zero request a random seed; valid nonzero longs remain exact; other text is
/// the sign-extended Java UTF-16 string hash.
pub fn java_seed_from_text(input: &str) -> JavaSeedResolution {
    if input.is_empty() {
        return JavaSeedResolution::Random;
    }

    match java_parse_long(input) {
        Ok(0) => JavaSeedResolution::Random,
        Ok(seed) => JavaSeedResolution::Fixed(seed),
        Err(_) => JavaSeedResolution::Fixed(i64::from(java_string_hash_utf16(input))),
    }
}

fn java_decimal_digit(unit: u16) -> Option<u32> {
    let mut low = 0;
    let mut high = JAVA8_DECIMAL_DIGIT_RANGES.len();
    while low < high {
        let middle = low + (high - low) / 2;
        let (start, end) = JAVA8_DECIMAL_DIGIT_RANGES[middle];
        if unit < start {
            high = middle;
        } else if unit > end {
            low = middle + 1;
        } else {
            return Some(u32::from(unit - start));
        }
    }
    None
}

impl JavaRandom {
    /// Creates a generator with the state produced by `new Random(seed)`.
    pub const fn new(seed: i64) -> Self {
        Self {
            state: ((seed as u64) ^ RANDOM_MULTIPLIER) & RANDOM_MASK,
            next_gaussian: None,
        }
    }

    /// Resets the LCG and clears the cached second Gaussian value.
    pub fn set_seed(&mut self, seed: i64) {
        self.state = ((seed as u64) ^ RANDOM_MULTIPLIER) & RANDOM_MASK;
        self.next_gaussian = None;
    }

    /// Returns an unbounded signed 32-bit value.
    pub fn next_int(&mut self) -> i32 {
        self.next_bits(32) as i32
    }

    /// Returns a value from `0..bound`, using Java's power-of-two and
    /// rejection-sampling paths.
    pub fn next_int_bound(&mut self, bound: i32) -> Result<i32, JavaRandomError> {
        if bound <= 0 {
            return Err(JavaRandomError::InvalidBound);
        }

        if (bound & bound.wrapping_neg()) == bound {
            return Ok(((i64::from(bound) * i64::from(self.next_bits(31))) >> 31) as i32);
        }

        loop {
            let bits = self.next_bits(31) as i32;
            let value = bits % bound;
            let acceptance = bits.wrapping_sub(value).wrapping_add(bound.wrapping_sub(1));
            if acceptance >= 0 {
                return Ok(value);
            }
        }
    }

    /// Returns the signed long assembled from Java's two signed 32-bit halves.
    pub fn next_long(&mut self) -> i64 {
        let upper = i64::from(self.next_bits(32) as i32) << 32;
        let lower = i64::from(self.next_bits(32) as i32);
        upper.wrapping_add(lower)
    }

    pub fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }

    /// Fills a byte slice using Java's `Random.nextBytes` byte order and draw
    /// consumption. Empty slices consume no state.
    pub fn next_bytes(&mut self, output: &mut [u8]) {
        let mut offset = 0;
        while offset < output.len() {
            let mut value = self.next_int();
            let count = (output.len() - offset).min(4);
            for byte in &mut output[offset..offset + count] {
                *byte = value as u8;
                value >>= 8;
            }
            offset += count;
        }
    }

    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / 16_777_216.0
    }

    pub fn next_double(&mut self) -> f64 {
        let high = u64::from(self.next_bits(26)) << 27;
        let low = u64::from(self.next_bits(27));
        (high + low) as f64 / 9_007_199_254_740_992.0
    }

    /// Returns Java's polar-transform Gaussian sample and caches its pair.
    /// `libm` is used so the method remains available in the no-std PSP core.
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(value) = self.next_gaussian.take() {
            return value;
        }

        loop {
            let first = 2.0 * self.next_double() - 1.0;
            let second = 2.0 * self.next_double() - 1.0;
            let radius_squared = first * first + second * second;
            if radius_squared >= 1.0 || radius_squared == 0.0 {
                continue;
            }

            let multiplier =
                libm::sqrt(-2.0 * strict_log_for_gaussian_input(radius_squared) / radius_squared);
            self.next_gaussian = Some(second * multiplier);
            return first * multiplier;
        }
    }

    fn next_bits(&mut self, bits: u32) -> u32 {
        debug_assert!((1..=32).contains(&bits));
        self.state = self
            .state
            .wrapping_mul(RANDOM_MULTIPLIER)
            .wrapping_add(RANDOM_ADDEND)
            & RANDOM_MASK;
        (self.state >> (48 - bits)) as u32
    }
}

/// Computes a deterministic little-endian replay digest from the JDK 8u514
/// RNG corpus shape used by the D01 PSP diagnostic: six seeds, twelve API
/// branches, and the first 64 samples of each branch.
pub fn d01_random_replay_digest() -> u64 {
    const SEEDS: [i64; 6] = [0, 1, -1, 1_522_013, i64::MIN, i64::MAX];
    const BOUNDS: [i32; 4] = [1, 16, 1_073_741_825, 1_500_000_001];
    const BYTE_LENGTHS: [usize; 6] = [0, 1, 3, 4, 5, 17];
    const SAMPLES: usize = 64;

    let mut digest = D01Fnv64::new();
    for seed in SEEDS {
        digest.update(&seed.to_le_bytes());
        for mode in 0_u8..12 {
            let argument = match mode {
                1..=4 => BOUNDS[(mode - 1) as usize],
                7 => BYTE_LENGTHS.len() as i32,
                _ => 0,
            };
            digest.update(&[mode]);
            digest.update(&argument.to_le_bytes());

            let mut random = if mode == 11 {
                let mut random = JavaRandom::new(seed ^ 0x0005_DEEC_E66D);
                let _ = random.next_gaussian();
                random.set_seed(seed);
                random
            } else {
                JavaRandom::new(seed)
            };

            for sample in 0..SAMPLES {
                match mode {
                    0 => digest.update(&random.next_int().to_le_bytes()),
                    1..=4 => digest.update(
                        &random
                            .next_int_bound(argument)
                            .expect("positive D01 replay bound")
                            .to_le_bytes(),
                    ),
                    5 => digest.update(&random.next_long().to_le_bytes()),
                    6 => digest.update(&[u8::from(random.next_boolean())]),
                    7 => {
                        let length = BYTE_LENGTHS[sample % BYTE_LENGTHS.len()];
                        let mut bytes = [0_u8; 17];
                        random.next_bytes(&mut bytes[..length]);
                        digest.update(&[length as u8]);
                        digest.update(&bytes[..length]);
                    }
                    8 => digest.update(&random.next_float().to_bits().to_le_bytes()),
                    9 => digest.update(&random.next_double().to_bits().to_le_bytes()),
                    10 | 11 => digest.update(&random.next_gaussian().to_bits().to_le_bytes()),
                    _ => unreachable!(),
                }
            }
        }
    }
    digest.finish()
}

/// Computes the D01 arithmetic and Minecraft seed-input replay digest. The
/// byte sequence is versioned with `D01SEM1\0` and encoded little-endian.
pub fn d01_semantics_replay_digest() -> u64 {
    let mut digest = D01Fnv64::with_prefix(b"D01SEM1\0");

    for value in [
        java_i32_add(i32::MAX, 1),
        java_i32_sub(i32::MIN, 1),
        java_i32_mul(i32::MAX, 2),
        java_i32_neg(i32::MIN),
        java_i32_shl(1, -1),
        java_i32_shr(-8, 34),
        java_i32_ushr(-1, 32),
        java_i32_div(i32::MIN, -1).expect("Java MIN/-1 division is defined"),
        java_i32_rem(i32::MIN, -1).expect("Java MIN%-1 is defined"),
    ] {
        digest.update(&value.to_le_bytes());
    }
    for value in [
        java_i64_add(i64::MAX, 1),
        java_i64_sub(i64::MIN, 1),
        java_i64_mul(i64::MAX, 2),
        java_i64_neg(i64::MIN),
        java_i64_shl(1, -1),
        java_i64_shr(-8, 66),
        java_i64_ushr(-1, 64),
        java_i64_div(i64::MIN, -1).expect("Java MIN/-1 division is defined"),
        java_i64_rem(i64::MIN, -1).expect("Java MIN%-1 is defined"),
    ] {
        digest.update(&value.to_le_bytes());
    }
    for value in [
        java_f32_to_i32(f32::NAN),
        java_f32_to_i32(f32::INFINITY),
        java_f32_to_i32(f32::NEG_INFINITY),
        java_f32_to_i32(1.9),
        java_f32_to_i32(-1.9),
    ] {
        digest.update(&value.to_le_bytes());
    }
    for value in [
        java_f64_to_i64(f64::NAN),
        java_f64_to_i64(f64::INFINITY),
        java_f64_to_i64(f64::NEG_INFINITY),
        java_f64_to_i64(-1.9),
    ] {
        digest.update(&value.to_le_bytes());
    }

    digest.update(&java_f32_min(0.0, -0.0).to_bits().to_le_bytes());
    digest.update(&java_f32_max(0.0, -0.0).to_bits().to_le_bytes());
    digest.update(&[
        u8::from(java_f32_min(f32::NAN, 1.0).is_nan()),
        u8::from(java_f32_max(1.0, f32::NAN).is_nan()),
    ]);
    digest.update(&java_f64_min(0.0, -0.0).to_bits().to_le_bytes());
    digest.update(&java_f64_max(0.0, -0.0).to_bits().to_le_bytes());
    digest.update(&[
        u8::from(java_f64_min(f64::NAN, 1.0).is_nan()),
        u8::from(java_f64_max(1.0, f64::NAN).is_nan()),
    ]);
    digest.update(&[
        u8::from(java_i32_div(1, 0).is_err()),
        u8::from(java_i32_rem(1, 0).is_err()),
        u8::from(java_i64_div(1, 0).is_err()),
        u8::from(java_i64_rem(1, 0).is_err()),
    ]);

    for input in [
        "",
        "0",
        "1",
        "-1",
        "9223372036854775807",
        "-9223372036854775808",
        "9223372036854775808",
        "-9223372036854775809",
        "RustCraft seed",
        "seed-😀",
        "١",
        "+42",
        "42 ",
    ] {
        match java_seed_from_text(input) {
            JavaSeedResolution::Random => {
                digest.update(&[0]);
                digest.update(&0_i64.to_le_bytes());
            }
            JavaSeedResolution::Fixed(seed) => {
                digest.update(&[1]);
                digest.update(&seed.to_le_bytes());
            }
        }
    }

    digest.finish()
}

struct D01Fnv64(u64);

impl D01Fnv64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    const fn new() -> Self {
        Self(Self::OFFSET)
    }

    fn with_prefix(prefix: &[u8]) -> Self {
        let mut digest = Self::new();
        digest.update(prefix);
        digest
    }

    fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    const fn finish(self) -> u64 {
        self.0
    }
}

pub const fn java_i32_add(left: i32, right: i32) -> i32 {
    left.wrapping_add(right)
}

pub const fn java_i32_sub(left: i32, right: i32) -> i32 {
    left.wrapping_sub(right)
}

pub const fn java_i32_mul(left: i32, right: i32) -> i32 {
    left.wrapping_mul(right)
}

pub const fn java_i32_neg(value: i32) -> i32 {
    value.wrapping_neg()
}

pub const fn java_i32_shl(value: i32, shift: i32) -> i32 {
    value.wrapping_shl((shift as u32) & 31)
}

pub const fn java_i32_shr(value: i32, shift: i32) -> i32 {
    value >> ((shift as u32) & 31)
}

pub const fn java_i32_ushr(value: i32, shift: i32) -> i32 {
    ((value as u32) >> ((shift as u32) & 31)) as i32
}

pub const fn java_i64_add(left: i64, right: i64) -> i64 {
    left.wrapping_add(right)
}

pub const fn java_i64_sub(left: i64, right: i64) -> i64 {
    left.wrapping_sub(right)
}

pub const fn java_i64_mul(left: i64, right: i64) -> i64 {
    left.wrapping_mul(right)
}

pub const fn java_i64_neg(value: i64) -> i64 {
    value.wrapping_neg()
}

pub const fn java_i64_shl(value: i64, shift: i32) -> i64 {
    value.wrapping_shl((shift as u32) & 63)
}

pub const fn java_i64_shr(value: i64, shift: i32) -> i64 {
    value >> ((shift as u32) & 63)
}

pub const fn java_i64_ushr(value: i64, shift: i32) -> i64 {
    ((value as u64) >> ((shift as u32) & 63)) as i64
}

pub const fn java_i32_div(left: i32, right: i32) -> Result<i32, JavaArithmeticError> {
    if right == 0 {
        Err(JavaArithmeticError::DivideByZero)
    } else if left == i32::MIN && right == -1 {
        Ok(i32::MIN)
    } else {
        Ok(left / right)
    }
}

pub const fn java_i32_rem(left: i32, right: i32) -> Result<i32, JavaArithmeticError> {
    if right == 0 {
        Err(JavaArithmeticError::DivideByZero)
    } else if left == i32::MIN && right == -1 {
        Ok(0)
    } else {
        Ok(left % right)
    }
}

pub const fn java_i64_div(left: i64, right: i64) -> Result<i64, JavaArithmeticError> {
    if right == 0 {
        Err(JavaArithmeticError::DivideByZero)
    } else if left == i64::MIN && right == -1 {
        Ok(i64::MIN)
    } else {
        Ok(left / right)
    }
}

pub const fn java_i64_rem(left: i64, right: i64) -> Result<i64, JavaArithmeticError> {
    if right == 0 {
        Err(JavaArithmeticError::DivideByZero)
    } else if left == i64::MIN && right == -1 {
        Ok(0)
    } else {
        Ok(left % right)
    }
}

pub fn java_f32_to_i32(value: f32) -> i32 {
    if value.is_nan() {
        0
    } else if value >= i32::MAX as f32 {
        i32::MAX
    } else if value <= i32::MIN as f32 {
        i32::MIN
    } else {
        value as i32
    }
}

pub fn java_f64_to_i64(value: f64) -> i64 {
    if value.is_nan() {
        0
    } else if value >= i64::MAX as f64 {
        i64::MAX
    } else if value <= i64::MIN as f64 {
        i64::MIN
    } else {
        value as i64
    }
}

pub fn java_f32_min(left: f32, right: f32) -> f32 {
    java_float_min(left, right)
}

pub fn java_f32_max(left: f32, right: f32) -> f32 {
    java_float_max(left, right)
}

pub fn java_f64_min(left: f64, right: f64) -> f64 {
    java_float_min(left, right)
}

pub fn java_f64_max(left: f64, right: f64) -> f64 {
    java_float_max(left, right)
}

fn java_float_min<T: JavaFloat>(left: T, right: T) -> T {
    if left.is_nan() {
        left
    } else if right.is_nan() {
        right
    } else if left == right {
        if left == T::zero() && right == T::zero() {
            if left.is_sign_negative() { left } else { right }
        } else {
            left
        }
    } else if left < right {
        left
    } else {
        right
    }
}

fn java_float_max<T: JavaFloat>(left: T, right: T) -> T {
    if left.is_nan() {
        left
    } else if right.is_nan() {
        right
    } else if left == right {
        if left == T::zero() && right == T::zero() {
            if left.is_sign_negative() { right } else { left }
        } else {
            left
        }
    } else if left > right {
        left
    } else {
        right
    }
}

/// Java 8 `StrictMath.log` operation order for the positive unit interval used
/// by `Random.nextGaussian`. Keeping the split-constant and reduction steps
/// explicit avoids the one-ULP differences from a general-purpose `libm::log`.
fn strict_log_for_gaussian_input(value: f64) -> f64 {
    debug_assert!(value > 0.0 && value < 1.0);

    let bits = value.to_bits();
    let high = (bits >> 32) as u32;
    let exponent = (high >> 20) as i32 - 1023;
    let mantissa = high & 0x000F_FFFF;
    let reduction = (mantissa + 0x0009_5F64) & 0x0010_0000;
    let normalized_high = mantissa | (reduction ^ 0x3FF0_0000);
    let normalized_bits = (u64::from(normalized_high) << 32) | (bits & 0xFFFF_FFFF);
    let normalized = f64::from_bits(normalized_bits);
    let k = exponent + (reduction >> 20) as i32;
    let f = normalized - 1.0;

    if (0x000F_FFFF & (2 + mantissa)) < 3 {
        if f == 0.0 {
            if k == 0 {
                return 0.0;
            }
            let dk = f64::from(k);
            return dk * LN2_HI + dk * LN2_LO;
        }

        let remainder = f * f * (0.5 - 0.333_333_333_333_333_3 * f);
        if k == 0 {
            return f - remainder;
        }
        let dk = f64::from(k);
        return dk * LN2_HI - ((remainder - dk * LN2_LO) - f);
    }

    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * (LG2 + w * (LG4 + w * LG6));
    let t2 = z * (LG1 + w * (LG3 + w * (LG5 + w * LG7)));
    let remainder = t2 + t1;
    let mantissa = mantissa as i32;
    let high_accuracy = ((mantissa - 0x0006_147A) | (0x0006_B851 - mantissa)) > 0;

    if high_accuracy {
        let half_square = 0.5 * f * f;
        if k == 0 {
            f - (half_square - s * (half_square + remainder))
        } else {
            let dk = f64::from(k);
            dk * LN2_HI - ((half_square - (s * (half_square + remainder) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - remainder)
    } else {
        let dk = f64::from(k);
        dk * LN2_HI - ((s * (f - remainder) - dk * LN2_LO) - f)
    }
}

trait JavaFloat: Copy + PartialEq + PartialOrd {
    fn is_nan(self) -> bool;
    fn is_sign_negative(self) -> bool;
    fn zero() -> Self;
}

impl JavaFloat for f32 {
    fn is_nan(self) -> bool {
        self.is_nan()
    }

    fn is_sign_negative(self) -> bool {
        self.is_sign_negative()
    }

    fn zero() -> Self {
        0.0
    }
}

impl JavaFloat for f64 {
    fn is_nan(self) -> bool {
        self.is_nan()
    }

    fn is_sign_negative(self) -> bool {
        self.is_sign_negative()
    }

    fn zero() -> Self {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::strict_log_for_gaussian_input;

    #[test]
    fn gaussian_log_matches_jdk_strictmath_boundary_and_random_vectors() {
        for line in include_str!("../tests/fixtures/java_random/strict_log.txt").lines() {
            let mut fields = line.split_ascii_whitespace();
            let input_bits = u64::from_str_radix(fields.next().unwrap(), 16).unwrap();
            let expected_bits = u64::from_str_radix(fields.next().unwrap(), 16).unwrap();
            assert!(fields.next().is_none());

            let input = f64::from_bits(input_bits);
            assert!(input > 0.0 && input < 1.0);
            assert_eq!(
                strict_log_for_gaussian_input(input).to_bits(),
                expected_bits,
                "input {input_bits:016x}"
            );
        }
    }
}
