//! Workspace-built plugin-fixture artifact resolution.
//!
//! This helper belongs to test/compatibility lanes whose fixture cdylib is a
//! Cargo final artifact. It is not part of the production generic-artifact
//! launch contract: production artifact runners still require an explicit
//! artifact path and have no directory fallback.
//!
//! **RT contract:** non-RT only — filesystem probing.

use std::path::{Path, PathBuf};

/// Resolves a workspace-built fixture artifact by file name.
///
/// `dir_override` wins verbatim and is joined with `file_name` even when the
/// result does not exist, preserving the caller's explicit-path error path.
/// Otherwise the current executable's directory and its ancestors are searched
/// for `file_name`. Cargo uplifts cdylib fixtures into `target/<profile>/` as
/// final artifacts, while test executables live in Cargo's internal build
/// directory whose layout is not a stable interface. Searching ancestors keeps
/// the default lane independent of any one build-dir layout.
///
/// When Cargo is configured with a build directory outside the target
/// directory, no stable relation between the two exists; callers must pass the
/// fixture directory explicitly.
///
/// # Errors
///
/// Returns an error when the current executable cannot be resolved or no
/// candidate names an existing file. The error lists every searched path.
pub fn resolve_workspace_fixture_artifact(
    dir_override: Option<&Path>,
    file_name: &str,
) -> Result<PathBuf, String> {
    if let Some(dir) = dir_override {
        return Ok(dir.join(file_name));
    }
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the executable path: {error}"))?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| format!("executable has no parent directory: {}", exe.display()))?;
    let mut searched = Vec::new();
    for dir in exe_dir.ancestors() {
        let candidate = dir.join(file_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
        searched.push(candidate);
    }
    let searched = searched
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "fixture artifact {file_name} not found; searched: {searched}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_wins_verbatim_without_existence_check() {
        let path = resolve_workspace_fixture_artifact(
            Some(Path::new("fixture-dir")),
            "missing-fixture.dll",
        )
        .expect("override resolution cannot fail");
        assert_eq!(path, Path::new("fixture-dir").join("missing-fixture.dll"));
    }

    #[test]
    fn missing_artifact_is_fail_closed_with_searched_paths() {
        let error = resolve_workspace_fixture_artifact(
            None,
            "ruviform-fixture-that-cannot-exist-6f0c1d7e.dll",
        )
        .expect_err("a uniquely named missing fixture cannot resolve");
        assert!(error.contains("not found; searched:"));
    }
}
