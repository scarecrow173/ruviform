#![doc = include_str!("../README.md")]

use std::path::PathBuf;

/// Environment variable that overrides the base directory for test fixtures.
pub const TEST_TMP_ENV: &str = "RUVIFORM_TEST_TMP";

/// Resolves the base directory for test fixture output.
///
/// `RUVIFORM_TEST_TMP` wins when it is set to a non-empty value. Otherwise
/// this returns the same system temporary directory tests used before the
/// override existed. The resolved root is created recursively here; each
/// fixture keeps its existing creation and cleanup behavior below that root.
///
/// A relative override is interpreted against the test process's current
/// directory. Cargo runs test binaries with the package root as that
/// directory, so direct `cargo test` invocations should use an absolute path;
/// the repository's mise lanes normalize `--test-tmp` to an absolute path.
///
/// # Panics
///
/// Panics when the resolved root cannot be created recursively.
#[must_use]
pub fn test_tmp_dir() -> PathBuf {
    let root = std::env::var_os(TEST_TMP_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    #[cfg(windows)]
    let root = if root.is_absolute() && root.as_os_str().to_string_lossy().contains('/') {
        let mut normalized = PathBuf::new();
        for component in root.components() {
            normalized.push(component.as_os_str());
        }
        normalized
    } else {
        root
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        panic!(
            "could not create test fixture root {}: {error}",
            root.display()
        );
    }
    root
}

#[cfg(test)]
mod tests {
    #![expect(unsafe_code)]

    use super::test_tmp_dir;
    use crate::TEST_TMP_ENV;
    use std::ffi::{OsStr, OsString};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct RestoreEnv {
        original: Option<OsString>,
    }

    impl RestoreEnv {
        fn replace(value: Option<&OsStr>) -> Self {
            let original = std::env::var_os(TEST_TMP_ENV);
            // SAFETY: every mutation in this test binary is serialized by
            // ENV_LOCK, and no other thread in this crate reads the variable
            // while these tests replace it.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(TEST_TMP_ENV, value),
                    None => std::env::remove_var(TEST_TMP_ENV),
                }
            }
            Self { original }
        }
    }

    impl Drop for RestoreEnv {
        fn drop(&mut self) {
            // SAFETY: the same ENV_LOCK critical section owns this restore.
            unsafe {
                match &self.original {
                    Some(value) => std::env::set_var(TEST_TMP_ENV, value),
                    None => std::env::remove_var(TEST_TMP_ENV),
                }
            }
        }
    }

    #[test]
    fn env_var_selects_fixture_base() {
        let _lock = ENV_LOCK.lock().unwrap();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let configured = std::env::temp_dir().join(format!(
            "rf1850-configured-test-tmp-{}-{nanos}",
            std::process::id()
        ));
        let _restore = RestoreEnv::replace(Some(configured.as_os_str()));

        assert_eq!(test_tmp_dir(), configured);
        std::fs::remove_dir_all(&configured).unwrap();
    }

    #[test]
    fn missing_env_var_uses_system_temp_dir() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _restore = RestoreEnv::replace(None);

        assert_eq!(test_tmp_dir(), std::env::temp_dir());
    }

    #[test]
    fn empty_env_var_uses_system_temp_dir() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _restore = RestoreEnv::replace(Some(OsStr::new("")));

        assert_eq!(test_tmp_dir(), std::env::temp_dir());
    }

    #[cfg(windows)]
    #[test]
    fn forward_slashes_are_normalized_to_native_windows_separators() {
        let _lock = ENV_LOCK.lock().unwrap();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let native = std::env::temp_dir().join(format!(
            "rvf-test-support-forward-{}-{nanos}",
            std::process::id()
        ));
        let forward = native.display().to_string().replace('\\', "/");
        let _restore = RestoreEnv::replace(Some(OsStr::new(&forward)));

        let resolved = test_tmp_dir();
        assert_eq!(resolved.as_os_str(), native.as_os_str());
        std::fs::remove_dir_all(&resolved).unwrap();
    }

    #[test]
    fn fresh_configured_root_is_created_end_to_end() {
        let _lock = ENV_LOCK.lock().unwrap();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let configured = std::env::temp_dir().join(format!(
            "rvf-test-support-fresh-{}-{nanos}/nested/root",
            std::process::id()
        ));
        assert!(!configured.exists());
        let _restore = RestoreEnv::replace(Some(configured.as_os_str()));

        let resolved = test_tmp_dir();
        assert_eq!(resolved, configured);
        assert!(resolved.is_dir());
        std::fs::write(resolved.join("fixture.txt"), b"fixture").unwrap();
        assert_eq!(
            std::fs::read(resolved.join("fixture.txt")).unwrap(),
            b"fixture"
        );

        std::fs::remove_dir_all(configured.parent().and_then(|path| path.parent()).unwrap())
            .unwrap();
    }
}
