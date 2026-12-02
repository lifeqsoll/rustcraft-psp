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
