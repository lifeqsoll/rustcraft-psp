use rustcraft_core::java_compat::{JavaRandom, JavaRandomError};

const CORPUS: &[u8] = include_bytes!("fixtures/java_random/jdk8u514.bin");
const SAMPLES_PER_BRANCH: usize = 10_000;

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

#[test]
fn java_random_matches_every_jdk_8u514_sample() {
    assert_eq!(&CORPUS[..8], b"JCRNG001");
    let mut offset = 8;
    let seed_count = read_u32(CORPUS, &mut offset);
    assert_eq!(seed_count, 6);

    for _ in 0..seed_count {
        let seed = read_i64(CORPUS, &mut offset);
        for _ in 0..12 {
            let mode = take(CORPUS, &mut offset, 1)[0];
            let argument = read_i32(CORPUS, &mut offset);
            let sample_count = read_u32(CORPUS, &mut offset) as usize;
            let payload_len = read_u32(CORPUS, &mut offset) as usize;
            let payload = take(CORPUS, &mut offset, payload_len);
            assert_eq!(sample_count, SAMPLES_PER_BRANCH);

            let mut random = if mode == 11 {
                let mut random = JavaRandom::new(seed ^ 0x0005_DEEC_E66D);
                let _ = random.next_gaussian();
                random.set_seed(seed);
                random
            } else {
                JavaRandom::new(seed)
            };
            let mut payload_offset = 0;

            match mode {
                0..=4 => {
                    let bound = (mode != 0).then_some(argument);
                    for sample in 0..sample_count {
                        let value = match bound {
                            Some(bound) => random.next_int_bound(bound).unwrap(),
                            None => random.next_int(),
                        };
                        assert_eq!(
                            value.to_be_bytes().as_slice(),
                            take(payload, &mut payload_offset, 4),
                            "seed {seed}, mode {mode}, sample {sample}"
                        );
                    }
                }
                5 => {
                    for sample in 0..sample_count {
                        let value = random.next_long();
                        assert_eq!(
                            value.to_be_bytes().as_slice(),
                            take(payload, &mut payload_offset, 8),
                            "seed {seed}, nextLong sample {sample}"
                        );
                    }
                }
                6 => {
                    for sample in 0..sample_count {
                        let value = u8::from(random.next_boolean());
                        assert_eq!(
                            [value].as_slice(),
                            take(payload, &mut payload_offset, 1),
                            "seed {seed}, nextBoolean sample {sample}"
                        );
                    }
                }
                7 => {
                    const LENGTHS: [usize; 6] = [0, 1, 3, 4, 5, 17];
                    assert_eq!(argument as usize, LENGTHS.len());
                    for sample in 0..sample_count {
                        let expected_len = take(payload, &mut payload_offset, 1)[0] as usize;
                        assert_eq!(expected_len, LENGTHS[sample % LENGTHS.len()]);
                        let expected = take(payload, &mut payload_offset, expected_len);
                        let mut actual = allocless_bytes(expected_len);
                        random.next_bytes(&mut actual);
                        assert_eq!(
                            actual.as_slice(),
                            expected,
                            "seed {seed}, byte sample {sample}"
                        );
                    }
                }
                8 => {
                    for sample in 0..sample_count {
                        let value = random.next_float().to_bits();
                        assert_eq!(
                            value.to_be_bytes().as_slice(),
                            take(payload, &mut payload_offset, 4),
                            "seed {seed}, nextFloat sample {sample}"
                        );
                    }
                }
                9 => {
                    for sample in 0..sample_count {
                        let value = random.next_double().to_bits();
                        assert_eq!(
                            value.to_be_bytes().as_slice(),
                            take(payload, &mut payload_offset, 8),
                            "seed {seed}, nextDouble sample {sample}"
                        );
                    }
                }
                10 | 11 => {
                    for sample in 0..sample_count {
                        let value = random.next_gaussian().to_bits();
                        assert_eq!(
                            value.to_be_bytes().as_slice(),
                            take(payload, &mut payload_offset, 8),
                            "seed {seed}, Gaussian mode {mode}, sample {sample}"
                        );
                    }
                }
                _ => panic!("unknown JDK corpus mode {mode}"),
            }
            assert_eq!(payload_offset, payload.len(), "seed {seed}, mode {mode}");
        }
    }
    assert_eq!(offset, CORPUS.len());
}

#[test]
fn java_random_rejects_nonpositive_bounds() {
    let mut random = JavaRandom::new(0);
    for bound in [0, -1, i32::MIN] {
        assert_eq!(
            random.next_int_bound(bound),
            Err(JavaRandomError::InvalidBound)
        );
    }
}

fn allocless_bytes(length: usize) -> std::vec::Vec<u8> {
    std::vec![0; length]
}
