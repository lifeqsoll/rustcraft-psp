use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::catalog::validate_catalog_with_level;
use crate::ValidationLevel;

const GROUPS: &[&str] = &[
    "blocks",
    "block_states",
    "items",
    "recipes",
    "smelting",
    "entities",
    "tile_entities",
    "effects",
    "enchantments",
    "commands",
    "ui",
    "asset_families",
    "statistics",
    "achievements",
    "game_rules",
    "biomes",
    "world_types",
    "structures",
    "dimensions",
    "packets",
    "options",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ObservationKind {
    Numeric,
    NumericNamed,
    NumericKeyed,
    Named,
    CodeOnly,
    CountOnly,
}

struct ObservationSpec {
    key: &'static str,
    group: &'static str,
    kind: ObservationKind,
    id_prefix: &'static str,
    entry_kind: &'static str,
}

const OBSERVATIONS: &[ObservationSpec] = &[
    ObservationSpec {
        key: "block_registry",
        group: "blocks",
        kind: ObservationKind::NumericNamed,
        id_prefix: "block",
        entry_kind: "block",
    },
    ObservationSpec {
        key: "item_registry",
        group: "items",
        kind: ObservationKind::Numeric,
        id_prefix: "item",
        entry_kind: "item",
    },
    ObservationSpec {
        key: "packet_ids",
        group: "packets",
        kind: ObservationKind::Numeric,
        id_prefix: "packet",
        entry_kind: "packet_id",
    },
    ObservationSpec {
        key: "tile_entity_names",
        group: "tile_entities",
        kind: ObservationKind::Named,
        id_prefix: "tile_entity",
        entry_kind: "tile_entity",
    },
    ObservationSpec {
        key: "effect_ids",
        group: "effects",
        kind: ObservationKind::NumericKeyed,
        id_prefix: "effect",
        entry_kind: "effect",
    },
    ObservationSpec {
        key: "creative_tabs",
        group: "ui",
        kind: ObservationKind::NumericKeyed,
        id_prefix: "ui:creative_tab",
        entry_kind: "creative_tab",
    },
    ObservationSpec {
        key: "chat_format_codes",
        group: "ui",
        kind: ObservationKind::CodeOnly,
        id_prefix: "ui:chat_format_code",
        entry_kind: "chat_format_code",
    },
    ObservationSpec {
        key: "chat_format_names",
        group: "ui",
        kind: ObservationKind::Named,
        id_prefix: "ui:chat_format_name",
        entry_kind: "chat_format_name",
    },
    ObservationSpec {
        key: "statistics",
        group: "statistics",
        kind: ObservationKind::Numeric,
        id_prefix: "statistic",
        entry_kind: "statistic_id",
    },
    ObservationSpec {
        key: "achievement_count",
        group: "achievements",
        kind: ObservationKind::CountOnly,
        id_prefix: "",
        entry_kind: "",
    },
    ObservationSpec {
        key: "recipe_count",
        group: "recipes",
        kind: ObservationKind::CountOnly,
        id_prefix: "",
        entry_kind: "",
    },
    ObservationSpec {
        key: "entity_metadata_types",
        group: "entities",
        kind: ObservationKind::Numeric,
        id_prefix: "entity_metadata_type",
        entry_kind: "entity_metadata_type",
    },
    ObservationSpec {
        key: "biome_registry",
        group: "biomes",
        kind: ObservationKind::NumericKeyed,
        id_prefix: "biome",
        entry_kind: "biome",
    },
    ObservationSpec {
        key: "enchantment_ids",
        group: "enchantments",
        kind: ObservationKind::Numeric,
        id_prefix: "enchantment",
        entry_kind: "enchantment_id",
    },
];

struct Source {
    jar_sha256: String,
    capture_sha256: String,
    startup_log_sha256: Option<String>,
}

struct ClassifiedGroup {
    id: String,
    sheet: String,
    observation_keys: Vec<String>,
    questions: Vec<String>,
}

pub fn export_catalog(
    input: &Value,
    classification: &Value,
    repo_root: &Path,
) -> Result<(Value, Value), Vec<String>> {
    let sources = parse_input(input)?;
    let classified = parse_classification(classification)?;
    let observations = input
        .get("observations")
        .and_then(Value::as_object)
        .expect("parse_input validates observations object");

    for observation_key in observations.keys() {
        if !classified.values().any(|group| {
            group
                .observation_keys
                .iter()
                .any(|key| key == observation_key)
        }) {
            return Err(vec![format!(
                "observation {observation_key} is not assigned to a catalog group"
            )]);
        }
    }

    let mut catalog_groups = Vec::with_capacity(GROUPS.len());
    let mut coverage_groups = Vec::with_capacity(GROUPS.len());
    let mut coverage_entries = Vec::new();
    let mut group_entry_count = 0;

    for group_id in GROUPS {
        let group = classified
            .get(*group_id)
            .expect("parse_classification validates required groups");
        let mut entries = Vec::new();
        let mut source_sides = BTreeSet::new();
        let mut evidence_ids = BTreeSet::new();
        let mut observed_count = 0usize;
        let mut has_count_only = false;

        for observation_key in &group.observation_keys {
            let raw_observation = observations.get(observation_key).ok_or_else(|| {
                vec![format!(
                    "classification group {} references missing observation {observation_key}",
                    group.id
                )]
            })?;
            let spec = observation_spec(observation_key).expect("validated observation key");
            let record = export_observation(
                spec,
                raw_observation,
                &group.sheet,
                &mut source_sides,
                &mut evidence_ids,
                &sources,
            )?;
            observed_count += record.0;
            has_count_only |= record.1;
            entries.extend(record.2);
        }

        entries.sort_by(|left, right| {
            left.get("id")
                .and_then(Value::as_str)
                .cmp(&right.get("id").and_then(Value::as_str))
        });
        let status = if group.observation_keys.is_empty() {
            "NOT_STARTED"
        } else {
            "INVENTORIED"
        };
        let inventory_scope = if group.observation_keys.is_empty() {
            "not_observed"
        } else if has_count_only {
            "count_only"
        } else if group.id == "ui" || group.id == "entities" || group.id == "biomes" {
            "partial"
        } else {
            "enumerated"
        };
        let side_list = source_sides.into_iter().collect::<Vec<_>>();
        let inventory = json!({
            "state": if group.observation_keys.is_empty() { "not_observed" } else { "observed" },
            "scope": inventory_scope,
            "observed_count": observed_count,
            "source_sides": side_list,
            "observation_keys": group.observation_keys,
        });
        let catalog_group = json!({
            "id": group.id,
            "required": true,
            "status": status,
            "behavior_sheet": group.sheet,
            "inventory": inventory,
            "unresolved_questions": group.questions,
            "entries": entries,
        });
        let evidence = evidence_ids.into_iter().collect::<Vec<_>>();
        let coverage_group = json!({
            "id": group.id,
            "status": status,
            "behavior_sheet": group.sheet,
            "tests": [],
            "oracle_evidence": evidence,
        });
        for entry in &entries {
            let entry_id = entry["id"].as_str().expect("exported entry ID");
            let entry_sides = entry["source_sides"]
                .as_array()
                .expect("exported sides array")
                .iter()
                .filter_map(Value::as_str)
                .collect::<BTreeSet<_>>();
            let entry_evidence = ["client", "server"]
                .iter()
                .filter(|side| entry_sides.contains(**side))
                .map(|side| match *side {
                    "client" => "A07-CLIENT-REGISTRY-CENSUS",
                    _ => "A07-SERVER-REGISTRY-CENSUS",
                })
                .collect::<Vec<_>>();
            coverage_entries.push(json!({
                "id": entry_id,
                "status": "INVENTORIED",
                "behavior_sheet": group.sheet,
                "tests": [],
                "oracle_evidence": entry_evidence,
            }));
        }
        group_entry_count += entries.len();
        catalog_groups.push(catalog_group);
        coverage_groups.push(coverage_group);
    }

    let has_startup_counts = ["recipe_count", "achievement_count"]
        .iter()
        .any(|key| observations.contains_key(*key));
    if has_startup_counts && sources["server"].startup_log_sha256.is_none() {
        return Err(vec![
            "server startup-count observations require a hashed startup log".to_owned(),
        ]);
    }

    let mut evidence_registry = ["client", "server"]
        .iter()
        .map(|side| {
            let source = sources.get(*side).expect("both sources validated");
            json!({
                "id": if *side == "client" { "A07-CLIENT-REGISTRY-CENSUS" } else { "A07-SERVER-REGISTRY-CENSUS" },
                "task_id": "A07",
                "scope": "read-only initialized static registry inventory; does not establish behavior",
                "status": "PASS",
                "side": side,
                "version": "1.5.2",
                "jar_sha256": source.jar_sha256,
                "capture_sha256": source.capture_sha256,
            })
        })
        .collect::<Vec<_>>();
    if has_startup_counts {
        evidence_registry.push(json!({
            "id": "A06-SERVER-STARTUP-COUNTS",
            "task_id": "A06",
            "scope": "final 1.5.2 server startup counts only; registry rows and behavior remain unverified",
            "status": "PASS",
            "side": "server",
            "version": "1.5.2",
            "log_sha256": sources["server"].startup_log_sha256,
        }));
    }

    let source_json = json!({
        "client": {
            "jar_sha256": sources["client"].jar_sha256,
            "capture_sha256": sources["client"].capture_sha256,
            "oracle_evidence": "A07-CLIENT-REGISTRY-CENSUS",
        },
        "server": {
            "jar_sha256": sources["server"].jar_sha256,
            "capture_sha256": sources["server"].capture_sha256,
            "oracle_evidence": "A07-SERVER-REGISTRY-CENSUS",
            "startup_log_sha256": sources["server"].startup_log_sha256,
        }
    });
    let catalog = json!({
        "schema": 1,
        "version": "1.5.2",
        "sources": source_json,
        "groups": catalog_groups,
    });
    let coverage = json!({
        "schema": 1,
        "version": "1.5.2",
        "oracle_evidence_registry": evidence_registry,
        "test_registry": [],
        "groups": coverage_groups,
        "entries": coverage_entries,
    });

    validate_catalog_with_level(&catalog, &coverage, repo_root, ValidationLevel::Inventory)
        .map_err(|errors| {
            errors
                .into_iter()
                .map(|error| format!("generated catalog: {error}"))
                .collect::<Vec<_>>()
        })?;
    debug_assert_eq!(group_entry_count, coverage_entries.len());
    Ok((catalog, coverage))
}

pub fn export_catalog_files(
    input_path: &Path,
    classification_path: &Path,
    catalog_path: &Path,
    coverage_path: &Path,
    repo_root: &Path,
) -> Result<(usize, usize), String> {
    let input_canonical = input_path.canonicalize().map_err(|error| {
        format!(
            "cannot read catalog input {}: {error}",
            input_path.display()
        )
    })?;
    let classification_canonical = classification_path.canonicalize().map_err(|error| {
        format!(
            "cannot read classification {}: {error}",
            classification_path.display()
        )
    })?;
    let catalog_destination = canonical_destination(catalog_path)?;
    let coverage_destination = canonical_destination(coverage_path)?;
    if catalog_destination == coverage_destination {
        return Err("catalog and coverage output paths must be different".to_owned());
    }
    if catalog_destination == input_canonical || catalog_destination == classification_canonical {
        return Err("catalog output must not overwrite an input file".to_owned());
    }
    if coverage_destination == input_canonical || coverage_destination == classification_canonical {
        return Err("coverage output must not overwrite an input file".to_owned());
    }
    if catalog_destination.exists() || coverage_destination.exists() {
        return Err("catalog and coverage output files must not already exist".to_owned());
    }

    let input_bytes = fs::read(&input_canonical).map_err(|error| {
        format!(
            "cannot read catalog input {}: {error}",
            input_canonical.display()
        )
    })?;
    let classification_bytes = fs::read(&classification_canonical).map_err(|error| {
        format!(
            "cannot read classification {}: {error}",
            classification_canonical.display()
        )
    })?;
    let input: Value = serde_json::from_slice(&input_bytes)
        .map_err(|error| format!("cannot parse catalog input: {error}"))?;
    let classification: Value = serde_json::from_slice(&classification_bytes)
        .map_err(|error| format!("cannot parse classification: {error}"))?;
    let (catalog, coverage) =
        export_catalog(&input, &classification, repo_root).map_err(|errors| errors.join("\n"))?;
    let catalog_bytes = pretty_json(&catalog)?;
    let coverage_bytes = pretty_json(&coverage)?;

    write_new_file(&catalog_destination, &catalog_bytes)?;
    if let Err(error) = write_new_file(&coverage_destination, &coverage_bytes) {
        let _ = fs::remove_file(&catalog_destination);
        return Err(error);
    }
    let groups = catalog["groups"].as_array().expect("validated groups");
    let entries = groups
        .iter()
        .filter_map(|group| group["entries"].as_array())
        .map(Vec::len)
        .sum();
    Ok((entries, groups.len()))
}

fn pretty_json(value: &Value) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot create output {}: {error}", path.display()))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(format!("cannot write output {}: {error}", path.display()));
    }
    Ok(())
}

fn canonical_destination(path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = parent.canonicalize().map_err(|error| {
        format!(
            "cannot access output directory {}: {error}",
            parent.display()
        )
    })?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("output path {} has no file name", path.display()))?;
    Ok(parent.join(file_name))
}

fn parse_input(input: &Value) -> Result<BTreeMap<String, Source>, Vec<String>> {
    let object = require_object(input, "input")?;
    require_exact_keys(
        object,
        &["schema", "version", "sources", "observations"],
        "input",
    )?;
    if object.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err(vec!["input schema must be 1".to_owned()]);
    }
    if object.get("version").and_then(Value::as_str) != Some("1.5.2") {
        return Err(vec!["input version must be 1.5.2".to_owned()]);
    }
    let sources = object
        .get("sources")
        .and_then(Value::as_object)
        .ok_or_else(|| vec!["input sources must be an object".to_owned()])?;
    require_exact_keys(sources, &["client", "server"], "input sources")?;
    let mut parsed = BTreeMap::new();
    for side in ["client", "server"] {
        let side_object = sources[side]
            .as_object()
            .ok_or_else(|| vec![format!("input source {side} must be an object")])?;
        let required = ["jar_sha256", "capture_sha256"];
        for key in side_object.keys() {
            if !(required.contains(&key.as_str())
                || side == "server" && key == "startup_log_sha256")
            {
                return Err(vec![format!(
                    "input source {side} has unknown input field {key}"
                )]);
            }
        }
        for key in required {
            if !side_object.contains_key(key) {
                return Err(vec![format!("input source {side} is missing field {key}")]);
            }
        }
        let jar_sha256 = required_string(side_object, "jar_sha256", side)?;
        let capture_sha256 = required_string(side_object, "capture_sha256", side)?;
        let startup_log_sha256 = side_object.get("startup_log_sha256").and_then(|value| {
            value
                .as_str()
                .filter(|value| is_sha256(value))
                .map(str::to_owned)
        });
        if side_object.contains_key("startup_log_sha256") && startup_log_sha256.is_none() {
            return Err(vec![
                "input source server has an invalid startup-log SHA-256".to_owned(),
            ]);
        }
        if !is_sha256(&jar_sha256) || !is_sha256(&capture_sha256) {
            return Err(vec![format!("input source {side} has an invalid SHA-256")]);
        }
        parsed.insert(
            side.to_owned(),
            Source {
                jar_sha256,
                capture_sha256,
                startup_log_sha256,
            },
        );
    }
    let observations = object
        .get("observations")
        .and_then(Value::as_object)
        .ok_or_else(|| vec!["input observations must be an object".to_owned()])?;
    for (key, observation) in observations {
        let spec = observation_spec(key)
            .ok_or_else(|| vec![format!("unknown input observation {key}")])?;
        validate_observation(spec, observation)?;
    }
    Ok(parsed)
}

fn validate_observation(spec: &ObservationSpec, value: &Value) -> Result<(), Vec<String>> {
    let context = format!("observation {}", spec.key);
    let object = require_object(value, &context)?;
    let kind = match spec.kind {
        ObservationKind::Numeric => "numeric_registry",
        ObservationKind::NumericNamed => "numeric_named_registry",
        ObservationKind::NumericKeyed => "numeric_key_registry",
        ObservationKind::Named => "named_registry",
        ObservationKind::CodeOnly => "code_registry",
        ObservationKind::CountOnly => "count_only",
    };
    if object.get("kind").and_then(Value::as_str) != Some(kind) {
        return Err(vec![format!("{context} kind must be {kind}")]);
    }
    let sides = parse_sides(object.get("source_sides"), &context)?;
    if spec.kind == ObservationKind::CountOnly {
        require_exact_keys(object, &["kind", "source_sides", "count"], &context)?;
        if object.get("count").and_then(Value::as_u64).is_none() {
            return Err(vec![format!(
                "{context} count must be a nonnegative integer"
            )]);
        }
        return Ok(());
    }
    require_exact_keys(object, &["kind", "source_sides", "entries"], &context)?;
    let entries = object
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| vec![format!("{context} entries must be an array")])?;
    let mut entry_ids = BTreeSet::new();
    let mut union_sides = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let entry_context = format!("{context} entries[{index}]");
        let entry = require_object(entry, &entry_context)?;
        let keys = match spec.kind {
            ObservationKind::Numeric => &["numeric_id", "source_sides"][..],
            ObservationKind::NumericNamed => &["numeric_id", "name", "source_sides"][..],
            ObservationKind::NumericKeyed => &["numeric_id", "key", "source_sides"][..],
            ObservationKind::Named => &["name", "source_sides"][..],
            ObservationKind::CodeOnly => &["code", "source_sides"][..],
            ObservationKind::CountOnly => unreachable!(),
        };
        require_exact_keys(entry, keys, &entry_context)?;
        let id = match spec.kind {
            ObservationKind::Numeric
            | ObservationKind::NumericNamed
            | ObservationKind::NumericKeyed => {
                let id = entry
                    .get("numeric_id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        vec![format!(
                            "{entry_context} numeric_id must be a nonnegative integer"
                        )]
                    })?;
                if id > i32::MAX as u64 {
                    return Err(vec![format!("{entry_context} numeric_id is out of range")]);
                }
                id.to_string()
            }
            ObservationKind::Named => {
                let name = required_string(entry, "name", &entry_context)?;
                if !is_safe_name(&name) {
                    return Err(vec![format!(
                        "{entry_context} name is not a safe registry name"
                    )]);
                }
                name.to_ascii_lowercase()
            }
            ObservationKind::CodeOnly => {
                let code = required_string(entry, "code", &entry_context)?;
                if !is_safe_format_code(&code) {
                    return Err(vec![format!(
                        "{entry_context} has an unsupported format code"
                    )]);
                }
                code
            }
            ObservationKind::CountOnly => unreachable!(),
        };
        if !entry_ids.insert(id.clone()) {
            return Err(vec![format!("{context} has duplicate registry key {id}")]);
        }
        match spec.kind {
            ObservationKind::NumericNamed => {
                let name = required_string(entry, "name", &entry_context)?;
                if !is_safe_name(&name) {
                    return Err(vec![format!(
                        "{entry_context} name must be a safe registry name"
                    )]);
                }
            }
            ObservationKind::NumericKeyed => {
                let key = required_string(entry, "key", &entry_context)?;
                if !is_safe_key(&key) {
                    return Err(vec![format!(
                        "{entry_context} key is not a safe registry key"
                    )]);
                }
            }
            _ => {}
        }
        let entry_sides = parse_sides(entry.get("source_sides"), &entry_context)?;
        if !entry_sides.is_subset(&sides) {
            return Err(vec![format!(
                "{entry_context} source sides exceed the observation sides"
            )]);
        }
        union_sides.extend(entry_sides);
    }
    if union_sides != sides {
        return Err(vec![format!(
            "{context} source sides do not match its entries"
        )]);
    }
    Ok(())
}

fn export_observation(
    spec: &ObservationSpec,
    raw: &Value,
    behavior_sheet: &str,
    group_sides: &mut BTreeSet<String>,
    evidence_ids: &mut BTreeSet<String>,
    _sources: &BTreeMap<String, Source>,
) -> Result<(usize, bool, Vec<Value>), Vec<String>> {
    validate_observation(spec, raw)?;
    let object = raw.as_object().expect("validated observation object");
    let sides = parse_sides(object.get("source_sides"), spec.key)?;
    group_sides.extend(sides.iter().cloned());
    for side in &sides {
        if spec.kind == ObservationKind::CountOnly {
            evidence_ids.insert("A06-SERVER-STARTUP-COUNTS".to_owned());
        } else {
            evidence_ids.insert(if side == "client" {
                "A07-CLIENT-REGISTRY-CENSUS".to_owned()
            } else {
                "A07-SERVER-REGISTRY-CENSUS".to_owned()
            });
        }
    }
    if spec.kind == ObservationKind::CountOnly {
        let count = object["count"].as_u64().expect("validated count") as usize;
        return Ok((count, true, Vec::new()));
    }
    let mut exported = Vec::new();
    for raw_entry in object["entries"].as_array().expect("validated entries") {
        let entry = raw_entry.as_object().expect("validated entry object");
        let source_sides = parse_sides(entry.get("source_sides"), spec.key)?;
        let (id, mut out) = match spec.kind {
            ObservationKind::Numeric
            | ObservationKind::NumericNamed
            | ObservationKind::NumericKeyed => {
                let numeric_id = entry["numeric_id"].as_u64().expect("validated numeric id");
                let id = format!("{}:{numeric_id}", spec.id_prefix);
                let mut out = Map::new();
                out.insert("id".to_owned(), json!(id));
                out.insert("kind".to_owned(), json!(spec.entry_kind));
                out.insert("numeric_id".to_owned(), json!(numeric_id));
                match spec.kind {
                    ObservationKind::NumericNamed => {
                        out.insert("name".to_owned(), entry["name"].clone());
                    }
                    ObservationKind::NumericKeyed => {
                        out.insert("key".to_owned(), entry["key"].clone());
                    }
                    _ => {}
                }
                (id, out)
            }
            ObservationKind::Named => {
                let name = entry["name"].as_str().expect("validated name");
                let id = format!("{}:{}", spec.id_prefix, name.to_ascii_lowercase());
                let mut out = Map::new();
                out.insert("id".to_owned(), json!(id));
                out.insert("kind".to_owned(), json!(spec.entry_kind));
                out.insert("name".to_owned(), json!(name));
                (id, out)
            }
            ObservationKind::CodeOnly => {
                let code = entry["code"].as_str().expect("validated code");
                let id = format!("{}:{code}", spec.id_prefix);
                let mut out = Map::new();
                out.insert("id".to_owned(), json!(id));
                out.insert("kind".to_owned(), json!(spec.entry_kind));
                out.insert("code".to_owned(), json!(code));
                (id, out)
            }
            ObservationKind::CountOnly => unreachable!(),
        };
        out.insert("source_sides".to_owned(), json!(source_sides));
        out.insert("behavior_sheet".to_owned(), json!(behavior_sheet));
        let _ = id;
        exported.push(Value::Object(out));
    }
    Ok((exported.len(), false, exported))
}

fn parse_classification(value: &Value) -> Result<BTreeMap<String, ClassifiedGroup>, Vec<String>> {
    let object = require_object(value, "classification")?;
    require_exact_keys(object, &["schema", "version", "groups"], "classification")?;
    if object.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err(vec!["classification schema must be 1".to_owned()]);
    }
    if object.get("version").and_then(Value::as_str) != Some("1.5.2") {
        return Err(vec!["classification version must be 1.5.2".to_owned()]);
    }
    let rows = object
        .get("groups")
        .and_then(Value::as_array)
        .ok_or_else(|| vec!["classification groups must be an array".to_owned()])?;
    let mut parsed = BTreeMap::new();
    for (index, row) in rows.iter().enumerate() {
        let context = format!("classification groups[{index}]");
        let row = require_object(row, &context)?;
        require_exact_keys(
            row,
            &[
                "id",
                "required",
                "behavior_sheet",
                "observation_keys",
                "unresolved_questions",
            ],
            &context,
        )?;
        let id = required_string(row, "id", &context)?;
        if !GROUPS.contains(&id.as_str()) {
            return Err(vec![format!("unknown classification group {id}")]);
        }
        if row.get("required").and_then(Value::as_bool) != Some(true) {
            return Err(vec![format!("classification group {id} must be required")]);
        }
        let sheet = required_string(row, "behavior_sheet", &context)?;
        if !safe_sheet_path(&sheet) {
            return Err(vec![format!("unsafe behavior sheet path {sheet}")]);
        }
        let observation_values = row["observation_keys"].as_array().ok_or_else(|| {
            vec![format!(
                "classification group {id} observation_keys must be an array"
            )]
        })?;
        let mut observation_keys = Vec::new();
        for value in observation_values {
            let key = value.as_str().ok_or_else(|| {
                vec![format!(
                    "classification group {id} has invalid observation key"
                )]
            })?;
            let spec = observation_spec(key)
                .ok_or_else(|| vec![format!("unknown classification observation {key}")])?;
            if spec.group != id {
                return Err(vec![format!(
                    "observation {key} cannot be assigned to group {id}"
                )]);
            }
            if observation_keys.iter().any(|seen| seen == key) {
                return Err(vec![format!(
                    "classification group {id} duplicates observation {key}"
                )]);
            }
            observation_keys.push(key.to_owned());
        }
        let question_values = row["unresolved_questions"]
            .as_array()
            .filter(|questions| !questions.is_empty())
            .ok_or_else(|| {
                vec![format!(
                    "classification group {id} must list unresolved questions"
                )]
            })?;
        let mut questions = Vec::new();
        for value in question_values {
            let question = value
                .as_str()
                .filter(|question| !question.trim().is_empty() && question.len() <= 400)
                .ok_or_else(|| {
                    vec![format!(
                        "classification group {id} has an invalid unresolved question"
                    )]
                })?;
            questions.push(question.to_owned());
        }
        let classified = ClassifiedGroup {
            id: id.clone(),
            sheet,
            observation_keys,
            questions,
        };
        if parsed.insert(id.clone(), classified).is_some() {
            return Err(vec![format!("duplicate classification group {id}")]);
        }
    }
    for group in GROUPS {
        if !parsed.contains_key(*group) {
            return Err(vec![format!(
                "classification is missing required group {group}"
            )]);
        }
    }
    Ok(parsed)
}

fn observation_spec(key: &str) -> Option<&'static ObservationSpec> {
    OBSERVATIONS.iter().find(|spec| spec.key == key)
}

fn require_object<'a>(
    value: &'a Value,
    context: &str,
) -> Result<&'a Map<String, Value>, Vec<String>> {
    value
        .as_object()
        .ok_or_else(|| vec![format!("{context} must be an object")])
}

fn require_exact_keys(
    object: &Map<String, Value>,
    expected: &[&str],
    context: &str,
) -> Result<(), Vec<String>> {
    for key in object.keys() {
        if !expected.contains(&key.as_str()) {
            return Err(vec![format!("{context} has unknown input field {key}")]);
        }
    }
    for key in expected {
        if !object.contains_key(*key) {
            return Err(vec![format!("{context} is missing field {key}")]);
        }
    }
    Ok(())
}

fn required_string(
    object: &Map<String, Value>,
    field: &str,
    context: &str,
) -> Result<String, Vec<String>> {
    object
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| vec![format!("{context} field {field} must be a nonempty string")])
}

fn parse_sides(value: Option<&Value>, context: &str) -> Result<BTreeSet<String>, Vec<String>> {
    let values = value
        .and_then(Value::as_array)
        .ok_or_else(|| vec![format!("{context} source_sides must be an array")])?;
    let mut sides = BTreeSet::new();
    for value in values {
        let side = value
            .as_str()
            .filter(|side| ["client", "server"].contains(side))
            .ok_or_else(|| vec![format!("{context} has an unknown source side")])?;
        if !sides.insert(side.to_owned()) {
            return Err(vec![format!("{context} duplicates source side {side}")]);
        }
    }
    if sides.is_empty() {
        return Err(vec![format!("{context} source_sides must not be empty")]);
    }
    Ok(sides)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn is_safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn is_safe_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn is_safe_format_code(value: &str) -> bool {
    value.len() == 1 && "0123456789abcdefklmnor".contains(value)
}

fn safe_sheet_path(value: &str) -> bool {
    let path = Path::new(value);
    !value.contains('\\')
        && !path.is_absolute()
        && value.starts_with("docs/compat/features/")
        && value.ends_with(".md")
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
