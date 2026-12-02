use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use xtask::{validate_ledger, verify_bootstrap};

fn main() -> ExitCode {
    match run(env::args().skip(1).collect()) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("ERROR: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<String, String> {
    let Some(command) = args.first().map(String::as_str) else {
        return Err(usage().to_owned());
    };
    match command {
        "verify-ledger" => verify_ledger_command(&args[1..]),
        "verify-bootstrap" => verify_bootstrap_command(&args[1..]),
        "help" | "--help" | "-h" => Ok(usage().to_owned()),
        unknown => Err(format!("unknown command {unknown}\n{}", usage())),
    }
}

fn verify_ledger_command(args: &[String]) -> Result<String, String> {
    let root = discover_root(None)?;
    let path = match args {
        [] => root.join(".agent-private/tasks.json"),
        [flag, path] if flag == "--path" => resolve_path(&root, path),
        _ => return Err(format!("invalid verify-ledger arguments\n{}", usage())),
    };
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("cannot read ledger {}: {error}", path.display()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("cannot parse ledger {}: {error}", path.display()))?;
    let summary = validate_ledger(&value).map_err(|errors| errors.join("\n"))?;
    Ok(format!(
        "PASS ledger: tasks={} edges={}",
        summary.task_count, summary.dependency_edge_count
    ))
}

fn verify_bootstrap_command(args: &[String]) -> Result<String, String> {
    let root = match args {
        [] => discover_root(None)?,
        [flag, path] if flag == "--repo" => discover_root(Some(Path::new(path)))?,
        _ => return Err(format!("invalid verify-bootstrap arguments\n{}", usage())),
    };
    let summary = verify_bootstrap(&root).map_err(|errors| errors.join("\n"))?;
    Ok(format!(
        "PASS bootstrap: tasks={} edges={} private_paths={}",
        summary.ledger.task_count, summary.ledger.dependency_edge_count, summary.ignored_path_count
    ))
}

fn resolve_path(root: &Path, path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn discover_root(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(root) = explicit {
        return root
            .canonicalize()
            .map_err(|error| format!("cannot access repository {}: {error}", root.display()));
    }
    let current =
        env::current_dir().map_err(|error| format!("cannot read current directory: {error}"))?;
    current
        .ancestors()
        .find(|path| path.join("SPEC.md").is_file() && path.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            "could not find repository root (expected SPEC.md and Cargo.toml)".to_owned()
        })
}

fn usage() -> &'static str {
    "Usage:\n  xtask verify-ledger [--path PATH]\n  xtask verify-bootstrap [--repo DIR]\n  xtask help"
}
