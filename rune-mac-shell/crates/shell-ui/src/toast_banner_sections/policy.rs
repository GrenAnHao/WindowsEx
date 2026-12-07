/// Raw `QUERY_USER_NOTIFICATION_STATE` value for D3D exclusive fullscreen (`QUNS_RUNNING_D3D_FULL_SCREEN`).
pub const QUNS_RUNNING_D3D_FULL_SCREEN_RAW: i32 = 3;
/// Raw `QUERY_USER_NOTIFICATION_STATE` value for presentation mode (`QUNS_PRESENTATION_MODE`).
pub const QUNS_PRESENTATION_MODE_RAW: i32 = 4;

/// Pure helper returning `true` when raw `SHQueryUserNotificationState` equals `3`
/// (`QUNS_RUNNING_D3D_FULL_SCREEN`) or `4` (`QUNS_PRESENTATION_MODE`).
#[inline]
pub const fn is_quns_fullscreen_or_presentation(quns_state: i32) -> bool {
    quns_state == QUNS_RUNNING_D3D_FULL_SCREEN_RAW || quns_state == QUNS_PRESENTATION_MODE_RAW
}

/// Reason why a toast notification was routed silently to Notification Center instead of popping a
/// desktop banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToastSuppressionReason {
    /// User's pre-takeover Windows toast preference (`NOC_GLOBAL_SETTING_TOASTS_ENABLED`) was `0`.
    UserOriginallyDisabled,
    /// Shell Do Not Disturb mode is currently enabled.
    DoNotDisturb,
    /// OS reported D3D exclusive fullscreen (`QUNS == 3`) or Presentation Mode (`QUNS == 4`).
    FullscreenOrPresentation,
}

/// Pure routing decision returned by [`ToastPresentationPolicy::evaluate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToastPresentationDecision {
    /// Pop a floating desktop toast banner AND store the notification in Notification Center.
    ShowBannerAndStore,
    /// Do NOT pop a desktop banner; still store the notification in Notification Center.
    NotificationCenterOnly(ToastSuppressionReason),
}

impl ToastPresentationDecision {
    /// Returns `true` iff the desktop banner should be presented.
    #[inline]
    pub const fn should_show_banner(self) -> bool {
        matches!(self, Self::ShowBannerAndStore)
    }

    /// Returns the suppression reason when the banner is withheld (`None` when showing).
    #[inline]
    pub const fn suppression_reason(self) -> Option<ToastSuppressionReason> {
        match self {
            Self::ShowBannerAndStore => None,
            Self::NotificationCenterOnly(reason) => Some(reason),
        }
    }
}

/// Pure presentation policy inputs evaluated before popping a desktop toast banner (task 3.3).
///
/// Regardless of the decision, callers still persist the incoming notification into Notification
/// Center and Dock unread badges; this policy strictly controls whether the floating desktop
/// banner pops up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ToastPresentationPolicy {
    /// Whether the shell's Do Not Disturb toggle is enabled.
    pub is_dnd_enabled: bool,
    /// Whether the user had natively disabled toast banners prior to WPN takeover
    /// (`NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0`, design D4).
    pub user_originally_disabled: bool,
    /// Whether `SHQueryUserNotificationState` returned `3` (`QUNS_RUNNING_D3D_FULL_SCREEN`) or
    /// `4` (`QUNS_PRESENTATION_MODE`) (design D6).
    pub user_notification_state_fullscreen_or_presentation: bool,
}

impl ToastPresentationPolicy {
    /// Constructs a [`ToastPresentationPolicy`] directly from raw `SHQueryUserNotificationState`.
    #[inline]
    pub const fn from_quns(
        is_dnd_enabled: bool,
        user_originally_disabled: bool,
        quns_state: i32,
    ) -> Self {
        Self {
            is_dnd_enabled,
            user_originally_disabled,
            user_notification_state_fullscreen_or_presentation: is_quns_fullscreen_or_presentation(
                quns_state,
            ),
        }
    }

    /// Evaluates whether the notification should pop a desktop banner or go to Notification Center
    /// only.
    #[inline]
    pub const fn evaluate(self) -> ToastPresentationDecision {
        if self.user_originally_disabled {
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled,
            )
        } else if self.is_dnd_enabled {
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        } else if self.user_notification_state_fullscreen_or_presentation {
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation,
            )
        } else {
            ToastPresentationDecision::ShowBannerAndStore
        }
    }

    /// Convenience boolean predicate (`true` iff the desktop banner should be shown).
    #[inline]
    pub const fn should_show_banner(self) -> bool {
        self.evaluate().should_show_banner()
    }
}

/// Top-level pure predicate deciding whether a desktop toast banner should pop under `policy`.
#[inline]
pub const fn should_show_banner(policy: ToastPresentationPolicy) -> bool {
    policy.should_show_banner()
}
