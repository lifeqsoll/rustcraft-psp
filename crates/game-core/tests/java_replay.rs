use rustcraft_core::java_compat::{d01_random_replay_digest, d01_semantics_replay_digest};

const CORPUS: &[u8] = include_bytes!("fixtures/java_random/jdk8u514.bin");
const REPLAY_SAMPLES: usize = 64;
const BYTE_LENGTHS: [usize; 6] = [0, 1, 3, 4, 5, 17];

#[test]
fn psp_random_replay_digest_matches_jdk_corpus() {
    let expected = corpus_replay_digest();
    let actual = d01_random_replay_digest();
    println!("D01_RANDOM_DIGEST={actual:016x}");
    assert_eq!(actual, expected);
}

#[test]
fn psp_numeric_and_seed_replay_digest_matches_reference_vectors() {
    let expected = semantics_reference_digest();
    let actual = d01_semantics_replay_digest();
    println!("D01_SEMANTICS_DIGEST={actual:016x}");
    assert_eq!(actual, expected);
}

fn corpus_replay_digest() -> u64 {
    assert_eq!(&CORPUS[..8], b"JCRNG001");
    let mut offset = 8;
    let seed_count = read_u32(CORPUS, &mut offset) as usize;
    let mut digest = Fnv64::new();

    for _ in 0..seed_count {
        let seed = read_i64(CORPUS, &mut offset);
        digest.update(&seed.to_le_bytes());
        for _ in 0..12 {
            let mode = take(CORPUS, &mut offset, 1)[0];
            let argument = read_i32(CORPUS, &mut offset);
            let sample_count = read_u32(CORPUS, &mut offset) as usize;
            let payload_len = read_u32(CORPUS, &mut offset) as usize;
            let payload = take(CORPUS, &mut offset, payload_len);
            assert!(sample_count >= REPLAY_SAMPLES);
            digest.update(&[mode]);
            digest.update(&argument.to_le_bytes());

            let mut payload_offset = 0;
            for sample in 0..REPLAY_SAMPLES {
                match mode {
                    0..=4 | 8 => {
                        let expected = take(payload, &mut payload_offset, 4);
                        digest.update(
                            &u32::from_be_bytes(expected.try_into().unwrap()).to_le_bytes(),
                        );
                    }
                    5 | 9..=11 => {
                        let expected = take(payload, &mut payload_offset, 8);
                        digest.update(
                            &u64::from_be_bytes(expected.try_into().unwrap()).to_le_bytes(),
                        );
                    }
                    6 => digest.update(take(payload, &mut payload_offset, 1)),
                    7 => {
                        let length = take(payload, &mut payload_offset, 1)[0] as usize;
                        assert_eq!(length, BYTE_LENGTHS[sample % BYTE_LENGTHS.len()]);
                        digest.update(&[length as u8]);
                        digest.update(take(payload, &mut payload_offset, length));
                    }
                    _ => panic!("unknown JDK corpus mode {mode}"),
                }
            }
        }
    }

    assert_eq!(offset, CORPUS.len());
    digest.finish()
}

fn semantics_reference_digest() -> u64 {
    let mut digest = Fnv64::with_prefix(b"D01SEM1\0");

    for value in [
        i32::MIN, // MAX + 1
        i32::MAX, // MIN - 1
        -2,       // MAX * 2
        i32::MIN, // -MIN
        i32::MIN, // 1 << -1
        -2,       // -8 >> 34
        -1,       // -1 >>> 32
        i32::MIN, // MIN / -1
        0,        // MIN % -1
    ] {
        digest.update(&value.to_le_bytes());
    }
    for value in [
        i64::MIN,
        i64::MAX,
        -2,
        i64::MIN,
        i64::MIN,
        -2,
        -1,
        i64::MIN,
        0,
    ] {
        digest.update(&value.to_le_bytes());
    }
    for value in [0, i32::MAX, i32::MIN, 1, -1] {
        digest.update(&value.to_le_bytes());
    }
    for value in [0, i64::MAX, i64::MIN, -1] {
        digest.update(&value.to_le_bytes());
    }

    digest.update(&(-0.0_f32).to_bits().to_le_bytes());
    digest.update(&0.0_f32.to_bits().to_le_bytes());
    digest.update(&[1, 1]); // min/max propagate NaN
    digest.update(&(-0.0_f64).to_bits().to_le_bytes());
    digest.update(&0.0_f64.to_bits().to_le_bytes());
    digest.update(&[1, 1]);
    digest.update(&[1, 1, 1, 1]); // i32/i64 div/rem by zero reject

    for (tag, seed) in [
        (0_u8, 0_i64),
        (0, 0),
        (1, 1),
        (1, -1),
        (1, i64::MAX),
        (1, i64::MIN),
        (1, -1_773_151_197),
        (1, 1_304_595_159),
        (1, 1_963_287_445),
        (1, 1_973_323_327),
        (1, 1),
        (1, 42),
        (1, 51_554),
    ] {
        digest.update(&[tag]);
        digest.update(&seed.to_le_bytes());
    }

    digest.finish()
}

fn take<'a>(bytes: &'a [u8], offset: &mut usize, length: usize) -> &'a [u8] {
    let end = offset.checked_add(length).expect("fixture offset overflow");
    let slice = bytes.get(*offset..end).expect("truncated JDK fixture");
    *offset = end;
    slice
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> u32 {
    u32::from_be_bytes(take(bytes, offset, 4).try_into().unwrap())
}

fn read_i32(bytes: &[u8], offset: &mut usize) -> i32 {
    i32::from_be_bytes(take(bytes, offset, 4).try_into().unwrap())
}

fn read_i64(bytes: &[u8], offset: &mut usize) -> i64 {
    i64::from_be_bytes(take(bytes, offset, 8).try_into().unwrap())
}

struct Fnv64(u64);

impl Fnv64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Self {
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

    fn finish(self) -> u64 {
        self.0
    }
}
