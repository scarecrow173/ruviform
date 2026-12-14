//! Pinned to the same in-box SDK as abi.rs: MidiLoopbackManager.idl,
//! MidiLoopbackEntry.idl, MidiLoopbackEndpointEntry.idl and
//! MidiEndpointConnection.idl. Never call create/remove/mute.
#![expect(unsafe_code)]

use super::Loopback;
use super::abi::{Getter, Unused};
use windows::{
    Win32::System::WinRT::RoGetActivationFactory,
    core::{
        GUID, HSTRING, IInspectable, IInspectable_Vtbl, Interface, Result, RuntimeName,
        RuntimeType, imp::ConstBuffer,
    },
};
use windows_collections::IVectorView;

projection!(Selector, SelectorVtbl, 0x8087b303_0519_c0de_31d1_ee0010006000, {
    get: Getter<HSTRING>
});
projection!(Manager, ManagerVtbl, 0x8087b303_0519_c0de_31d1_ee00f0201000, {
    _available_transport_create_remove:[Unused;4],
    _associated:[Unused;3],
    _exists_a_b_association_mute_unmute:[Unused;5],
    active:Getter<IVectorView<Entry>>
});
projection!(Entry, EntryVtbl, 0x8087b303_0519_c0de_31d1_dd00f0207000, {
    association:Getter<GUID>,a:Getter<Endpoint>,b:Getter<Endpoint>,muted:Getter<u8>
});
projection!(Endpoint, EndpointVtbl, 0x8087b303_0519_c0de_31d1_dd00f0208000, {
    id:Getter<HSTRING>,name:Getter<HSTRING>
});
impl RuntimeName for Entry {
    const NAME: &'static str = "Windows.Devices.Midi2.Transports.Loopback.MidiLoopbackEntry";
}
impl RuntimeType for Entry {
    const SIGNATURE: ConstBuffer = ConstBuffer::for_class::<Self, Self>();
}

pub(super) fn selector() -> Result<HSTRING> {
    let mut filter = HSTRING::new();
    // SAFETY: first static method on the pinned connection statics.
    unsafe {
        let s: Selector = RoGetActivationFactory(&HSTRING::from(
            "Windows.Devices.Midi2.MidiEndpointConnection",
        ))?;
        (s.vtable().get)(s.as_raw(), (&mut filter).into()).ok()?;
    }
    Ok(filter)
}

impl Endpoint {
    fn describe(&self) -> Result<(String, String)> {
        let (mut id, mut name) = (HSTRING::new(), HSTRING::new());
        // SAFETY: initialized output strings; live SDK endpoint.
        unsafe {
            (self.vtable().id)(self.as_raw(), (&mut id).into()).ok()?;
            (self.vtable().name)(self.as_raw(), (&mut name).into()).ok()?;
        }
        Ok((id.to_string(), name.to_string()))
    }
}

pub(super) fn active() -> Result<Vec<Loopback>> {
    let mut list: Option<IVectorView<Entry>> = None;
    // SAFETY: exact statics IID, SDK typed view in a nullable out slot.
    unsafe {
        let manager: Manager = RoGetActivationFactory(&HSTRING::from(
            "Windows.Devices.Midi2.Transports.Loopback.MidiLoopbackManager",
        ))?;
        (manager.vtable().active)(manager.as_raw(), (&mut list).into()).ok()?;
    }
    let mut pairs = Vec::new();
    let Some(list) = list else {
        return Ok(pairs);
    };
    for index in 0..list.Size()? {
        let entry = list.GetAt(index)?;
        let (mut a, mut b): (Option<Endpoint>, Option<Endpoint>) = (None, None);
        let (mut association, mut muted) = (GUID::zeroed(), 1);
        // SAFETY: IDL-ordered getters, nullable endpoints, GUID and
        // Boolean output slots held for the entire call.
        unsafe {
            (entry.vtable().association)(entry.as_raw(), (&mut association).into()).ok()?;
            (entry.vtable().a)(entry.as_raw(), (&mut a).into()).ok()?;
            (entry.vtable().b)(entry.as_raw(), (&mut b).into()).ok()?;
            (entry.vtable().muted)(entry.as_raw(), (&mut muted).into()).ok()?;
        }
        let (Some(a), Some(b)) = (a, b) else {
            continue;
        };
        if muted != 0 || association == GUID::zeroed() {
            continue;
        }
        let ((a, an), (b, bn)) = (a.describe()?, b.describe()?);
        if !a.is_empty() && !b.is_empty() && !a.eq_ignore_ascii_case(&b) {
            pairs.push(Loopback {
                association: Some(association),
                ids: [a, b],
                names: [an, bn],
            });
        }
    }
    Ok(pairs)
}
