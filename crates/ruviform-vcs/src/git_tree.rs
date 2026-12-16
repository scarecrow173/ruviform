//! Bounded, borrowed decoding of the standard long Git tree listing.

use std::fmt;

use crate::ObjectFormat;

/// Limits on unquoted Git tree listing input. The count includes rejected
/// records; malformed data cannot bypass the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitTreeLimits {
    /// Maximum input size, including separators.
    pub max_bytes: usize,
    /// Maximum number of NUL-terminated records.
    pub max_records: usize,
}

/// The Git mode and object type of one tree entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitTreeMode {
    /// A subtree.
    Tree,
    /// A regular file.
    Blob {
        /// Whether the Git executable bit is set.
        executable: bool,
    },
    /// A symlink whose Git blob holds the link text.
    Symlink,
    /// A recorded submodule commit; no recursion or fetch is implied.
    Gitlink,
}

/// One record borrowed from the decoded byte stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitTreeEntry<'a> {
    /// Validated Git mode/object-type pair.
    pub mode: GitTreeMode,
    /// Full nonzero lowercase object ID. This does not prove existence.
    pub oid: &'a str,
    /// Declared byte size of a blob or symlink, absent for tree/gitlink.
    pub size: Option<u64>,
    /// Exact unquoted name bytes after the header's first TAB. No path
    /// normalization, UTF-8 conversion, or authorization is performed.
    pub name: &'a [u8],
}

/// Rejection of the whole output. No iterator is returned on these errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitTreeDecodeError {
    /// The input exceeds `max_bytes`.
    ByteLimit,
    /// The input exceeds `max_records`.
    RecordLimit,
    /// Nonempty input did not end in NUL; it may be truncated.
    Unterminated,
}

impl fmt::Display for GitTreeDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ByteLimit => "Git tree listing exceeds byte limit",
            Self::RecordLimit => "Git tree listing exceeds record limit",
            Self::Unterminated => "Git tree listing does not end in NUL",
        })
    }
}

impl std::error::Error for GitTreeDecodeError {}

/// Rejection of one complete record. Later records remain available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitTreeRecordError {
    /// No separator, or the header does not contain four ASCII fields.
    InvalidHeader,
    /// The name after the header separator is empty.
    EmptyName,
    /// The mode/type pair is not one of the defined Git tree entry kinds.
    InvalidMode,
    /// The object ID is noncanonical, zero, or not of the specified width.
    InvalidOid,
    /// The size is missing, overflowing, or incompatible with the mode.
    InvalidSize,
}

impl fmt::Display for GitTreeRecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidHeader => "invalid Git tree record header",
            Self::EmptyName => "empty Git tree record name",
            Self::InvalidMode => "invalid Git tree record mode",
            Self::InvalidOid => "invalid Git tree record object ID",
            Self::InvalidSize => "invalid Git tree record size",
        })
    }
}

impl std::error::Error for GitTreeRecordError {}

/// Decodes the standard `git ls-tree -z -l` output (not a custom format).
///
/// An empty stream is a valid empty listing. The byte limit, final NUL,
/// and record count are checked before exposing any records. A complete
/// invalid record yields a typed error in its position, rather than being
/// silently omitted. Records are decoded in input order, without
/// allocating, collecting, deduplicating, or interpreting names as paths.
///
/// This only decodes bytes already captured by the caller. The caller
/// still owns process output bounds and all repository access decisions.
///
/// **RT contract:** non-RT; checking the stream takes linear time.
pub fn decode_ls_tree_zl(
    bytes: &[u8],
    format: ObjectFormat,
    limits: GitTreeLimits,
) -> Result<impl Iterator<Item = Result<GitTreeEntry<'_>, GitTreeRecordError>>, GitTreeDecodeError>
{
    if bytes.len() > limits.max_bytes {
        return Err(GitTreeDecodeError::ByteLimit);
    }
    if !bytes.is_empty() && bytes.last() != Some(&0) {
        return Err(GitTreeDecodeError::Unterminated);
    }
    let records = bytes
        .iter()
        .filter(|&&b| b == 0)
        .take(limits.max_records.saturating_add(1))
        .count();
    if records > limits.max_records {
        return Err(GitTreeDecodeError::RecordLimit);
    }
    // Remove just the terminator; consecutive NULs still expose invalid
    // empty rows. An empty input has zero rows, even though split would
    // give an empty slice.
    let body = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    Ok(body
        .split(|&b| b == 0)
        .take(records)
        .map(move |record| decode_record(record, format)))
}

fn decode_record(
    record: &[u8],
    format: ObjectFormat,
) -> Result<GitTreeEntry<'_>, GitTreeRecordError> {
    use GitTreeRecordError::{EmptyName, InvalidHeader, InvalidMode, InvalidOid, InvalidSize};

    let tab = record
        .iter()
        .position(|&b| b == b'\t')
        .ok_or(InvalidHeader)?;
    let name = &record[tab + 1..];
    if name.is_empty() {
        return Err(EmptyName);
    }
    let header = std::str::from_utf8(&record[..tab]).map_err(|_| InvalidHeader)?;
    if !header.is_ascii() {
        return Err(InvalidHeader);
    }
    let mut fields = header.split_ascii_whitespace();
    let (Some(mode), Some(kind), Some(oid), Some(size), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return Err(InvalidHeader);
    };
    let mode = match (mode, kind) {
        ("040000", "tree") => GitTreeMode::Tree,
        ("160000", "commit") => GitTreeMode::Gitlink,
        ("120000", "blob") => GitTreeMode::Symlink,
        ("100644", "blob") => GitTreeMode::Blob { executable: false },
        ("100755", "blob") => GitTreeMode::Blob { executable: true },
        _ => return Err(InvalidMode),
    };
    if !format.is_canonical(oid) || !oid.bytes().any(|b| b != b'0') {
        return Err(InvalidOid);
    }
    let size = match mode {
        GitTreeMode::Tree | GitTreeMode::Gitlink if size == "-" => None,
        GitTreeMode::Blob { .. } | GitTreeMode::Symlink
            if size.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Some(size.parse().map_err(|_| InvalidSize)?)
        }
        _ => return Err(InvalidSize),
    };
    Ok(GitTreeEntry {
        mode,
        oid,
        size,
        name,
    })
}
