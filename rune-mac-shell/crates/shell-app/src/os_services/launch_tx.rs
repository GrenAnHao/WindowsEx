//! First-class launch transaction state machine (`LaunchTransactionManager`).
//!
//! Coordinates click-to-window-appearance foreground promotion across Dock, Apps Launcher,
//! Spotlight, UWP/MSIX `ActivateApplication`, and single-instance IPC wake flows while
//! preventing slow-launching apps from stealing focus if the user deliberately switches
//! to another window in the meantime.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use shell_win32::{
    extract_msix_package_family_name, normalize_helper_exe_path, normalize_path_key,
};

use crate::os_services::app_activator::{AppTargetSpec, target_lookup_keys};
use crate::os_services::app_discovery::strip_aumid_prefix;

/// Default time-to-live for an active launch transaction before automatic expiry.
pub const DEFAULT_LAUNCH_TX_TTL: Duration = Duration::from_secs(8);

/// Grace period after the first window of a launched app appears during which a second
/// top-level window of the same process (splash screen -> main window handoff) also
/// receives foreground promotion before the transaction completes.
pub const SPLASH_GRACE_WINDOW: Duration = Duration::from_millis(1200);

/// Maximum number of concurrent active launch transactions retained (oldest evicted).
const MAX_ACTIVE_LAUNCH_TXS: usize = 16;

/// Promotion directive returned by [`LaunchTransactionManager::on_window_shown`] when a
/// newly visible top-level window matches an active launch transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchPromotionDecision {
    pub tx_id: u64,
    pub hwnd: isize,
    pub pid: Option<u32>,
    /// `true` when `current_fg_hwnd != hwnd` and Win32 foreground promotion should run.
    pub needs_foreground_promotion: bool,
    /// `true` when this is the secondary main-window promotion during the splash grace window.
    pub is_splash_followup: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxPhase {
    Waiting {
        expires_at: Instant,
    },
    SplashGrace {
        matched_pid: u32,
        grace_until: Instant,
    },
}

#[derive(Debug, Clone)]
struct LaunchTransaction {
    tx_id: u64,
    target_keys: Vec<String>,
    existing_hwnds: HashSet<isize>,
    promoted_hwnds: HashSet<isize>,
    spawned_pids: HashSet<u32>,
    origin_fg_hwnd: isize,
    phase: TxPhase,
}

impl LaunchTransaction {
    fn is_expired(&self, now: Instant) -> bool {
        match self.phase {
            TxPhase::Waiting { expires_at } => now >= expires_at,
            TxPhase::SplashGrace { grace_until, .. } => now >= grace_until,
        }
    }

    fn matches_pid(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        if self.spawned_pids.contains(&pid) {
            return true;
        }
        matches!(self.phase, TxPhase::SplashGrace { matched_pid, .. } if matched_pid == pid)
    }

    fn matches_any_key(&self, candidate_keys: &[String]) -> bool {
        if candidate_keys.is_empty() || self.target_keys.is_empty() {
            return false;
        }
        candidate_keys
            .iter()
            .any(|ck| self.target_keys.iter().any(|tk| tk == ck))
    }

    fn owns_foreground_candidate(&self, hwnd: isize, pid: u32) -> bool {
        (hwnd != 0 && self.promoted_hwnds.contains(&hwnd)) || self.matches_pid(pid)
    }
}

#[derive(Debug, Default)]
struct LaunchTxInner {
    next_id: u64,
    txs: VecDeque<LaunchTransaction>,
}

impl LaunchTxInner {
    fn prune_expired(&mut self, now: Instant) {
        self.txs.retain(|tx| !tx.is_expired(now));
    }
}

/// Thread-safe state machine tracking in-flight application launches and deciding when newly
/// shown top-level windows should be promoted to the foreground.
#[derive(Debug)]
pub struct LaunchTransactionManager {
    inner: Mutex<LaunchTxInner>,
    splash_grace: Duration,
}

impl Default for LaunchTransactionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LaunchTransactionManager {
    /// Creates a new [`LaunchTransactionManager`] using [`SPLASH_GRACE_WINDOW`].
    pub fn new() -> Self {
        Self::with_splash_grace(SPLASH_GRACE_WINDOW)
    }

    /// Creates a manager with a custom splash-to-main-window grace duration (useful for tests).
    pub fn with_splash_grace(splash_grace: Duration) -> Self {
        Self {
            inner: Mutex::new(LaunchTxInner::default()),
            splash_grace,
        }
    }

    /// Registers a new launch transaction and returns its monotonic `tx_id`.
    pub fn begin(
        &self,
        target_keys: Vec<String>,
        existing_hwnds: HashSet<isize>,
        origin_fg_hwnd: isize,
        ttl: Duration,
    ) -> u64 {
        self.begin_at(target_keys, existing_hwnds, origin_fg_hwnd, ttl, Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::begin`].
    pub fn begin_at(
        &self,
        target_keys: Vec<String>,
        existing_hwnds: HashSet<isize>,
        origin_fg_hwnd: isize,
        ttl: Duration,
        now: Instant,
    ) -> u64 {
        let norm_keys = normalize_target_keys(target_keys);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.prune_expired(now);
        while guard.txs.len() >= MAX_ACTIVE_LAUNCH_TXS {
            guard.txs.pop_front();
        }
        guard.next_id = guard.next_id.wrapping_add(1).max(1);
        let tx_id = guard.next_id;
        let effective_ttl = if ttl.is_zero() {
            DEFAULT_LAUNCH_TX_TTL
        } else {
            ttl
        };
        guard.txs.push_back(LaunchTransaction {
            tx_id,
            target_keys: norm_keys,
            existing_hwnds,
            promoted_hwnds: HashSet::new(),
            spawned_pids: HashSet::new(),
            origin_fg_hwnd,
            phase: TxPhase::Waiting {
                expires_at: now + effective_ttl,
            },
        });
        tx_id
    }

    /// Attaches a spawned process ID (`ShellExecuteExW` child PID or UWP `ActivateApplication` PID)
    /// to an active launch transaction.
    pub fn attach_pid(&self, tx_id: u64, pid: u32) -> bool {
        self.attach_pid_at(tx_id, pid, Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::attach_pid`].
    pub fn attach_pid_at(&self, tx_id: u64, pid: u32, now: Instant) -> bool {
        if tx_id == 0 || pid == 0 {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.prune_expired(now);
        if let Some(tx) = guard.txs.iter_mut().find(|t| t.tx_id == tx_id) {
            tx.spawned_pids.insert(pid);
            true
        } else {
            false
        }
    }

    /// Enriches an active transaction with additional normalized target keys (e.g. after resolving
    /// `.lnk` shortcut target metadata on the background launch worker).
    pub fn merge_target_keys(&self, tx_id: u64, extra_keys: Vec<String>) {
        if tx_id == 0 || extra_keys.is_empty() {
            return;
        }
        let normalized = normalize_target_keys(extra_keys);
        if normalized.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = guard.txs.iter_mut().find(|t| t.tx_id == tx_id) {
            for k in normalized {
                if !tx.target_keys.contains(&k) {
                    tx.target_keys.push(k);
                }
            }
        }
    }

    /// Explicitly cancels an active transaction by `tx_id`.
    pub fn cancel(&self, tx_id: u64) -> bool {
        if tx_id == 0 {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.txs.len();
        guard.txs.retain(|t| t.tx_id != tx_id);
        guard.txs.len() < before
    }

    /// Removes a destroyed `hwnd` from tracked `existing_hwnds` snapshots so Windows HWND reuse
    /// cannot falsely suppress a future launch.
    pub fn on_window_destroyed(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for tx in &mut guard.txs {
            tx.existing_hwnds.remove(&hwnd);
        }
    }

    /// Handles an external (non-shell) foreground change.
    ///
    /// If `(new_fg_hwnd, new_fg_pid)` does NOT belong to any active launch transaction, cancels
    /// every active transaction whose `origin_fg_hwnd != new_fg_hwnd` so a slow-starting app will
    /// never steal focus after the user deliberately switched to another window.
    pub fn on_user_foreground_change(&self, new_fg_hwnd: isize, new_fg_pid: u32) -> usize {
        self.on_user_foreground_change_at(new_fg_hwnd, new_fg_pid, Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::on_user_foreground_change`].
    pub fn on_user_foreground_change_at(
        &self,
        new_fg_hwnd: isize,
        new_fg_pid: u32,
        now: Instant,
    ) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.prune_expired(now);
        if new_fg_hwnd == 0 || guard.txs.is_empty() {
            return 0;
        }
        let belongs_to_active_tx = guard
            .txs
            .iter()
            .any(|tx| tx.owns_foreground_candidate(new_fg_hwnd, new_fg_pid));
        if belongs_to_active_tx {
            return 0;
        }
        let before = guard.txs.len();
        guard.txs.retain(|tx| tx.origin_fg_hwnd == new_fg_hwnd);
        before.saturating_sub(guard.txs.len())
    }

    /// Evaluates a newly shown eligible top-level window against active launch transactions.
    ///
    /// Returns `Some(LaunchPromotionDecision)` when `hwnd` is not in `existing_hwnds`, has not
    /// already been promoted by this transaction, and matches either `spawned_pids` or
    /// `target_keys`. Callers execute Win32 foreground promotion strictly outside this lock when
    /// `decision.needs_foreground_promotion` is `true`.
    pub fn on_window_shown(
        &self,
        hwnd: isize,
        pid: u32,
        exe_key: Option<&str>,
        aumid_key: Option<&str>,
        current_fg_hwnd: isize,
    ) -> Option<LaunchPromotionDecision> {
        self.on_window_shown_at(hwnd, pid, exe_key, aumid_key, current_fg_hwnd, Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::on_window_shown`].
    pub fn on_window_shown_at(
        &self,
        hwnd: isize,
        pid: u32,
        exe_key: Option<&str>,
        aumid_key: Option<&str>,
        current_fg_hwnd: isize,
        now: Instant,
    ) -> Option<LaunchPromotionDecision> {
        if hwnd == 0 {
            return None;
        }
        let candidate_keys = build_window_candidate_keys(exe_key, aumid_key);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.prune_expired(now);
        if guard.txs.is_empty() {
            return None;
        }

        // Priority 1: Direct PID match (newest active tx first).
        let pid_match_idx = if pid != 0 {
            guard.txs.iter().rposition(|tx| {
                !tx.existing_hwnds.contains(&hwnd)
                    && !tx.promoted_hwnds.contains(&hwnd)
                    && tx.matches_pid(pid)
            })
        } else {
            None
        };

        // Priority 2: Canonical key / AUMID / PFN / exe-path match (newest active tx first).
        // SplashGrace transactions only accept key fallback if no PID was captured initially.
        let key_match_idx = if pid_match_idx.is_none() && !candidate_keys.is_empty() {
            guard.txs.iter().rposition(|tx| {
                if tx.existing_hwnds.contains(&hwnd) || tx.promoted_hwnds.contains(&hwnd) {
                    return false;
                }
                let allow_key_match = match tx.phase {
                    TxPhase::Waiting { .. } => true,
                    TxPhase::SplashGrace { matched_pid, .. } => matched_pid == 0,
                };
                allow_key_match && tx.matches_any_key(&candidate_keys)
            })
        } else {
            None
        };

        let idx = pid_match_idx.or(key_match_idx)?;
        let decision = {
            let tx = &mut guard.txs[idx];
            tx.promoted_hwnds.insert(hwnd);
            if pid != 0 {
                tx.spawned_pids.insert(pid);
            }
            let (is_splash_followup, remove_now) = match tx.phase {
                TxPhase::Waiting { .. } => {
                    if self.splash_grace.is_zero() {
                        (false, true)
                    } else {
                        tx.phase = TxPhase::SplashGrace {
                            matched_pid: pid,
                            grace_until: now + self.splash_grace,
                        };
                        (false, false)
                    }
                }
                TxPhase::SplashGrace { .. } => (true, true),
            };
            let decision = LaunchPromotionDecision {
                tx_id: tx.tx_id,
                hwnd,
                pid: (pid != 0).then_some(pid),
                needs_foreground_promotion: current_fg_hwnd != hwnd,
                is_splash_followup,
            };
            (decision, remove_now)
        };

        if decision.1 {
            guard.txs.remove(idx);
        }
        Some(decision.0)
    }

    /// Returns the number of currently live (non-expired) transactions at `now`.
    #[cfg(test)]
    pub fn active_count_at(&self, now: Instant) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.prune_expired(now);
        guard.txs.len()
    }
}

/// Builds normalized launch transaction match keys for `target`, combining [`target_lookup_keys`]
/// with optional Squirrel `--processStart` leaf aliases so wrapper launches (`Update.exe`) match
/// the real child executable when it creates its main window.
pub fn build_launch_tx_keys(target: &AppTargetSpec) -> Vec<String> {
    let mut keys = target_lookup_keys(target);
    if let Some(ref sq) = target.squirrel_process_start
        && let Some(leaf) = sq.trim().rsplit(['\\', '/']).next()
    {
        let clean = leaf.trim().to_ascii_lowercase();
        if !clean.is_empty() {
            keys.push(format!("leaf:{clean}"));
        }
    }
    normalize_target_keys(keys)
}

fn normalize_target_keys(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let trimmed = item.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        if !out.contains(&trimmed) {
            out.push(trimmed.clone());
        }
        if let Some(stripped) = strip_aumid_prefix(&trimmed) {
            let clean = stripped.to_ascii_lowercase();
            if !clean.is_empty() && !out.contains(&clean) {
                out.push(clean);
            }
        }
        if let Some(pfn) = extract_msix_package_family_name(&trimmed) {
            let pfn_key = format!("pfn:{pfn}");
            if !out.contains(&pfn_key) {
                out.push(pfn_key);
            }
        }
    }
    out
}

fn build_window_candidate_keys(exe_key: Option<&str>, aumid_key: Option<&str>) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push_unique = |k: String| {
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    };

    if let Some(raw_exe) = exe_key {
        let trimmed = raw_exe.trim();
        if !trimmed.is_empty() {
            let norm = normalize_path_key(Path::new(trimmed));
            push_unique(norm.clone());
            if let Some(pfn) = extract_msix_package_family_name(&norm) {
                push_unique(format!("pfn:{pfn}"));
            }
            if let Some(parent) = normalize_helper_exe_path(Path::new(&norm)) {
                push_unique(normalize_path_key(&parent));
            }
            if let Some(leaf) = Path::new(&norm).file_name().and_then(|n| n.to_str()) {
                let leaf_l = leaf.trim().to_ascii_lowercase();
                if !leaf_l.is_empty() {
                    push_unique(format!("leaf:{leaf_l}"));
                }
            }
        }
    }

    if let Some(raw_aumid) = aumid_key {
        let trimmed = raw_aumid.trim();
        if !trimmed.is_empty() {
            let clean = strip_aumid_prefix(trimmed)
                .unwrap_or(trimmed)
                .to_ascii_lowercase();
            push_unique(clean.clone());
            if let Some(pfn) = extract_msix_package_family_name(&clean) {
                push_unique(format!("pfn:{pfn}"));
            }
        }
    }

    keys
}

#[cfg(test)]
mod tests;
