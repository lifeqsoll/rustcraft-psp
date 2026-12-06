use std::process::Command;

fn resolve_save_profile(
    requested: Option<&str>,
    snapshot_enabled: bool,
) -> Result<String, &'static str> {
    let profile = match (requested, snapshot_enabled) {
        (Some(profile), _) => profile,
        (None, false) => "RUSTCFT1",
        (None, true) => {
            return Err("RUSTCRAFT_SAVE_PROFILE must be explicit for framebuffer-snapshot builds")
        }
    };
    if profile.is_empty()
        || profile.len() > 32
        || !profile
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-')
    {
        return Err("save profile must be one safe ASCII directory name");
    }
    Ok(profile.to_owned())
}

#[cfg(test)]
mod tests {
    use super::resolve_save_profile;

    #[test]
    fn normal_build_uses_the_creative_sandbox_profile_by_default() {
        assert_eq!(resolve_save_profile(None, false).as_deref(), Ok("RUSTCFT1"));
    }

    #[test]
    fn snapshot_build_requires_an_explicit_isolated_profile() {
        assert_eq!(
            resolve_save_profile(None, true),
            Err("RUSTCRAFT_SAVE_PROFILE must be explicit for framebuffer-snapshot builds")
        );
    }

    #[test]
    fn explicit_profile_is_shared_by_all_outputs() {
        assert_eq!(
            resolve_save_profile(Some("RCPSF022"), true).as_deref(),
            Ok("RCPSF022")
        );
    }

    #[test]
    fn profile_rejects_path_traversal_and_subdirectories() {
        assert!(resolve_save_profile(Some("../RCPSF001"), true).is_err());
        assert!(resolve_save_profile(Some("RCPSF001/WORLD"), true).is_err());
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=RUSTCRAFT_SAVE_PROFILE");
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

    let requested_profile = std::env::var("RUSTCRAFT_SAVE_PROFILE").ok();
    let snapshot_enabled = std::env::var_os("CARGO_FEATURE_FRAMEBUFFER_SNAPSHOT").is_some();
    let save_profile = resolve_save_profile(requested_profile.as_deref(), snapshot_enabled)
        .unwrap_or_else(|message| panic!("invalid RUSTCRAFT_SAVE_PROFILE: {message}"));
    println!("cargo:rustc-env=RUSTCRAFT_SAVE_PROFILE={save_profile}");
}
