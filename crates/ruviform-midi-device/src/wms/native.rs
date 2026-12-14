//! Session and device watcher stay on the caller's MTA control thread.
//! Events retain only an Arc, never a borrowed COM object.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
use std::time::{Duration, Instant};

use ruviform_audio_core::device::{DeviceError, DeviceResult};
use windows::{
    Devices::Enumeration::{
        DeviceInformation, DeviceInformationUpdate, DeviceWatcher, DeviceWatcherStatus,
    },
    Foundation::TypedEventHandler,
    core::{GUID, HSTRING, IInspectable},
};

use super::{PROBES, Session, Shared, State, WindowsMidiServices, Wire, abi, accepted, time_base};

#[path = "discovery.rs"]
mod discovery;

/// Exact, opaque identity of an active Windows MIDI Services loopback pair.
/// Fields are private: names or caller-provided IDs never authorize a probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loopback {
    association: Option<GUID>,
    ids: [String; 2],
    names: [String; 2],
}

fn unavailable(_: windows::core::Error) -> DeviceError {
    DeviceError::Unsupported
}

/// Discover unmuted, paired virtual endpoints only. No packets sent.
/// Does not create, configure, or unmute devices.
pub fn discover() -> DeviceResult<Vec<Loopback>> {
    let _apartment = abi::Apartment::init().map_err(unavailable)?;
    discovery::active().map_err(unavailable)
}

fn wait_until(mut ready: impl FnMut() -> DeviceResult<bool>) -> DeviceResult<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready()? {
        if Instant::now() >= deadline {
            return Err(DeviceError::Backend("WMS qualification timeout"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

impl Loopback {
    /// Names for presentation only, A then B.
    #[must_use]
    pub fn names(&self) -> &[String; 2] {
        &self.names
    }
    /// Exact endpoint identities used for selection, A then B.
    #[must_use]
    pub fn ids(&self) -> &[String; 2] {
        &self.ids
    }

    /// Select Microsoft's built-in diagnostic A/B pair, never hardware.
    pub fn diagnostics() -> DeviceResult<Self> {
        let _apartment = abi::Apartment::init().map_err(unavailable)?;
        let (a, b, _, _) = abi::diagnostics().map_err(unavailable)?;
        if a.is_empty() || b.is_empty() || a == b {
            return Err(DeviceError::DeviceNotFound);
        }
        Ok(Self {
            association: None,
            ids: [a.to_string(), b.to_string()],
            names: ["WMS Diagnostics A".into(), "WMS Diagnostics B".into()],
        })
    }

    fn validate(&self) -> DeviceResult<()> {
        let present = if self.association.is_some() {
            discover()?
                .iter()
                .any(|other| other.association == self.association && other.ids == self.ids)
        } else {
            Self::diagnostics()?.ids == self.ids
        };
        if !present {
            return Err(DeviceError::DeviceNotFound);
        }
        Ok(())
    }

    /// **Transmits** two note-offs and a pitch bend plus reset per side.
    /// Only use on an isolated pair with no other clients. Blocks the
    /// control thread during qualification. Neither discovery nor opening
    /// a subsequently enumerated port repeats these probes.
    pub fn qualify_isolated(self) -> DeviceResult<WindowsMidiServices> {
        let apartment = abi::Apartment::init().map_err(unavailable)?;
        self.validate()?;
        let (frequency, immediate) = abi::clock().map_err(unavailable)?;
        let shared = Arc::new(Shared(Mutex::new(State::new(time_base(frequency)?))));
        let watch = Watch::start(&self.ids, &shared)?;
        let ids = self.ids.each_ref().map(HSTRING::from);
        let (session, guard, a, b) =
            abi::pair(&ids[0], &ids[1]).ok_or(DeviceError::DeviceNotFound)?;
        let mut wire = Native {
            subscriptions: Vec::with_capacity(2),
            session,
            connections: [a, b],
            guard: Some(guard),
            immediate,
            _watch: watch,
            _apartment: apartment,
        };
        for (side, connection) in wire.connections.iter().enumerate() {
            let ingress = Arc::clone(&shared);
            wire.subscriptions.push(
                connection
                    .listen(move |count, words, ticks| {
                        ingress.lock().receive(side, count, words, ticks);
                    })
                    .map_err(unavailable)?,
            );
            if !connection.open().map_err(unavailable)?
                || connection.identity().map_err(unavailable)? != ids[side]
            {
                return Err(DeviceError::DeviceNotFound);
            }
        }
        self.validate()?;
        for (side, packets) in PROBES.iter().enumerate() {
            for packet in packets {
                {
                    let mut state = shared.lock();
                    state.check()?;
                    state.sent[side] += 1;
                }
                wire.send(side, packet)?;
            }
            wait_until(|| {
                let state = shared.lock();
                state.check()?;
                Ok(state.received[1 - side] == packets.len())
            })?;
        }
        // Also reject late echoes and unsolicited traffic in the guard window.
        std::thread::sleep(Duration::from_millis(20));
        self.validate()?;
        WindowsMidiServices::finish(Session {
            wire: Box::new(wire),
            shared,
            ids: self.ids,
            names: self.names,
        })
    }
}

struct Native {
    subscriptions: Vec<abi::Subscription>,
    session: abi::Session,
    connections: [abi::Connection; 2],
    guard: Option<abi::CloseSession>,
    immediate: u64,
    _watch: Watch,
    // Last field dropped, after all WinRT references.
    _apartment: abi::Apartment,
}

impl Wire for Native {
    fn send(&self, side: usize, words: &[u32]) -> DeviceResult<()> {
        let flags = self.connections[side]
            .send(self.immediate, words)
            .map_err(|_| DeviceError::StreamInvalidated)?;
        accepted(flags)
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        for sub in self.subscriptions.drain(..) {
            let _ = sub.remove();
        }
        for conn in &self.connections {
            let _ = self.session.disconnect(conn);
        }
        if let Some(guard) = self.guard.take() {
            let _ = guard.close();
        }
    }
}

// At the pinned SDK revision the session's own removal notifications
// monitor only auto-reconnecting connections. We explicitly forbid that
// mode. Use the same AQS selector with a separate fail-closed watcher.
struct Watch {
    watcher: DeviceWatcher,
    added: Option<i64>,
    removed: Option<i64>,
    stopped: Option<i64>,
}
impl Watch {
    fn start(ids: &[String; 2], shared: &Arc<Shared>) -> DeviceResult<Self> {
        let selector = discovery::selector().map_err(unavailable)?;
        if selector.is_empty() {
            return Err(DeviceError::Unsupported);
        }
        let watcher = DeviceInformation::CreateWatcherAqsFilter(&selector).map_err(unavailable)?;
        let mut watch = Self {
            watcher,
            added: None,
            removed: None,
            stopped: None,
        };
        let seen = Arc::new(AtomicU8::new(0));
        let seen_ids = ids.clone();
        let found = Arc::clone(&seen);
        watch.added = Some(
            watch
                .watcher
                .Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
                    move |_, device| {
                        let id = device.ok()?.Id()?.to_string();
                        for (side, expected) in seen_ids.iter().enumerate() {
                            if id.eq_ignore_ascii_case(expected) {
                                found.fetch_or(1 << side, Ordering::Release);
                            }
                        }
                        Ok(())
                    },
                ))
                .map_err(unavailable)?,
        );
        let removed_ids = ids.clone();
        let removed = Arc::clone(shared);
        watch.removed = Some(
            watch
                .watcher
                .Removed(
                    &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                        move |_, update| {
                            let id = update.ok().and_then(DeviceInformationUpdate::Id);
                            if id.map_or(true, |value| {
                                removed_ids.iter().any(|expected| {
                                    value.to_string().eq_ignore_ascii_case(expected)
                                })
                            }) {
                                removed.invalidate();
                            }
                            Ok(())
                        },
                    ),
                )
                .map_err(unavailable)?,
        );
        let stopped = Arc::clone(shared);
        watch.stopped = Some(
            watch
                .watcher
                .Stopped(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(
                    move |_, _| {
                        stopped.invalidate();
                        Ok(())
                    },
                ))
                .map_err(unavailable)?,
        );
        watch.watcher.Start().map_err(unavailable)?;
        wait_until(|| {
            shared.lock().check()?;
            Ok(watch.watcher.Status().map_err(unavailable)?
                == DeviceWatcherStatus::EnumerationCompleted
                && seen.load(Ordering::Acquire) == 3)
        })?;
        Ok(watch)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(token) = self.added.take() {
            let _ = self.watcher.RemoveAdded(token);
        }
        if let Some(token) = self.removed.take() {
            let _ = self.watcher.RemoveRemoved(token);
        }
        if let Some(token) = self.stopped.take() {
            let _ = self.watcher.RemoveStopped(token);
        }
        let _ = self.watcher.Stop();
    }
}
