//! Minimal API-compatible replacement for the `win-sys` 0.3.1 surface
//! consumed by `shared_memory` 0.12.4.
//!
//! The original crate implements these wrappers through `windows` 0.34,
//! whose target import library predates the corrected `WaitOnAddress` /
//! `WakeByAddress*` metadata. Rust 1.100 no longer force-loads those
//! symbols as raw dylib imports, so merely linking that legacy import
//! library can bind them to `vertdll.dll` and crash the process before
//! user code runs. This implementation keeps the small compatibility API
//! but delegates to `windows-sys` 0.61, whose `windows-link` metadata
//! names the correct system libraries.

#![allow(non_snake_case, non_camel_case_types)]

use std::ffi::{c_void, OsStr};
use std::fmt;
use std::mem::size_of;
use std::ops::BitOr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null;

pub use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
pub use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
pub use windows_sys::Win32::Storage::FileSystem::DELETE;
pub use windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION;

use windows_sys::Win32::{Foundation, Storage::FileSystem, System::Memory};

macro_rules! flags_type {
    ($name:ident) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $name(pub u32);

        impl BitOr for $name {
            type Output = Self;

            fn bitor(self, rhs: Self) -> Self::Output {
                Self(self.0 | rhs.0)
            }
        }
    };
}

flags_type!(FILE_SHARE_MODE);
flags_type!(FILE_FLAGS_AND_ATTRIBUTES);
flags_type!(FILE_MAP);
flags_type!(PAGE_PROTECTION_FLAGS);

pub const FILE_SHARE_READ: FILE_SHARE_MODE = FILE_SHARE_MODE(FileSystem::FILE_SHARE_READ);
pub const FILE_SHARE_WRITE: FILE_SHARE_MODE = FILE_SHARE_MODE(FileSystem::FILE_SHARE_WRITE);
pub const FILE_SHARE_DELETE: FILE_SHARE_MODE = FILE_SHARE_MODE(FileSystem::FILE_SHARE_DELETE);
pub const FILE_ATTRIBUTE_TEMPORARY: FILE_FLAGS_AND_ATTRIBUTES =
    FILE_FLAGS_AND_ATTRIBUTES(FileSystem::FILE_ATTRIBUTE_TEMPORARY);
pub const FILE_FLAG_DELETE_ON_CLOSE: FILE_FLAGS_AND_ATTRIBUTES =
    FILE_FLAGS_AND_ATTRIBUTES(FileSystem::FILE_FLAG_DELETE_ON_CLOSE);

pub const FILE_MAP_ALL_ACCESS: FILE_MAP = FILE_MAP(Memory::FILE_MAP_ALL_ACCESS);
pub const FILE_MAP_READ: FILE_MAP = FILE_MAP(Memory::FILE_MAP_READ);
pub const FILE_MAP_WRITE: FILE_MAP = FILE_MAP(Memory::FILE_MAP_WRITE);
pub const PAGE_READWRITE: PAGE_PROTECTION_FLAGS = PAGE_PROTECTION_FLAGS(Memory::PAGE_READWRITE);

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct WIN32_ERROR(pub u32);

pub const ERROR_FILE_NOT_FOUND: WIN32_ERROR = WIN32_ERROR(Foundation::ERROR_FILE_NOT_FOUND);
pub const ERROR_ALREADY_EXISTS: WIN32_ERROR = WIN32_ERROR(Foundation::ERROR_ALREADY_EXISTS);

/// Win32 error payload matching the small `windows 0.34` error surface
/// `shared_memory` consumes (`win32_error` only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    code: WIN32_ERROR,
}

impl Error {
    pub fn from_win32() -> Self {
        Self {
            code: WIN32_ERROR(unsafe { Foundation::GetLastError() }),
        }
    }

    pub fn win32_error(&self) -> Option<WIN32_ERROR> {
        Some(self.code)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Win32 error {}", self.code.0)
    }
}

impl std::error::Error for Error {}

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HANDLE(pub isize);

impl HANDLE {
    pub fn is_invalid(&self) -> bool {
        self.0 == 0 || self.0 == -1
    }

    pub fn ok(self) -> Result<Self, Error> {
        if self.is_invalid() {
            Err(Error::from_win32())
        } else {
            Ok(self)
        }
    }
}

#[allow(non_snake_case)]
pub fn CloseHandle(h: HANDLE) -> Result<(), Error> {
    let ok = unsafe { Foundation::CloseHandle(h.0 as _) };
    if ok == 0 {
        Err(Error::from_win32())
    } else {
        Ok(())
    }
}

pub struct ViewOfFile(*mut c_void);

impl ViewOfFile {
    pub fn as_mut_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl fmt::Pointer for ViewOfFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Pointer::fmt(&self.0, f)
    }
}

impl Drop for ViewOfFile {
    fn drop(&mut self) {
        unsafe {
            Memory::UnmapViewOfFile(Memory::MEMORY_MAPPED_VIEW_ADDRESS { Value: self.0 });
        }
    }
}

pub struct FileMapping(HANDLE);

impl FileMapping {
    pub fn as_handle(&self) -> HANDLE {
        self.0
    }
}

impl fmt::UpperHex for FileMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&(self.0 .0 as usize), f)
    }
}

impl Drop for FileMapping {
    fn drop(&mut self) {
        let _ = CloseHandle(self.0);
    }
}

fn wide(name: &OsStr) -> Vec<u16> {
    name.encode_wide().chain(Some(0)).collect()
}

#[allow(non_snake_case)]
pub fn MapViewOfFile(
    hfilemappingobject: HANDLE,
    dwdesiredaccess: FILE_MAP,
    dwfileoffsethigh: u32,
    dwfileoffsetlow: u32,
    dwnumberofbytestomap: usize,
) -> Result<ViewOfFile, Error> {
    let value = unsafe {
        Memory::MapViewOfFile(
            hfilemappingobject.0 as _,
            dwdesiredaccess.0,
            dwfileoffsethigh,
            dwfileoffsetlow,
            dwnumberofbytestomap,
        )
    };
    if value.Value.is_null() {
        return Err(Error::from_win32());
    }
    Ok(ViewOfFile(value.Value))
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[allow(non_snake_case)]
pub fn CreateFileMapping<S: AsRef<OsStr>>(
    hfile: HANDLE,
    lpfilemappingattributes: Option<&SECURITY_ATTRIBUTES>,
    flprotect: PAGE_PROTECTION_FLAGS,
    dwmaximumsizehigh: u32,
    dwmaximumsizelow: u32,
    lpname: S,
) -> Result<FileMapping, Error> {
    let security_attributes = lpfilemappingattributes.map_or(null(), |attrs| attrs as *const _);
    let name = wide(lpname.as_ref());
    let handle = unsafe {
        Memory::CreateFileMappingW(
            hfile.0 as _,
            security_attributes,
            flprotect.0,
            dwmaximumsizehigh,
            dwmaximumsizelow,
            name.as_ptr(),
        )
    };
    Ok(FileMapping(HANDLE(handle as _).ok()?))
}

#[allow(non_snake_case)]
pub fn OpenFileMapping<S: AsRef<OsStr>>(
    desired_access: FILE_MAP,
    inherit_handle: bool,
    name: S,
) -> Result<FileMapping, Error> {
    let name = wide(name.as_ref());
    let handle = unsafe {
        Memory::OpenFileMappingW(desired_access.0, i32::from(inherit_handle), name.as_ptr())
    };
    Ok(FileMapping(HANDLE(handle as _).ok()?))
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[allow(non_snake_case)]
pub fn VirtualQuery(
    lpaddress: *const c_void,
    lpbuffer: &mut MEMORY_BASIC_INFORMATION,
) -> Result<(), Error> {
    let bytes_written = unsafe {
        Memory::VirtualQuery(
            lpaddress,
            lpbuffer as *mut MEMORY_BASIC_INFORMATION,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if (bytes_written as usize) < size_of::<MEMORY_BASIC_INFORMATION>() {
        return Err(Error::from_win32());
    }
    Ok(())
}
