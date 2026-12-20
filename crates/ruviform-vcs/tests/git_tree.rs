//! Bounded stream vs. per-record errors, raw names and real local Git.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ruviform_vcs::{
    GitTreeDecodeError, GitTreeEntry, GitTreeLimits, GitTreeMode, GitTreeRecordError, ObjectFormat,
    decode_ls_tree_zl,
};

const SHA1: &str = "1111111111111111111111111111111111111111";
const SHA256: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn limits(bytes: &[u8], records: usize) -> GitTreeLimits {
    GitTreeLimits {
        max_bytes: bytes.len(),
        max_records: records,
    }
}

fn decode(bytes: &[u8], format: ObjectFormat) -> Vec<Result<GitTreeEntry<'_>, GitTreeRecordError>> {
    decode_ls_tree_zl(bytes, format, limits(bytes, 32))
        .unwrap()
        .collect()
}

#[test]
fn whole_stream_failures_never_expose_even_valid_prefixes() {
    use GitTreeDecodeError::{ByteLimit, RecordLimit, Unterminated};

    let bytes = format!("100644 blob {SHA1} 2\ta\0bad row\0");
    let bytes = bytes.as_bytes();
    assert_eq!(
        decode_ls_tree_zl(bytes, ObjectFormat::Sha1, limits(bytes, 2))
            .unwrap()
            .count(),
        2,
    );
    assert_eq!(
        decode_ls_tree_zl(
            bytes,
            ObjectFormat::Sha1,
            limits(&bytes[..bytes.len() - 1], 2)
        )
        .err(),
        Some(ByteLimit),
    );
    assert_eq!(
        decode_ls_tree_zl(bytes, ObjectFormat::Sha1, limits(bytes, 1)).err(),
        Some(RecordLimit),
    );
    assert_eq!(
        decode_ls_tree_zl(
            &bytes[..bytes.len() - 1],
            ObjectFormat::Sha1,
            limits(bytes, 2)
        )
        .err(),
        Some(Unterminated),
    );
    assert_eq!(
        decode_ls_tree_zl(b"", ObjectFormat::Sha1, limits(b"", 0))
            .unwrap()
            .count(),
        0,
    );
    assert_eq!(
        decode_ls_tree_zl(b"\0", ObjectFormat::Sha1, limits(b"\0", usize::MAX))
            .unwrap()
            .count(),
        1,
    );
}

#[test]
fn complete_rows_are_ordered_and_names_and_ids_borrow_input_bytes() {
    let mut bytes = format!("100755 blob {SHA256}       0\t").into_bytes();
    let raw_name = b"sub/\xff\tretained\nname";
    let name_offset = bytes.len();
    bytes.extend_from_slice(raw_name);
    let first_len = bytes.len();
    bytes.extend_from_slice(b"\0\0bad row\0");
    bytes.extend_from_within(..first_len);
    bytes.push(0);
    let results = decode(&bytes, ObjectFormat::Sha256);
    assert_eq!(results.len(), 4);
    let entry = results[0].unwrap();
    assert_eq!(entry.name, raw_name);
    assert_eq!(entry.mode, GitTreeMode::Blob { executable: true });
    assert_eq!(entry.size, Some(0));
    assert_eq!(entry.oid, SHA256);
    assert_eq!(entry.name.as_ptr(), bytes[name_offset..].as_ptr());
    assert_eq!(entry.oid.as_ptr(), bytes["100755 blob ".len()..].as_ptr());
    assert_eq!(results[1], Err(GitTreeRecordError::InvalidHeader));
    assert_eq!(results[2], Err(GitTreeRecordError::InvalidHeader));
    assert_eq!(results[3], Ok(entry));
}

#[test]
fn record_errors_preserve_format_and_integer_boundaries() {
    use GitTreeRecordError::{EmptyName, InvalidHeader, InvalidMode, InvalidOid, InvalidSize};

    let uppercase = "B".repeat(40);
    let zero = "0".repeat(40);
    for (format, line, expected) in [
        (
            ObjectFormat::Sha1,
            format!("100644 blob {SHA1} 0\t\0"),
            EmptyName,
        ),
        (
            ObjectFormat::Sha1,
            format!("100644 blob {SHA1} 0 extra\tx\0"),
            InvalidHeader,
        ),
        (
            ObjectFormat::Sha1,
            format!("160000 blob {SHA1} 0\tx\0"),
            InvalidMode,
        ),
        (
            ObjectFormat::Sha1,
            format!("100644 blob {uppercase} 0\tx\0"),
            InvalidOid,
        ),
        (
            ObjectFormat::Sha1,
            format!("100644 blob {zero} 0\tx\0"),
            InvalidOid,
        ),
        (
            ObjectFormat::Sha256,
            format!("100644 blob {SHA1} 0\tx\0"),
            InvalidOid,
        ),
        (
            ObjectFormat::Sha1,
            format!("100644 blob {SHA1} 18446744073709551616\tx\0"),
            InvalidSize,
        ),
        (
            ObjectFormat::Sha1,
            format!("120000 blob {SHA1} +1\tx\0"),
            InvalidSize,
        ),
        (
            ObjectFormat::Sha1,
            format!("100644 blob {SHA1} -\tx\0"),
            InvalidSize,
        ),
        (
            ObjectFormat::Sha1,
            format!("040000 tree {SHA1} 1\tx\0"),
            InvalidSize,
        ),
    ] {
        assert_eq!(decode(line.as_bytes(), format), [Err(expected)]);
    }
    let max = format!("100644 blob {SHA1} {}\tx\0", u64::MAX);
    assert_eq!(
        decode(max.as_bytes(), ObjectFormat::Sha1)[0].unwrap().size,
        Some(u64::MAX)
    );
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = ruviform_test_support::test_tmp_dir().join(format!(
            "rf-git-tree-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        let output = Command::new("git")
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.0.join("empty-config"))
            .env("GIT_AUTHOR_NAME", "Tree Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tree Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .expect("Git subprocess did not run");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn oid(&self, args: &[&str]) -> String {
        String::from_utf8(self.git(args)).unwrap().trim().to_owned()
    }

    fn blob(&self, path: &str, body: &[u8]) -> String {
        fs::write(self.0.join(path), body).unwrap();
        self.oid(&["hash-object", "-w", "--", path])
    }

    fn index(&self, mode: &str, oid: &str, name: &str) {
        let entry = format!("{mode},{oid},{name}");
        self.git(&["update-index", "--add", "--cacheinfo", &entry]);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires Git with local SHA-1 and SHA-256 repository support"]
fn reads_real_git_sha1_and_sha256_tree_output() {
    use GitTreeMode::{Blob, Gitlink, Symlink, Tree};
    for (algo, format) in [
        ("sha1", ObjectFormat::Sha1),
        ("sha256", ObjectFormat::Sha256),
    ] {
        let fixture = Fixture::new();
        fixture.git(&["init", "--quiet", &format!("--object-format={algo}")]);
        let bytes = fixture.blob("regular.bytes", b"data");
        let zero = fixture.blob("empty.bytes", b"");
        let link = fixture.blob("link.bytes", b"spaced name");
        let blank_tree = fixture.oid(&["write-tree"]);
        let submodule = fixture.oid(&["commit-tree", &blank_tree, "-m", "fixture commit"]);
        fixture.index("160000", &submodule, "gitlink");
        fixture.index("100644", &bytes, "subdir/item");
        fixture.index("120000", &link, "link");
        fixture.index("100755", &bytes, "run");
        fixture.index("100644", &bytes, "spaced name");
        fixture.index("100644", &zero, "zero");

        let tree = fixture.oid(&["write-tree"]);
        let subdir = fixture.oid(&["rev-parse", &format!("{tree}:subdir")]);
        let actual = fixture.git(&["ls-tree", "-z", "-l", &tree]);
        let records = decode_ls_tree_zl(&actual, format, limits(&actual, 6))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let expected: [(GitTreeMode, &str, Option<u64>, &[u8]); 6] = [
            (Gitlink, &submodule, None, b"gitlink"),
            (Symlink, &link, Some(11), b"link"),
            (Blob { executable: true }, &bytes, Some(4), b"run"),
            (Blob { executable: false }, &bytes, Some(4), b"spaced name"),
            (Tree, &subdir, None, b"subdir"),
            (Blob { executable: false }, &zero, Some(0), b"zero"),
        ];
        assert_eq!(records.len(), expected.len());
        for (record, (mode, oid, size, name)) in records.iter().zip(expected) {
            assert_eq!(
                (record.mode, record.oid, record.size, record.name),
                (mode, oid, size, name)
            );
        }
    }
}
