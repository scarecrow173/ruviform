//! Apartment ownership is *thread local*, never a property of the child
//! process. No OLE drag/drop, clipboard or other `OleInitialize` contract is
//! claimed here. The guard must outlive release of the owner's COM clients.
use std::marker::PhantomData;
use std::ptr;
use std::rc::Rc;

use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows_sys::Win32::System::Com::{
    APTTYPE_MAINSTA, APTTYPE_STA, COINIT_APARTMENTTHREADED, CoGetApartmentType, CoInitializeEx,
    CoUninitialize,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    ChangedMode,
    Initialize(i32),
    Observe(i32),
    UnexpectedApartment(i32),
}

pub(super) struct OwnerApartment {
    // CoUninitialize on a different thread must be impossible.
    _same_thread: PhantomData<Rc<()>>,
}

fn classify_initialization(result: i32) -> Result<(), Refusal> {
    match result {
        RPC_E_CHANGED_MODE => Err(Refusal::ChangedMode),
        failure if failure < 0 => Err(Refusal::Initialize(failure)),
        _ => Ok(()), // Includes S_FALSE, which must still be balanced.
    }
}

impl OwnerApartment {
    pub(super) fn enter() -> Result<Self, Refusal> {
        // SAFETY: reserved argument is NULL; this is the owning, non-RT
        // thread. Every successful call (including S_FALSE) owns one
        // CoUninitialize. A failed call owns none.
        let result =
            unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED.cast_unsigned()) };
        classify_initialization(result)?;
        let guard = Self {
            _same_thread: PhantomData,
        };
        let mut apartment = 0;
        let mut qualifier = 0;
        // SAFETY: both out pointers are local initialized variables.
        let observed = unsafe { CoGetApartmentType(&raw mut apartment, &raw mut qualifier) };
        if observed < 0 {
            return Err(Refusal::Observe(observed));
        }
        if !matches!(apartment, APTTYPE_STA | APTTYPE_MAINSTA) {
            return Err(Refusal::UnexpectedApartment(apartment));
        }
        Ok(guard)
    }
}

impl Drop for OwnerApartment {
    fn drop(&mut self) {
        // SAFETY: only constructed after successful CoInitializeEx and
        // cannot be moved to another thread. Drop balances exactly one call.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use windows_sys::Win32::Foundation::{CO_E_NOTINITIALIZED, S_OK};
    use windows_sys::Win32::System::Com::{APTTYPE_MTA, COINIT_MULTITHREADED};

    fn observe() -> Result<i32, i32> {
        let (mut kind, mut qualifier) = (0, 0);
        // SAFETY: valid, distinct native output slots on the observing thread.
        let hr = unsafe { CoGetApartmentType(&raw mut kind, &raw mut qualifier) };
        if hr < 0 { Err(hr) } else { Ok(kind) }
    }

    #[test]
    fn native_errors_are_not_relabelled_plugin_failures_or_successful_references() {
        use windows_sys::Win32::Foundation::{E_OUTOFMEMORY, S_FALSE};
        assert_eq!(classify_initialization(S_OK), Ok(()));
        assert_eq!(classify_initialization(S_FALSE), Ok(()));
        assert_eq!(
            classify_initialization(RPC_E_CHANGED_MODE),
            Err(Refusal::ChangedMode)
        );
        assert_eq!(
            classify_initialization(E_OUTOFMEMORY),
            Err(Refusal::Initialize(E_OUTOFMEMORY))
        );
    }

    #[test]
    fn owner_apartment_survives_nested_enter_and_balances_both_successes() {
        thread::spawn(|| {
            let outer = OwnerApartment::enter().unwrap();
            let first = observe().unwrap();
            assert!(matches!(first, APTTYPE_STA | APTTYPE_MAINSTA));
            let inner = OwnerApartment::enter().unwrap();
            assert_eq!(observe(), Ok(first));
            drop(inner);
            assert_eq!(observe(), Ok(first));
            drop(outer);
            // Other parallel tests may start an MTA between these probes.
            assert!(matches!(
                observe(),
                Err(CO_E_NOTINITIALIZED) | Ok(APTTYPE_MTA)
            ));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn incompatible_owner_is_refused_without_consuming_existing_mta_reference() {
        thread::spawn(|| {
            // SAFETY: fresh dedicated test thread, NULL reserved parameter.
            let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED.cast_unsigned()) };
            assert_eq!(hr, S_OK);
            assert_eq!(OwnerApartment::enter().err(), Some(Refusal::ChangedMode));
            assert_eq!(observe(), Ok(APTTYPE_MTA));
            // SAFETY: balances the successful test-owned MTA initialization.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
