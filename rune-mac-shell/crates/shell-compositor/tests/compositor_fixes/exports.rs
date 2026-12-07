//! Exported constants and coalesced state-updated helper.

use super::common::*;

#[test]
fn exported_constants_and_coalesced_state_updated_helper() {
    assert_eq!(WM_APP_STATE_UPDATED, 0x8000 + 0x51);
    assert_eq!(DOCK_ANIM_TIMER_ID, 0x4441_4E4D);
    assert_eq!(DOCK_ANIM_TIMER_INTERVAL_MS, 8);

    let latch = AtomicBool::new(false);
    assert!(!post_wm_app_state_updated(0, &latch));
    assert!(!latch.load(Ordering::Acquire));

    let hwnd = create_test_hwnd(w!("sc-test-post-state"), 0, 0, 200, 40);
    // Pre-latched true -> coalesces and returns false without touching latch.
    latch.store(true, Ordering::Release);
    assert!(!post_wm_app_state_updated(hwnd.0 as isize, &latch));
    assert!(latch.load(Ordering::Acquire));

    // Unlatched -> sets true and queues one WM_APP_STATE_UPDATED.
    latch.store(false, Ordering::Release);
    assert!(post_wm_app_state_updated(hwnd.0 as isize, &latch));
    assert!(latch.load(Ordering::Acquire));
    assert!(!post_wm_app_state_updated(hwnd.0 as isize, &latch));

    // Drain posted message from the thread queue.
    let mut msg = MSG::default();
    let mut count = 0usize;
    unsafe {
        while PeekMessageW(
            &mut msg,
            Some(hwnd),
            WM_APP_STATE_UPDATED,
            WM_APP_STATE_UPDATED,
            PM_REMOVE,
        )
        .as_bool()
        {
            count += 1;
        }
        let _ = DestroyWindow(hwnd);
    }
    assert_eq!(count, 1);
}

