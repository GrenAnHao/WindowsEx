//! Incremental top-level window registry (`WindowRegistry`) and lightweight real-time
//! `WindowLifecycleEvent` notifications for `WindowTracker`.

use std::collections::HashMap;
use std::sync::Arc;

use super::enumerate::RunningWindowInfo;

/// Lightweight real-time window lifecycle event emitted immediately by [`super::WindowTracker`]
/// on incremental registry mutations (without waiting for timers or full `EnumWindows` scans).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowLifecycleEvent {
    /// A taskbar-eligible top-level window became visible, created, or uncloaked.
    Shown {
        hwnd: isize,
        pid: u32,
        exe_key: Option<String>,
        aumid_key: Option<String>,
    },
    /// A previously tracked top-level window was destroyed, hidden, or cloaked.
    Destroyed {
        hwnd: isize,
        pid: u32,
    },
    /// The active foreground top-level window changed to an external window.
    ForegroundChanged {
        hwnd: isize,
        pid: u32,
    },
}

/// Callback invoked immediately on the `WindowTracker` thread when a [`WindowLifecycleEvent`]
/// occurs.
pub type WindowLifecycleCallback = Arc<dyn Fn(&WindowLifecycleEvent) + Send + Sync>;

/// Complete tracked window record maintained inside [`WindowRegistry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedWindowRecord {
    pub info: RunningWindowInfo,
    pub pid: u32,
    pub exe_key: Option<String>,
    pub aumid_key: Option<String>,
}

impl TrackedWindowRecord {
    /// Builds a [`WindowLifecycleEvent::Shown`] payload from this tracked record.
    #[inline]
    pub fn to_shown_event(&self) -> WindowLifecycleEvent {
        WindowLifecycleEvent::Shown {
            hwnd: self.info.hwnd,
            pid: self.pid,
            exe_key: self.exe_key.clone(),
            aumid_key: self.aumid_key.clone(),
        }
    }

    /// Builds a [`WindowLifecycleEvent::Destroyed`] payload from this tracked record.
    #[inline]
    pub fn to_destroyed_event(&self) -> WindowLifecycleEvent {
        WindowLifecycleEvent::Destroyed {
            hwnd: self.info.hwnd,
            pid: self.pid,
        }
    }

    /// Returns `true` when the resolved process or application identity differs from `other`
    /// (for example, when a UWP `ApplicationFrameWindow` transitions from `ApplicationFrameHost`
    /// to its hosted `CoreWindow` PID/EXE/AUMID).
    #[inline]
    pub fn identity_differs(&self, other: &Self) -> bool {
        self.pid != other.pid
            || self.exe_key != other.exe_key
            || self.aumid_key != other.aumid_key
    }
}

/// Result of upserting a single [`TrackedWindowRecord`] into [`WindowRegistry`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowUpsertOutcome {
    /// `true` if `hwnd` was newly inserted into the registry.
    pub was_new: bool,
    /// `true` if the stored record changed (new insertion or field update).
    pub changed: bool,
    /// `true` if an existing `hwnd` changed its resolved `(pid, exe_key, aumid_key)` identity
    /// (e.g. UWP `ApplicationFrameHost` -> hosted `CoreWindow` resolution).
    pub identity_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OrderedWindowRecord {
    order_seq: u64,
    record: TrackedWindowRecord,
}

/// Incremental `HashMap<isize, TrackedWindowRecord>` registry eliminating full `EnumWindows`
/// rescans on window close, hide, show, title change, and minimize transitions.
///
/// Preserves deterministic discovery order (`order_seq`) when exporting [`RunningWindowInfo`]
/// slices so `DockSnapshot` diffs never churn due to hash-map iteration order.
#[derive(Debug, Default)]
pub struct WindowRegistry {
    next_order_seq: u64,
    records: HashMap<isize, OrderedWindowRecord>,
}

impl WindowRegistry {
    /// Creates an empty [`WindowRegistry`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of currently tracked top-level windows.
    #[inline]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when no windows are currently tracked.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Returns `true` if `hwnd` is currently tracked in the registry.
    #[inline]
    pub fn contains(&self, hwnd: isize) -> bool {
        hwnd != 0 && self.records.contains_key(&hwnd)
    }

    /// Returns the tracked record for `hwnd`, if present.
    #[inline]
    pub fn get(&self, hwnd: isize) -> Option<&TrackedWindowRecord> {
        self.records.get(&hwnd).map(|o| &o.record)
    }

    /// Replaces the entire registry from a baseline full enumeration, preserving existing
    /// `order_seq` for windows that remained open.
    ///
    /// Returns `(added, removed)` records for incremental lifecycle reporting.
    pub fn replace_all(
        &mut self,
        fresh: Vec<TrackedWindowRecord>,
    ) -> (Vec<TrackedWindowRecord>, Vec<TrackedWindowRecord>) {
        let mut next_map: HashMap<isize, OrderedWindowRecord> = HashMap::with_capacity(fresh.len());
        let mut added = Vec::new();

        for rec in fresh {
            let hwnd = rec.info.hwnd;
            if hwnd == 0 {
                continue;
            }
            if let Some(prev) = self.records.remove(&hwnd) {
                next_map.insert(
                    hwnd,
                    OrderedWindowRecord {
                        order_seq: prev.order_seq,
                        record: rec,
                    },
                );
            } else {
                self.next_order_seq = self.next_order_seq.saturating_add(1);
                added.push(rec.clone());
                next_map.insert(
                    hwnd,
                    OrderedWindowRecord {
                        order_seq: self.next_order_seq,
                        record: rec,
                    },
                );
            }
        }

        let mut removed_ordered: Vec<OrderedWindowRecord> =
            self.records.drain().map(|(_, v)| v).collect();
        removed_ordered.sort_unstable_by_key(|o| o.order_seq);
        let removed: Vec<TrackedWindowRecord> =
            removed_ordered.into_iter().map(|o| o.record).collect();

        self.records = next_map;
        (added, removed)
    }

    /// Inserts or updates a single tracked window in O(1), reporting whether it was newly
    /// inserted, whether any field changed, and whether its resolved `(pid, exe_key, aumid_key)`
    /// identity changed.
    pub fn upsert_with_identity(&mut self, record: TrackedWindowRecord) -> WindowUpsertOutcome {
        let hwnd = record.info.hwnd;
        if hwnd == 0 {
            return WindowUpsertOutcome::default();
        }
        if let Some(existing) = self.records.get_mut(&hwnd) {
            if existing.record == record {
                return WindowUpsertOutcome::default();
            }
            let identity_changed = existing.record.identity_differs(&record);
            existing.record = record;
            WindowUpsertOutcome {
                was_new: false,
                changed: true,
                identity_changed,
            }
        } else {
            self.next_order_seq = self.next_order_seq.saturating_add(1);
            self.records.insert(
                hwnd,
                OrderedWindowRecord {
                    order_seq: self.next_order_seq,
                    record,
                },
            );
            WindowUpsertOutcome {
                was_new: true,
                changed: true,
                identity_changed: false,
            }
        }
    }

    /// Inserts or updates a single tracked window in O(1).
    ///
    /// Returns `(was_new, changed)` where `was_new` is `true` iff `hwnd` was not previously
    /// tracked, and `changed` is `true` iff the registry state changed.
    pub fn upsert(&mut self, record: TrackedWindowRecord) -> (bool, bool) {
        let outcome = self.upsert_with_identity(record);
        (outcome.was_new, outcome.changed)
    }

    /// Removes `hwnd` in O(1), returning the removed [`TrackedWindowRecord`] if present.
    #[inline]
    pub fn remove(&mut self, hwnd: isize) -> Option<TrackedWindowRecord> {
        if hwnd == 0 {
            return None;
        }
        self.records.remove(&hwnd).map(|o| o.record)
    }

    /// Updates only the window title of an already-tracked `hwnd` in O(1) without touching DWM,
    /// `SHGetPropertyStoreForWindow`, or process EXE queries.
    ///
    /// Returns `true` if the stored title actually changed.
    pub fn update_title(&mut self, hwnd: isize, new_title: String) -> bool {
        let Some(existing) = self.records.get_mut(&hwnd) else {
            return false;
        };
        if existing.record.info.title == new_title {
            return false;
        }
        existing.record.info.title = new_title;
        if existing.record.info.exe_path.is_none() && !existing.record.info.title.is_empty() {
            existing.record.info.app_name = existing.record.info.title.clone();
        }
        true
    }

    /// Updates only the minimized (`IsIconic`) state of an already-tracked `hwnd` in O(1).
    ///
    /// Returns `true` if the stored minimized state actually changed.
    pub fn update_minimized(&mut self, hwnd: isize, is_minimized: bool) -> bool {
        let Some(existing) = self.records.get_mut(&hwnd) else {
            return false;
        };
        if existing.record.info.is_minimized == is_minimized {
            return false;
        }
        existing.record.info.is_minimized = is_minimized;
        true
    }

    /// Returns all currently tracked HWNDs in deterministic discovery order.
    pub fn hwnds(&self) -> Vec<isize> {
        let mut pairs: Vec<(u64, isize)> = self
            .records
            .iter()
            .map(|(&hwnd, o)| (o.order_seq, hwnd))
            .collect();
        pairs.sort_unstable_by_key(|&(seq, _)| seq);
        pairs.into_iter().map(|(_, hwnd)| hwnd).collect()
    }

    /// Builds a deterministically ordered [`Vec<RunningWindowInfo>`] snapshot from in-memory
    /// registry records (zero Win32 syscalls).
    pub fn running_windows(&self) -> Vec<RunningWindowInfo> {
        let mut ordered: Vec<(u64, &RunningWindowInfo)> = self
            .records
            .values()
            .map(|o| (o.order_seq, &o.record.info))
            .collect();
        ordered.sort_unstable_by_key(|&(seq, _)| seq);
        ordered.into_iter().map(|(_, info)| info.clone()).collect()
    }
}
