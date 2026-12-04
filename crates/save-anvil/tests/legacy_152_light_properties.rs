use rustcraft_save_anvil::{Legacy152BlockLightProperties, legacy_152_block_light_properties};

const FIXTURE: &str = include_str!("fixtures/mc152-block-light-properties-v1.tsv");
const LEGACY_BLOCK_ID_COUNT: usize = 4096;

#[test]
fn matches_all_original_1_5_2_block_light_registry_entries() {
    let mut rows = 0;
    let mut registered = 0;
    for line in FIXTURE.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 5);
        let id = fields[0].parse::<usize>().unwrap();
        let is_registered = fields[1].parse::<u8>().unwrap() != 0;
        let light_opacity = fields[2].parse::<u8>().unwrap();
        let light_emission = fields[3].parse::<u8>().unwrap();
        let opaque_cube = fields[4].parse::<u8>().unwrap() != 0;
        assert_eq!(id, rows, "registry rows remain ordered and complete");

        let expected = is_registered.then_some(Legacy152BlockLightProperties {
            light_opacity,
            light_emission,
            opaque_cube,
        });
        assert_eq!(
            legacy_152_block_light_properties(id as u16),
            expected,
            "ID {id}"
        );
        rows += 1;
        registered += usize::from(is_registered);
    }
    assert_eq!(rows, LEGACY_BLOCK_ID_COUNT);
    assert_eq!(registered, 158);
}

#[test]
fn rejects_ids_outside_the_legacy_twelve_bit_registry() {
    assert_eq!(legacy_152_block_light_properties(4096), None);
    assert_eq!(legacy_152_block_light_properties(u16::MAX), None);
}

#[test]
fn retains_well_known_opaque_transparent_and_emissive_values() {
    assert_eq!(
        legacy_152_block_light_properties(1),
        Some(Legacy152BlockLightProperties {
            light_opacity: 255,
            light_emission: 0,
            opaque_cube: true,
        })
    );
    assert_eq!(
        legacy_152_block_light_properties(8).unwrap().light_opacity,
        3,
        "flowing water"
    );
    assert_eq!(
        legacy_152_block_light_properties(20).unwrap().light_opacity,
        0,
        "glass"
    );
    assert_eq!(
        legacy_152_block_light_properties(50)
            .unwrap()
            .light_emission,
        14,
        "torch"
    );
    assert_eq!(
        legacy_152_block_light_properties(10)
            .unwrap()
            .light_emission,
        15,
        "lava"
    );
}
