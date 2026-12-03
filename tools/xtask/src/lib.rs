use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;

mod catalog;
mod catalog_export;
mod psp;

pub use catalog::{validate_catalog, validate_catalog_with_level, CatalogSummary, ValidationLevel};
pub use catalog_export::export_catalog_files;
pub use psp::package_psp_eboot;

const LEDGER_SCHEMA: u64 = 1;
const SPEC_REVISION: &str = "2.0";
const VALID_STATES: &[&str] = &[
    "NOT_STARTED",
    "READY",
    "IN_PROGRESS",
    "IMPLEMENTED_UNVERIFIED",
    "PASS",
    "STALE",
    "BLOCKED",
    "FAILED",
];

/// Summary of a validated task ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerSummary {
    /// Number of task records in the ledger.
    pub task_count: usize,
    /// Number of unique, valid dependency edges.
    pub dependency_edge_count: usize,
    state_counts: BTreeMap<String, usize>,
}

/// Result of validating the repository bootstrap and private-file boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapSummary {
    /// Validated local task ledger.
    pub ledger: LedgerSummary,
    /// Number of private path probes verified as ignored by Git.
    pub ignored_path_count: usize,
}

impl LedgerSummary {
    /// Returns the number of tasks with `state`.
    pub fn count_by_state(&self, state: &str) -> usize {
        self.state_counts.get(state).copied().unwrap_or(0)
    }
}

/// Validates the private task ledger's schema, IDs, evidence, and DAG.
///
/// This bootstrap validator checks ledger integrity. It does not prove that
/// implementation or release evidence is true; release validation is a later
/// project task with a broader evidence contract.
pub fn validate_ledger(value: &serde_json::Value) -> Result<LedgerSummary, Vec<String>> {
    let mut errors = Vec::new();
    let Some(root) = value.as_object() else {
        return Err(vec!["ledger root must be a JSON object".to_owned()]);
    };

    match root.get("schema").and_then(serde_json::Value::as_u64) {
        Some(LEDGER_SCHEMA) => {}
        _ => errors.push(format!(
            "unsupported ledger schema; expected {LEDGER_SCHEMA}"
        )),
    }
    match root
        .get("spec_revision")
        .and_then(serde_json::Value::as_str)
    {
        Some(SPEC_REVISION) => {}
        Some(revision) => errors.push(format!(
            "ledger revision {revision} does not match SPEC revision {SPEC_REVISION}"
        )),
        None => errors.push("ledger spec_revision must be a string".to_owned()),
    }

    let Some(tasks) = root.get("tasks").and_then(serde_json::Value::as_array) else {
        errors.push("ledger tasks must be an array".to_owned());
        return Err(errors);
    };
    if tasks.is_empty() {
        errors.push("ledger tasks must not be empty".to_owned());
    }

    let mut ids = BTreeSet::new();
    let mut state_counts = BTreeMap::new();
    let mut acceptance_ids = BTreeSet::new();
    let mut graph = BTreeMap::<String, Vec<String>>::new();
    let mut task_states = BTreeMap::<String, String>::new();
    let mut edge_count = 0;

    for (index, task) in tasks.iter().enumerate() {
        let prefix = format!("tasks[{index}]");
        let Some(object) = task.as_object() else {
            errors.push(format!("{prefix} must be an object"));
            continue;
        };

        let id = match object.get("id").and_then(serde_json::Value::as_str) {
            Some(id) if !id.trim().is_empty() => id.trim().to_owned(),
            _ => {
                errors.push(format!("{prefix} has no nonempty id"));
                continue;
            }
        };
        if !ids.insert(id.clone()) {
            errors.push(format!("duplicate task id {id}"));
        }

        let state = match object.get("state").and_then(serde_json::Value::as_str) {
            Some(state) if VALID_STATES.contains(&state) => {
                *state_counts.entry(state.to_owned()).or_insert(0) += 1;
                task_states.insert(id.clone(), state.to_owned());
                state.to_owned()
            }
            Some(state) => {
                errors.push(format!("task {id} has unknown state {state}"));
                String::new()
            }
            None => {
                errors.push(format!("task {id} has no string state"));
                String::new()
            }
        };

        match object.get("scope").and_then(serde_json::Value::as_str) {
            Some(scope) if !scope.trim().is_empty() => {}
            _ => errors.push(format!("task {id} has no nonempty scope")),
        }
        match object
            .get("next_action")
            .and_then(serde_json::Value::as_str)
        {
            Some(action) if !action.trim().is_empty() => {}
            _ => errors.push(format!("task {id} has no next_action")),
        }

        let mut dependencies = Vec::new();
        match object.get("requires").and_then(serde_json::Value::as_array) {
            Some(required) => {
                let mut seen = BTreeSet::new();
                for dependency in required {
                    match dependency.as_str() {
                        Some(dependency) if !dependency.trim().is_empty() => {
                            let dependency = dependency.trim().to_owned();
                            if !seen.insert(dependency.clone()) {
                                errors.push(format!("task {id} repeats dependency {dependency}"));
                            } else if dependency == id {
                                errors.push(format!("task {id} depends on itself"));
                            } else {
                                dependencies.push(dependency);
                                edge_count += 1;
                            }
                        }
                        _ => errors.push(format!(
                            "task {id} has a dependency that is not a nonempty string"
                        )),
                    }
                }
            }
            None => errors.push(format!("task {id} requires must be an array")),
        }
        graph.insert(id.clone(), dependencies);

        match object
            .get("acceptance")
            .and_then(serde_json::Value::as_array)
        {
            Some(acceptance) if !acceptance.is_empty() => {
                for criterion in acceptance {
                    match criterion.as_str() {
                        Some(criterion) if !criterion.trim().is_empty() => {
                            if !acceptance_ids.insert(criterion.to_owned()) {
                                errors.push(format!("duplicate acceptance id {criterion}"));
                            }
                        }
                        _ => errors.push(format!(
                            "task {id} has an acceptance criterion that is not a nonempty string"
                        )),
                    }
                }
            }
            _ => errors.push(format!("task {id} has no acceptance criteria")),
        }

        match object.get("evidence").and_then(serde_json::Value::as_array) {
            Some(evidence) => {
                let valid_evidence = evidence
                    .iter()
                    .all(|item| item.as_str().is_some_and(|item| !item.trim().is_empty()));
                if !valid_evidence {
                    errors.push(format!("task {id} has invalid evidence entries"));
                }
                if state == "PASS" && evidence.is_empty() {
                    errors.push(format!("PASS task {id} has no evidence"));
                }
            }
            None => errors.push(format!("task {id} evidence must be an array")),
        }

        if state == "PASS"
            && object
                .get("source_fingerprint")
                .and_then(serde_json::Value::as_str)
                .is_none_or(|fingerprint| fingerprint.trim().is_empty())
        {
            errors.push(format!("PASS task {id} has no source_fingerprint"));
        }

        if state == "BLOCKED" && object.get("blocker").is_none_or(serde_json::Value::is_null) {
            errors.push(format!("BLOCKED task {id} has no blocker details"));
        }
    }

    for (id, dependencies) in &graph {
        for dependency in dependencies {
            if !ids.contains(dependency) {
                errors.push(format!("task {id} has unknown dependency {dependency}"));
            }
        }
    }

    if !has_acyclic_graph(&graph, &ids) {
        errors.push("task dependency cycle detected".to_owned());
    }

    for (id, dependencies) in &graph {
        if task_states.get(id).is_some_and(|state| {
            matches!(
                state.as_str(),
                "READY" | "IN_PROGRESS" | "IMPLEMENTED_UNVERIFIED" | "PASS"
            )
        }) {
            for dependency in dependencies {
                if task_states
                    .get(dependency)
                    .is_none_or(|state| state != "PASS")
                {
                    errors.push(format!(
                        "{} task {id} has dependency {dependency} that is not PASS",
                        task_states.get(id).map_or("active", String::as_str)
                    ));
                }
            }
        }
    }

    if errors.is_empty() {
        Ok(LedgerSummary {
            task_count: tasks.len(),
            dependency_edge_count: edge_count,
            state_counts,
        })
    } else {
        errors.sort();
        Err(errors)
    }
}

/// Checks the bootstrap documents, the local ledger, and Git's private-file boundary.
pub fn verify_bootstrap(root: &Path) -> Result<BootstrapSummary, Vec<String>> {
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(error) => {
            return Err(vec![format!(
                "cannot access repository root {}: {error}",
                root.display()
            )]);
        }
    };
    let required_files = [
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
        ".agent-private/tasks.json",
    ];
    let mut errors = Vec::new();
    for relative in required_files {
        if !root.join(relative).is_file() {
            errors.push(format!("required bootstrap file is missing: {relative}"));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let ledger_path = root.join(".agent-private/tasks.json");
    let ledger_value: serde_json::Value = match std::fs::read(&ledger_path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(error) => {
                return Err(vec![format!(
                    "cannot parse {}: {error}",
                    ledger_path.display()
                )]);
            }
        },
        Err(error) => {
            return Err(vec![format!(
                "cannot read {}: {error}",
                ledger_path.display()
            )]);
        }
    };
    let ledger = validate_ledger(&ledger_value)?;

    let probes = [
        ".agent-private/STATE.md",
        ".reference/test",
        ".local/test",
        ".user-assets/test",
        ".generated-saves/test",
        ".oracle-traces/test",
        ".local-logs/test",
    ];
    for probe in probes {
        let output = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["check-ignore", "--quiet", "--", probe])
            .output()
            .map_err(|error| vec![format!("cannot run git check-ignore: {error}")])?;
        if !output.status.success() {
            errors.push(format!("private path is not ignored: {probe}"));
        }
    }

    let tracked = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args([
            "ls-files",
            "-z",
            "--",
            ".agent-private",
            ".reference",
            ".local",
            ".user-assets",
            ".generated-saves",
            ".oracle-traces",
            ".local-logs",
        ])
        .output()
        .map_err(|error| vec![format!("cannot run git ls-files: {error}")])?;
    if !tracked.status.success() {
        errors.push(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&tracked.stderr).trim()
        ));
    } else if !tracked.stdout.is_empty() {
        let paths = String::from_utf8_lossy(&tracked.stdout).replace('\0', ", ");
        errors.push(format!("private files are tracked by Git: {paths}"));
    }

    if errors.is_empty() {
        Ok(BootstrapSummary {
            ledger,
            ignored_path_count: probes.len(),
        })
    } else {
        Err(errors)
    }
}

fn has_acyclic_graph(graph: &BTreeMap<String, Vec<String>>, ids: &BTreeSet<String>) -> bool {
    let mut indegree: BTreeMap<String, usize> = ids.iter().map(|id| (id.clone(), 0)).collect();
    let mut dependents = BTreeMap::<String, Vec<String>>::new();
    for (task, dependencies) in graph {
        for dependency in dependencies {
            if ids.contains(dependency) {
                *indegree.entry(task.clone()).or_default() += 1;
                dependents
                    .entry(dependency.clone())
                    .or_default()
                    .push(task.clone());
            }
        }
    }

    let mut ready: VecDeque<String> = indegree
        .iter()
        .filter_map(|(id, degree)| (*degree == 0).then_some(id.clone()))
        .collect();
    let mut visited = 0;
    while let Some(id) = ready.pop_front() {
        visited += 1;
        if let Some(children) = dependents.get(&id) {
            for child in children {
                if let Some(degree) = indegree.get_mut(child) {
                    *degree -= 1;
                    if *degree == 0 {
                        ready.push_back(child.clone());
                    }
                }
            }
        }
    }
    visited == ids.len()
}

#[cfg(test)]
mod tests {
    use super::{validate_ledger, LedgerSummary};
    use serde_json::{json, Value};

    fn task(id: &str, requires: &[&str], state: &str, evidence: &[&str]) -> Value {
        json!({
            "id": id,
            "requires": requires,
            "state": state,
            "scope": "required",
            "owner": "agent",
            "acceptance": [format!("T-{id}")],
            "evidence": evidence,
            "source_fingerprint": null,
            "blocker": null,
            "next_action": "Continue the task"
        })
    }

    fn ledger(tasks: Vec<Value>) -> Value {
        json!({ "schema": 1, "spec_revision": "2.0", "tasks": tasks })
    }

    fn errors(value: &Value) -> Vec<String> {
        validate_ledger(value).expect_err("ledger should be rejected")
    }

    #[test]
    fn accepts_a_valid_acyclic_ledger_and_reports_counts() {
        let value = ledger(vec![
            task("A01", &[], "IN_PROGRESS", &[]),
            task("A02", &["A01"], "NOT_STARTED", &[]),
        ]);
        let summary: LedgerSummary = validate_ledger(&value).expect("valid ledger");
        assert_eq!(summary.task_count, 2);
        assert_eq!(summary.dependency_edge_count, 1);
        assert_eq!(summary.count_by_state("IN_PROGRESS"), 1);
    }

    #[test]
    fn accepts_every_specified_task_state() {
        let states = [
            "NOT_STARTED",
            "READY",
            "IN_PROGRESS",
            "IMPLEMENTED_UNVERIFIED",
            "PASS",
            "STALE",
            "BLOCKED",
            "FAILED",
        ];
        let tasks: Vec<Value> = states
            .iter()
            .enumerate()
            .map(|(index, state)| {
                let id = format!("T{index:02}");
                let evidence = if *state == "PASS" {
                    &["verified-run"][..]
                } else {
                    &[]
                };
                let mut value = task(&id, &[], state, evidence);
                if *state == "PASS" {
                    value["source_fingerprint"] = json!("verified-commit");
                }
                if *state == "BLOCKED" {
                    value["blocker"] = json!({ "reason": "external prerequisite" });
                }
                value
            })
            .collect();
        let summary = validate_ledger(&ledger(tasks)).expect("all SPEC states are supported");
        assert_eq!(summary.task_count, states.len());
        for state in states {
            assert_eq!(summary.count_by_state(state), 1, "{state}");
        }
    }

    #[test]
    fn rejects_duplicate_task_ids() {
        let e = errors(&ledger(vec![
            task("A01", &[], "READY", &[]),
            task("A01", &[], "READY", &[]),
        ]));
        assert!(
            e.iter().any(|m| m.contains("duplicate task id A01")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_unknown_task_state() {
        let e = errors(&ledger(vec![task("A01", &[], "SKIPPED", &[])]));
        assert!(
            e.iter().any(|m| m.contains("unknown state SKIPPED")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_dangling_dependency() {
        let e = errors(&ledger(vec![task("A02", &["A01"], "NOT_STARTED", &[])]));
        assert!(
            e.iter().any(|m| m.contains("unknown dependency A01")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_self_dependency_and_cycles() {
        let self_dep = errors(&ledger(vec![task("A01", &["A01"], "READY", &[])]));
        assert!(
            self_dep.iter().any(|m| m.contains("depends on itself")),
            "{self_dep:?}"
        );

        let cycle = errors(&ledger(vec![
            task("A01", &["A02"], "READY", &[]),
            task("A02", &["A01"], "READY", &[]),
        ]));
        assert!(
            cycle.iter().any(|m| m.contains("dependency cycle")),
            "{cycle:?}"
        );
    }

    #[test]
    fn rejects_pass_without_evidence() {
        let e = errors(&ledger(vec![task("A01", &[], "PASS", &[])]));
        assert!(
            e.iter()
                .any(|m| m.contains("PASS task A01 has no evidence")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_pass_without_source_fingerprint() {
        let mut passed = task("A01", &[], "PASS", &["verified-run"]);
        passed["source_fingerprint"] = json!(null);
        let result = validate_ledger(&ledger(vec![passed]));
        assert!(
            result.is_err(),
            "PASS task without source fingerprint was accepted"
        );
        let e = result.expect_err("asserted error above");
        assert!(
            e.iter()
                .any(|m| m.contains("PASS task A01 has no source_fingerprint")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_pass_when_a_dependency_is_not_passed() {
        let mut child = task("A02", &["A01"], "PASS", &["oracle-trace"]);
        child["source_fingerprint"] = json!("verified-commit");
        let value = ledger(vec![task("A01", &[], "IN_PROGRESS", &[]), child]);
        let result = validate_ledger(&value);
        assert!(
            result.is_err(),
            "PASS task with unfinished dependency was accepted"
        );
        let e = result.expect_err("asserted error above");
        assert!(
            e.iter()
                .any(|m| m.contains("PASS task A02 has dependency A01 that is not PASS")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_missing_acceptance_id() {
        let mut value = ledger(vec![task("A01", &[], "READY", &[])]);
        value["tasks"][0]["acceptance"] = json!([]);
        let e = errors(&value);
        assert!(
            e.iter()
                .any(|m| m.contains("A01 has no acceptance criteria")),
            "{e:?}"
        );
    }

    #[test]
    fn rejects_wrong_schema_revision_and_empty_next_action() {
        let mut value = ledger(vec![task("A01", &[], "READY", &[])]);
        value["schema"] = json!(99);
        value["spec_revision"] = json!("0.0");
        value["tasks"][0]["next_action"] = json!(" ");
        let e = errors(&value);
        assert!(
            e.iter().any(|m| m.contains("unsupported ledger schema")),
            "{e:?}"
        );
        assert!(
            e.iter().any(|m| m.contains("does not match SPEC revision")),
            "{e:?}"
        );
        assert!(
            e.iter().any(|m| m.contains("A01 has no next_action")),
            "{e:?}"
        );
    }
}
