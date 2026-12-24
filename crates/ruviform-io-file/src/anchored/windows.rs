//! Windows local NTFS held-parent, file-sync-only adapter.
//! The original named stage is never renamed. A handle-relative link
//! is the only publication operation; disposition addresses the held
//! source link only, even on an indeterminate publication result.

use super::ReadLeafParent;
use crate::platform::{
    ApplyOutcome, CleanupAttempt, PlatformFileOps, PublishAttempt, ReadSeek, TempDisposition,
};
use crate::rooted::{RelativePath, RootedDir, ops_error};
use crate::vfs::windows::{
    create_selected_file_sync_stage, file_sync_dir_probe, nt_error, open_selected_file_sync_child,
    open_selected_file_sync_dir,
};
use crate::{
    Durability, FileError, FileErrorKind, PublishMode, PublishOptions, StagedFile,
    VisibilityRequirement,
};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::mem::{offset_of, size_of};
use std::num::NonZeroU64;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DISPOSITION_DELETE, FILE_DISPOSITION_INFORMATION_EX, FILE_DISPOSITION_POSIX_SEMANTICS,
    FILE_LINK_INFORMATION, FileDispositionInformationEx, FileFsDeviceInformation,
    FileLinkInformation, NtQueryVolumeInformationFile, NtSetInformationFile,
};
use windows_sys::Wdk::System::SystemServices::{FILE_FS_DEVICE_INFORMATION, FILE_REMOTE_DEVICE};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{FILE_DEVICE_DISK, GetVolumeInformationByHandleW};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Ioctl::FILE_DEVICE_DISK_FILE_SYSTEM;
use windows_sys::Win32::System::SystemServices::FILE_SUPPORTS_HARD_LINKS;

pub(super) struct Parent {
    dir: Arc<File>,
    diagnostic: PathBuf,
}

impl Parent {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let diagnostic = std::path::absolute(path)?;
        let dir = open_selected_file_sync_dir(&diagnostic, false)?;
        require_local_ntfs(&dir)?;
        Ok(Self {
            dir: Arc::new(dir),
            diagnostic,
        })
    }

    pub(super) fn open_child(
        approved_root: &Path,
        expected_root: &RootedDir,
        child: &RelativePath,
    ) -> Result<Self, FileError> {
        // Bound the simultaneous handles used to pin ancestry during
        // the no-follow walk (and keep root lock through the last open).
        if child.depth() > 64 {
            return Err(FileError::from_kind(FileErrorKind::LimitExceeded));
        }
        let components: Vec<_> = child.components().collect();
        let (last, ancestors) = components
            .split_last()
            .ok_or_else(|| FileError::from_kind(FileErrorKind::InvalidInput))?;
        let mut diagnostic = std::path::absolute(approved_root).map_err(ops_error)?;
        let root = open_selected_file_sync_dir(&diagnostic, true).map_err(ops_error)?;
        require_local_ntfs(&root).map_err(ops_error)?;
        expected_root.verify_selected_dir(&root)?;
        let volume = file_sync_dir_probe(&root)
            .map_err(ops_error)?
            .identity
            .volume;
        let mut chain = vec![root];
        for name in ancestors {
            let parent = chain.last().expect("root is held");
            let dir =
                open_selected_file_sync_child(parent, OsStr::new(name), true).map_err(ops_error)?;
            verify_volume(&dir, volume)?;
            diagnostic.push(name);
            chain.push(dir);
        }
        let dir = open_selected_file_sync_child(
            chain.last().expect("root is held"),
            OsStr::new(last),
            false,
        )
        .map_err(ops_error)?;
        require_local_ntfs(&dir).map_err(ops_error)?;
        verify_volume(&dir, volume)?;
        diagnostic.push(last);
        Ok(Self {
            dir: Arc::new(dir),
            diagnostic,
        })
    }

    pub(super) fn read_port(&self) -> ReadLeafParent {
        ReadLeafParent {
            dir: Arc::clone(&self.dir),
        }
    }

    pub(super) fn stage(&self, leaf: &str, max_bytes: NonZeroU64) -> io::Result<StagedFile> {
        let name = LinkName::new(leaf)?;
        for _ in 0..64 {
            let temp = next_temp_name();
            // A digit-only 8.3 name is its own DOS short spelling;
            // there is no case-fold or generated-alias overlap with
            // the final portable leaf. Never create the final name.
            if temp == leaf {
                continue;
            }
            match create_selected_file_sync_stage(&self.dir, OsStr::new(&temp)) {
                Ok(file) => {
                    let stage = NamedStage {
                        dir: Arc::clone(&self.dir),
                        name,
                        file: Some(file),
                        max_bytes,
                        diagnostic: self.diagnostic.join(temp),
                        disposition: TempDisposition::Retained,
                    };
                    return Ok(StagedFile::held_named(
                        Box::new(stage),
                        self.diagnostic.join(leaf),
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "stage name attempts exhausted",
        ))
    }
}

fn verify_volume(dir: &File, expected: u64) -> Result<(), FileError> {
    let volume = file_sync_dir_probe(dir).map_err(ops_error)?.identity.volume;
    if volume == expected {
        Ok(())
    } else {
        Err(FileError::from_kind(FileErrorKind::EscapesRoot))
    }
}

fn next_temp_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_secs() ^ u64::from(elapsed.subsec_nanos())
        });
    let token = clock
        .wrapping_add(u64::from(std::process::id()))
        .wrapping_add(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{:08}.000", token % 100_000_000)
}

fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

// Identify filesystem family and local device from the same open handle.
// NTFS on a remote server is not in scope even when it reports "NTFS".
#[expect(
    unsafe_code,
    reason = "Native filesystem capability queries use live handle and initialized buffers"
)]
fn require_local_ntfs(dir: &File) -> io::Result<()> {
    let mut info = FILE_FS_DEVICE_INFORMATION::default();
    let mut sb = IO_STATUS_BLOCK::default();
    // SAFETY: live synchronous directory handle and all out-buffers
    // remain valid for the call.
    let status = unsafe {
        NtQueryVolumeInformationFile(
            dir.as_raw_handle(),
            &raw mut sb,
            (&raw mut info).cast(),
            u32::try_from(size_of::<FILE_FS_DEVICE_INFORMATION>()).unwrap_or(u32::MAX),
            FileFsDeviceInformation,
        )
    };
    if status != 0 {
        return Err(io::Error::new(io::ErrorKind::Unsupported, nt_error(status)));
    }
    if !matches!(
        info.DeviceType,
        FILE_DEVICE_DISK | FILE_DEVICE_DISK_FILE_SYSTEM
    ) || info.Characteristics & FILE_REMOTE_DEVICE != 0
    {
        return Err(unsupported("not a local disk filesystem"));
    }
    let mut name = [0_u16; 64];
    let mut flags = 0;
    // SAFETY: live handle, writable FS name/flags for the supplied lengths.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            dir.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut flags,
            name.as_mut_ptr(),
            u32::try_from(name.len()).unwrap_or(u32::MAX),
        )
    };
    if ok == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            io::Error::last_os_error(),
        ));
    }
    let end = name.iter().position(|&ch| ch == 0).unwrap_or(name.len());
    if !String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("NTFS")
        || flags & FILE_SUPPORTS_HARD_LINKS == 0
    {
        return Err(unsupported("only local NTFS hard links are supported"));
    }
    Ok(())
}

struct LinkName {
    units: [u16; 255],
    len: usize,
}

impl LinkName {
    fn new(name: &str) -> io::Result<Self> {
        let mut units = [0; 255];
        let mut len = 0;
        for unit in name.encode_utf16() {
            *units.get_mut(len).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "leaf exceeds NTFS component limit",
                )
            })? = unit;
            len += 1;
        }
        Ok(Self { units, len })
    }
}

// The Windows binding describes a flexible array of one WCHAR. This
// fixed-capacity repr(C) buffer supplies the remaining wide characters,
// with the header offsets checked against that binding on each target.
#[repr(C)]
struct LinkBuffer {
    flags: u32,
    root_directory: HANDLE,
    file_name_length: u32,
    file_name: [u16; 255],
}

const _: () = {
    assert!(offset_of!(LinkBuffer, flags) == offset_of!(FILE_LINK_INFORMATION, Anonymous));
    assert!(
        offset_of!(LinkBuffer, root_directory) == offset_of!(FILE_LINK_INFORMATION, RootDirectory)
    );
    assert!(
        offset_of!(LinkBuffer, file_name_length)
            == offset_of!(FILE_LINK_INFORMATION, FileNameLength)
    );
    assert!(offset_of!(LinkBuffer, file_name) == offset_of!(FILE_LINK_INFORMATION, FileName));
};

#[expect(
    unsafe_code,
    reason = "NT link operation from an exclusively owned source handle; see SAFETY"
)]
fn bind_leaf(file: &File, parent: &File, name: &LinkName) -> io::Result<()> {
    let bytes = u32::try_from(name.len * size_of::<u16>())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "link name overflow"))?;
    let data = LinkBuffer {
        flags: 0, // ReplaceIfExists=false (legacy FileLinkInformation)
        root_directory: parent.as_raw_handle(),
        file_name_length: bytes,
        file_name: name.units,
    };
    let length = (offset_of!(LinkBuffer, file_name) + usize::try_from(bytes).unwrap_or(0))
        .max(size_of::<FILE_LINK_INFORMATION>());
    let mut sb = IO_STATUS_BLOCK::default();
    // SAFETY: buffer is aligned and has the native structure layout
    // with a validated, single-component UTF-16 leaf. Both synchronous
    // handles remain live and are not converted to path strings.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &raw mut sb,
            (&raw const data).cast(),
            u32::try_from(length).unwrap_or(u32::MAX),
            FileLinkInformation,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(nt_error(status))
    }
}

#[expect(
    unsafe_code,
    reason = "NT POSIX unlink disposition on the held original link; see SAFETY"
)]
fn delete_stage_on_close(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFORMATION_EX {
        Flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS,
    };
    let mut sb = IO_STATUS_BLOCK::default();
    // SAFETY: the live synchronous stage handle was created with DELETE
    // access and exclusive sharing. This marks its original link only;
    // the API never renames that link or opens a destination for deletion.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &raw mut sb,
            (&raw const info).cast(),
            u32::try_from(size_of::<FILE_DISPOSITION_INFORMATION_EX>()).unwrap_or(u32::MAX),
            FileDispositionInformationEx,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(nt_error(status))
    }
}

struct NamedStage {
    dir: Arc<File>,
    name: LinkName,
    file: Option<File>,
    max_bytes: NonZeroU64,
    diagnostic: PathBuf,
    disposition: TempDisposition,
}

impl NamedStage {
    fn file(&mut self) -> io::Result<&mut File> {
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("closed stage"))
    }

    fn bound(&self, position: Option<u64>) -> io::Result<u64> {
        position
            .filter(|position| *position <= self.max_bytes.get())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "staged byte limit exceeded")
            })
    }
}

impl PlatformFileOps for NamedStage {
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
            SeekFrom::Current(offset) => self.file()?.stream_position()?.checked_add_signed(offset),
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
            && options.durability == Durability::FileSync
        {
            Ok(())
        } else {
            Err(unsupported(
                "held file-sync publication requires atomic CreateNew with FileSync",
            ))
        }
    }

    fn sync_file(&mut self) -> io::Result<()> {
        self.file()?.sync_all()
    }

    fn prepare_for_publish(&mut self) -> io::Result<()> {
        // Keep the exclusively owned staged link's handle.
        Ok(())
    }

    fn publish(&mut self, mode: PublishMode) -> PublishAttempt {
        let (PublishMode::CreateNew, Some(file)) = (mode, self.file.as_ref()) else {
            return PublishAttempt {
                effect: ApplyOutcome::NotApplied,
                temp: self.disposition,
                error: Some(unsupported("no eligible held staged file")),
            };
        };
        match bind_leaf(file, &self.dir, &self.name) {
            Ok(()) => PublishAttempt {
                effect: ApplyOutcome::Applied,
                temp: self.disposition,
                error: None,
            },
            Err(error) => PublishAttempt {
                // The native attempt may have applied before reporting
                // its error. No retry or destructive final-leaf probe.
                effect: ApplyOutcome::Unknown,
                temp: self.disposition,
                error: Some(error),
            },
        }
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        Err(unsupported(
            "directory sync is not supported by this contract",
        ))
    }

    fn cleanup_temp(&mut self) -> CleanupAttempt {
        if let Some(file) = &self.file {
            if let Err(error) = delete_stage_on_close(file) {
                self.disposition = TempDisposition::Unknown;
                return CleanupAttempt {
                    temp: self.disposition,
                    error: Some(error),
                };
            }
            // A successful POSIX disposition removes the exact source
            // link on close, not other links to the same file object.
            drop(self.file.take());
            self.disposition = TempDisposition::Removed;
        }
        CleanupAttempt {
            temp: self.disposition,
            error: None,
        }
    }

    fn inspect_temp(&self) -> io::Result<TempDisposition> {
        Ok(self.disposition)
    }

    fn temp_path(&self) -> Option<&Path> {
        Some(&self.diagnostic)
    }
}
