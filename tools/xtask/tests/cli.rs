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
            if *id == "blocks" {
                json!({
                    "id": id,
                    "required": true,
                    "entries": [{
                        "id": "block:1",
                        "source_sides": ["client", "server"],
                        "behavior_sheet": sheet
                    }]
                })
            } else {
                json!({ "id": id, "required": true, "entries": [] })
            }
        })
        .collect::<Vec<_>>();
    let catalog = json!({"schema": 1, "version": "1.5.2", "groups": groups});
    let coverage = json!({
        "schema": 1,
        "version": "1.5.2",
        "oracle_evidence_registry": [{
            "id": "A06-reference-workspace-2026-12-03",
            "task_id": "A06",
            "scope": "ORACLE",
            "status": evidence_status
        }],
        "test_registry": [{
            "id": "BLOCK-001-BEHAVIOR",
            "catalog_ids": ["block:1"],
            "status": test_status
        }],
        "entries": [{
            "id": "block:1",
            "status": entry_status,
            "behavior_sheet": sheet,
            "tests": ["BLOCK-001-BEHAVIOR"],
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
        .contains("PASS catalog: level=inventory version=1.5.2 entries=1 groups=21"));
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
        stderr.contains("test BLOCK-001-BEHAVIOR has status NOT_RUN"),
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
        .contains("PASS catalog: level=complete version=1.5.2 entries=1 groups=21"));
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
