use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use serde_json::Value;

const KNOWN_GROUPS: &[&str] = &[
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

const COVERAGE_STATUSES: &[&str] = &[
    "NOT_STARTED",
    "INVENTORIED",
    "RESEARCHED",
    "IMPLEMENTED",
    "UNVERIFIED",
    "PASS",
    "FAILED",
    "BLOCKED",
    "STALE",
];
const TEST_STATUSES: &[&str] = &["PASS", "FAILED", "NOT_RUN", "STALE", "SKIPPED"];
const EVIDENCE_STATUSES: &[&str] = &["PASS", "FAIL", "INCOMPLETE"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationLevel {
    Inventory,
    Complete,
}

impl ValidationLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Complete => "complete",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSummary {
    pub version: String,
    pub entry_count: usize,
    pub group_count: usize,
}

pub fn validate_catalog(
    catalog: &Value,
    coverage: &Value,
    repo_root: &Path,
) -> Result<CatalogSummary, Vec<String>> {
    validate_catalog_with_level(catalog, coverage, repo_root, ValidationLevel::Inventory)
}

pub fn validate_catalog_with_level(
    catalog: &Value,
    coverage: &Value,
    repo_root: &Path,
    level: ValidationLevel,
) -> Result<CatalogSummary, Vec<String>> {
    let Some(catalog) = catalog.as_object() else {
        return Err(vec!["catalog root must be a JSON object".to_owned()]);
    };
    let version = catalog
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(groups) = catalog.get("groups").and_then(Value::as_array) else {
        return Err(vec!["catalog groups must be an array".to_owned()]);
    };
    let Some(coverage) = coverage.as_object() else {
        return Err(vec!["coverage root must be a JSON object".to_owned()]);
    };
    let Some(coverage_entries) = coverage.get("entries").and_then(Value::as_array) else {
        return Err(vec!["coverage entries must be an array".to_owned()]);
    };
    let mut ids = BTreeSet::new();
    let mut errors = Vec::new();
    let mut entry_count = 0;
    let mut group_counts = BTreeMap::new();
    let mut group_ids = BTreeSet::new();
    let mut group_statuses = BTreeMap::<String, String>::new();
    let mut group_inventories = BTreeMap::<String, (String, String, usize)>::new();
    let mut group_sheets = BTreeMap::<String, String>::new();
    let mut required_ids = BTreeSet::new();
    let mut catalog_sheets = BTreeMap::new();
    let canonical_root = repo_root.canonicalize().ok();
    if canonical_root.is_none() {
        errors.push(format!(
            "cannot resolve repository root {}",
            repo_root.display()
        ));
    }
    for group in groups {
        let Some(group) = group.as_object() else {
            errors.push("catalog group must be an object".to_owned());
            continue;
        };
        let group_id = group.get("id").and_then(Value::as_str).unwrap_or_default();
        if !group_ids.insert(group_id.to_owned()) {
            errors.push(format!("duplicate catalog group ID {group_id}"));
        }
        if !KNOWN_GROUPS.contains(&group_id) {
            errors.push(format!("unknown catalog group {group_id}"));
        }
        let required = group
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if KNOWN_GROUPS.contains(&group_id) && !required {
            errors.push(format!("catalog group {group_id} must be required"));
        }
        let group_status = group
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !COVERAGE_STATUSES.contains(&group_status) {
            errors.push(format!(
                "catalog group {group_id} has unknown status {group_status}"
            ));
        }
        group_statuses.insert(group_id.to_owned(), group_status.to_owned());
        let group_sheet = group
            .get("behavior_sheet")
            .and_then(Value::as_str)
            .unwrap_or_default();
        group_sheets.insert(group_id.to_owned(), group_sheet.to_owned());
        validate_behavior_sheet(
            group_sheet,
            canonical_root.as_deref(),
            group_id,
            &mut errors,
        );
        match group.get("inventory").and_then(Value::as_object) {
            Some(inventory) => {
                let state = inventory
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let scope = inventory
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let observed_count = inventory
                    .get("observed_count")
                    .and_then(Value::as_u64)
                    .map(|value| value as usize);
                let source_sides = inventory.get("source_sides").and_then(Value::as_array);
                let observation_keys = inventory.get("observation_keys").and_then(Value::as_array);
                if !["observed", "not_observed"].contains(&state) {
                    errors.push(format!(
                        "catalog group {group_id} has unknown inventory state {state}"
                    ));
                }
                if !["enumerated", "partial", "count_only", "not_observed"].contains(&scope) {
                    errors.push(format!(
                        "catalog group {group_id} has unknown inventory scope {scope}"
                    ));
                }
                if source_sides.is_none() || observation_keys.is_none() || observed_count.is_none()
                {
                    errors.push(format!(
                        "catalog group {group_id} has incomplete inventory metadata"
                    ));
                }
                let mut seen_sides = BTreeSet::new();
                if let Some(source_sides) = source_sides {
                    for side in source_sides {
                        match side.as_str() {
                            Some(side) if ["client", "server"].contains(&side) => {
                                if !seen_sides.insert(side.to_owned()) {
                                    errors.push(format!(
                                        "catalog group {group_id} duplicates source side {side}"
                                    ));
                                }
                            }
                            _ => errors.push(format!(
                                "catalog group {group_id} has an invalid source side"
                            )),
                        }
                    }
                }
                if let Some(keys) = observation_keys {
                    let mut seen = BTreeSet::new();
                    for key in keys {
                        match key.as_str().filter(|key| !key.is_empty()) {
                            Some(key) if !seen.insert(key.to_owned()) => errors.push(format!(
                                "catalog group {group_id} duplicates observation {key}"
                            )),
                            Some(_) => {}
                            None => errors.push(format!(
                                "catalog group {group_id} has an invalid observation key"
                            )),
                        }
                    }
                }
                if group_status == "NOT_STARTED" && state != "not_observed" {
                    errors.push(format!(
                        "catalog group {group_id} status does not match its inventory state"
                    ));
                }
                if state == "not_observed"
                    && ["INVENTORIED", "RESEARCHED", "IMPLEMENTED", "PASS"].contains(&group_status)
                {
                    errors.push(format!(
                        "catalog group {group_id} status does not match its inventory state"
                    ));
                }
                if state == "not_observed"
                    && (scope != "not_observed"
                        || observed_count != Some(0)
                        || !seen_sides.is_empty()
                        || observation_keys.is_some_and(|keys| !keys.is_empty()))
                {
                    errors.push(format!(
                        "catalog group {group_id} has inconsistent not-observed inventory metadata"
                    ));
                }
                if state == "observed"
                    && (scope == "not_observed"
                        || seen_sides.is_empty()
                        || observation_keys.is_some_and(Vec::is_empty))
                {
                    errors.push(format!(
                        "catalog group {group_id} has inconsistent observed inventory metadata"
                    ));
                }
                group_inventories.insert(
                    group_id.to_owned(),
                    (
                        state.to_owned(),
                        scope.to_owned(),
                        observed_count.unwrap_or(0),
                    ),
                );
            }
            None => {
                errors.push(format!(
                    "catalog group {group_id} inventory must be an object"
                ));
                group_inventories.insert(group_id.to_owned(), (String::new(), String::new(), 0));
            }
        }
        let Some(entries) = group.get("entries").and_then(Value::as_array) else {
            errors.push(format!("catalog group {group_id} entries must be an array"));
            continue;
        };
        group_counts.insert(group_id.to_owned(), entries.len());
        if let Some((_, scope, observed_count)) = group_inventories.get(group_id) {
            if ["enumerated", "partial"].contains(&scope.as_str())
                && *observed_count != entries.len()
            {
                errors.push(format!(
                    "catalog group {group_id} observed count does not match its entries"
                ));
            }
            if scope == "count_only" && !entries.is_empty() {
                errors.push(format!(
                    "catalog group {group_id} count-only inventory must not include entries"
                ));
            }
        }
        for entry in entries {
            let Some(entry) = entry.as_object() else {
                errors.push(format!("catalog group {group_id} entry must be an object"));
                continue;
            };
            let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
            entry_count += 1;
            if !ids.insert(id.to_owned()) {
                errors.push(format!("duplicate catalog entry ID {id}"));
            }
            if required {
                required_ids.insert(id.to_owned());
            }
            let behavior_sheet = entry
                .get("behavior_sheet")
                .and_then(Value::as_str)
                .unwrap_or_default();
            catalog_sheets.insert(id.to_owned(), behavior_sheet.to_owned());
            validate_behavior_sheet(behavior_sheet, canonical_root.as_deref(), id, &mut errors);
        }
    }
    for required_group in KNOWN_GROUPS {
        if !group_ids.contains(*required_group) {
            errors.push(format!(
                "catalog is missing required group {required_group}"
            ));
        }
    }

    let mut oracle_evidence_statuses = BTreeMap::new();
    match coverage
        .get("oracle_evidence_registry")
        .and_then(Value::as_array)
    {
        Some(registry) => {
            for evidence in registry {
                let Some(evidence) = evidence.as_object() else {
                    errors.push("oracle evidence registry entry must be an object".to_owned());
                    continue;
                };
                let evidence_id = evidence
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let status = evidence
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if evidence_id.is_empty() {
                    errors.push("oracle evidence registry entry is missing its ID".to_owned());
                } else if oracle_evidence_statuses.contains_key(evidence_id) {
                    errors.push(format!(
                        "duplicate oracle evidence registry ID {evidence_id}"
                    ));
                } else {
                    oracle_evidence_statuses.insert(evidence_id.to_owned(), status.to_owned());
                }
                if !EVIDENCE_STATUSES.contains(&status) {
                    errors.push(format!(
                        "oracle evidence {evidence_id} has unknown status {status}"
                    ));
                }
            }
        }
        None => errors.push("coverage oracle_evidence_registry must be an array".to_owned()),
    }

    let mut coverage_group_ids = BTreeSet::new();
    match coverage.get("groups").and_then(Value::as_array) {
        Some(coverage_groups) => {
            for group in coverage_groups {
                let Some(group) = group.as_object() else {
                    errors.push("coverage group must be an object".to_owned());
                    continue;
                };
                let id = group.get("id").and_then(Value::as_str).unwrap_or_default();
                if !group_ids.contains(id) {
                    errors.push(format!("coverage references unknown catalog group {id}"));
                }
                if !coverage_group_ids.insert(id.to_owned()) {
                    errors.push(format!("duplicate coverage group ID {id}"));
                }
                let status = group
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !COVERAGE_STATUSES.contains(&status) {
                    errors.push(format!("coverage group {id} has unknown status {status}"));
                }
                if group_statuses
                    .get(id)
                    .is_some_and(|catalog_status| catalog_status != status)
                {
                    errors.push(format!("coverage group {id} status mismatch"));
                }
                let sheet = group
                    .get("behavior_sheet")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if group_sheets
                    .get(id)
                    .is_some_and(|catalog_sheet| catalog_sheet != sheet)
                {
                    errors.push(format!("coverage group {id} behavior sheet mismatch"));
                }
                if group.get("tests").and_then(Value::as_array).is_none() {
                    errors.push(format!("coverage group {id} tests must be an array"));
                }
                let evidence = group.get("oracle_evidence").and_then(Value::as_array);
                if evidence.is_none() {
                    errors.push(format!(
                        "coverage group {id} oracle_evidence must be an array"
                    ));
                    continue;
                }
                let evidence = evidence.expect("checked array");
                let required = groups
                    .iter()
                    .find_map(|catalog_group| {
                        let catalog_group = catalog_group.as_object()?;
                        (catalog_group.get("id").and_then(Value::as_str) == Some(id)).then(|| {
                            catalog_group
                                .get("required")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false);
                let inventory_state = group_inventories
                    .get(id)
                    .map(|inventory| inventory.0.as_str())
                    .unwrap_or("");
                if required && inventory_state == "observed" && evidence.is_empty() {
                    errors.push(format!(
                        "observed required catalog group {id} has no oracle evidence"
                    ));
                }
                if level == ValidationLevel::Complete && required {
                    if status != "PASS" {
                        errors.push(format!(
                            "required catalog group {id} status {status} is not PASS"
                        ));
                    }
                    let (state, scope, count) = group_inventories
                        .get(id)
                        .map(|(state, scope, count)| (state.as_str(), scope.as_str(), *count))
                        .unwrap_or(("", "", 0));
                    if state != "observed" || scope != "enumerated" || count == 0 {
                        errors.push(format!(
                            "required catalog group {id} inventory is not fully enumerated"
                        ));
                    }
                    if evidence.is_empty() {
                        errors.push(format!(
                            "required catalog group {id} has no oracle evidence"
                        ));
                    }
                }
                let mut seen_evidence = BTreeSet::new();
                for evidence_id in evidence {
                    let evidence_id = evidence_id.as_str().unwrap_or_default();
                    if !seen_evidence.insert(evidence_id.to_owned()) {
                        errors.push(format!(
                            "coverage group {id} duplicates oracle evidence {evidence_id}"
                        ));
                    }
                    match oracle_evidence_statuses.get(evidence_id) {
                        None => errors.push(format!(
                            "coverage group {id} references unknown oracle evidence {evidence_id}"
                        )),
                        Some(evidence_status)
                            if level == ValidationLevel::Complete
                                && required
                                && evidence_status != "PASS" =>
                        {
                            errors.push(format!(
                                "oracle evidence {evidence_id} has status {evidence_status}"
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        None => errors.push("coverage groups must be an array".to_owned()),
    }
    for id in &group_ids {
        if !coverage_group_ids.contains(id) {
            errors.push(format!(
                "catalog group {id} is missing from coverage groups"
            ));
        }
    }

    let mut test_registry = BTreeMap::<String, (BTreeSet<String>, String)>::new();
    match coverage.get("test_registry").and_then(Value::as_array) {
        Some(registry) => {
            for test in registry {
                let Some(test) = test.as_object() else {
                    errors.push("test registry entry must be an object".to_owned());
                    continue;
                };
                let test_id = test.get("id").and_then(Value::as_str).unwrap_or_default();
                if test_id.is_empty() {
                    errors.push("test registry entry is missing its ID".to_owned());
                    continue;
                }
                let Some(catalog_ids) = test.get("catalog_ids").and_then(Value::as_array) else {
                    errors.push(format!(
                        "test registry entry {test_id} catalog_ids must be an array"
                    ));
                    continue;
                };
                let status = test
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !TEST_STATUSES.contains(&status) {
                    errors.push(format!("test {test_id} has unknown status {status}"));
                }
                let mut referenced_ids = BTreeSet::new();
                for catalog_id in catalog_ids {
                    let catalog_id = catalog_id.as_str().unwrap_or_default();
                    if !ids.contains(catalog_id) {
                        errors.push(format!(
                            "test registry entry {test_id} references unknown catalog entry {catalog_id}"
                        ));
                    }
                    if !referenced_ids.insert(catalog_id.to_owned()) {
                        errors.push(format!(
                            "test registry entry {test_id} duplicates catalog entry {catalog_id}"
                        ));
                    }
                }
                if test_registry
                    .insert(test_id.to_owned(), (referenced_ids, status.to_owned()))
                    .is_some()
                {
                    errors.push(format!("duplicate test registry ID {test_id}"));
                }
            }
        }
        None => errors.push("coverage test_registry must be an array".to_owned()),
    }

    let mut coverage_ids = BTreeSet::new();
    let mut coverage_test_links = BTreeMap::<String, BTreeSet<String>>::new();
    for entry in coverage_entries {
        let Some(entry) = entry.as_object() else {
            errors.push("coverage entry must be an object".to_owned());
            continue;
        };
        let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
        if !ids.contains(id) {
            errors.push(format!("coverage references unknown catalog entry {id}"));
        }
        if !coverage_ids.insert(id.to_owned()) {
            errors.push(format!("duplicate coverage entry ID {id}"));
        }

        let behavior_sheet = entry
            .get("behavior_sheet")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(catalog_sheet) = catalog_sheets.get(id) {
            if catalog_sheet != behavior_sheet {
                errors.push(format!(
                    "coverage entry {id} behavior sheet mismatch: catalog {catalog_sheet}, coverage {behavior_sheet}"
                ));
            }
        }
        if behavior_sheet.is_empty() {
            errors.push(format!(
                "coverage entry {id} has no behavior sheet reference"
            ));
        } else {
            validate_behavior_sheet(behavior_sheet, canonical_root.as_deref(), id, &mut errors);
        }

        let status = entry
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !COVERAGE_STATUSES.contains(&status) {
            errors.push(format!("coverage entry {id} has unknown status {status}"));
        }
        if level == ValidationLevel::Complete && required_ids.contains(id) && status != "PASS" {
            errors.push(format!(
                "required catalog entry {id} status {status} is not PASS"
            ));
        }

        let mut entry_test_ids = BTreeSet::new();
        match entry.get("tests").and_then(Value::as_array) {
            Some(test_ids) => {
                for test_id in test_ids {
                    let test_id = test_id.as_str().unwrap_or_default();
                    if !entry_test_ids.insert(test_id.to_owned()) {
                        errors.push(format!("coverage entry {id} duplicates test {test_id}"));
                    }
                    match test_registry.get(test_id) {
                        None => errors.push(format!(
                            "coverage entry {id} references unknown test {test_id}"
                        )),
                        Some((catalog_ids, _)) if !catalog_ids.contains(id) => errors.push(
                            format!("test {test_id} does not reference catalog entry {id}"),
                        ),
                        Some((_, test_status)) => {
                            if (level == ValidationLevel::Complete || status == "PASS")
                                && test_status != "PASS"
                            {
                                errors.push(format!("test {test_id} has status {test_status}"));
                            }
                            coverage_test_links
                                .entry(id.to_owned())
                                .or_default()
                                .insert(test_id.to_owned());
                        }
                    }
                }
            }
            None => errors.push(format!("coverage entry {id} tests must be an array")),
        }

        let evidence = entry.get("oracle_evidence").and_then(Value::as_array);
        if required_ids.contains(id) && evidence.is_none_or(Vec::is_empty) {
            errors.push(format!(
                "required catalog entry {id} has no oracle evidence"
            ));
        }
        if let Some(evidence) = evidence {
            if (level == ValidationLevel::Complete || status == "PASS") && evidence.is_empty() {
                errors.push(format!("coverage entry {id} has no oracle evidence"));
            }
            let mut entry_evidence_ids = BTreeSet::new();
            for evidence_id in evidence {
                let evidence_id = evidence_id.as_str().unwrap_or_default();
                if !entry_evidence_ids.insert(evidence_id.to_owned()) {
                    errors.push(format!(
                        "coverage entry {id} duplicates oracle evidence {evidence_id}"
                    ));
                }
                match oracle_evidence_statuses.get(evidence_id) {
                    None => errors.push(format!(
                        "coverage entry {id} references unknown oracle evidence {evidence_id}"
                    )),
                    Some(evidence_status)
                        if (level == ValidationLevel::Complete || status == "PASS")
                            && evidence_status != "PASS" =>
                    {
                        errors.push(format!(
                            "oracle evidence {evidence_id} has status {evidence_status}"
                        ));
                    }
                    Some(_) => {}
                }
            }
        }

        if status == "PASS"
            && entry
                .get("tests")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        {
            errors.push(format!("coverage entry {id} has PASS status without tests"));
        }
    }
    for (test_id, (catalog_ids, _)) in &test_registry {
        for catalog_id in catalog_ids {
            if !coverage_test_links
                .get(catalog_id)
                .is_some_and(|tests| tests.contains(test_id))
            {
                errors.push(format!(
                    "test registry entry {test_id} is missing from coverage for {catalog_id}"
                ));
            }
        }
    }
    for id in &ids {
        if !coverage_ids.contains(id) {
            errors.push(format!("catalog entry {id} is missing from coverage"));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(CatalogSummary {
        version,
        entry_count,
        group_count: group_counts.len(),
    })
}

fn validate_behavior_sheet(
    sheet: &str,
    canonical_root: Option<&Path>,
    entry_id: &str,
    errors: &mut Vec<String>,
) {
    if sheet.is_empty() {
        errors.push(format!(
            "catalog entry {entry_id} has no behavior sheet reference"
        ));
        return;
    }

    let relative_path = Path::new(sheet);
    let is_lexically_safe = !sheet.contains('\\')
        && !relative_path.is_absolute()
        && sheet.starts_with("docs/compat/features/")
        && sheet.ends_with(".md")
        && relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !is_lexically_safe {
        errors.push(format!("unsafe behavior sheet path {sheet}"));
        return;
    }

    let Some(canonical_root) = canonical_root else {
        return;
    };
    let joined_path = canonical_root.join(relative_path);
    match joined_path.canonicalize() {
        Ok(canonical_sheet) if !canonical_sheet.starts_with(canonical_root) => {
            errors.push(format!("unsafe behavior sheet path {sheet}"));
        }
        Ok(canonical_sheet) if !canonical_sheet.is_file() => {
            errors.push(format!("behavior sheet is not a file {sheet}"));
        }
        Ok(_) => {}
        Err(_) => errors.push(format!("missing behavior sheet {sheet}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{validate_catalog, validate_catalog_with_level, ValidationLevel};
    use serde_json::{json, Value};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP_ID: AtomicUsize = AtomicUsize::new(0);

    struct TestRepo {
        root: PathBuf,
        outside_file: PathBuf,
    }

    impl TestRepo {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let name = format!("rustcraft-catalog-{}-{id}", std::process::id());
            let root = std::env::temp_dir().join(&name);
            let outside_file = std::env::temp_dir().join(format!("{name}-outside.md"));
            fs::create_dir_all(&root).expect("create test repo");
            Self { root, outside_file }
        }
    }

    impl Drop for TestRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
            let _ = fs::remove_file(&self.outside_file);
        }
    }

    fn fixture(catalog_ids: &[&str], coverage_ids: &[&str]) -> (Value, Value) {
        let entries = catalog_ids
            .iter()
            .map(|id| json!({ "id": id }))
            .collect::<Vec<_>>();
        let coverage_entries = coverage_ids
            .iter()
            .map(|id| json!({ "id": id }))
            .collect::<Vec<_>>();
        (
            json!({
                "version": "1.5.2",
                "groups": [{ "id": "blocks", "entries": entries }]
            }),
            json!({ "version": "1.5.2", "entries": coverage_entries }),
        )
    }

    #[test]
    fn rejects_catalog_requirement_missing_from_coverage() {
        let (catalog, coverage) = fixture(&["block:1"], &[]);
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("missing coverage entry should be rejected");
        assert!(
            errors
                .iter()
                .any(|error| error == "catalog entry block:1 is missing from coverage"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_coverage_reference_missing_from_catalog() {
        let (catalog, coverage) = fixture(&["block:1"], &["item:9"]);
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("unknown coverage ID should be rejected");
        assert!(
            errors
                .iter()
                .any(|error| error == "coverage references unknown catalog entry item:9"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_duplicate_coverage_ids() {
        let (catalog, coverage) = fixture(&["block:1"], &["block:1", "block:1"]);
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("duplicate coverage ID should be rejected");
        assert!(
            errors
                .iter()
                .any(|error| error == "duplicate coverage entry ID block:1"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_unknown_catalog_group() {
        let catalog = json!({
            "version": "1.5.2",
            "groups": [{ "id": "mystery_family", "entries": [] }]
        });
        let coverage = json!({ "version": "1.5.2", "entries": [] });
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("unknown group should be rejected");
        assert!(
            errors
                .iter()
                .any(|error| error == "unknown catalog group mystery_family"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_required_entry_without_oracle_evidence() {
        let catalog = json!({
            "version": "1.5.2",
            "groups": [{
                "id": "blocks",
                "required": true,
                "entries": [{ "id": "block:1" }]
            }]
        });
        let coverage = json!({
            "version": "1.5.2",
            "entries": [{ "id": "block:1", "oracle_evidence": [] }]
        });
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("required entry without oracle evidence should fail");
        assert!(
            errors
                .iter()
                .any(|error| error == "required catalog entry block:1 has no oracle evidence"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_catalog_missing_required_group() {
        let required_groups = [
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
        let catalog = json!({
            "version": "1.5.2",
            "groups": required_groups
                .iter()
                .filter(|id| **id != "packets")
                .map(|id| json!({ "id": id, "entries": [] }))
                .collect::<Vec<_>>()
        });
        let coverage = json!({ "version": "1.5.2", "entries": [] });
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("missing required group should fail");
        assert!(
            errors
                .iter()
                .any(|error| error == "catalog is missing required group packets"),
            "{errors:?}"
        );
    }

    fn catalog_with_block_sheet(sheet: &str) -> (Value, Value) {
        let groups = super::KNOWN_GROUPS
            .iter()
            .map(|id| {
                if *id == "blocks" {
                    json!({
                        "id": id,
                        "required": true,
                        "status": "INVENTORIED",
                        "behavior_sheet": sheet,
                        "inventory": {"state": "observed", "scope": "enumerated", "observed_count": 1, "source_sides": ["client", "server"], "observation_keys": ["block_registry"]},
                        "entries": [{
                            "id": "block:1",
                            "source_sides": ["client", "server"],
                            "behavior_sheet": sheet
                        }]
                    })
                } else {
                    json!({
                        "id": id,
                        "required": true,
                        "status": "NOT_STARTED",
                        "behavior_sheet": sheet,
                        "inventory": {"state": "not_observed", "scope": "not_observed", "observed_count": 0, "source_sides": [], "observation_keys": []},
                        "entries": []
                    })
                }
            })
            .collect::<Vec<_>>();
        let catalog = json!({ "version": "1.5.2", "groups": groups });
        let coverage_groups = super::KNOWN_GROUPS.iter().map(|id| {
            if *id == "blocks" {
                json!({"id": id, "status": "INVENTORIED", "behavior_sheet": sheet, "tests": [], "oracle_evidence": ["A06-reference-workspace-2026-12-03"]})
            } else {
                json!({"id": id, "status": "NOT_STARTED", "behavior_sheet": sheet, "tests": [], "oracle_evidence": []})
            }
        }).collect::<Vec<_>>();
        let coverage = json!({
            "version": "1.5.2",
            "oracle_evidence_registry": [{
                "id": "A06-reference-workspace-2026-12-03",
                "task_id": "A06",
                "scope": "ORACLE",
                "status": "PASS"
            }],
            "test_registry": [],
            "groups": coverage_groups,
            "entries": [{
                "id": "block:1",
                "status": "INVENTORIED",
                "behavior_sheet": sheet,
                "tests": [],
                "oracle_evidence": ["A06-reference-workspace-2026-12-03"]
            }]
        });
        (catalog, coverage)
    }

    fn write_behavior_sheet(repo: &TestRepo, sheet: &str) {
        let sheet_path = repo.root.join(sheet);
        fs::create_dir_all(sheet_path.parent().expect("sheet parent"))
            .expect("create feature directory");
        fs::write(sheet_path, "# Behavior fixture\n").expect("write feature sheet");
    }

    #[test]
    fn accepts_existing_behavior_sheet_inside_repository() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        let sheet_path = repo.root.join(sheet);
        fs::create_dir_all(sheet_path.parent().expect("sheet parent"))
            .expect("create feature directory");
        fs::write(&sheet_path, "# Block 1 behavior\n").expect("write feature sheet");
        let (catalog, mut coverage) = catalog_with_block_sheet(sheet);
        coverage["test_registry"] = json!([{
            "id": "BLOCK-001-BEHAVIOR",
            "catalog_ids": ["block:1"],
            "status": "NOT_RUN"
        }]);
        coverage["entries"][0]["tests"] = json!(["BLOCK-001-BEHAVIOR"]);

        let summary = validate_catalog(&catalog, &coverage, &repo.root)
            .expect("existing in-repository sheet should be accepted");

        assert_eq!(summary.entry_count, 1);
        assert_eq!(summary.group_count, super::KNOWN_GROUPS.len());
    }

    #[test]
    fn complete_level_rejects_unobserved_required_group() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (catalog, coverage) = catalog_with_block_sheet(sheet);
        let errors =
            validate_catalog_with_level(&catalog, &coverage, &repo.root, ValidationLevel::Complete)
                .expect_err("unobserved required groups must not pass complete mode");
        assert!(
            errors.iter().any(|error| {
                error == "required catalog group block_states status NOT_STARTED is not PASS"
            }),
            "{errors:?}"
        );
    }

    #[test]
    fn inventory_level_rejects_downgraded_required_group() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (mut catalog, coverage) = catalog_with_block_sheet(sheet);
        catalog["groups"][0]["required"] = json!(false);
        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("required group cannot be downgraded");
        assert!(
            errors
                .iter()
                .any(|error| error == "catalog group blocks must be required"),
            "{errors:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_behavior_sheet_symlink_escape() {
        use std::os::unix::fs::symlink;

        let repo = TestRepo::new();
        let sheet = "docs/compat/features/OUTSIDE.md";
        let sheet_path = repo.root.join(sheet);
        fs::create_dir_all(sheet_path.parent().expect("sheet parent"))
            .expect("create feature directory");
        fs::write(&repo.outside_file, "outside repository\n").expect("write outside file");
        symlink(&repo.outside_file, &sheet_path).expect("create escaping symlink");
        let (catalog, coverage) = catalog_with_block_sheet(sheet);

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("sheet symlink escaping the repo should be rejected");

        assert!(
            errors
                .iter()
                .any(|error| error == "unsafe behavior sheet path docs/compat/features/OUTSIDE.md"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_coverage_behavior_sheet_mismatch() {
        let repo = TestRepo::new();
        let catalog_sheet = "docs/compat/features/BLOCK-001.md";
        let coverage_sheet = "docs/compat/features/BLOCK-ALT.md";
        write_behavior_sheet(&repo, catalog_sheet);
        write_behavior_sheet(&repo, coverage_sheet);
        let (catalog, mut coverage) = catalog_with_block_sheet(catalog_sheet);
        coverage["entries"][0]["behavior_sheet"] = json!(coverage_sheet);

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("stale coverage sheet reference should be rejected");

        assert!(
            errors
                .iter()
                .any(|error| error.contains("behavior sheet mismatch")),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_unregistered_oracle_evidence_id() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (catalog, mut coverage) = catalog_with_block_sheet(sheet);
        coverage["entries"][0]["oracle_evidence"] = json!(["UNKNOWN-EVIDENCE"]);

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("unknown oracle evidence ID should be rejected");

        assert!(
            errors.iter().any(|error| error
                == "coverage entry block:1 references unknown oracle evidence UNKNOWN-EVIDENCE"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_unregistered_test_id() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (catalog, mut coverage) = catalog_with_block_sheet(sheet);
        coverage["entries"][0]["tests"] = json!(["UNKNOWN-TEST"]);

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("unknown test ID should be rejected");

        assert!(
            errors
                .iter()
                .any(|error| error == "coverage entry block:1 references unknown test UNKNOWN-TEST"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_test_registry_for_unknown_catalog_id() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (catalog, mut coverage) = catalog_with_block_sheet(sheet);
        coverage["test_registry"] = json!([{
            "id": "BLOCK-001-BEHAVIOR",
            "catalog_ids": ["block:missing"]
        }]);

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("test referencing an unknown catalog ID should be rejected");

        assert!(
            errors.iter().any(|error| {
                error
                    == "test registry entry BLOCK-001-BEHAVIOR references unknown catalog entry block:missing"
            }),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_unknown_coverage_status() {
        let repo = TestRepo::new();
        let sheet = "docs/compat/features/BLOCK-001.md";
        write_behavior_sheet(&repo, sheet);
        let (catalog, mut coverage) = catalog_with_block_sheet(sheet);
        coverage["entries"][0]["status"] = json!("DONEISH");

        let errors = validate_catalog(&catalog, &coverage, &repo.root)
            .expect_err("unknown status should be rejected");

        assert!(
            errors
                .iter()
                .any(|error| error == "coverage entry block:1 has unknown status DONEISH"),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_missing_behavior_sheet() {
        let (catalog, coverage) = catalog_with_block_sheet("docs/compat/features/MISSING-BLOCK.md");
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("missing behavior sheet should be rejected");
        assert!(
            errors.iter().any(|error| error
                .contains("missing behavior sheet docs/compat/features/MISSING-BLOCK.md")),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_parent_traversal_behavior_sheet_path() {
        let (catalog, coverage) = catalog_with_block_sheet("../private.md");
        let errors = validate_catalog(&catalog, &coverage, Path::new("."))
            .expect_err("parent traversal should be rejected");
        assert!(
            errors
                .iter()
                .any(|error| error.contains("unsafe behavior sheet path ../private.md")),
            "{errors:?}"
        );
    }
}
