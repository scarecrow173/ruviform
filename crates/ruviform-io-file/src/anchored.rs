//! Strict single-leaf publication, optionally paired with read authority.

use crate::rooted::{RelativePath, RootedDir};
use crate::{FileError, FileErrorKind, StagedFile};
use std::ffi::OsStr;
use std::fmt;
use std::io::{Read, Seek};
use std::num::NonZeroU64;
use std::path::Path;

/// A selected directory for strict, non-replacing staged publication.
///
/// The caller supplies an approved path for initial acquisition. Later
/// operations address that held directory object, not the current
/// interpretation of the path. This is not a store lock or a guarantee
/// about subsequent changes by other writers. No path-based fallback is used.
///
/// Before file sync, validation probes descriptor linking without addressing
/// the destination. A denied empty-path source yields
/// [`PublishFailureKind::Unsupported`](crate::PublishFailureKind::Unsupported)
/// with [`PublishEffect::NotPublished`](crate::PublishEffect::NotPublished).
///
/// After a native publication attempt, an error (including an OS collision)
/// yields [`PublishEffect::Indeterminate`](crate::PublishEffect::Indeterminate).
/// The raw error is diagnostic, not proof of the effect. This differs from
/// the path-based API's definite existing-destination refusal. This adapter
/// does not retry or remove the final leaf on failure.
///
/// Non-RT only.
pub struct PublishParent {
    #[cfg(target_os = "linux")]
    inner: linux::Parent,
    #[cfg(not(target_os = "linux"))]
    _unavailable: (),
}

impl fmt::Debug for PublishParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublishParent").finish_non_exhaustive()
    }
}

impl PublishParent {
    /// Acquires the selected directory once.
    ///
    /// # Errors
    ///
    /// Returns [`FileErrorKind::Unsupported`] on platforms and filesystem
    /// families outside the implementation's scope. Other acquisition
    /// errors are returned without creating a staged object.
    pub fn open_selected(path: &Path) -> Result<Self, FileError> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                inner: linux::Parent::open(path).map_err(FileError::from_ops_error)?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Acquires one explicitly selected directory for both strict
    /// publication and separate single-leaf reads.
    ///
    /// Both ports retain the same directory object. A diagnostic path is
    /// not reused for reading, and the read port grants neither publication
    /// nor access to descendants. Existing [`Self::open_selected`] remains
    /// publication-only.
    ///
    /// # Errors
    ///
    /// The same acquisition failures as [`Self::open_selected`], including
    /// [`FileErrorKind::Unsupported`] on other platforms or unsupported
    /// filesystem families. No file is created during acquisition.
    pub fn open_selected_with_leaf_read(path: &Path) -> Result<(Self, ReadLeafParent), FileError> {
        #[cfg(target_os = "linux")]
        {
            let publish = Self::open_selected(path)?;
            let read = publish.inner.read_port();
            Ok((publish, read))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Opens a non-empty, existing directory under an explicitly approved
    /// root, then returns the strict publication and read-only leaf ports
    /// for that same held child directory.
    ///
    /// `approved_root` is the caller's authority to select this root;
    /// `expected_root` supplies a live identity comparison, not write
    /// authority. The child is reached relative to that matched root in a
    /// single constrained resolution, without following links or crossing
    /// mounts. Neither the root nor the child is created by this method.
    ///
    /// Non-RT only. No child traversal, listing, or write operations are
    /// added to the returned read port.
    ///
    /// # Errors
    ///
    /// An empty child is [`InvalidInput`](FileErrorKind::InvalidInput), a
    /// different root object is [`IdentityMismatch`](FileErrorKind::IdentityMismatch),
    /// and a missing or non-directory component is
    /// [`NotFound`](FileErrorKind::NotFound) or [`NotDirectory`](FileErrorKind::NotDirectory).
    /// A child resolution outside the permitted root/mount is
    /// [`EscapesRoot`](FileErrorKind::EscapesRoot). Unsupported platforms,
    /// filesystems, or primitives are [`Unsupported`](FileErrorKind::Unsupported);
    /// no path-based fallback is attempted.
    pub fn open_selected_child_with_leaf_read(
        approved_root: &Path,
        expected_root: &RootedDir,
        child: &RelativePath,
    ) -> Result<(Self, ReadLeafParent), FileError> {
        #[cfg(target_os = "linux")]
        {
            // The broader read API also constructs locators from raw
            // directory entry names. Require full portable grammar here.
            let relative = child.components().collect::<Vec<_>>().join("/");
            if relative.is_empty() {
                return Err(FileError::from_kind(FileErrorKind::InvalidInput));
            }
            RelativePath::new(&relative)?;
            let publish = Self {
                inner: linux::Parent::open_child(
                    approved_root,
                    expected_root,
                    Path::new(&relative),
                )?,
            };
            let read = publish.inner.read_port();
            Ok((publish, read))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (approved_root, expected_root, child);
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Starts an anonymous stage of at most `max_bytes` for a single
    /// portable leaf. The limit is a logical extent and must fit in a
    /// signed 64-bit offset. Publish with `CreateNew`, atomic visibility and
    /// `FileAndDirectorySync`; other options are refused before publication.
    ///
    /// # Errors
    ///
    /// Rejects invalid leaf names and out-of-range byte limits before
    /// touching the held directory. Reports unsupported primitives and other
    /// staging I/O failures.
    pub fn stage_create_new(
        &self,
        leaf: &OsStr,
        max_bytes: NonZeroU64,
    ) -> Result<StagedFile, FileError> {
        let leaf = portable_leaf(leaf)?;
        if max_bytes.get() > i64::MAX.unsigned_abs() {
            return Err(FileError::from_kind(FileErrorKind::InvalidInput));
        }
        #[cfg(target_os = "linux")]
        {
            self.inner
                .stage(leaf, max_bytes)
                .map_err(FileError::from_ops_error)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (leaf, max_bytes);
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }
}

/// Explicit opt-in held-parent atomic `CreateNew` publication with
/// [`FileSync`](crate::Durability::FileSync) only. Unlike [`PublishParent`],
/// this contract does not require anonymous staging or directory sync.
/// Supported initially on local NTFS on Windows (RS1 or newer).
///
/// Staging uses an exclusively created and held named sibling. Its name
/// may be visible, but no other file's contents are used or replaced.
/// A crash or dropping a named recovery handle may leave that stage.
/// The final name is never written in place or removed by cleanup.
/// A successful receipt reports file sync, not directory-entry or
/// power-loss durability. Other publish options are refused.
///
/// Non-RT only.
pub struct FileSyncPublishParent {
    #[cfg(windows)]
    inner: windows::Parent,
    #[cfg(not(windows))]
    _unavailable: (),
}

impl fmt::Debug for FileSyncPublishParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSyncPublishParent")
            .finish_non_exhaustive()
    }
}

impl FileSyncPublishParent {
    /// Selects one explicitly approved directory for file-synced
    /// publication and single-leaf reading. Both retain the same object.
    /// # Errors
    /// Returns [`FileErrorKind::Unsupported`] outside the supported
    /// platform/filesystem scope, or acquisition I/O errors.
    pub fn open_selected_with_leaf_read(path: &Path) -> Result<(Self, ReadLeafParent), FileError> {
        #[cfg(windows)]
        {
            let inner = windows::Parent::open(path).map_err(crate::rooted::ops_error)?;
            let read = inner.read_port();
            Ok((Self { inner }, read))
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Selects an existing non-empty child locator under the approved
    /// root, checking that the root matches the independently held
    /// `expected_root`. Only no-follow single-component acquisitions
    /// within that volume are allowed. Intermediate directory handles
    /// exclude concurrent rename/write during acquisition. The final
    /// held object, not the path, is used for all later operations.
    /// # Errors
    /// Invalid locators, root identity mismatch, reparse point traversal,
    /// unsupported primitives and other acquisition I/O errors all fail
    /// without creating a stage or using a path-based fallback.
    pub fn open_selected_child_with_leaf_read(
        approved_root: &Path,
        expected_root: &RootedDir,
        child: &RelativePath,
    ) -> Result<(Self, ReadLeafParent), FileError> {
        #[cfg(windows)]
        {
            // Revalidate the full portable grammar, including locators
            // constructed from directory listings.
            let relative = child.components().collect::<Vec<_>>().join("/");
            if relative.is_empty() {
                return Err(FileError::from_kind(FileErrorKind::InvalidInput));
            }
            let child = RelativePath::new(&relative)?;
            let inner = windows::Parent::open_child(approved_root, expected_root, &child)?;
            let read = inner.read_port();
            Ok((Self { inner }, read))
        }
        #[cfg(not(windows))]
        {
            let _ = (approved_root, expected_root, child);
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Opens an exclusive named stage for a single portable leaf.
    /// Bounded writes and seeks and sealed readback address that handle.
    /// Publish must request `CreateNew`, `RequireAtomic`, `FileSync`.
    /// Native publication errors, including collisions, are classified
    /// as [`PublishEffect::Indeterminate`](crate::PublishEffect::Indeterminate).
    /// No path-based fallback or final-leaf cleanup is performed.
    /// # Errors
    /// Invalid leaf names and limits outside a signed 64-bit extent are
    /// rejected before touching the held directory. Unsupported
    /// primitives and staging I/O errors are reported without fallback.
    pub fn stage_create_new(
        &self,
        leaf: &OsStr,
        max_bytes: NonZeroU64,
    ) -> Result<StagedFile, FileError> {
        let leaf = portable_leaf(leaf)?;
        if max_bytes.get() > i64::MAX.unsigned_abs() {
            return Err(FileError::from_kind(FileErrorKind::InvalidInput));
        }
        #[cfg(windows)]
        {
            self.inner
                .stage(leaf, max_bytes)
                .map_err(FileError::from_ops_error)
        }
        #[cfg(not(windows))]
        {
            let _ = (leaf, max_bytes);
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }
}

#[cfg(windows)]
mod windows;

/// Read-only access to single regular leaves in an explicitly selected
/// directory. Obtained only by the joint acquisition, not by converting
/// another capability. No path traversal, listing or write operations.
///
/// Non-RT only.
pub struct ReadLeafParent {
    #[cfg(any(target_os = "linux", windows))]
    dir: std::sync::Arc<std::fs::File>,
    #[cfg(not(any(target_os = "linux", windows)))]
    _unavailable: (),
}

impl fmt::Debug for ReadLeafParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadLeafParent").finish_non_exhaustive()
    }
}

impl ReadLeafParent {
    /// Checks that this port and `expected` hold the same directory object.
    ///
    /// Does not resolve a path, read a leaf, or create a new capability.
    /// Success is not a claim about what a path may resolve to now or later.
    ///
    /// Non-RT only.
    ///
    /// # Errors
    ///
    /// Returns [`FileErrorKind::IdentityMismatch`] for different directory
    /// objects, [`FileErrorKind::Unsupported`] on unavailable platforms, or an error
    /// obtaining the identity of a held object.
    pub fn verify_expected_directory(&self, expected: &RootedDir) -> Result<(), FileError> {
        #[cfg(any(target_os = "linux", windows))]
        {
            expected.verify_selected_dir(&self.dir)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = expected;
            Err(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }

    /// Opens a single portable regular leaf without following links.
    /// Returns an owned read-only stream and the byte length observed
    /// on that same open file. The stream can outlive both parent ports.
    ///
    /// The name chooses a leaf, not its identity. The result does not
    /// assert that this object was previously published by this caller
    /// or is immutable; independently verify content as needed.
    ///
    /// # Errors
    ///
    /// Rejects invalid leaf names, missing or non-regular leaves, and
    /// unavailable handle-relative reads. No path-based fallback.
    pub fn open_regular_leaf(
        &self,
        name: &OsStr,
    ) -> Result<(impl Read + Seek + Send + use<>, u64), FileError> {
        let leaf = portable_leaf(name)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            let (file, probe) = crate::vfs::open_selected_parent_leaf(&self.dir, OsStr::new(leaf))
                .map_err(crate::rooted::ops_error)?;
            if probe.kind != crate::vfs::VfsKind::File {
                return Err(FileError::from_kind(FileErrorKind::NotRegularFile));
            }
            let byte_len = probe
                .byte_len
                .ok_or_else(|| FileError::from_kind(FileErrorKind::Io))?;
            Ok((file, byte_len))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = leaf;
            Err::<(std::fs::File, u64), _>(FileError::from_kind(FileErrorKind::Unsupported))
        }
    }
}

fn portable_leaf(name: &OsStr) -> Result<&str, FileError> {
    let name = name
        .to_str()
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .ok_or_else(|| FileError::from_kind(FileErrorKind::InvalidInput))?;
    // Validate the whole path grammar as well as our single-leaf constraint.
    // from_component alone does not apply all of RelativePath::new's checks.
    RelativePath::new(name)?;
    Ok(name)
}

#[cfg(target_os = "linux")]
mod linux {
    use crate::platform::{
        ApplyOutcome, CleanupAttempt, PlatformFileOps, PublishAttempt, ReadSeek, TempDisposition,
    };
    use crate::rooted::{RootedDir, ops_error};
    use crate::{
        Durability, FileError, FileErrorKind, PublishMode, PublishOptions, StagedFile,
        VisibilityRequirement,
    };
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::io::{self, Seek, SeekFrom, Write};
    use std::mem::MaybeUninit;
    use std::num::NonZeroU64;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    pub(super) struct Parent {
        dir: Arc<File>,
        diagnostic: PathBuf,
    }

    impl Parent {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let diagnostic = std::path::absolute(path)?;
            let dir = crate::vfs::open_selected_publish_parent(&diagnostic)?;
            require_local_family(&dir)?;
            Ok(Self {
                dir: Arc::new(dir),
                diagnostic,
            })
        }

        pub(super) fn open_child(
            approved_root: &Path,
            expected_root: &RootedDir,
            child: &Path,
        ) -> Result<Self, FileError> {
            let diagnostic = std::path::absolute(approved_root).map_err(ops_error)?;
            let root = crate::vfs::open_selected_publish_parent(&diagnostic).map_err(ops_error)?;
            expected_root.verify_selected_dir(&root)?;
            require_local_family(&root).map_err(ops_error)?;

            let dir = crate::vfs::open_selected_publish_child(&root, child)
                .map_err(child_resolution_error)?;
            require_local_family(&dir).map_err(ops_error)?;
            Ok(Self {
                dir: Arc::new(dir),
                // The absolute spelling is only a stage diagnostic.
                diagnostic: diagnostic.join(child),
            })
        }

        pub(super) fn read_port(&self) -> super::ReadLeafParent {
            super::ReadLeafParent {
                dir: Arc::clone(&self.dir),
            }
        }

        pub(super) fn stage(&self, leaf: &str, max_bytes: NonZeroU64) -> io::Result<StagedFile> {
            let name = CString::new(leaf)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            let file = open_anonymous(&self.dir).map_err(classify_unavailable)?;
            Ok(StagedFile::anonymous(
                Box::new(Anonymous {
                    dir: Arc::clone(&self.dir),
                    name,
                    file: Some(file),
                    max_bytes,
                }),
                self.diagnostic.join(leaf),
            ))
        }
    }

    fn child_resolution_error(error: io::Error) -> FileError {
        let kind = match error.raw_os_error() {
            Some(libc::EXDEV) => FileErrorKind::EscapesRoot,
            // The request always uses the same validated UAPI flags and
            // structure. An unavailable syscall/flag cannot be emulated.
            Some(libc::ENOSYS | libc::E2BIG | libc::EINVAL) => FileErrorKind::Unsupported,
            _ => return ops_error(error),
        };
        FileError::with_source(kind, error)
    }

    struct Anonymous {
        dir: Arc<File>,
        name: CString,
        file: Option<File>,
        max_bytes: NonZeroU64,
    }

    impl Anonymous {
        fn file(&mut self) -> io::Result<&mut File> {
            self.file
                .as_mut()
                .ok_or_else(|| io::Error::other("staged handle is closed"))
        }

        fn bound(&self, position: Option<u64>) -> io::Result<u64> {
            position
                .filter(|position| *position <= self.max_bytes.get())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "staged byte limit exceeded")
                })
        }
    }

    impl PlatformFileOps for Anonymous {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let position = self.file()?.stream_position()?;
            self.bound(
                u64::try_from(buf.len())
                    .ok()
                    .and_then(|len| position.checked_add(len)),
            )?;
            self.file()?.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file()?.flush()
        }

        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            let next = match position {
                SeekFrom::Start(offset) => Some(offset),
                SeekFrom::Current(offset) => {
                    self.file()?.stream_position()?.checked_add_signed(offset)
                }
                SeekFrom::End(offset) => self.file()?.metadata()?.len().checked_add_signed(offset),
            };
            let offset = self.bound(next)?;
            self.file()?.seek(SeekFrom::Start(offset))
        }

        fn open_readback(&mut self) -> io::Result<&mut dyn ReadSeek> {
            let file = self.file()?;
            file.seek(SeekFrom::Start(0))?;
            Ok(file)
        }

        fn validate_publish(&self, options: PublishOptions) -> io::Result<()> {
            if options.mode == PublishMode::CreateNew
                && options.visibility == VisibilityRequirement::RequireAtomic
                && options.durability == Durability::FileAndDirectorySync
            {
                let file = self
                    .file
                    .as_ref()
                    .ok_or_else(|| io::Error::other("staged handle is closed"))?;
                // Linux checks the empty source before resolving the target.
                // A regular file as newdirfd cannot receive a relative link,
                // and keeps a removed parent out of the probe.
                check_link_probe(bind_leaf(file, file, c"probe"))
            } else {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "held-parent publication requires strict atomic CreateNew",
                ))
            }
        }

        fn sync_file(&mut self) -> io::Result<()> {
            self.file()?.sync_all()
        }

        fn prepare_for_publish(&mut self) -> io::Result<()> {
            // Publication consumes the staged type, not this needed descriptor.
            Ok(())
        }

        fn publish(&mut self, mode: PublishMode) -> PublishAttempt {
            let (PublishMode::CreateNew, Some(file)) = (mode, self.file.as_ref()) else {
                return PublishAttempt {
                    effect: ApplyOutcome::NotApplied,
                    temp: self.temp_disposition(),
                    error: Some(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "no eligible held staged file",
                    )),
                };
            };
            observed_link_result(
                bind_leaf(file, &self.dir, &self.name),
                self.temp_disposition(),
            )
        }

        fn sync_directory(&mut self) -> io::Result<()> {
            self.dir.sync_all()
        }

        fn cleanup_temp(&mut self) -> CleanupAttempt {
            drop(self.file.take());
            CleanupAttempt {
                temp: TempDisposition::Removed,
                error: None,
            }
        }

        fn inspect_temp(&self) -> io::Result<TempDisposition> {
            Ok(self.temp_disposition())
        }

        fn temp_path(&self) -> Option<&Path> {
            None
        }
    }

    impl Anonymous {
        fn temp_disposition(&self) -> TempDisposition {
            if self.file.is_some() {
                TempDisposition::Retained
            } else {
                TempDisposition::Removed
            }
        }
    }

    fn classify_unavailable(error: io::Error) -> io::Error {
        match error.raw_os_error() {
            Some(libc::ENOSYS | libc::EOPNOTSUPP) => {
                io::Error::new(io::ErrorKind::Unsupported, error)
            }
            _ => error,
        }
    }

    fn observed_link_result(result: io::Result<()>, temp: TempDisposition) -> PublishAttempt {
        match result {
            Ok(()) => PublishAttempt {
                effect: ApplyOutcome::Applied,
                temp,
                error: None,
            },
            Err(error) => PublishAttempt {
                // Journaled links can report errors after a metadata change;
                // even EEXIST need not identify the first internal attempt.
                effect: ApplyOutcome::Unknown,
                temp,
                error: Some(error),
            },
        }
    }

    // Narrow v1 scope: Linux's ext-family superblock type and tmpfs.
    // This is an admission filter, not proof of sync support or physical durability.
    #[expect(
        unsafe_code,
        reason = "fstatfs fills libc statfs on success; see SAFETY"
    )]
    fn require_local_family(dir: &File) -> io::Result<()> {
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: dir is live; info points to writable storage of the required type.
        if unsafe { libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful fstatfs initialized info.
        let ty = unsafe { info.assume_init() }.f_type;
        if ty == 0x0000_EF53 || ty == 0x0102_1994 {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem family outside the held-parent adapter scope",
            ))
        }
    }

    #[expect(
        unsafe_code,
        reason = "openat creates the owned unnamed fd; see SAFETY"
    )]
    fn open_anonymous(dir: &File) -> io::Result<File> {
        // SAFETY: dir is live, the leaf is a C string, mode_t is passed for O_TMPFILE.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c".".as_ptr(),
                libc::O_TMPFILE | libc::O_CLOEXEC | libc::O_RDWR,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: a successful openat returns a fresh owned descriptor.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }

    fn check_link_probe(result: io::Result<()>) -> io::Result<()> {
        let Err(error) = result else {
            return Err(io::Error::other("linkat accepted a non-directory target"));
        };
        match error.raw_os_error() {
            Some(libc::ENOTDIR) => Ok(()),
            Some(libc::ENOENT | libc::EPERM | libc::EACCES | libc::EINVAL) => {
                Err(io::Error::new(io::ErrorKind::Unsupported, error))
            }
            _ => Err(classify_unavailable(error)),
        }
    }

    #[expect(
        unsafe_code,
        reason = "Linux descriptor-only linkat syscall; see SAFETY"
    )]
    fn bind_leaf(staged: &File, parent: &File, leaf: &CStr) -> io::Result<()> {
        // SAFETY: both descriptors and both C strings remain live for the syscall.
        let status = unsafe {
            libc::syscall(
                libc::SYS_linkat,
                staged.as_raw_fd(),
                c"".as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
                libc::AT_EMPTY_PATH,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn child_resolution_refuses_unavailable_or_out_of_scope_operations() {
            for (errno, kind) in [
                (libc::EXDEV, FileErrorKind::EscapesRoot),
                (libc::ENOSYS, FileErrorKind::Unsupported),
                (libc::EINVAL, FileErrorKind::Unsupported),
                (libc::E2BIG, FileErrorKind::Unsupported),
                (libc::EOPNOTSUPP, FileErrorKind::Unsupported),
                (libc::EAGAIN, FileErrorKind::Io),
                (libc::EACCES, FileErrorKind::Io),
            ] {
                let error = child_resolution_error(io::Error::from_raw_os_error(errno));
                assert_eq!(error.kind(), kind, "errno {errno}");
            }
        }

        #[test]
        fn link_probe_only_admits_the_expected_target_rejection() {
            let probe = |errno| check_link_probe(Err(io::Error::from_raw_os_error(errno)));
            probe(libc::ENOTDIR).unwrap();
            for errno in [
                libc::ENOENT,
                libc::EACCES,
                libc::EPERM,
                libc::EINVAL,
                libc::ENOSYS,
                libc::EOPNOTSUPP,
            ] {
                assert_eq!(probe(errno).unwrap_err().kind(), io::ErrorKind::Unsupported);
            }
            for errno in [libc::EAGAIN, libc::EIO, libc::ENOSPC] {
                assert_eq!(probe(errno).unwrap_err().raw_os_error(), Some(errno));
            }
            assert!(check_link_probe(Ok(())).is_err());
        }

        #[test]
        fn native_link_errors_preserve_uncertainty_and_owned_stage() {
            for raw in [
                libc::EEXIST,
                libc::EROFS,
                libc::ENOSPC,
                libc::EDQUOT,
                libc::EIO,
                libc::ENOENT,
                libc::EPERM,
                libc::EOPNOTSUPP,
                libc::ENOSYS,
            ] {
                let attempt = observed_link_result(
                    Err(io::Error::from_raw_os_error(raw)),
                    TempDisposition::Retained,
                );
                assert_eq!(attempt.effect, ApplyOutcome::Unknown, "errno {raw}");
                assert_eq!(attempt.temp, TempDisposition::Retained);
                assert_eq!(attempt.error.unwrap().raw_os_error(), Some(raw));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_names_never_reach_the_selected_parent() {
        for name in ["", ".", "a/", "a/b", "a\\b", "a:b", "a\0b", "CON", "a."] {
            let error = portable_leaf(OsStr::new(name)).expect_err("not a single portable leaf");
            assert_eq!(error.kind(), FileErrorKind::InvalidInput, "{name:?}");
        }
        assert_eq!(
            portable_leaf(OsStr::new("clip-01.wav")).unwrap(),
            "clip-01.wav"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn file_sync_parent_does_not_fall_back_to_path_access() {
        let error = FileSyncPublishParent::open_selected_with_leaf_read(Path::new("")).unwrap_err();
        assert_eq!(error.kind(), FileErrorKind::Unsupported);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn other_platform_refuses_before_path_access() {
        let err = PublishParent::open_selected(Path::new("")).expect_err("no backend");
        assert_eq!(err.kind(), FileErrorKind::Unsupported);
        let err =
            PublishParent::open_selected_with_leaf_read(Path::new("")).expect_err("no backend");
        assert_eq!(err.kind(), FileErrorKind::Unsupported);
    }
}
