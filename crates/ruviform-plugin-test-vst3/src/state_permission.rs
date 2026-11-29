//! `IRvfStatePermission` — the fixture-private VST3 `FUnknown`
//! interface carrying the explicit state-rejection diagnostic contract
//! for issue #1070.
//!
//! This is the implementer half of the contract. The host-side mirror is
//! inline in `crates/ruviform-plugin-vst3/src/host.rs`; because the
//! fixture cdylib intentionally does not depend on that crate, the IID,
//! vtable layout and semantics must stay byte-identical in both files.
//!
//! ## ABI contract v1
//!
//! - IID/TUID: `RVFSTATEPERM0001` (16 bytes, ruviform-private).
//! - vtable: `FUnknown` prefix, then `contract_version`, then
//!   `state_rejection`.
//! - `contract_version(this, 0, 0) -> 1`. Nonzero reserved arguments or
//!   another version make the seam unusable to the adapter.
//! - `state_rejection(this, 0, 0) -> u32` returns a packed diagnostic:
//!   bits 16-31 a generation incremented by every rejected state verb,
//!   bits 0-15 the rejection code (`1` permission denial, `2` generic
//!   state failure, `0` none yet). The host snapshots this value before
//!   one serialized state verb and consults it after failure; only a
//!   changed generation may classify that failure. A bare VST3
//!   `kResultFalse` is never evidence by itself.

use std::ffi::c_void;
use std::ptr;

use vst3::Steinberg::kResultOk;
use vst3::Steinberg::{FUnknown, FUnknownVtbl, TUID, uint32};
use vst3::com_scrape_types::{Guid, Inherits, SmartPtr};
use vst3::{Class, Interface};

/// The ruviform-private state-permission interface — see the module docs
/// for the contract and the adapter-side mirror file.
#[repr(C)]
#[derive(Copy, Clone)]
pub(crate) struct IRvfStatePermission {
    vtbl: *const IRvfStatePermissionVtbl,
}

// COM object pointers cross threads only as opaque handles the
// owning UI thread drives — the same convention the generated
// bindings apply to every interface.
#[expect(unsafe_code)]
unsafe impl Send for IRvfStatePermission {}
#[expect(unsafe_code)]
unsafe impl Sync for IRvfStatePermission {}

#[expect(unsafe_code)]
impl vst3::com_scrape_types::Unknown for IRvfStatePermission {
    /// Routes the QI through the object's own `FUnknownVtbl` prefix —
    /// `IRvfStatePermission`'s vtbl starts with the shared `FUnknownVtbl`,
    /// so `this` reinterpreted as `*mut FUnknown` is valid (the
    /// `Interface` layout contract).
    unsafe fn query_interface(this: *mut Self, iid: &Guid) -> Option<*mut c_void> {
        let ptr = this.cast::<FUnknown>();
        let mut obj = ptr::null_mut();
        // SAFETY: `ptr` is a live interface pointer whose vtbl prefix
        // is `FUnknownVtbl`; `iid`/`obj` are valid call arguments.
        let result = unsafe {
            ((*(*ptr).vtbl).queryInterface)(ptr, iid.as_ptr().cast::<TUID>(), &raw mut obj)
        };
        if result == kResultOk { Some(obj) } else { None }
    }
    unsafe fn add_ref(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer.
        unsafe { ((*(*ptr).vtbl).addRef)(ptr) as usize }
    }
    unsafe fn release(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer whose last
        // `release` runs while the implementer is still alive.
        unsafe { ((*(*ptr).vtbl).release)(ptr) as usize }
    }
}

#[expect(unsafe_code)]
unsafe impl Interface for IRvfStatePermission {
    type Vtbl = IRvfStatePermissionVtbl;
    /// `"RVFSTATEPERM0001"` — a ruviform-namespaced 16-byte TUID, not
    /// an SDK-assigned IID; collision with a standard interface is
    /// impossible by construction.
    const IID: Guid = *b"RVFSTATEPERM0001";
    #[inline]
    fn inherits(iid: &Guid) -> bool {
        iid == &Self::IID || FUnknown::inherits(iid)
    }
}

#[expect(unsafe_code)]
unsafe impl Inherits<FUnknown> for IRvfStatePermission {}

/// The seam vtable — `FUnknownVtbl` prefix plus the two state-permission
/// verbs. Layout is the contract: fields may only ever be appended.
#[repr(C)]
#[derive(Copy, Clone)]
pub(crate) struct IRvfStatePermissionVtbl {
    pub base: FUnknownVtbl,
    /// `contract_version(reserved0, reserved1)` — see the module docs.
    pub contract_version: unsafe extern "system" fn(
        this: *mut IRvfStatePermission,
        reserved0: uint32,
        reserved1: uint32,
    ) -> uint32,
    /// `state_rejection(reserved0, reserved1)` — see the module docs.
    pub state_rejection: unsafe extern "system" fn(
        this: *mut IRvfStatePermission,
        reserved0: uint32,
        reserved1: uint32,
    ) -> uint32,
}

/// The seam's verb surface — the same blanket-`SmartPtr` dispatch the
/// generated `*Trait`s use, so `ComPtr<IRvfStatePermission>` calls through
/// the vtable exactly like `IPlugView`.
#[expect(unsafe_code)]
pub(crate) trait IRvfStatePermissionTrait {
    /// Returns the contract version — see the module docs.
    unsafe fn contract_version(&self, reserved0: uint32, reserved1: uint32) -> uint32;
    /// Reads the packed state-rejection diagnostic — see the module docs.
    unsafe fn state_rejection(&self, reserved0: uint32, reserved1: uint32) -> uint32;
}

#[expect(unsafe_code)]
impl<P> IRvfStatePermissionTrait for P
where
    P: SmartPtr,
    P::Target: Inherits<IRvfStatePermission>,
{
    #[inline]
    unsafe fn contract_version(&self, reserved0: uint32, reserved1: uint32) -> uint32 {
        let ptr = self.ptr().cast::<IRvfStatePermission>();
        // SAFETY: `ptr` is a live `IRvfStatePermission` pointer; the vtbl
        // slot is the implementer's `contract_version`.
        unsafe { ((*(*ptr).vtbl).contract_version)(ptr, reserved0, reserved1) }
    }
    #[inline]
    unsafe fn state_rejection(&self, reserved0: uint32, reserved1: uint32) -> uint32 {
        let ptr = self.ptr().cast::<IRvfStatePermission>();
        // SAFETY: `ptr` is a live `IRvfStatePermission` pointer.
        unsafe { ((*(*ptr).vtbl).state_rejection)(ptr, reserved0, reserved1) }
    }
}

#[expect(unsafe_code)]
impl IRvfStatePermission {
    /// The per-class vtable — the same `OFFSET`-slot trampoline
    /// pattern the generated `make_vtbl`s use: `this` points at this
    /// interface's slot inside `Header<C>`, and `OFFSET` (the slot's
    /// byte offset in the header) walks back to the header base.
    const fn make_vtbl<C, W, const OFFSET: isize>() -> IRvfStatePermissionVtbl
    where
        C: IRvfStatePermissionTrait + Class,
        W: vst3::com_scrape_types::Wrapper<C>,
    {
        unsafe extern "system" fn contract_version<C, W, const OFFSET: isize>(
            this: *mut IRvfStatePermission,
            reserved0: uint32,
            reserved1: uint32,
        ) -> uint32
        where
            C: IRvfStatePermissionTrait + Class,
            W: vst3::com_scrape_types::Wrapper<C>,
        {
            // SAFETY: `this` points at the `IRvfStatePermission` slot inside
            // the object's `Header<C>` — OFFSET is that slot's byte
            // offset, so `header_ptr` is the valid header the
            // com-scrape-types dispatch contract guarantees.
            unsafe {
                let header_ptr = this
                    .cast::<u8>()
                    .offset(-OFFSET)
                    .cast::<vst3::com_scrape_types::Header<C>>();
                let ptr = <W as vst3::com_scrape_types::Wrapper<C>>::data_from_header(header_ptr);
                (*ptr).contract_version(reserved0, reserved1)
            }
        }
        unsafe extern "system" fn state_rejection<C, W, const OFFSET: isize>(
            this: *mut IRvfStatePermission,
            reserved0: uint32,
            reserved1: uint32,
        ) -> uint32
        where
            C: IRvfStatePermissionTrait + Class,
            W: vst3::com_scrape_types::Wrapper<C>,
        {
            // SAFETY: same dispatch contract as `contract_version`.
            unsafe {
                let header_ptr = this
                    .cast::<u8>()
                    .offset(-OFFSET)
                    .cast::<vst3::com_scrape_types::Header<C>>();
                let ptr = <W as vst3::com_scrape_types::Wrapper<C>>::data_from_header(header_ptr);
                (*ptr).state_rejection(reserved0, reserved1)
            }
        }
        IRvfStatePermissionVtbl {
            base: FUnknown::make_vtbl::<C, W, OFFSET>(),
            contract_version: contract_version::<C, W, OFFSET>,
            state_rejection: state_rejection::<C, W, OFFSET>,
        }
    }
}

#[expect(unsafe_code)]
unsafe impl<C, W, const OFFSET: isize> vst3::com_scrape_types::Construct<C, W, OFFSET>
    for IRvfStatePermission
where
    C: IRvfStatePermissionTrait + Class,
    W: vst3::com_scrape_types::Wrapper<C>,
{
    const OBJ: Self = IRvfStatePermission {
        vtbl: &Self::make_vtbl::<C, W, OFFSET>(),
    };
}
