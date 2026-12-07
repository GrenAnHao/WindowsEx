//! Windows notification presentation state query (`SHQueryUserNotificationState`).

use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState};

/// Queries the current Windows notification presentation state via `SHQueryUserNotificationState`.
///
/// Key raw values used by `shell_ui::ToastPresentationPolicy::from_quns`:
/// - `3` (`QUNS_RUNNING_D3D_FULL_SCREEN`): exclusive D3D fullscreen app -> suppress banner, store in Notification Center
/// - `4` (`QUNS_PRESENTATION_MODE`): presentation mode -> suppress banner, store in Notification Center
/// - `5` (`QUNS_ACCEPTS_NOTIFICATIONS`): normal desktop -> eligible to display banner
///
/// Falls back to `5` (`QUNS_ACCEPTS_NOTIFICATIONS`) if the Win32 query fails.
pub fn query_user_notification_state() -> i32 {
    unsafe { SHQueryUserNotificationState() }
        .map(|state| state.0)
        .unwrap_or(QUNS_ACCEPTS_NOTIFICATIONS.0)
}

#[cfg(test)]
mod tests {
    use shell_ui::{ToastPresentationDecision, ToastPresentationPolicy, ToastSuppressionReason};

    use super::*;

    #[test]
    fn query_user_notification_state_returns_valid_enum_and_wires_policy() {
        let quns = query_user_notification_state();
        assert!(
            (1..=7).contains(&quns),
            "SHQueryUserNotificationState returned unexpected code: {quns}"
        );

        // Verify 3.3 QUNS 3/4 + DND + user_originally_disabled routing against `ToastPresentationPolicy`.
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 3).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 4).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(true, false, 5).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, true, 5).evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled
            )
        );
        assert_eq!(
            ToastPresentationPolicy::from_quns(false, false, 5).evaluate(),
            ToastPresentationDecision::ShowBannerAndStore
        );
    }
}
