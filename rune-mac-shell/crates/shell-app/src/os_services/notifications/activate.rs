//! System-native Toast activation (protocol URI -> packaged AUMID launch).

use shell_win32::open_settings_uri;

use super::super::app_discovery::activate_application_with_args;
use super::super::thread_pool::MtaComGuard;
use super::types::SystemNotificationItem;

/// Returns `true` when `s` looks like a shell-launchable URI scheme (e.g., `https://...`,
/// `ntqq-notification://...`, `ms-settings:...`, `tg://...`).
pub fn looks_like_activation_uri(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.starts_with('{') {
        return false;
    }
    if let Some((scheme, rest)) = trimmed.split_once(':') {
        // Reject Windows drive letters like `C:\...`
        if scheme.len() <= 1 {
            return false;
        }
        let scheme_ok = scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        scheme_ok
            && !rest.is_empty()
            && (rest.starts_with("//")
                || scheme.eq_ignore_ascii_case("ms-settings")
                || scheme.eq_ignore_ascii_case("mailto"))
    } else {
        false
    }
}

/// Routes a Toast activation payload (`launch_arg` / protocol URI) to an already-running packaged
/// UWP/MSIX application (such as Microsoft Edge web notifications) on an MTA worker thread.
///
/// **Never** cold-launches unpackaged desktop `.exe` paths: callers must first verify the target
/// application is already running so clicking a retained notification from an exited app never
/// spawns a brand-new process.
pub fn activate_system_notification_on_mta(item: &SystemNotificationItem) -> bool {
    let _com = MtaComGuard::enter();
    let launch = item.launch_arg.trim();
    let is_protocol = item.activation_type.eq_ignore_ascii_case("protocol")
        || looks_like_activation_uri(launch);

    if is_protocol && !launch.is_empty() && open_settings_uri(launch).is_ok() {
        return true;
    }

    let args_opt = (!launch.is_empty()).then_some(launch);
    if item.app_id.contains('!')
        && activate_application_with_args(item.app_id.trim(), args_opt).is_ok()
    {
        return true;
    }
    if let Some(ref parent) = item.parent_id
        && parent.contains('!')
        && activate_application_with_args(parent.trim(), args_opt).is_ok()
    {
        return true;
    }
    false
}
