//! Shared `WinRT` projections for the in-box `Windows.Devices.Midi2` API.
//! Source: microsoft/MIDI 7819759ebec1cc98eab68140ae7a932b423da1bf,
//! src/in-box/{Inc/midi_sdk_idl_defs.h,Client/WinRT/core/*.idl}.
//! Same IDL family as `examples/midi_wms_api_probe.rs`. Never fall back to
//! Microsoft.Windows.Devices.Midi2 or substitute another IID on activation.
#![expect(unsafe_code)]

use std::ffi::c_void;
use windows::{
    Foundation::{IClosable, TypedEventHandler},
    Win32::System::WinRT::{
        RO_INIT_MULTITHREADED, RoActivateInstance, RoGetActivationFactory, RoInitialize,
        RoUninitialize,
    },
    core::{
        GUID, HRESULT, HSTRING, IInspectable, IInspectable_Vtbl, Interface, OutRef, Ref, Result,
        RuntimeName, RuntimeType, imp::ConstBuffer,
    },
};

type Raw = *mut c_void;
// One pointer per *uninvoked* method. All slots after the final method
// needed by the observer are omitted.
pub(super) type Unused = *const c_void;
pub(super) type Getter<T> = unsafe extern "system" fn(Raw, OutRef<T>) -> HRESULT;

macro_rules! projection {
    ($interface:ident, $vtbl:ident, $iid:literal, {$($method:ident:$signature:ty),* $(,)?}) => {
        #[repr(transparent)]
        #[derive(Clone)]
        pub(super) struct $interface(IInspectable);
        #[repr(C)]
        pub(super) struct $vtbl {
            _base: IInspectable_Vtbl,
            $($method:$signature,)*
        }
        // SAFETY: transparent IInspectable with its interface's IDL UUID;
        // repr(C) prefix is the IInspectable base followed by the declared
        // methods in IDL order. Unused slots are never called.
        unsafe impl Interface for $interface {
            type Vtable = $vtbl;
            const IID: GUID = GUID::from_u128($iid);
        }
    }
}

projection!(Diagnostics, DiagnosticsVtbl, 0x8087b303_0519_c0de_31d1_ee0030001000, {
    a: Getter<HSTRING>, b: Getter<HSTRING>
});
projection!(Clock, ClockVtbl, 0x8087b303_0519_c0de_31d1_ee0010004000, {
    _now: Unused, immediate: Getter<u64>, _future: Unused, frequency: Getter<u64>
});
projection!(Factory, FactoryVtbl, 0x8087b303_0519_c0de_31d1_ee0010009000, {
    create: unsafe extern "system" fn(Raw, Ref<HSTRING>, OutRef<Session>) -> HRESULT
});
projection!(Session, SessionVtbl, 0x8087b303_0519_c0de_31d1_dd0010009000, {
    _id_name_open_connections: [Unused; 4],
    _connect: Unused,
    connect: unsafe extern "system" fn(Raw, Ref<HSTRING>, Ref<Settings>, OutRef<Connection>) -> HRESULT,
    disconnect: unsafe extern "system" fn(Raw, GUID) -> HRESULT
});
projection!(Connection, ConnectionVtbl, 0x8087b303_0519_c0de_31d1_dd0010006000, {
    _log_validation_errors_get_set: [Unused; 2],
    open: Getter<u8>,
    _plugins_get_add_remove: [Unused; 3],
    _send_packet_struct: [Unused; 2],
    send_words: unsafe extern "system" fn(Raw, u64, u32, u8, u32, *const u32, OutRef<u32>) -> HRESULT
});
projection!(Source, SourceVtbl, 0x8087b303_0519_c0de_31d1_cc001000f030, {
    _disconnect_reconnect_add_remove: [Unused; 4],
    _tag_get_set: [Unused; 2],
    connection_id: Getter<GUID>, endpoint_id: Getter<HSTRING>,
    _settings: Unused, is_open: Getter<u8>
});
projection!(Settings, SettingsVtbl, 0x8087b303_0519_c0de_31d1_dd0010007000, {
    _wait: Unused, auto_reconnect: Getter<u8>
});
projection!(Events, EventsVtbl, 0x8087b303_0519_c0de_31d1_cc001000f050, {
    add: unsafe extern "system" fn(Raw, Raw, OutRef<i64>) -> HRESULT,
    remove: unsafe extern "system" fn(Raw, i64) -> HRESULT
});
projection!(Args, ArgsVtbl, 0x8087b303_0519_c0de_31d1_dd0010008000, {
    timestamp: Getter<u64>,
    _packet_type_message_type_peek_get: [Unused; 4],
    fill: unsafe extern "system" fn(Raw, OutRef<u32>, OutRef<u32>, OutRef<u32>, OutRef<u32>, OutRef<u8>) -> HRESULT
});

impl RuntimeType for Events {
    const SIGNATURE: ConstBuffer = ConstBuffer::for_interface::<Self>();
}
impl RuntimeName for Args {
    const NAME: &'static str = "Windows.Devices.Midi2.MidiMessageReceivedEventArgs";
}
impl RuntimeType for Args {
    // Args projects both the runtime class and its default interface.
    // Embed the interface IID, not the class signature recursively.
    const SIGNATURE: ConstBuffer = ConstBuffer::from_slice(b"rc(")
        .push_slice(Self::NAME.as_bytes())
        .push_slice(b";")
        .push_other(ConstBuffer::for_interface::<Self>())
        .push_slice(b")");
}

// Independent UUIDv5 over the WinRT pinterface signature from the two
// pinned IDL UUIDs. Force evaluation even when checking without codegen.
const _: () = assert!(
    TypedEventHandler::<Events, Args>::IID.to_u128() == 0x3c0d41fa_1439_538f_b525_c8767aae16a6
);

pub(super) struct Apartment(std::marker::PhantomData<Raw>);
impl Apartment {
    pub(super) fn init() -> Result<Self> {
        // SAFETY: balanced on this same thread by the non-Send guard.
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: exactly one successful RoInitialize on this thread.
        unsafe {
            RoUninitialize();
        }
    }
}
pub(super) fn diagnostics() -> Result<(HSTRING, HSTRING, u64, u64)> {
    let (mut a, mut b) = (HSTRING::new(), HSTRING::new());

    // SAFETY: the caller initialized the apartment. Query only the named
    // statics interfaces. Every output has its declared type and lifetime.
    unsafe {
        let d: Diagnostics = RoGetActivationFactory(&HSTRING::from(
            "Windows.Devices.Midi2.Diagnostics.MidiDiagnostics",
        ))?;

        (d.vtable().a)(d.as_raw(), (&mut a).into()).ok()?;
        (d.vtable().b)(d.as_raw(), (&mut b).into()).ok()?;
    }
    let (frequency, immediate) = clock()?;
    Ok((a, b, frequency, immediate))
}

pub(super) fn clock() -> Result<(u64, u64)> {
    let (mut frequency, mut immediate) = (0, 0);
    // SAFETY: initialized apartment; exact clock statics and UInt64 out slots.
    unsafe {
        let clock: Clock =
            RoGetActivationFactory(&HSTRING::from("Windows.Devices.Midi2.MidiClock"))?;
        (clock.vtable().immediate)(clock.as_raw(), (&mut immediate).into()).ok()?;
        (clock.vtable().frequency)(clock.as_raw(), (&mut frequency).into()).ok()?;
    }
    Ok((frequency, immediate))
}

// Even a failed second connection or failed assertion must close the session.
// This guard is separate from the projected COM reference, which can be cloned.
pub(super) struct CloseSession(Option<IClosable>);
impl CloseSession {
    pub(super) fn close(mut self) -> Result<()> {
        self.0.take().unwrap().Close()
    }
}
impl Drop for CloseSession {
    fn drop(&mut self) {
        if let Some(session) = self.0.take() {
            let _ = session.Close();
        }
    }
}

pub(super) fn pair(
    a: &HSTRING,
    b: &HSTRING,
) -> Option<(Session, CloseSession, Connection, Connection)> {
    // SAFETY: live activation factory and session, HSTRINGs held across the
    // calls, and null-initialized output slots for nullable WinRT objects.
    unsafe {
        let factory: Factory =
            RoGetActivationFactory(&HSTRING::from("Windows.Devices.Midi2.MidiSession")).ok()?;
        let mut session = None;
        let name = HSTRING::from("Ruviform UMP");
        (factory.vtable().create)(factory.as_raw(), (&name).into(), (&mut session).into())
            .ok()
            .ok()?;
        let session = session?;
        let guard = CloseSession(Some(session.cast::<IClosable>().ok()?));
        // Check and pass the actual settings. At the pinned revision
        // Source.Settings() may return null (separate m_settings member).
        let settings = RoActivateInstance(&HSTRING::from(
            "Windows.Devices.Midi2.MidiEndpointConnectionSettings",
        ))
        .ok()?
        .cast::<Settings>()
        .ok()?;
        let mut reconnect = 1;
        (settings.vtable().auto_reconnect)(settings.as_raw(), (&mut reconnect).into())
            .ok()
            .ok()?;
        if reconnect != 0 {
            return None;
        }
        let open = |id: &HSTRING| {
            let mut connection = None;
            (session.vtable().connect)(
                session.as_raw(),
                id.into(),
                (&settings).into(),
                (&mut connection).into(),
            )
            .ok()
            .ok()?;
            connection
        };
        let (tx, rx) = (open(a)?, open(b)?);
        Some((session, guard, tx, rx))
    }
}

impl Session {
    pub(super) fn disconnect(&self, connection: &Connection) -> Result<()> {
        let source = connection.cast::<Source>()?;
        let mut id = GUID::zeroed();
        // SAFETY: QI yielded the source; valid GUID out slot and by-value GUID.
        unsafe {
            (source.vtable().connection_id)(source.as_raw(), (&mut id).into()).ok()?;
            (self.vtable().disconnect)(self.as_raw(), id).ok()
        }
    }
}

impl Connection {
    pub(super) fn identity(&self) -> Result<HSTRING> {
        let source = self.cast::<Source>()?;
        let mut id = HSTRING::new();
        // SAFETY: same source interface with writable HSTRING output.
        unsafe {
            (source.vtable().endpoint_id)(source.as_raw(), (&mut id).into()).ok()?;
        }
        Ok(id)
    }
    pub(super) fn open(&self) -> Result<bool> {
        let source = self.cast::<Source>()?;
        let (mut ok, mut live) = (0, 0);
        // SAFETY: QI returned Source; both WinRT Boolean outputs are bytes.
        unsafe {
            (self.vtable().open)(self.as_raw(), (&mut ok).into()).ok()?;
            (source.vtable().is_open)(source.as_raw(), (&mut live).into()).ok()?;
        }
        Ok(ok != 0 && live != 0)
    }
    pub(super) fn send(&self, when: u64, words: &[u32]) -> Result<u32> {
        let len = u8::try_from(words.len()).unwrap();
        let mut flags = 0;
        // SAFETY: SendSingleMessageWordArray receives a synchronous input
        // array as (length, data); startIndex=0 and wordCount=length.
        unsafe {
            (self.vtable().send_words)(
                self.as_raw(),
                when,
                0,
                len,
                u32::from(len),
                words.as_ptr(),
                (&mut flags).into(),
            )
            .ok()?;
        }
        Ok(flags)
    }
    pub(super) fn listen(
        &self,
        observe: impl Fn(u8, [u32; 4], u64) + Send + Sync + 'static,
    ) -> Result<Subscription> {
        let source = self.cast::<Events>()?;
        let handler = TypedEventHandler::<Events, Args>::new(move |_, args| {
            let (mut a, mut b, mut c, mut d, mut count, mut timestamp) = (0, 0, 0, 0, 0, 0);
            let mut read = || -> Result<()> {
                let args = args.ok()?;
                // SAFETY: only read event args in callback scope. All four
                // out words and the independent byte count have disjoint slots.
                unsafe {
                    (args.vtable().timestamp)(args.as_raw(), (&mut timestamp).into()).ok()?;
                    (args.vtable().fill)(
                        args.as_raw(),
                        (&mut a).into(),
                        (&mut b).into(),
                        (&mut c).into(),
                        (&mut d).into(),
                        (&mut count).into(),
                    )
                    .ok()?;
                }
                Ok(())
            };
            if read().is_err() {
                // Never swallow a callback failure: zero is not a UMP word count.
                observe(0, [0; 4], 0);
                return Ok(());
            }
            observe(count, [a, b, c, d], timestamp);
            Ok(())
        });
        let mut token = 0;
        // SAFETY: exact TypedEventHandler signature, token is a WinRT
        // EventRegistrationToken (i64). Keep both objects through removal.
        unsafe {
            (source.vtable().add)(source.as_raw(), handler.as_raw(), (&mut token).into()).ok()?;
        }
        Ok(Subscription {
            source,
            token: Some(token),
            _handler: handler,
        })
    }
}

pub(super) struct Subscription {
    source: Events,
    token: Option<i64>,
    _handler: TypedEventHandler<Events, Args>,
}
impl Subscription {
    pub(super) fn remove(mut self) -> Result<()> {
        self.unregister()
    }
    fn unregister(&mut self) -> Result<()> {
        let Some(token) = self.token.take() else {
            return Ok(());
        };
        // SAFETY: remove the registration on its originating interface once.
        unsafe { (self.source.vtable().remove)(self.source.as_raw(), token).ok() }
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.unregister();
    }
}
