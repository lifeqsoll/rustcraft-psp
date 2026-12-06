use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    println!("cargo:rerun-if-changed=../../.cargo/config.toml");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/index");

    // The EBOOT compiles path dependencies outside this package, so Cargo's
    // default build-script tracking would miss their source edits. Watch all
    // tracked and non-ignored Rust workspace inputs that can affect this binary
    // before deriving the diagnostic build ID from Git's dirty state.
    for directory in ["crates", "examples"] {
        println!("cargo:rerun-if-changed=../../{directory}");
    }
    if let Some(files) = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "crates",
            "examples",
        ])
        .output()
        .ok()
        .filter(|files| files.status.success())
    {
        for path in files
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let path = String::from_utf8_lossy(path);
            println!("cargo:rerun-if-changed=../../{path}");
        }
    }

    let revision = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|result| result.status.success())
        .map(|result| String::from_utf8_lossy(&result.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=normal"])
        .output()
        .ok()
        .is_some_and(|result| result.status.success() && !result.stdout.is_empty());
    let build_id = if dirty {
        format!("{revision}-dirty")
    } else {
        revision
    };
    println!("cargo:rustc-env=RUSTCRAFT_BUILD_ID={build_id}");
}
