use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

// --- Mock LayeredWindowOps ---

#[derive(Debug, Clone)]
struct MockWindow {
    alive: bool,
    ex_style: isize,
    /// `None` models a non-layered window OR an `UpdateLayeredWindow` window where
    /// `GetLayeredWindowAttributes` returns FALSE/Err.
    layered_attrs: Option<SavedLayeredAttributes>,
    fail_get_ex_style: bool,
    fail_set_ex_style: bool,
    fail_set_layered: bool,
}

impl MockWindow {
    fn normal(ex_style: isize) -> Self {
        Self {
            alive: true,
            ex_style,
            layered_attrs: None,
            fail_get_ex_style: false,
            fail_set_ex_style: false,
            fail_set_layered: false,
        }
    }

    fn update_layered(extra_ex_style: isize) -> Self {
        Self {
            alive: true,
            ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
            layered_attrs: None, // GetLayeredWindowAttributes fails!
            fail_get_ex_style: false,
            fail_set_ex_style: false,
            fail_set_layered: false,
        }
    }

    fn lwa_layered(extra_ex_style: isize, attrs: SavedLayeredAttributes) -> Self {
        Self {
            alive: true,
            ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
            layered_attrs: Some(attrs),
            fail_get_ex_style: false,
            fail_set_ex_style: false,
            fail_set_layered: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LayeredCall {
    GetExStyle(isize),
    SetExStyle(isize, isize),
    GetLayered(isize),
    SetLayered(isize, u32, u8, u32),
}

type BeforeSetLayeredHook = Arc<dyn Fn(isize, u8) + Send + Sync>;

#[derive(Default)]
struct MockLayeredOps {
    windows: Mutex<HashMap<isize, MockWindow>>,
    calls: Mutex<Vec<LayeredCall>>,
    on_win32_call: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    on_before_set_layered: Mutex<Option<BeforeSetLayeredHook>>,
}

impl MockLayeredOps {
    fn with_windows(entries: impl IntoIterator<Item = (isize, MockWindow)>) -> Self {
        Self {
            windows: Mutex::new(entries.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
            on_win32_call: Mutex::new(None),
            on_before_set_layered: Mutex::new(None),
        }
    }

    fn set_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.on_win32_call.lock().unwrap() = Some(hook);
    }

    fn set_before_set_layered_hook(&self, hook: Option<BeforeSetLayeredHook>) {
        *self.on_before_set_layered.lock().unwrap() = hook;
    }

    fn fire_hook(&self) {
        let hook = self.on_win32_call.lock().unwrap().clone();
        if let Some(h) = hook {
            h();
        }
    }

    fn fire_before_set_layered(&self, hwnd: isize, alpha: u8) {
        let hook = self.on_before_set_layered.lock().unwrap().clone();
        if let Some(h) = hook {
            h(hwnd, alpha);
        }
    }

    fn take_calls(&self) -> Vec<LayeredCall> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn calls(&self) -> Vec<LayeredCall> {
        self.calls.lock().unwrap().clone()
    }

    fn window(&self, hwnd: isize) -> MockWindow {
        self.windows.lock().unwrap().get(&hwnd).cloned().unwrap()
    }
}

impl LayeredWindowOps for MockLayeredOps {
    fn is_window(&self, hwnd: isize) -> bool {
        self.fire_hook();
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .is_some_and(|w| w.alive)
    }

    fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
        self.fire_hook();
        self.calls.lock().unwrap().push(LayeredCall::GetExStyle(hwnd));
        let map = self.windows.lock().unwrap();
        let w = map.get(&hwnd)?;
        if !w.alive || w.fail_get_ex_style {
            return None;
        }
        Some(w.ex_style)
    }

    fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
        self.fire_hook();
        self.calls
            .lock()
            .unwrap()
            .push(LayeredCall::SetExStyle(hwnd, ex_style));
        let mut map = self.windows.lock().unwrap();
        let Some(w) = map.get_mut(&hwnd) else {
            return false;
        };
        if !w.alive || w.fail_set_ex_style {
            return false;
        }
        w.ex_style = ex_style;
        true
    }

    fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
        self.fire_hook();
        self.calls
            .lock()
            .unwrap()
            .push(LayeredCall::GetLayered(hwnd));
        let map = self.windows.lock().unwrap();
        let w = map.get(&hwnd)?;
        if !w.alive {
            return None;
        }
        w.layered_attrs
    }

    fn set_layered_attributes(
        &self,
        hwnd: isize,
        color_key: u32,
        alpha: u8,
        flags: u32,
    ) -> bool {
        self.fire_hook();
        self.fire_before_set_layered(hwnd, alpha);
        self.calls.lock().unwrap().push(LayeredCall::SetLayered(
            hwnd, color_key, alpha, flags,
        ));
        let mut map = self.windows.lock().unwrap();
        let Some(w) = map.get_mut(&hwnd) else {
            return false;
        };
        if !w.alive || w.fail_set_layered {
            return false;
        }
        w.layered_attrs = Some(SavedLayeredAttributes {
            color_key,
            alpha,
            flags,
        });
        true
    }
}

// --- Mock MinAnimateOps ---

struct MockMinAnimateOps {
    current: Mutex<Option<i32>>,
    set_calls: Mutex<Vec<(i32, u32)>>,
    get_calls: Mutex<usize>,
    fail_set: AtomicBool,
    on_win32_call: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl MockMinAnimateOps {
    fn new(initial: Option<i32>) -> Self {
        Self {
            current: Mutex::new(initial),
            set_calls: Mutex::new(Vec::new()),
            get_calls: Mutex::new(0),
            fail_set: AtomicBool::new(false),
            on_win32_call: Mutex::new(None),
        }
    }

    fn set_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.on_win32_call.lock().unwrap() = Some(hook);
    }

    fn fire_hook(&self) {
        let hook = self.on_win32_call.lock().unwrap().clone();
        if let Some(h) = hook {
            h();
        }
    }

    fn current(&self) -> Option<i32> {
        *self.current.lock().unwrap()
    }

    fn set_calls(&self) -> Vec<(i32, u32)> {
        self.set_calls.lock().unwrap().clone()
    }

    fn get_calls(&self) -> usize {
        *self.get_calls.lock().unwrap()
    }
}

impl MinAnimateOps for MockMinAnimateOps {
    fn get_min_animate(&self) -> Option<i32> {
        self.fire_hook();
        *self.get_calls.lock().unwrap() += 1;
        *self.current.lock().unwrap()
    }

    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
        self.fire_hook();
        self.set_calls.lock().unwrap().push((value, update_flags));
        if self.fail_set.load(Ordering::Acquire) {
            return false;
        }
        *self.current.lock().unwrap() = Some(value);
        true
    }
}

// --- Layered Cloak Tests ---

#[test]
fn update_layered_window_returns_none_and_never_mutates_style_or_attributes() {
    let hwnd = 0x1001;
    let orig_style = 0x0000_0100 | WS_EX_LAYERED_BIT;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::update_layered(0x0000_0100),
    )]));

    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd);
    assert!(token.is_none(), "UpdateLayeredWindow must refuse cloaking");
    assert_eq!(ledger.active_count(), 0);
    assert!(!ledger.is_cloaked(hwnd));

    let calls = ledger.ops().calls();
    assert_eq!(
        calls,
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::GetLayered(hwnd),
        ],
        "MUST NEVER call SetLayeredWindowAttributes or SetWindowLongPtrW on UpdateLayeredWindow"
    );
    assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
}

#[test]
fn already_layered_lwa_window_cloaks_and_restores_exact_saved_attributes() {
    let hwnd = 0x1002;
    let saved = SavedLayeredAttributes {
        color_key: 0x00AA_BBCC,
        alpha: 210,
        flags: LWA_ALPHA_FLAG | LWA_COLORKEY_FLAG,
    };
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::lwa_layered(0x0000_0008, saved),
    )]));

    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd)
        .expect("LWA-managed layered window should cloak cleanly");
    assert_eq!(token.hwnd(), hwnd);
    assert_eq!(ledger.active_count(), 1);
    assert_eq!(
        ledger.ops().window(hwnd).layered_attrs,
        Some(SavedLayeredAttributes {
            color_key: saved.color_key,
            alpha: CLOAK_LAYERED_ALPHA,
            flags: LWA_ALPHA_FLAG | LWA_COLORKEY_FLAG,
        })
    );

    token.restore();
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs, Some(saved));
    assert_eq!(
        ledger.ops().calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::GetLayered(hwnd),
            LayeredCall::SetLayered(
                hwnd,
                saved.color_key,
                CLOAK_LAYERED_ALPHA,
                LWA_ALPHA_FLAG | LWA_COLORKEY_FLAG,
            ),
            LayeredCall::SetLayered(hwnd, saved.color_key, saved.alpha, saved.flags),
        ]
    );
}

#[test]
fn uipi_denial_on_set_layered_rolls_back_ex_style_and_leaves_ledger_empty() {
    let hwnd = 0x2001;
    let orig_ex_style = 0x0004_0100;
    let mut win = MockWindow::normal(orig_ex_style);
    win.fail_set_layered = true;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd);
    assert!(token.is_none());
    assert_eq!(ledger.active_count(), 0);
    assert!(!ledger.is_cloaked(hwnd));
    assert_eq!(
        ledger.ops().window(hwnd).ex_style,
        orig_ex_style,
        "GWL_EXSTYLE must be cleanly rolled back on SetLayeredWindowAttributes failure"
    );
    assert_eq!(
        ledger.ops().calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::SetExStyle(hwnd, orig_ex_style | WS_EX_LAYERED_BIT),
            LayeredCall::SetLayered(hwnd, 0, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG),
            LayeredCall::SetExStyle(hwnd, orig_ex_style),
        ]
    );
}

#[test]
fn uipi_denial_on_set_ex_style_does_not_call_set_layered_or_rollback() {
    let hwnd = 0x2002;
    let mut win = MockWindow::normal(0);
    win.fail_set_ex_style = true;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

    assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).is_none());
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(
        ledger.ops().calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
        ]
    );
}

#[test]
fn uipi_denial_on_already_layered_lwa_window_returns_none_without_mutating_ex_style() {
    let hwnd = 0x2003;
    let saved = SavedLayeredAttributes {
        color_key: 0x0010_2030,
        alpha: 200,
        flags: LWA_ALPHA_FLAG,
    };
    let mut win = MockWindow::lwa_layered(0x0000_0008, saved);
    win.fail_set_layered = true;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

    assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).is_none());
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs, Some(saved));
    assert_eq!(
        ledger.ops().calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::GetLayered(hwnd),
            LayeredCall::SetLayered(hwnd, saved.color_key, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG),
        ]
    );
}

#[test]
fn normal_window_restore_and_drop_are_idempotent_including_zero_ex_style() {
    let hwnd = 0x3001;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::normal(0),
    )]));

    // Explicit restore() path (also runs Drop afterward -> must not double-restore).
    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    assert_eq!(token.hwnd(), hwnd);
    assert_eq!(ledger.ops().window(hwnd).ex_style, WS_EX_LAYERED_BIT);
    assert_eq!(
        ledger.ops().window(hwnd).layered_attrs,
        Some(SavedLayeredAttributes {
            color_key: 0,
            alpha: 1,
            flags: LWA_ALPHA_FLAG,
        })
    );
    token.restore();

    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).ex_style, 0);
    assert_eq!(
        ledger.ops().take_calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
            LayeredCall::SetLayered(hwnd, 0, 1, LWA_ALPHA_FLAG),
            LayeredCall::SetLayered(hwnd, 0, 255, LWA_ALPHA_FLAG),
            LayeredCall::SetExStyle(hwnd, 0),
        ]
    );

    // Implicit Drop path.
    {
        let _token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        assert_eq!(ledger.active_count(), 1);
    }
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).ex_style, 0);
    assert_eq!(
        ledger.ops().calls(),
        vec![
            LayeredCall::GetExStyle(hwnd),
            LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
            LayeredCall::SetLayered(hwnd, 0, 1, LWA_ALPHA_FLAG),
            LayeredCall::SetLayered(hwnd, 0, 255, LWA_ALPHA_FLAG),
            LayeredCall::SetExStyle(hwnd, 0),
        ]
    );
}

#[test]
fn emergency_restore_all_layered_cloaks_is_idempotent_and_double_call_safe() {
    let hwnd_normal = 0x4001;
    let hwnd_lwa = 0x4002;
    let orig_normal_style = 0x0000_0100;
    let saved_lwa = SavedLayeredAttributes {
        color_key: 0x0012_3456,
        alpha: 180,
        flags: LWA_ALPHA_FLAG,
    };
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([
        (hwnd_normal, MockWindow::normal(orig_normal_style)),
        (hwnd_lwa, MockWindow::lwa_layered(0x0000_0020, saved_lwa)),
    ]));

    let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_normal).unwrap();
    let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_lwa).unwrap();
    assert_eq!(ledger.active_count(), 2);
    let _ = ledger.ops().take_calls();

    // First emergency restore restores both windows.
    ledger.emergency_restore_all();
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd_normal).ex_style, orig_normal_style);
    assert_eq!(
        ledger.ops().window(hwnd_normal).layered_attrs.unwrap().alpha,
        255
    );
    assert_eq!(ledger.ops().window(hwnd_lwa).layered_attrs, Some(saved_lwa));
    let first_emergency_calls = ledger.ops().take_calls();
    assert_eq!(first_emergency_calls.len(), 3); // normal: SetLayered + SetExStyle; lwa: SetLayered

    // Second emergency restore must be a strict no-op.
    ledger.emergency_restore_all();
    assert!(ledger.ops().calls().is_empty());

    // Subsequent explicit restore() and Drop of original tokens must also be strict no-ops.
    t1.restore();
    drop(t2);
    assert!(ledger.ops().calls().is_empty());
}

#[test]
fn overlapping_cloaks_on_same_hwnd_preserve_true_pre_cloak_state() {
    let hwnd = 0x5001;
    let orig_style = 0x0000_0100;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::normal(orig_style),
    )]));

    let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    assert_eq!(ledger.active_count(), 1);

    // Dropping first token keeps window cloaked while second token is active.
    drop(t1);
    assert!(ledger.is_cloaked(hwnd));
    assert_eq!(
        ledger.ops().window(hwnd).ex_style,
        orig_style | WS_EX_LAYERED_BIT
    );
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

    // Dropping last token restores true original opacity (255) and non-layered ex_style.
    t2.restore();
    assert!(!ledger.is_cloaked(hwnd));
    assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
}

#[test]
fn layered_cloak_rejects_null_and_dead_hwnds() {
    let hwnd_dead = 0x6001;
    let mut dead = MockWindow::normal(0);
    dead.alive = false;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd_dead, dead)]));

    assert!(try_cloak_via_layered_alpha_with_ops(&ledger, 0).is_none());
    assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_dead).is_none());
    assert!(try_cloak_via_layered_alpha_with_ops(&ledger, 0x9999).is_none());
    assert!(ledger.ops().calls().is_empty());
    assert_eq!(ledger.active_count(), 0);
}

// --- MinAnimateSuppressor Tests ---

#[test]
fn min_animate_refcount_nesting_and_zero_spif_flags() {
    let state = MinAnimateState::new(MockMinAnimateOps::new(Some(1)));

    let g1 = state.acquire_with_delay(Duration::ZERO);
    assert_eq!(state.active_count(), 1);
    assert!(state.is_suppressed());
    assert_eq!(state.ops().current(), Some(0));
    assert_eq!(state.ops().get_calls(), 1);
    assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

    let g2 = state.acquire_with_delay(Duration::ZERO);
    assert_eq!(state.active_count(), 2);
    assert_eq!(state.ops().get_calls(), 1);
    assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

    drop(g1);
    assert_eq!(state.active_count(), 1);
    assert!(state.is_suppressed());
    assert_eq!(state.ops().current(), Some(0));
    assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

    drop(g2);
    assert_eq!(state.active_count(), 0);
    assert!(!state.is_suppressed());
    assert_eq!(state.ops().current(), Some(1));
    assert_eq!(state.ops().set_calls(), vec![(0, 0), (1, 0)]);
    assert!(
        state.ops().set_calls().iter().all(|&(_, flags)| flags == 0),
        "SPI_SETANIMATION must never pass SPIF_SENDCHANGE or SPIF_UPDATEINIFILE"
    );
}

#[test]
fn min_animate_60ms_delayed_restore_is_cancelled_by_reacquire_and_worker_exits_cleanly() {
    let state = MinAnimateState::with_idle_exit_grace(
        MockMinAnimateOps::new(Some(1)),
        Duration::from_millis(60),
    );

    let g1 = state.acquire_with_delay(Duration::from_millis(60));
    assert_eq!(state.ops().current(), Some(0));
    drop(g1);

    // Inside the 60ms delay window: still suppressed with pending restore.
    std::thread::sleep(Duration::from_millis(20));
    assert!(state.is_suppressed());
    assert!(state.has_pending_restore());
    assert_eq!(state.ops().current(), Some(0));

    // Re-acquire cancels the pending restore without re-querying OS or setting again.
    let g2 = state.acquire_with_delay(Duration::from_millis(60));
    assert!(!state.has_pending_restore());
    assert_eq!(state.ops().get_calls(), 1);
    assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

    // Wait past g1's original 60ms deadline — MUST stay suppressed while g2 is held!
    std::thread::sleep(Duration::from_millis(75));
    assert!(state.is_suppressed());
    assert_eq!(state.ops().current(), Some(0));
    assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

    // Drop g2 and wait for delayed restore to fire.
    drop(g2);
    let deadline = Instant::now() + Duration::from_millis(500);
    while state.is_suppressed() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.is_suppressed());
    assert_eq!(state.ops().current(), Some(1));
    assert_eq!(state.ops().set_calls(), vec![(0, 0), (1, 0)]);

    // Worker thread must exit cleanly after idle grace.
    let exit_deadline = Instant::now() + Duration::from_millis(500);
    while state.worker_running() && Instant::now() < exit_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.worker_running());
}

#[test]
fn min_animate_emergency_restore_is_idempotent_and_cancels_pending_timer() {
    // Case A: Emergency restore while guard is held.
    let state_a = MinAnimateState::new(MockMinAnimateOps::new(Some(1)));
    let g = state_a.acquire_with_delay(Duration::from_millis(60));
    assert_eq!(state_a.ops().current(), Some(0));

    state_a.emergency_restore();
    assert!(!state_a.is_suppressed());
    assert_eq!(state_a.ops().current(), Some(1));
    assert_eq!(state_a.ops().set_calls(), vec![(0, 0), (1, 0)]);

    // Second emergency restore & subsequent guard drop must both be no-ops.
    state_a.emergency_restore();
    drop(g);
    assert_eq!(state_a.ops().set_calls(), vec![(0, 0), (1, 0)]);

    // Case B: Emergency restore while delayed restore is pending.
    let state_b = MinAnimateState::with_idle_exit_grace(
        MockMinAnimateOps::new(Some(1)),
        Duration::from_millis(40),
    );
    let g = state_b.acquire_with_delay(Duration::from_millis(80));
    drop(g);
    assert!(state_b.has_pending_restore());

    state_b.emergency_restore();
    assert!(!state_b.has_pending_restore());
    assert!(!state_b.is_suppressed());
    assert_eq!(state_b.ops().current(), Some(1));
    assert_eq!(state_b.ops().set_calls(), vec![(0, 0), (1, 0)]);

    // Wait past the original 80ms timer deadline: cancelled timer must NOT call set_min_animate again.
    std::thread::sleep(Duration::from_millis(110));
    assert_eq!(state_b.ops().set_calls(), vec![(0, 0), (1, 0)]);
}

#[test]
fn min_animate_noop_when_os_already_disabled() {
    let state = MinAnimateState::new(MockMinAnimateOps::new(Some(0)));
    let g = state.acquire_with_delay(Duration::from_millis(60));
    assert!(!state.is_suppressed());
    assert!(state.ops().set_calls().is_empty());
    drop(g);
    assert!(!state.has_pending_restore());
    assert!(!state.worker_running());
    assert!(state.ops().set_calls().is_empty());
    state.emergency_restore();
    assert!(state.ops().set_calls().is_empty());
}

#[test]
fn no_mutex_is_held_during_any_win32_ops_callback() {
    // Re-acquiring internal ledger / state mutexes FROM INSIDE mock Win32 callbacks would
    // immediately deadlock if any Win32 API were ever called while holding a lock.
    let hwnd = 0x7001;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::normal(0x0000_0100),
    )]));
    let ledger_probe = Arc::clone(&ledger);
    ledger.ops().set_hook(Arc::new(move || {
        let _ = ledger_probe.active_count();
        let _ = ledger_probe.is_cloaked(hwnd);
    }));

    let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    t1.restore();
    let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    ledger.emergency_restore_all();
    drop(t2);

    let min_state = MinAnimateState::with_idle_exit_grace(
        MockMinAnimateOps::new(Some(1)),
        Duration::from_millis(40),
    );
    let min_probe = Arc::clone(&min_state);
    min_state.ops().set_hook(Arc::new(move || {
        let _ = min_probe.active_count();
        let _ = min_probe.is_suppressed();
        let _ = min_probe.generation();
    }));

    let g1 = min_state.acquire_with_delay(Duration::ZERO);
    drop(g1);
    let g2 = min_state.acquire_with_delay(Duration::from_millis(20));
    drop(g2);
    let deadline = Instant::now() + Duration::from_millis(400);
    while min_state.is_suppressed() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!min_state.is_suppressed());
    let g3 = min_state.acquire_with_delay(Duration::from_millis(60));
    min_state.emergency_restore();
    drop(g3);
}

#[test]
fn min_animate_suppress_with_is_zero_side_effect_when_os_already_zero_and_restores_when_one() {
    // Case 1: OS orig_min_animate == 0 -> 100% No-op (0 SPI_SETANIMATION on entry or Drop).
    let ops_zero = Arc::new(MockMinAnimateOps::new(Some(0)));
    {
        let guard = MinAnimateSuppressor::suppress_with(Arc::clone(&ops_zero));
        assert!(!guard.is_suppressed());
        assert_eq!(ops_zero.get_calls(), 1);
        assert!(ops_zero.set_calls().is_empty());
        assert_eq!(ops_zero.current(), Some(0));
    }
    assert!(
        ops_zero.set_calls().is_empty(),
        "Drop must NEVER mutate iMinAnimate back to 1 when OS original value was 0"
    );
    assert_eq!(ops_zero.current(), Some(0));

    // Case 2: OS orig_min_animate == 1 (e.g. Shell animations off while OS animations on) ->
    // silently suppresses to 0 (flags = 0) and restores 1 (flags = 0) on Drop.
    let ops_one = Arc::new(MockMinAnimateOps::new(Some(1)));
    {
        let guard = MinAnimateSuppressor::suppress_with(Arc::clone(&ops_one));
        assert!(guard.is_suppressed());
        assert_eq!(ops_one.current(), Some(0));
        assert_eq!(ops_one.set_calls(), vec![(0, 0)]);
    }
    assert_eq!(ops_one.current(), Some(1));
    assert_eq!(ops_one.set_calls(), vec![(0, 0), (1, 0)]);
}

#[test]
fn in_flight_restore_blocks_concurrent_recloak_until_orig_style_is_restored() {
    let hwnd = 0x8001;
    let orig_style = 0x0000_0100;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::normal(orig_style),
    )]));

    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    let _ = ledger.ops().take_calls();

    // Pause Thread 1 right BEFORE `set_layered_attributes(255)` inside `release_token`'s
    // unlocked restore window while `WS_EX_LAYERED` + `alpha = 1` are still active on `hwnd`.
    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_hook = Arc::clone(&entered);
    let release_hook = Arc::clone(&release);
    let pause_once = Arc::new(AtomicBool::new(true));
    ledger
        .ops()
        .set_before_set_layered_hook(Some(Arc::new(move |h, alpha| {
            if h == hwnd && alpha == 255 && pause_once.swap(false, Ordering::AcqRel) {
                {
                    let mut flag = entered_hook.0.lock().unwrap();
                    *flag = true;
                }
                entered_hook.1.notify_all();
                let mut go = release_hook.0.lock().unwrap();
                while !*go {
                    go = release_hook.1.wait(go).unwrap();
                }
            }
        })));

    let h1 = std::thread::spawn(move || {
        token.restore();
    });

    // Wait until Thread 1 is inside the unlocked restore window.
    {
        let mut flag = entered.0.lock().unwrap();
        while !*flag {
            flag = entered.1.wait(flag).unwrap();
        }
    }
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(
        ledger.ops().window(hwnd).ex_style,
        orig_style | WS_EX_LAYERED_BIT
    );
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

    // Concurrent `try_cloak(hwnd)` MUST block on `in_flight_hwnds` until restore completes
    // instead of observing stale `WS_EX_LAYERED / alpha = 1`.
    let ledger_recloak = Arc::clone(&ledger);
    let h2 = std::thread::spawn(move || {
        try_cloak_via_layered_alpha_with_ops(&ledger_recloak, hwnd)
    });

    std::thread::sleep(Duration::from_millis(25));
    assert!(
        ledger
            .ops()
            .calls()
            .iter()
            .all(|c| !matches!(c, LayeredCall::GetExStyle(_))),
        "concurrent try_cloak must wait on in_flight_hwnds before probing GWL_EXSTYLE"
    );

    // Unblock Thread 1's restore; Thread 2 must then observe the clean restored non-layered window.
    {
        let mut go = release.0.lock().unwrap();
        *go = true;
    }
    release.1.notify_all();

    h1.join().unwrap();
    let token2 = h2.join().unwrap().expect("re-cloak after restore must succeed");
    let rec = ledger
        .active_record(hwnd)
        .expect("re-cloaked hwnd must be registered");
    assert_eq!(rec.orig_ex_style, orig_style);
    assert_eq!(
        rec.original_layered, None,
        "re-cloak must NOT capture stale WS_EX_LAYERED / alpha=1 as original state"
    );

    ledger.ops().set_before_set_layered_hook(None);
    token2.restore();
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
}

#[test]
fn emergency_restore_during_in_flight_restore_synchronously_restores_window() {
    let hwnd = 0x8002;
    let orig_style = 0x0000_0100;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockWindow::normal(orig_style),
    )]));

    let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
    let _ = ledger.ops().take_calls();

    // Pause Thread 1 inside `release_token`'s unlocked restore window BEFORE `bAlpha=255` and
    // `orig_ex_style` are written.
    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_hook = Arc::clone(&entered);
    let release_hook = Arc::clone(&release);
    let pause_once = Arc::new(AtomicBool::new(true));
    ledger
        .ops()
        .set_before_set_layered_hook(Some(Arc::new(move |h, alpha| {
            if h == hwnd && alpha == 255 && pause_once.swap(false, Ordering::AcqRel) {
                {
                    let mut flag = entered_hook.0.lock().unwrap();
                    *flag = true;
                }
                entered_hook.1.notify_all();
                let mut go = release_hook.0.lock().unwrap();
                while !*go {
                    go = release_hook.1.wait(go).unwrap();
                }
            }
        })));

    let h1 = std::thread::spawn(move || {
        token.restore();
    });

    {
        let mut flag = entered.0.lock().unwrap();
        while !*flag {
            flag = entered.1.wait(flag).unwrap();
        }
    }
    // `by_hwnd` is already empty, yet the window is still cloaked at alpha=1 / WS_EX_LAYERED!
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(
        ledger.ops().window(hwnd).ex_style,
        orig_style | WS_EX_LAYERED_BIT
    );
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

    // Emergency recovery MUST drain `restoring_records` and synchronously restore BEFORE returning,
    // without deadlocking on Thread 1.
    ledger.emergency_restore_all();
    assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);

    // Second emergency_restore_all call while Thread 1 is still paused must be a strict no-op.
    let _ = ledger.ops().take_calls();
    ledger.emergency_restore_all();
    assert!(ledger.ops().calls().is_empty());

    // Release Thread 1 and verify clean final state.
    {
        let mut go = release.0.lock().unwrap();
        *go = true;
    }
    release.1.notify_all();
    h1.join().unwrap();

    ledger.ops().set_before_set_layered_hook(None);
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
    assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
}

#[test]
fn min_animate_is_suppressed_remains_true_while_restore_is_in_flight() {
    let state = MinAnimateState::with_idle_exit_grace(
        MockMinAnimateOps::new(Some(1)),
        Duration::from_millis(40),
    );
    let saw_suppressed_during_restore = Arc::new(AtomicBool::new(false));
    let probe_state = Arc::clone(&state);
    let probe_flag = Arc::clone(&saw_suppressed_during_restore);
    state.ops().set_hook(Arc::new(move || {
        // Once `set_min_animate(0, 0)` has run, during the subsequent `set_min_animate(1, 0)`
        // callback `current()` is still `Some(0)` and `is_suppressed()` MUST still be `true`.
        if probe_state.ops().current() == Some(0) && probe_state.active_count() == 0 {
            assert!(
                probe_state.is_suppressed(),
                "is_suppressed() must stay true while SPI_SETANIMATION(orig) is in flight"
            );
            probe_flag.store(true, Ordering::Release);
        }
    }));

    let g = state.acquire_with_delay(Duration::from_millis(20));
    assert_eq!(state.ops().current(), Some(0));
    drop(g);

    let deadline = Instant::now() + Duration::from_millis(500);
    while state.is_suppressed() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!state.is_suppressed());
    assert_eq!(
        state.ops().current(),
        Some(1),
        "once is_suppressed() turns false, OS iMinAnimate must already be restored"
    );
    assert!(saw_suppressed_during_restore.load(Ordering::Acquire));
}
