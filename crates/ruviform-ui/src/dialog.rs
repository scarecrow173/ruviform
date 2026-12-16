//! Local dialog contracts. The requesting driver owns response authority.
//!
//! No request or result is an IPC message, permission to open a path, or
//! evidence of native window parenting. Callers apply their own operation
//! policy only after receiving a result through their owned adapter callback.

use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};

/// Largest number of paths accepted in one platform picker result.
pub const MAX_LOCAL_DIALOG_PATHS: usize = 64;
const MAX_LABEL_BYTES: usize = 128;
const MAX_DETAIL_BYTES: usize = 4096;

/// What the local chooser may offer. Mixed selections and saving are not supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathDialogRequest {
    /// Open a single existing file.
    File,
    /// Open one or more existing files.
    Files,
    /// Open a single existing directory.
    Directory,
}

/// Outcome of a local chooser, not permission to read or interpret a path.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathDialogAnswer {
    /// Paths chosen by the operator; platform ordering is preserved.
    Selected(Vec<PathBuf>),
    /// The operator dismissed the picker without a selection.
    Cancelled,
}

impl PathDialogRequest {
    /// Normalize an adapter-owned reply before delivering it to the caller.
    ///
    /// This does not open, canonicalize, filter by extension or test a path.
    /// On Windows a path must use an absolute drive-letter form, not an
    /// explicit UNC or device namespace. Syntax is not evidence about actual
    /// storage: mapped drives and mounted paths may still be network-backed.
    /// An operation requiring local storage must check that separately.
    ///
    /// # Errors
    /// Rejects empty, relative, explicitly remote/device, duplicate or
    /// oversized selections and extra results in single-selection mode.
    pub fn normalize(
        self,
        response: Option<Vec<PathBuf>>,
    ) -> Result<PathDialogAnswer, LocalDialogError> {
        let Some(paths) = response else {
            return Ok(PathDialogAnswer::Cancelled);
        };
        let max = if self == Self::Files {
            MAX_LOCAL_DIALOG_PATHS
        } else {
            1
        };
        let mut seen = BTreeSet::new();
        if paths.is_empty()
            || paths.len() > max
            || paths
                .iter()
                .any(|p| !local_path_shape(p) || !seen.insert(p.as_path()))
        {
            return Err(LocalDialogError::InvalidSelection);
        }
        Ok(PathDialogAnswer::Selected(paths))
    }
}

#[cfg(windows)]
fn local_path_shape(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
}

#[cfg(not(windows))]
fn local_path_shape(path: &Path) -> bool {
    path.is_absolute()
}

/// Captions for a window-local confirmation. The driver chooses the passive
/// default where the platform supports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmationDialogRequest {
    title: String,
    detail: String,
    approve_label: String,
    cancel_label: String,
}

impl ConfirmationDialogRequest {
    /// Prepare bounded display text before requesting a dialog.
    ///
    /// # Errors
    /// Titles/labels must be nonempty bounded text with no control characters.
    /// Detail allows newline and tab. Two actions must not share the same caption.
    pub fn new(
        title: String,
        detail: String,
        approve_label: String,
        cancel_label: String,
    ) -> Result<Self, LocalDialogError> {
        let label_ok = |s: &str| {
            !s.trim().is_empty() && s.len() <= MAX_LABEL_BYTES && !s.chars().any(char::is_control)
        };
        if ![&title, &approve_label, &cancel_label]
            .iter()
            .all(|s| label_ok(s))
            || approve_label.trim() == cancel_label.trim()
            || detail.len() > MAX_DETAIL_BYTES
            || detail
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(LocalDialogError::InvalidRequest);
        }
        Ok(Self {
            title,
            detail,
            approve_label,
            cancel_label,
        })
    }

    /// Text to show above the confirmation detail.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Supporting text; may be empty.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// Caption for the explicit affirmative choice.
    #[must_use]
    pub fn approve_label(&self) -> &str {
        &self.approve_label
    }

    /// Caption for dismissal without approval.
    #[must_use]
    pub fn cancel_label(&self) -> &str {
        &self.cancel_label
    }
}

/// Answer to the confirmation dialog belonging to the originating mount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfirmationDialogAnswer {
    /// The adapter observed the explicit affirmative response.
    Confirmed,
    /// The adapter observed dismissal without approval.
    Cancelled,
}

/// A dialog could not be delivered as a live, typed response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocalDialogError {
    /// The caption or options are malformed.
    InvalidRequest,
    /// The backend's path list violates the requested cardinality or shape.
    InvalidSelection,
    /// The selected driver/platform has no such dialog capability.
    Unsupported,
    /// Another platform dialog has not yet retired.
    Busy,
    /// The pinned window no longer exists.
    WindowUnavailable,
    /// The pinned window is in a close sequence.
    WindowClosing,
    /// There is no ready mounted view.
    ViewNotMounted,
    /// The current view does not have the requested mount identity.
    MountMismatch,
    /// The backend could not show the dialog or deliver its response.
    Backend,
    /// The driver's event loop is no longer running.
    DriverStopped,
}

impl Display for LocalDialogError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => "invalid local dialog request",
            Self::InvalidSelection => "invalid local dialog selection",
            Self::Unsupported => "local dialog unsupported",
            Self::Busy => "another local dialog is still open",
            Self::WindowUnavailable => "local dialog window unavailable",
            Self::WindowClosing => "local dialog window closing",
            Self::ViewNotMounted => "local dialog view not mounted",
            Self::MountMismatch => "local dialog mount changed",
            Self::Backend => "local dialog backend failed",
            Self::DriverStopped => "local dialog driver stopped",
        })
    }
}

impl std::error::Error for LocalDialogError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_reply_preserves_selection_order_and_distinguishes_dismissal() {
        let root = std::env::current_dir().unwrap();
        let paths = vec![root.join("second"), root.join("first")];
        assert_eq!(
            PathDialogRequest::Files.normalize(Some(paths.clone())),
            Ok(PathDialogAnswer::Selected(paths))
        );
        assert_eq!(
            PathDialogRequest::File.normalize(None),
            Ok(PathDialogAnswer::Cancelled)
        );
    }

    #[test]
    fn path_reply_checks_bounds_without_opening_paths() {
        let root = std::env::current_dir().unwrap();
        let abs = root.join("missing");
        assert_eq!(
            PathDialogRequest::File.normalize(Some(vec![abs.clone()])),
            Ok(PathDialogAnswer::Selected(vec![abs.clone()]))
        );
        for paths in [
            vec![],
            vec![PathBuf::from("relative")],
            vec![abs.clone(), abs],
        ] {
            assert_eq!(
                PathDialogRequest::Files.normalize(Some(paths)),
                Err(LocalDialogError::InvalidSelection)
            );
        }
        let too_many = (0..=MAX_LOCAL_DIALOG_PATHS)
            .map(|i| root.join(i.to_string()))
            .collect();
        assert_eq!(
            PathDialogRequest::Files.normalize(Some(too_many)),
            Err(LocalDialogError::InvalidSelection)
        );
        assert_eq!(
            PathDialogRequest::Directory.normalize(Some(vec![root.join("a"), root.join("b")])),
            Err(LocalDialogError::InvalidSelection)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_reply_requires_an_absolute_drive_letter() {
        for raw in [r"C:\sample.wav", r"\\?\C:\sample.wav"] {
            let path = PathBuf::from(raw);
            assert_eq!(
                PathDialogRequest::File.normalize(Some(vec![path.clone()])),
                Ok(PathDialogAnswer::Selected(vec![path]))
            );
        }
        for raw in [
            r"C:relative.wav",
            r"\path-without-drive\sample.wav",
            r"\\host\share\sample.wav",
            r"\\?\UNC\host\share\sample.wav",
            r"\\.\test-device\sample.wav",
            r"\\?\test-volume\sample.wav",
        ] {
            assert_eq!(
                PathDialogRequest::File.normalize(Some(vec![PathBuf::from(raw)])),
                Err(LocalDialogError::InvalidSelection),
                "{raw}"
            );
        }
    }

    #[test]
    fn approval_captions_are_independently_bounded_and_distinct() {
        let text = |title: &str, detail: &str, yes: &str, no: &str| {
            ConfirmationDialogRequest::new(title.into(), detail.into(), yes.into(), no.into())
        };
        let valid = text(
            "Publish catalog",
            "First line\nSecond line",
            "Publish",
            "Cancel",
        )
        .unwrap();
        assert_eq!(valid.cancel_label(), "Cancel");
        for result in [
            text("", "", "Yes", "No"),
            text("OK", "", "same", " same"),
            text("OK", "", "Yes\n", "No"),
            text("OK", "\u{0000}", "Yes", "No"),
            text("OK", &"x".repeat(MAX_DETAIL_BYTES + 1), "Yes", "No"),
        ] {
            assert_eq!(result, Err(LocalDialogError::InvalidRequest));
        }
    }
}
