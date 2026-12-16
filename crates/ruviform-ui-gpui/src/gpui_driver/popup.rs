//! Host-owned popup OS glue (Issue #1729).
//!
//! GPUI's Windows `WindowKind::PopUp` creates a borderless top-level window
//! but gives it no owner. Ownership is required here because the embedded
//! native surface is a `WS_CHILD` clipped out of the owner's parent paint:
//! only an owned top-level window is kept above that owner by the window
//! manager. This module is the narrow adapter boundary that applies that
//! ownership and physical placement. It is used only for host-created GPUI
//! popups — never for plugin-owned popup windows.

use ruviform_ui::{PhysicalRect, PopupActivation, UiError};

/// Whether this backend can implement owned host popups.
pub(super) const BACKEND_AVAILABLE: bool = cfg!(target_os = "windows");

/// Makes `popup` an owned window of `owner`, applies its activation policy,
/// and places its client/content rectangle at `rect` in physical screen
/// pixels.
///
/// The contract's physical rectangle is the popup content rectangle, not the
/// outer Win32 frame rectangle. GPUI's hidden-border popup frame can differ
/// from the client rectangle by several pixels, so this function measures
/// both rectangles, converts through the actual border offsets, and returns
/// the measured client rectangle after placement. The measured rectangle is
/// evidence; a mismatch is an error rather than a silently adjusted claim.
///
/// `PopupActivation::Activate` means activation is not suppressed: GPUI's
/// popup creation performs the ordinary activation request, and ownership
/// gives Windows the information it needs for owner z-order/close behavior.
/// `PopupActivation::Passive` enforces `WS_EX_NOACTIVATE`. This boundary
/// deliberately does not call `SetActiveWindow`, `SetFocus`, or simulated
/// input to steal foreground: those calls synchronously re-enter window
/// activation/focus messages and Windows may legitimately refuse foreground
/// transfer while another process owns foreground input.
///
/// # Errors
/// [`UiError::Unsupported`] without a backend; [`UiError::Host`] when either
/// handle is not a live window, a window-manager call fails, or the measured
/// client rectangle cannot be made equal to `rect`.
pub(super) fn apply_owned_popup(
    owner: usize,
    popup: usize,
    rect: PhysicalRect,
    activation: PopupActivation,
) -> Result<PhysicalRect, UiError> {
    imp::apply_owned_popup(owner, popup, rect, activation)
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
mod imp {
    use windows_sys::Win32::Foundation::{GetLastError, POINT, RECT, SetLastError};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWLP_HWNDPARENT, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOP,
        IsWindow, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_EX_NOACTIVATE,
    };

    use super::{PhysicalRect, PopupActivation, UiError};

    /// Measured screen-space client rectangle of `window`.
    fn client_rect(window: usize) -> Result<PhysicalRect, UiError> {
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: both calls are query-only rectangle/coordinate conversions
        // for a live same-process HWND validated by the caller.
        unsafe {
            if GetClientRect(window as _, &raw mut client) == 0 {
                return Err(UiError::host("GetClientRect failed for host popup"));
            }
            if ClientToScreen(window as _, &raw mut origin) == 0 {
                return Err(UiError::host("ClientToScreen failed for host popup"));
            }
        }
        let width = u32::try_from(client.right - client.left)
            .map_err(|_| UiError::host("host popup client width is invalid"))?;
        let height = u32::try_from(client.bottom - client.top)
            .map_err(|_| UiError::host("host popup client height is invalid"))?;
        Ok(PhysicalRect {
            x: origin.x,
            y: origin.y,
            width,
            height,
        })
    }

    fn outer_rect(window: usize) -> Result<RECT, UiError> {
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: query-only rectangle read for a live same-process HWND.
        unsafe {
            if GetWindowRect(window as _, &raw mut outer) == 0 {
                return Err(UiError::host("GetWindowRect failed for host popup"));
            }
        }
        Ok(outer)
    }

    pub(super) fn apply_owned_popup(
        owner: usize,
        popup: usize,
        rect: PhysicalRect,
        activation: PopupActivation,
    ) -> Result<PhysicalRect, UiError> {
        if owner == 0 || popup == 0 || owner == popup {
            return Err(UiError::host("invalid host-popup owner pair"));
        }
        let width = i32::try_from(rect.width)
            .map_err(|_| UiError::host("host popup width exceeds Win32 i32 geometry"))?;
        let height = i32::try_from(rect.height)
            .map_err(|_| UiError::host("host popup height exceeds Win32 i32 geometry"))?;
        // SAFETY: every window-manager use below is on same-process,
        // same-UI-thread host windows. `GWLP_HWNDPARENT` is the owner handle
        // for a top-level popup despite the legacy parameter name. No
        // plugin-owned or cross-process window can reach this seam.
        unsafe {
            if IsWindow(owner as _) == 0 || IsWindow(popup as _) == 0 {
                return Err(UiError::host(
                    "host-popup owner or popup window is not live",
                ));
            }

            SetLastError(0);
            let _previous_owner =
                SetWindowLongPtrW(popup as _, GWLP_HWNDPARENT, owner.cast_signed());
            if GetWindowLongPtrW(popup as _, GWLP_HWNDPARENT) != owner.cast_signed() {
                return Err(UiError::host(
                    "SetWindowLongPtrW owner failed for host popup",
                ));
            }

            // GPUI's `focus: false` only changes the initial show command; it
            // does not make later mouse presses non-activating. Passive host
            // popups must never steal activation, so enforce the real extended
            // style at the same ownership boundary.
            let noactivate = isize::try_from(WS_EX_NOACTIVATE)
                .map_err(|_| UiError::host("WS_EX_NOACTIVATE does not fit isize"))?;
            let style = GetWindowLongPtrW(popup as _, GWL_EXSTYLE);
            let next = if matches!(activation, PopupActivation::Passive) {
                style | noactivate
            } else {
                style & !noactivate
            };
            if next != style {
                SetLastError(0);
                let previous_style = SetWindowLongPtrW(popup as _, GWL_EXSTYLE, next);
                if previous_style == 0 && GetLastError() != 0 {
                    return Err(UiError::host(
                        "SetWindowLongPtrW exstyle failed for host popup",
                    ));
                }
            }

            let before_client = client_rect(popup)?;
            if before_client != rect {
                let outer = outer_rect(popup)?;
                let border_left = before_client.x - outer.left;
                let border_top = before_client.y - outer.top;
                let outer_width = outer.right - outer.left;
                let outer_height = outer.bottom - outer.top;
                let border_right = outer_width
                    - i32::try_from(before_client.width)
                        .map_err(|_| UiError::host("host popup client width overflows i32"))?
                    - border_left;
                let border_bottom = outer_height
                    - i32::try_from(before_client.height)
                        .map_err(|_| UiError::host("host popup client height overflows i32"))?
                    - border_top;
                let target_outer_width = width + border_left + border_right;
                let target_outer_height = height + border_top + border_bottom;
                if SetWindowPos(
                    popup as _,
                    HWND_TOP,
                    rect.x - border_left,
                    rect.y - border_top,
                    target_outer_width,
                    target_outer_height,
                    // Ownership already establishes the popup's z-order above
                    // its owner. Omitting the z-order operation avoids the
                    // synchronous owner-chain rearrangement that can stall a
                    // UI thread while native child windows are present.
                    SWP_NOACTIVATE | SWP_NOZORDER,
                ) == 0
                {
                    return Err(UiError::host("SetWindowPos failed for host popup"));
                }
            }

            let measured = client_rect(popup)?;
            if measured != rect {
                return Err(UiError::host(format!(
                    "host popup client placement mismatch: wanted {}x{} at {},{}; measured {}x{} at {},{}",
                    rect.width,
                    rect.height,
                    rect.x,
                    rect.y,
                    measured.width,
                    measured.height,
                    measured.x,
                    measured.y
                )));
            }
            Ok(measured)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{PhysicalRect, PopupActivation, UiError};

    pub(super) fn apply_owned_popup(
        _owner: usize,
        _popup: usize,
        _rect: PhysicalRect,
        _activation: PopupActivation,
    ) -> Result<PhysicalRect, UiError> {
        Err(UiError::unsupported(
            "host_popup",
            "owned host popups are implemented only on Windows in this slice",
        ))
    }
}
