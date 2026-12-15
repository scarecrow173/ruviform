//! UI-thread-owned lookup and session keys. A numeric HWND is only an index.
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ruviform_plugin_core::PluginHandle;

pub(crate) struct Registry<T> {
    slots: HashMap<u64, Rc<T>>,
    pub(crate) registered: u64,
    pub(crate) released: u64,
}

impl<T> Registry<T> {
    pub(crate) fn new() -> Self {
        Self {
            slots: HashMap::new(),
            registered: 0,
            released: 0,
        }
    }

    pub(crate) fn attach(&mut self, hwnd: u64, value: Rc<T>) -> bool {
        if hwnd == 0 || self.slots.contains_key(&hwnd) {
            return false;
        }
        self.slots.insert(hwnd, value);
        self.registered += 1;
        true
    }

    pub(crate) fn lookup(&self, hwnd: u64) -> Option<Rc<T>> {
        self.slots.get(&hwnd).cloned()
    }

    pub(crate) fn owns(&self, hwnd: u64, owner: &Rc<T>) -> bool {
        self.slots
            .get(&hwnd)
            .is_some_and(|current| Rc::ptr_eq(current, owner))
    }

    pub(crate) fn detach(&mut self, hwnd: u64) -> Option<Rc<T>> {
        let prior = self.slots.remove(&hwnd)?;
        self.released += 1;
        Some(prior)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Route {
    pub(crate) instance: PluginHandle,
    surface: u64,
    generation: u64,
    retired: Arc<AtomicBool>,
}

impl Route {
    pub(crate) fn begin(instance: PluginHandle, surface: u64) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut generation = NEXT.load(Ordering::Relaxed);
        loop {
            let next = generation
                .checked_add(1)
                .expect("dock generation exhausted");
            match NEXT.compare_exchange_weak(generation, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(current) => generation = current,
            }
        }
        Self {
            instance,
            surface,
            generation,
            retired: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(all(windows, feature = "c2-poc"))]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    pub(crate) fn accepts(&self, incoming: &Self) -> bool {
        self.instance == incoming.instance
            && self.surface == incoming.surface
            && self.generation == incoming.generation
            && !self.retired.load(Ordering::Acquire)
            && !incoming.retired.load(Ordering::Acquire)
    }
}

/// C1.5 needs the sequence of the *copied* frame, not the callback
/// count (incremented before the WGC buffer can be read). A successful
/// capture start alone also says nothing about the re-opened dock.
#[derive(Default)]
pub(crate) struct Delivery {
    pub(crate) overlay_start: u64,
    pub(crate) overlay_frame: Option<u64>,
    pub(crate) reopened_frame: Option<u64>,
    pub(crate) reopened_green: Option<f64>,
    pub(crate) presented: u64,
}

impl Delivery {
    pub(crate) fn fresh_overlay(&self) -> bool {
        self.overlay_frame
            .is_some_and(|seq| seq > self.overlay_start)
    }
    pub(crate) fn confirmed(&self) -> bool {
        self.fresh_overlay()
            && self.presented != 0
            && self.reopened_frame == Some(self.presented)
            && self
                .reopened_green
                .is_some_and(|fraction| fraction > 0.4 && fraction <= 1.0)
    }
}

/// Never guess on a process or window collision.
pub(crate) fn unique<T>(mut candidates: impl Iterator<Item = T>) -> Option<T> {
    let sample = candidates.next()?;
    candidates.next().is_none().then_some(sample)
}

pub(crate) fn new_runner(before: &[u32], after: &[u32]) -> Option<u32> {
    unique(
        after
            .iter()
            .copied()
            .filter(|id| *id != 0 && !before.contains(id)),
    )
}

pub(crate) fn matching_window(pid: u32, windows: impl Iterator<Item = (u64, u32)>) -> Option<u64> {
    unique(
        windows.filter_map(|(hwnd, owner)| (hwnd != 0 && pid != 0 && owner == pid).then_some(hwnd)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_window_owner_cannot_destroy_a_reused_handle() {
        let mut controls = Registry::new();
        let old = Rc::new(());
        let live = Rc::new(());
        assert!(controls.attach(17, Rc::clone(&old)));
        assert!(controls.owns(17, &old));
        controls.detach(17).unwrap();
        assert!(controls.attach(17, Rc::clone(&live)));
        assert!(!controls.owns(17, &old));
        assert!(controls.owns(17, &live));
        controls.detach(17).unwrap();
        assert_eq!((controls.registered, controls.released), (2, 2));
    }

    #[test]
    fn foreign_probe_needs_a_new_buffer_and_the_new_docks_painted_frame() {
        let mut evidence = Delivery {
            overlay_start: 8,
            overlay_frame: Some(9),
            reopened_frame: Some(1),
            reopened_green: Some(0.9),
            presented: 1,
        };
        assert!(evidence.confirmed());
        for bad in [None, Some(0.4), Some(f64::NAN), Some(1.1)] {
            evidence.reopened_green = bad;
            assert!(!evidence.confirmed());
        }
        evidence.reopened_green = Some(0.9);
        for missing_or_stale in [None, Some(7), Some(8)] {
            evidence.overlay_frame = missing_or_stale;
            assert!(!evidence.confirmed());
        }
        evidence.overlay_frame = Some(9);
        for (copied, painted) in [
            (None, 0),
            (Some(0), 0),
            (Some(2), 0),
            (Some(2), 1),
            (None, 1),
        ] {
            evidence.reopened_frame = copied;
            evidence.presented = painted;
            assert!(!evidence.confirmed());
        }
    }

    #[test]
    fn new_dedicated_pid_and_exactly_one_window_never_first_match() {
        assert_eq!(new_runner(&[4], &[0, 4]), None);
        assert_eq!(new_runner(&[4], &[4, 7, 8]), None);
        let pid = new_runner(&[4], &[4, 7]).unwrap();
        assert_eq!(matching_window(pid, [(1, 4), (3, 7)].into_iter()), Some(3));
        assert_eq!(
            matching_window(pid, [(1, 4), (3, 7), (6, 7)].into_iter()),
            None
        );
        assert_eq!(
            matching_window(pid, [(0, 7), (4, 0), (9, 4)].into_iter()),
            None
        );
        assert_eq!(matching_window(0, [(9, 0)].into_iter()), None);
    }

    #[test]
    fn two_docks_can_interleave_and_one_can_be_recreated_without_aliasing() {
        let mut registry = Registry::new();
        let a = Rc::new(Route::begin(PluginHandle::new(1, 0), 7));
        let b = Rc::new(Route::begin(PluginHandle::new(2, 0), 8));
        assert!(registry.attach(7, Rc::clone(&a)));
        assert!(registry.attach(8, Rc::clone(&b)));
        assert!(!registry.attach(7, Rc::clone(&b)));
        let old_input = (*a).clone();
        let old_frame = (*a).clone();
        for target in [7, 8, 7, 8] {
            let current = registry.lookup(target).unwrap();
            assert_eq!(current.accepts(&a), target == 7);
            assert_eq!(current.accepts(&b), target == 8);
        }
        registry.detach(7).unwrap().retire();
        assert!(registry.detach(7).is_none());
        assert!(registry.lookup(8).unwrap().accepts(&b));
        let new = Rc::new(Route::begin(a.instance, 7));
        assert!(registry.attach(7, Rc::clone(&new)));
        assert!(!new.accepts(&old_input));
        assert!(!new.accepts(&old_frame));
        assert!(!a.accepts(&old_frame));
        assert!(registry.lookup(8).unwrap().accepts(&b));
        registry.detach(7).unwrap().retire();
        registry.detach(8).unwrap().retire();
        assert_eq!((registry.registered, registry.released), (3, 3));
        assert_eq!(Rc::strong_count(&b), 1);
    }

    #[test]
    fn equal_hwnd_and_sequence_do_not_override_the_three_part_key() {
        let mut current = Route::begin(PluginHandle::new(1, 0), 7);
        current.generation = 10;
        for _kind in ["input", "frame"] {
            let mut delivered = 0;
            for slot in [1, 2] {
                for surface in [7, 8] {
                    for generation in [9, 10] {
                        let incoming = Route {
                            instance: PluginHandle::new(slot, 0),
                            surface,
                            generation,
                            ..current.clone()
                        };
                        delivered += usize::from(current.accepts(&incoming));
                    }
                }
            }
            assert_eq!(delivered, 1);
        }
        assert!(!current.accepts(&Route {
            instance: PluginHandle::new(1, 1),
            ..current.clone()
        }));
    }
}

#[cfg(any(test, all(windows, feature = "c2-poc")))]
pub(crate) struct Reuse {
    pub(crate) old_hwnd: u64,
    pub(crate) old_pid: u32,
    pub(crate) new_hwnd: u64,
    pub(crate) new_pid: u32,
    pub(crate) spawned_pid: u32,
    pub(crate) sibling_pid: u32,
}

#[cfg(any(test, all(windows, feature = "c2-poc")))]
impl Reuse {
    pub(crate) fn observed(&self) -> bool {
        self.old_hwnd != 0
            && self.old_hwnd == self.new_hwnd
            && self.old_pid != 0
            && self.new_pid != 0
            && self.new_pid == self.spawned_pid
            && self.old_pid != self.new_pid
            && self.sibling_pid != 0
            && self.new_pid != self.sibling_pid
            && self.old_pid != self.sibling_pid
    }
}

#[cfg(test)]
#[test]
fn numeric_reuse_requires_exact_number_and_a_different_spawned_owner() {
    fn observation(old: u64, new: u64, old_pid: u32, later: u32, child: u32, sib: u32) -> bool {
        Reuse {
            old_hwnd: old,
            new_hwnd: new,
            old_pid,
            new_pid: later,
            spawned_pid: child,
            sibling_pid: sib,
        }
        .observed()
    }
    assert!(observation(100, 100, 10, 20, 20, 30));
    for (old, new, a, b, c, sibling) in [
        (0, 0, 10, 20, 20, 30),
        (100, 101, 10, 20, 20, 30),
        (100, 100, 10, 10, 10, 30),
        (100, 100, 10, 20, 30, 40),
        (100, 100, 10, 0, 0, 30),
        (100, 100, 0, 20, 20, 30),
        (100, 100, 10, 20, 20, 20),
        (100, 100, 10, 20, 20, 10),
        (100, 100, 10, 20, 20, 0),
    ] {
        assert!(!observation(old, new, a, b, c, sibling));
    }
}
