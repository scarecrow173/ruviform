#![doc = include_str!("../README.md")]

use std::path::PathBuf;

/// Environment variable that overrides the base directory for test fixtures.
pub const TEST_TMP_ENV: &str = "RUVIFORM_TEST_TMP";

/// Resolves the base directory for test fixture output.
///
/// `RUVIFORM_TEST_TMP` wins when it is set to a non-empty value. Otherwise
/// this returns the same system temporary directory tests used before the
/// override existed. The directory is not created here; each fixture keeps
/// its existing creation and cleanup behavior.
#[must_use]
pub fn test_tmp_dir() -> PathBuf {
    std::env::var_os(TEST_TMP_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
}

#[cfg(test)]
mod tests {
    #![expect(unsafe_code)]

    use super::test_tmp_dir;
    use crate::TEST_TMP_ENV;
    use std::ffi::{OsStr, OsString};
    use std::path::PathBuf;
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
        let configured = PathBuf::from("rf1850-configured-test-tmp");
        let _restore = RestoreEnv::replace(Some(configured.as_os_str()));

        assert_eq!(test_tmp_dir(), configured);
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
}
