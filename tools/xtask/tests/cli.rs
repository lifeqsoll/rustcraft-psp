use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustcraft-xtask-cli-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create test directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn task(id: &str) -> Value {
    json!({
        "id": id,
        "requires": [],
        "state": "IN_PROGRESS",
        "scope": "required",
        "owner": "test",
        "acceptance": [format!("T-{id}")],
        "evidence": [],
        "source_fingerprint": null,
        "blocker": null,
        "next_action": "Continue the task"
    })
}

fn run_ledger(ledger: Value) -> Output {
    let temp = TempDir::new();
    let path = temp.0.join("ledger.json");
    fs::write(
        &path,
        serde_json::to_vec(&ledger).expect("serialize fixture"),
    )
    .expect("write fixture");
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["verify-ledger", "--path"])
        .arg(path)
        .output()
        .expect("run xtask")
}

fn write_catalog_fixture(
    repo: &std::path::Path,
    entry_status: &str,
    test_status: &str,
    evidence_status: &str,
) -> (PathBuf, PathBuf) {
    let sheet = "docs/compat/features/BLOCK-001.md";
    let sheet_path = repo.join(sheet);
    fs::create_dir_all(sheet_path.parent().expect("sheet parent"))
        .expect("create feature directory");
    fs::write(&sheet_path, "# Block 1\n").expect("write feature sheet");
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
    let groups = required_groups
        .iter()
        .map(|id| {
            let status = if entry_status == "PASS" && test_status == "PASS" && evidence_status == "PASS" {
                "PASS"
            } else {
                "INVENTORIED"
            };
            let entry_id = if *id == "blocks" { "block:1".to_owned() } else { format!("{id}:fixture") };
            let group_sheet = if *id == "blocks" { sheet.to_owned() } else { format!("docs/compat/features/{id}.md") };
            fs::create_dir_all(repo.join("docs/compat/features")).expect("create feature directory");
            fs::write(repo.join(&group_sheet), format!("# {id}\n")).expect("write group sheet");
            json!({
                "id": id,
                "required": true,
                "status": status,
                "behavior_sheet": group_sheet,
                "inventory": {"state": "observed", "scope": "enumerated", "observed_count": 1, "source_sides": ["client", "server"], "observation_keys": [format!("{id}_fixture")]},
                "entries": [{
                    "id": entry_id,
                    "source_sides": ["client", "server"],
                    "behavior_sheet": group_sheet
                }]
            })
        })
        .collect::<Vec<_>>();
    let catalog = json!({"schema": 1, "version": "1.5.2", "groups": groups});
    let coverage_groups = required_groups.iter().map(|id| {
        let status = if entry_status == "PASS" && test_status == "PASS" && evidence_status == "PASS" {
            "PASS"
        } else {
            "INVENTORIED"
        };
        json!({
            "id": id,
            "status": status,
            "behavior_sheet": if *id == "blocks" { sheet.to_owned() } else { format!("docs/compat/features/{id}.md") },
            "tests": [],
            "oracle_evidence": ["A06-reference-workspace-2026-12-03"]
        })
    }).collect::<Vec<_>>();
    let entry_rows = required_groups
        .iter()
        .map(|id| {
            let entry_id = if *id == "blocks" {
                "block:1".to_owned()
            } else {
                format!("{id}:fixture")
            };
            let group_sheet = if *id == "blocks" {
                sheet.to_owned()
            } else {
                format!("docs/compat/features/{id}.md")
            };
            let test_id = format!("{id}-BEHAVIOR");
            json!({
                "id": entry_id,
                "status": entry_status,
                "behavior_sheet": group_sheet,
                "tests": [test_id],
                "oracle_evidence": ["A06-reference-workspace-2026-12-03"]
            })
        })
        .collect::<Vec<_>>();
    let test_registry = required_groups
        .iter()
        .map(|id| {
            let entry_id = if *id == "blocks" {
                "block:1".to_owned()
            } else {
                format!("{id}:fixture")
            };
            json!({
                "id": format!("{id}-BEHAVIOR"),
                "catalog_ids": [entry_id],
                "status": test_status
            })
        })
        .collect::<Vec<_>>();
    let coverage = json!({
        "schema": 1,
        "version": "1.5.2",
        "oracle_evidence_registry": [{
            "id": "A06-reference-workspace-2026-12-03",
            "task_id": "A06",
            "scope": "ORACLE",
            "status": evidence_status
        }],
        "test_registry": test_registry,
        "groups": coverage_groups,
        "entries": entry_rows
    });
    let catalog_path = repo.join("catalog.json");
    let coverage_path = repo.join("coverage.json");
    fs::write(
        &catalog_path,
        serde_json::to_vec(&catalog).expect("serialize catalog"),
    )
    .expect("write catalog");
    fs::write(
        &coverage_path,
        serde_json::to_vec(&coverage).expect("serialize coverage"),
    )
    .expect("write coverage");
    (catalog_path, coverage_path)
}

fn run_catalog(
    repo: &std::path::Path,
    catalog_path: &std::path::Path,
    coverage_path: &std::path::Path,
    level: Option<&str>,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
    command
        .args(["verify-catalog", "--catalog"])
        .arg(catalog_path)
        .args(["--coverage"])
        .arg(coverage_path)
        .args(["--repo"])
        .arg(repo);
    if let Some(level) = level {
        command.args(["--level", level]);
    }
    command.output().expect("run verify-catalog")
}

fn export_classification() -> Value {
    let groups = [
        ("blocks", vec!["block_registry"]),
        ("block_states", vec![]),
        ("items", vec![]),
        ("recipes", vec![]),
        ("smelting", vec![]),
        ("entities", vec![]),
        ("tile_entities", vec![]),
        ("effects", vec![]),
        ("enchantments", vec![]),
        ("commands", vec![]),
        ("ui", vec![]),
        ("asset_families", vec![]),
        ("statistics", vec![]),
        ("achievements", vec![]),
        ("game_rules", vec![]),
        ("biomes", vec!["biome_registry"]),
        ("world_types", vec![]),
        ("structures", vec![]),
        ("dimensions", vec![]),
        ("packets", vec![]),
        ("options", vec![]),
    ];
    json!({
        "schema": 1,
        "version": "1.5.2",
        "groups": groups.into_iter().map(|(id, observations)| json!({
            "id": id,
            "required": true,
            "behavior_sheet": format!("docs/compat/features/{id}.md"),
            "observation_keys": observations,
            "unresolved_questions": [format!("What behavior remains to verify for {id}?")]
        })).collect::<Vec<_>>()
    })
}

fn export_input() -> Value {
    json!({
        "schema": 1,
        "version": "1.5.2",
        "sources": {
            "client": {"jar_sha256": "a".repeat(64), "capture_sha256": "c".repeat(64)},
            "server": {"jar_sha256": "b".repeat(64), "capture_sha256": "d".repeat(64)}
        },
        "observations": {
            "block_registry": {
                "kind": "numeric_named_registry",
                "source_sides": ["client", "server"],
                "entries": [{
                    "numeric_id": 1,
                    "name": "stone",
                    "source_sides": ["client", "server"]
                }]
            },
            "biome_registry": {
                "kind": "numeric_key_registry",
                "source_sides": ["server"],
                "entries": [{
                    "numeric_id": 1,
                    "key": "plains",
                    "source_sides": ["server"]
                }]
            }
        }
    })
}

fn prepare_export_repo(root: &std::path::Path) {
    fs::create_dir_all(root.join("docs/compat/features")).expect("create feature sheets");
    fs::write(root.join("SPEC.md"), "# fixture\n").expect("write SPEC fixture");
    fs::write(root.join("Cargo.toml"), "[workspace]\nmembers=[]\n").expect("write Cargo fixture");
    for group in [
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
    ] {
        fs::write(
            root.join(format!("docs/compat/features/{group}.md")),
            format!("# {group}\n"),
        )
        .expect("write feature sheet");
    }
}

fn run_catalog_export(
    repo: &std::path::Path,
    input: &std::path::Path,
    classification: &std::path::Path,
    catalog: &std::path::Path,
    coverage: &std::path::Path,
) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .current_dir(repo)
        .args(["catalog", "--input"])
        .arg(input)
        .args(["--classification"])
        .arg(classification)
        .args(["--catalog"])
        .arg(catalog)
        .args(["--coverage"])
        .arg(coverage)
        .output()
        .expect("run catalog exporter")
}

#[test]
fn catalog_export_cli_help_and_argument_errors_are_actionable() {
    let help = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["catalog", "--help"])
        .output()
        .expect("run catalog help");
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout)
        .contains("--input PATH --classification PATH --catalog PATH --coverage PATH"));

    let duplicate = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["catalog", "--input", "first.json", "--input", "second.json"])
        .output()
        .expect("run duplicate catalog option");
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("duplicate catalog option --input"));

    let unknown = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["catalog", "--unknown", "value"])
        .output()
        .expect("run unknown catalog option");
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown catalog option --unknown"));
}

#[test]
fn catalog_export_writes_deterministic_sanitized_inventory() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&export_input()).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();

    let catalog_a = repo.join("catalog-a.json");
    let coverage_a = repo.join("coverage-a.json");
    let first = run_catalog_export(repo, &input, &classification, &catalog_a, &coverage_a);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let catalog_bytes = fs::read(&catalog_a).unwrap();
    let coverage_bytes = fs::read(&coverage_a).unwrap();

    let catalog_b = repo.join("catalog-b.json");
    let coverage_b = repo.join("coverage-b.json");
    let second = run_catalog_export(repo, &input, &classification, &catalog_b, &coverage_b);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(catalog_bytes, fs::read(catalog_b).unwrap());
    assert_eq!(coverage_bytes, fs::read(coverage_b).unwrap());

    let catalog: Value = serde_json::from_slice(&catalog_bytes).unwrap();
    assert_eq!(catalog["groups"].as_array().unwrap().len(), 21);
    assert_eq!(catalog["groups"][0]["status"], "INVENTORIED");
    assert_eq!(catalog["groups"][0]["entries"][0]["id"], "block:1");
    assert_eq!(catalog["groups"][1]["status"], "NOT_STARTED");
    let exported = format!(
        "{}{}",
        String::from_utf8_lossy(&catalog_bytes),
        String::from_utf8_lossy(&coverage_bytes)
    );
    assert!(!exported.contains("class_name"));
    assert!(!exported.contains("obfuscated_symbol"));

    let complete = run_catalog(repo, &catalog_a, &coverage_a, Some("complete"));
    assert!(
        !complete.status.success(),
        "unobserved required groups passed complete mode"
    );
    assert!(String::from_utf8_lossy(&complete.stderr)
        .contains("required catalog group block_states status NOT_STARTED is not PASS"));
}

#[test]
fn catalog_export_includes_server_side_biome_registry_with_source_evidence() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&export_input()).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();
    let catalog_path = repo.join("catalog.json");
    let coverage_path = repo.join("coverage.json");

    let output = run_catalog_export(repo, &input, &classification, &catalog_path, &coverage_path);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let catalog: Value = serde_json::from_slice(&fs::read(catalog_path).unwrap()).unwrap();
    let coverage: Value = serde_json::from_slice(&fs::read(coverage_path).unwrap()).unwrap();
    let biomes = catalog["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "biomes")
        .unwrap();
    assert_eq!(biomes["status"], "INVENTORIED");
    assert_eq!(biomes["inventory"]["scope"], "partial");
    assert_eq!(biomes["inventory"]["source_sides"], json!(["server"]));
    assert_eq!(biomes["entries"][0]["id"], "biome:1");
    assert_eq!(biomes["entries"][0]["key"], "plains");
    assert_eq!(biomes["entries"][0]["source_sides"], json!(["server"]));
    let evidence = coverage["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "biomes")
        .unwrap();
    assert_eq!(
        evidence["oracle_evidence"],
        json!(["A07-SERVER-REGISTRY-CENSUS"])
    );
    let entry_evidence = coverage["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "biome:1")
        .unwrap();
    assert_eq!(
        entry_evidence["oracle_evidence"],
        json!(["A07-SERVER-REGISTRY-CENSUS"])
    );
}

#[test]
fn catalog_export_rejects_unsafe_biome_registry_keys() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let mut input_value = export_input();
    input_value["observations"]["biome_registry"]["entries"][0]["key"] = json!("../unsafe");
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&input_value).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();
    let output = run_catalog_export(
        repo,
        &input,
        &classification,
        &repo.join("catalog.json"),
        &repo.join("coverage.json"),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("observation biome_registry entries[0] key is not a safe registry key"));
}

#[test]
fn catalog_export_rejects_private_or_unknown_input_fields() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let mut value = export_input();
    value["private_class_name"] = json!("must never be exported");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&value).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();
    let output = run_catalog_export(
        repo,
        &input,
        &classification,
        &repo.join("catalog.json"),
        &repo.join("coverage.json"),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown input field"));
    assert!(!repo.join("catalog.json").exists());
    assert!(!repo.join("coverage.json").exists());
}

#[test]
fn catalog_export_rejects_invalid_source_hashes() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let mut value = export_input();
    value["sources"]["client"]["jar_sha256"] = json!("not-a-hash");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&value).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();
    let catalog_path = repo.join("catalog.json");
    let output = run_catalog_export(
        repo,
        &input,
        &classification,
        &catalog_path,
        &repo.join("coverage.json"),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid SHA-256"));
    assert!(!catalog_path.exists());
}

#[test]
fn catalog_export_rejects_output_collision_and_existing_files() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    fs::write(&input, serde_json::to_vec(&export_input()).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&export_classification()).unwrap(),
    )
    .unwrap();
    let same = repo.join("same.json");
    let collision = run_catalog_export(repo, &input, &classification, &same, &same);
    assert!(!collision.status.success());
    assert!(String::from_utf8_lossy(&collision.stderr).contains("must be different"));

    let catalog = repo.join("existing.json");
    fs::write(&catalog, "keep me").unwrap();
    let existing = run_catalog_export(
        repo,
        &input,
        &classification,
        &catalog,
        &repo.join("coverage.json"),
    );
    assert!(!existing.status.success());
    assert_eq!(fs::read_to_string(catalog).unwrap(), "keep me");
}

#[test]
fn catalog_export_preserves_count_only_evidence_without_inventing_rows() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    let mut input_value = export_input();
    input_value["sources"]["server"]["startup_log_sha256"] = json!("e".repeat(64));
    input_value["observations"]["recipe_count"] = json!({
        "kind": "count_only",
        "source_sides": ["server"],
        "count": 229
    });
    let mut classification_value = export_classification();
    let groups = classification_value["groups"].as_array_mut().unwrap();
    let recipes = groups
        .iter_mut()
        .find(|group| group["id"] == "recipes")
        .unwrap();
    recipes["observation_keys"] = json!(["recipe_count"]);
    fs::write(&input, serde_json::to_vec(&input_value).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&classification_value).unwrap(),
    )
    .unwrap();
    let catalog_path = repo.join("catalog.json");
    let coverage_path = repo.join("coverage.json");

    let output = run_catalog_export(repo, &input, &classification, &catalog_path, &coverage_path);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: Value = serde_json::from_slice(&fs::read(catalog_path).unwrap()).unwrap();
    let coverage: Value = serde_json::from_slice(&fs::read(coverage_path).unwrap()).unwrap();
    let recipes = catalog["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "recipes")
        .unwrap();
    assert_eq!(recipes["inventory"]["scope"], "count_only");
    assert_eq!(recipes["inventory"]["observed_count"], 229);
    assert_eq!(recipes["entries"].as_array().unwrap().len(), 0);
    let recipe_coverage = coverage["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "recipes")
        .unwrap();
    assert_eq!(
        recipe_coverage["oracle_evidence"],
        json!(["A06-SERVER-STARTUP-COUNTS"])
    );
    assert_eq!(
        coverage["oracle_evidence_registry"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == "A06-SERVER-STARTUP-COUNTS")
            .unwrap()["log_sha256"],
        "e".repeat(64)
    );
}

#[test]
fn catalog_export_rejects_count_only_observation_without_log_hash() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);
    let input = repo.join("input.json");
    let classification = repo.join("classification.json");
    let mut input_value = export_input();
    input_value["observations"]["recipe_count"] =
        json!({"kind": "count_only", "source_sides": ["server"], "count": 229});
    let mut classification_value = export_classification();
    classification_value["groups"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|group| group["id"] == "recipes")
        .unwrap()["observation_keys"] = json!(["recipe_count"]);
    fs::write(&input, serde_json::to_vec(&input_value).unwrap()).unwrap();
    fs::write(
        &classification,
        serde_json::to_vec(&classification_value).unwrap(),
    )
    .unwrap();
    let output = run_catalog_export(
        repo,
        &input,
        &classification,
        &repo.join("catalog.json"),
        &repo.join("coverage.json"),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("require a hashed startup log"));
    assert!(!repo.join("catalog.json").exists());
}

#[test]
fn verify_catalog_cli_rejects_duplicate_requirement_ids() {
    let temp = TempDir::new();
    let repo = &temp.0;
    fs::create_dir_all(repo.join("docs/compat/features")).expect("create feature directory");
    fs::write(
        repo.join("docs/compat/features/BLOCK-001.md"),
        "# Block 1\n",
    )
    .expect("write feature sheet");
    let catalog = json!({
        "schema": 1,
        "version": "1.5.2",
        "groups": [{
            "id": "blocks",
            "required": true,
            "entries": [
                {"id": "block:1", "group": "blocks", "source_sides": ["client", "server"], "behavior_sheet": "docs/compat/features/BLOCK-001.md"},
                {"id": "block:1", "group": "blocks", "source_sides": ["client", "server"], "behavior_sheet": "docs/compat/features/BLOCK-001.md"}
            ]
        }]
    });
    let coverage = json!({
        "schema": 1,
        "version": "1.5.2",
        "entries": [{
            "id": "block:1",
            "status": "INVENTORIED",
            "behavior_sheet": "docs/compat/features/BLOCK-001.md",
            "tests": [],
            "oracle_evidence": ["A06-reference-workspace-2026-12-03"]
        }]
    });
    let catalog_path = repo.join("catalog.json");
    let coverage_path = repo.join("coverage.json");
    fs::write(
        &catalog_path,
        serde_json::to_vec(&catalog).expect("serialize catalog"),
    )
    .expect("write catalog");
    fs::write(
        &coverage_path,
        serde_json::to_vec(&coverage).expect("serialize coverage"),
    )
    .expect("write coverage");

    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["verify-catalog", "--catalog"])
        .arg(&catalog_path)
        .arg("--coverage")
        .arg(&coverage_path)
        .arg("--repo")
        .arg(repo)
        .output()
        .expect("run verify-catalog");

    assert!(
        !output.status.success(),
        "duplicate requirement IDs were accepted"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("duplicate catalog entry ID block:1"),
        "{stderr}"
    );
}

#[test]
fn verify_catalog_cli_defaults_to_inventory_and_accepts_unresolved_rows() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) =
        write_catalog_fixture(&temp.0, "INVENTORIED", "NOT_RUN", "PASS");

    let output = run_catalog(&temp.0, &catalog_path, &coverage_path, None);

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout)
        .contains("PASS catalog: level=inventory version=1.5.2 entries=21 groups=21"));
}

#[test]
fn verify_catalog_complete_rejects_unresolved_required_rows() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) =
        write_catalog_fixture(&temp.0, "INVENTORIED", "PASS", "PASS");

    let output = run_catalog(&temp.0, &catalog_path, &coverage_path, Some("complete"));

    assert!(
        !output.status.success(),
        "unresolved row passed complete mode"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("required catalog entry block:1 status INVENTORIED is not PASS"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn verify_catalog_complete_rejects_nonpassing_test_and_evidence() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) =
        write_catalog_fixture(&temp.0, "PASS", "NOT_RUN", "INCOMPLETE");

    let output = run_catalog(&temp.0, &catalog_path, &coverage_path, Some("complete"));

    assert!(
        !output.status.success(),
        "incomplete proof passed complete mode"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test blocks-BEHAVIOR has status NOT_RUN"),
        "{stderr}"
    );
    assert!(
        stderr.contains("oracle evidence A06-reference-workspace-2026-12-03 has status INCOMPLETE"),
        "{stderr}"
    );
}

#[test]
fn verify_catalog_complete_accepts_fully_verified_entry() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) = write_catalog_fixture(&temp.0, "PASS", "PASS", "PASS");

    let output = run_catalog(&temp.0, &catalog_path, &coverage_path, Some("complete"));

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout)
        .contains("PASS catalog: level=complete version=1.5.2 entries=21 groups=21"));
}

#[test]
fn verify_catalog_cli_rejects_invalid_level() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) =
        write_catalog_fixture(&temp.0, "INVENTORIED", "NOT_RUN", "PASS");

    let output = run_catalog(&temp.0, &catalog_path, &coverage_path, Some("full"));

    assert!(
        !output.status.success(),
        "invalid validation level was accepted"
    );
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("invalid verify-catalog level full; use inventory or complete"));
}

#[test]
fn verify_catalog_cli_rejects_duplicate_options() {
    let temp = TempDir::new();
    let (catalog_path, coverage_path) =
        write_catalog_fixture(&temp.0, "INVENTORIED", "NOT_RUN", "PASS");
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["verify-catalog", "--catalog"])
        .arg(&catalog_path)
        .args(["--coverage"])
        .arg(&coverage_path)
        .args(["--repo"])
        .arg(&temp.0)
        .args(["--level", "inventory", "--level", "complete"])
        .output()
        .expect("run verify-catalog");

    assert!(!output.status.success(), "duplicate option was accepted");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("duplicate verify-catalog option --level")
    );
}

#[test]
fn verify_catalog_cli_help_lists_validation_levels() {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["verify-catalog", "--help"])
        .output()
        .expect("run verify-catalog help");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("--level inventory|complete"));
}

fn bootstrap_repo() -> TempDir {
    let temp = TempDir::new();
    let root = &temp.0;
    for file in [
        "AGENTS.md",
        "Cargo.lock",
        "Cargo.toml",
        "LICENSE",
        "README.md",
        "SPEC.md",
        "STATUS.md",
        "docs/compat/matrix.md",
        "docs/superpowers/plans/2026-12-03-rustcraft-psp-bootstrap.md",
        "docs/superpowers/specs/2026-12-03-rustcraft-psp-design.md",
        "docs/toolchain.md",
        ".agent-private/NEXT.md",
        ".agent-private/STATE.md",
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("parent directory")).expect("create parent");
        fs::write(path, "test fixture\n").expect("write required file");
    }
    fs::write(
        root.join(".gitignore"),
        "/.agent-private/\n/.reference/\n/.local/\n/.user-assets/\n/.generated-saves/\n/.oracle-traces/\n/.local-logs/\n",
    )
    .expect("write ignore rules");
    fs::write(
        root.join(".agent-private/tasks.json"),
        serde_json::to_vec(&json!({
            "schema": 1,
            "spec_revision": "2.0",
            "tasks": [task("A01")]
        }))
        .expect("serialize ledger"),
    )
    .expect("write ledger");
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status()
        .expect("initialize fixture repository");
    assert!(init.success());
    temp
}

fn run_bootstrap(root: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["verify-bootstrap", "--repo"])
        .arg(root)
        .output()
        .expect("run bootstrap verifier")
}

fn sfo_value(bytes: &[u8], expected_key: &str) -> Option<(u8, Vec<u8>)> {
    if bytes.get(..4)? != b"\0PSF" || bytes.len() < 20 {
        return None;
    }
    let u32_at = |offset: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            bytes.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    let key_table = u32_at(8)? as usize;
    let value_table = u32_at(12)? as usize;
    let count = u32_at(16)? as usize;
    for index in 0..count {
        let entry = 20 + index * 16;
        let key_offset = u16::from_le_bytes(bytes.get(entry..entry + 2)?.try_into().ok()?) as usize;
        let kind = *bytes.get(entry + 3)?;
        let value_size = u32_at(entry + 4)? as usize;
        let data_offset = u32_at(entry + 12)? as usize;
        let key_start = key_table.checked_add(key_offset)?;
        let key_tail = bytes.get(key_start..)?;
        let key_bytes = &key_tail[..key_tail.iter().position(|byte| *byte == 0)?];
        if key_bytes == expected_key.as_bytes() {
            let value_start = value_table.checked_add(data_offset)?;
            let value_end = value_start.checked_add(value_size)?;
            return Some((kind, bytes.get(value_start..value_end)?.to_vec()));
        }
    }
    None
}

fn pbp_section(bytes: &[u8], section: usize) -> Option<&[u8]> {
    if section >= 7 || bytes.get(..4)? != b"\0PBP" || bytes.len() < 40 {
        return None;
    }
    let read_offset = |index: usize| {
        Some(
            u32::from_le_bytes(bytes.get(8 + index * 4..12 + index * 4)?.try_into().ok()?) as usize,
        )
    };
    let start = read_offset(section)?;
    let end = read_offset(section + 1)?;
    bytes.get(start..end)
}

#[test]
fn verify_ledger_cli_accepts_a_valid_fixture() {
    let output = run_ledger(json!({ "schema": 1, "spec_revision": "2.0", "tasks": [task("A01")] }));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("PASS ledger: tasks=1 edges=0"));
}

#[cfg(unix)]
#[test]
fn package_psp_emits_high_memory_sfo_and_calls_the_selected_packer() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new();
    let prx = temp.0.join("hello.prx");
    let packer = temp.0.join("pack-pbp-test-double");
    let output = temp.0.join("EBOOT.PBP");
    fs::write(&prx, b"test PRX input").expect("write PRX fixture");
    fs::write(
        &packer,
        "#!/usr/bin/env python3\nimport struct, sys\na=sys.argv[1:]\nassert len(a)==9\ndef read(p): return b'' if p=='NULL' else open(p,'rb').read()\nsections=[read(a[1]),read(a[2]),read(a[3]),read(a[4]),read(a[5]),read(a[6]),read(a[7]),read(a[8])]\no=[]\npos=40\nfor s in sections: o.append(pos); pos+=len(s)\nwith open(a[0],'wb') as f:\n f.write(b'\\0PBP'+struct.pack('<I',0x00010000)+struct.pack('<8I',*o))\n for s in sections: f.write(s)\n",
    )
    .expect("write packer test double");
    let mut permissions = fs::metadata(&packer)
        .expect("read packer permissions")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&packer, permissions).expect("make packer executable");

    let result = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["package-psp", "--prx"])
        .arg(&prx)
        .arg("--output")
        .arg(&output)
        .args([
            "--title",
            "RustCraft PSP SDK Smoke Test",
            "--disc-id",
            "RCPS00001",
            "--pack-pbp",
        ])
        .arg(&packer)
        .output()
        .expect("run package-psp");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    let packaged_pbp = fs::read(&output).expect("read test-double output");
    let packaged_sfo = pbp_section(&packaged_pbp, 0).expect("read test-double PARAM.SFO");
    assert_eq!(
        sfo_value(packaged_sfo, "MEMSIZE"),
        Some((4, 1u32.to_le_bytes().to_vec()))
    );
    assert_eq!(
        sfo_value(packaged_sfo, "TITLE").map(|(_, value)| value),
        Some(b"RustCraft PSP SDK Smoke Test\0".to_vec())
    );

    let repeated = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["package-psp", "--prx"])
        .arg(&prx)
        .arg("--output")
        .arg(&output)
        .args([
            "--title",
            "RustCraft PSP SDK Smoke Test",
            "--disc-id",
            "RCPS00001",
            "--pack-pbp",
        ])
        .arg(&packer)
        .output()
        .expect("rerun package-psp");
    assert!(!repeated.status.success());
    assert!(
        String::from_utf8_lossy(&repeated.stderr).contains("refusing to overwrite existing output")
    );
    assert_eq!(
        fs::read(output).expect("reread existing output"),
        packaged_pbp
    );
}

#[test]
fn verify_ledger_cli_rejects_duplicate_ids_with_actionable_error() {
    let output = run_ledger(json!({
        "schema": 1,
        "spec_revision": "2.0",
        "tasks": [task("A01"), task("A01")]
    }));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate task id A01"));
}

#[test]
fn verify_bootstrap_cli_checks_private_ignore_rules() {
    let temp = bootstrap_repo();
    let output = run_bootstrap(&temp.0);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("private_paths=7"));
}

#[test]
fn verify_bootstrap_cli_rejects_a_tracked_private_file() {
    let temp = bootstrap_repo();
    let staged = Command::new("git")
        .args(["add", "-f", ".agent-private/STATE.md"])
        .current_dir(&temp.0)
        .status()
        .expect("stage fixture private file");
    assert!(staged.success());

    let output = run_bootstrap(&temp.0);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("private files are tracked by Git"));
}

#[test]
fn verify_bootstrap_cli_rejects_a_missing_ignore_rule() {
    let temp = bootstrap_repo();
    let ignore = temp.0.join(".gitignore");
    let contents = fs::read_to_string(&ignore).expect("read ignore fixture");
    fs::write(&ignore, contents.replace("/.oracle-traces/\n", ""))
        .expect("remove one required ignore rule");

    let output = run_bootstrap(&temp.0);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("private path is not ignored: .oracle-traces/test"));
}

#[test]
fn catalog_export_includes_server_side_enchantment_ids_only() {
    let temp = TempDir::new();
    let repo = &temp.0;
    prepare_export_repo(repo);

    let mut input = export_input();
    input["observations"]["enchantment_ids"] = json!({
        "kind": "numeric_registry",
        "source_sides": ["server"],
        "entries": [
            {"numeric_id": 0, "source_sides": ["server"]},
            {"numeric_id": 16, "source_sides": ["server"]}
        ]
    });
    let mut classification = export_classification();
    let groups = classification["groups"].as_array_mut().unwrap();
    let enchantments = groups
        .iter_mut()
        .find(|group| group["id"] == "enchantments")
        .unwrap();
    enchantments["observation_keys"] = json!(["enchantment_ids"]);

    let input_path = repo.join("input.json");
    let classification_path = repo.join("classification.json");
    fs::write(&input_path, serde_json::to_vec(&input).unwrap()).unwrap();
    fs::write(
        &classification_path,
        serde_json::to_vec(&classification).unwrap(),
    )
    .unwrap();
    let catalog_path = repo.join("catalog.json");
    let coverage_path = repo.join("coverage.json");

    let output = run_catalog_export(
        repo,
        &input_path,
        &classification_path,
        &catalog_path,
        &coverage_path,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let catalog: Value = serde_json::from_slice(&fs::read(catalog_path).unwrap()).unwrap();
    let coverage: Value = serde_json::from_slice(&fs::read(coverage_path).unwrap()).unwrap();
    let group = catalog["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "enchantments")
        .unwrap();
    assert_eq!(group["status"], "INVENTORIED");
    assert_eq!(group["inventory"]["source_sides"], json!(["server"]));
    assert_eq!(group["entries"][0]["id"], "enchantment:0");
    assert_eq!(group["entries"][1]["id"], "enchantment:16");
    assert_eq!(group["entries"][0]["source_sides"], json!(["server"]));
    let row = coverage["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "enchantment:0")
        .unwrap();
    assert_eq!(row["status"], "INVENTORIED");
    let evidence = coverage["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["id"] == "enchantments")
        .unwrap();
    assert_eq!(
        evidence["oracle_evidence"],
        json!(["A07-SERVER-REGISTRY-CENSUS"])
    );
    let exported = format!("{}{}", catalog, coverage);
    assert!(!exported.contains("yz."));
    assert!(!exported.contains("class_name"));
}
