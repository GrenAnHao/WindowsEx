//! UWP/MSIX AUMID detection, launch planning, and async application launch dispatch.

use std::path::{Path, PathBuf};

/// Returns `true` when `path` is a virtual `shell:AppsFolder\<AUMID>` launch path.
pub fn is_virtual_uwp_launch_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let trimmed = s.trim();
    trimmed
        .get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case("shell:appsfolder\\"))
}

/// Resolves a clean UWP/MSIX Application User Model ID from an explicit `aumid` field or a
/// virtual `shell:AppsFolder\<AUMID>` launch path.
pub fn resolve_uwp_aumid(aumid: Option<&str>, launch_path: Option<&Path>) -> Option<String> {
    if let Some(raw) = aumid
        && let Some(clean) = crate::os_services::strip_aumid_prefix(raw)
    {
        return Some(clean.to_string());
    }
    if let Some(lp) = launch_path
        && is_virtual_uwp_launch_path(lp)
        && let Some(clean) = crate::os_services::strip_aumid_prefix(&lp.to_string_lossy())
    {
        return Some(clean.to_string());
    }
    None
}

/// Returns `true` when a `SpotlightEntry` should decode its icon strictly on the MTA WinRT
/// `GetLogo` pipeline rather than the STA `IShellItemImageFactory` `.lnk` pipeline.
pub fn should_load_uwp_logo_on_mta(
    aumid: Option<&str>,
    icon_path: Option<&Path>,
    launch_path: Option<&Path>,
) -> bool {
    if resolve_uwp_aumid(aumid, launch_path).is_none() {
        return false;
    }
    if icon_path.is_some() {
        return false;
    }
    launch_path.is_none_or(is_virtual_uwp_launch_path)
}

/// Strategy selected for launching an application from Spotlight, Apps Launcher, or Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppLaunchPlan {
    /// Launch via STA `ShellExecuteExW` first (for real on-disk `.lnk`/`.exe`/`.url`/`.appref-ms`),
    /// optionally falling back to `IApplicationActivationManager::ActivateApplication`.
    ShellPathThenAumid {
        path: PathBuf,
        fallback_aumid: Option<String>,
    },
    /// Launch via `IApplicationActivationManager::ActivateApplication` first (for packaged UWP/MSIX
    /// or off-disk AUMID entries), falling back to an on-disk path or `shell:AppsFolder\<AUMID>`.
    AumidThenShellFolder {
        aumid: String,
        fallback_path: Option<PathBuf>,
    },
    /// Neither a launchable path nor a valid AUMID is present.
    Unlaunchable,
}

/// Pure launch planner prioritizing on-disk shell paths (`.lnk`/`.exe`/`.url`/`.appref-ms`) over
/// Win32 `PKEY_AppUserModel_ID` metadata while routing `shell:AppsFolder\` virtual UWP apps to
/// `IApplicationActivationManager` with Shell fallback.
pub fn decide_app_launch_plan(
    launch_path: Option<&Path>,
    aumid: Option<&str>,
    path_exists_on_disk: bool,
) -> AppLaunchPlan {
    let resolved_aumid = resolve_uwp_aumid(aumid, launch_path);
    let clean_path = launch_path.filter(|p| !p.to_string_lossy().trim().is_empty());

    if let Some(path) = clean_path {
        if is_virtual_uwp_launch_path(path) {
            return match resolved_aumid {
                Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
                    aumid,
                    fallback_path: None,
                },
                None => AppLaunchPlan::ShellPathThenAumid {
                    path: path.to_path_buf(),
                    fallback_aumid: None,
                },
            };
        }
        if shell_win32::is_protected_windows_apps_package_path(path)
            && let Some(aumid) = resolved_aumid
        {
            return AppLaunchPlan::AumidThenShellFolder {
                aumid,
                fallback_path: None,
            };
        }
        if path_exists_on_disk {
            return AppLaunchPlan::ShellPathThenAumid {
                path: path.to_path_buf(),
                fallback_aumid: resolved_aumid,
            };
        }
        return match resolved_aumid {
            Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
                aumid,
                fallback_path: Some(path.to_path_buf()),
            },
            None => AppLaunchPlan::ShellPathThenAumid {
                path: path.to_path_buf(),
                fallback_aumid: None,
            },
        };
    }

    match resolved_aumid {
        Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path: None,
        },
        None => AppLaunchPlan::Unlaunchable,
    }
}

fn open_shell_path_with_url_fallback(path: &Path) -> Result<(), String> {
    match shell_win32::launch_path_deelevated(path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let is_url = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("url"));
            if is_url
                && let Some(uri) = shell_win32::icons::parse_url_shortcut_fields(path).url
            {
                match shell_win32::open_settings_uri(&uri) {
                    Ok(()) => return Ok(()),
                    Err(uri_err) => {
                        return Err(format!("{err}; .url fallback '{uri}' failed: {uri_err}"));
                    }
                }
            }
            Err(err.to_string())
        }
    }
}

/// Launches an application asynchronously using [`decide_app_launch_plan`] with bidirectional
/// ShellExecute <-> `ActivateApplication` fallback and structured diagnostic logging.
pub fn launch_app_entry_async(
    source: &'static str,
    launch_path: Option<PathBuf>,
    aumid: Option<String>,
) {
    let path_exists = launch_path
        .as_deref()
        .is_some_and(|p| !is_virtual_uwp_launch_path(p) && p.exists());
    match decide_app_launch_plan(launch_path.as_deref(), aumid.as_deref(), path_exists) {
        AppLaunchPlan::ShellPathThenAumid {
            path,
            fallback_aumid,
        } => {
            let spawn_res = std::thread::Builder::new()
                .name("shell-app-launch".into())
                .spawn(move || {
                    if let Err(err) = open_shell_path_with_url_fallback(&path) {
                        let msg =
                            format!("{source} shell launch '{}' failed: {err}", path.display());
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        if let Some(aumid) = fallback_aumid {
                            let aumid_log = aumid.clone();
                            crate::os_services::activate_application_async(
                                aumid,
                                Some(Box::new(move |res| {
                                    if let Err(act_err) = res {
                                        let fb_msg = format!(
                                            "{source} fallback activate_application('{aumid_log}') failed: {act_err}"
                                        );
                                        shell_win32::log_warn(&fb_msg);
                                        eprintln!("[shell-app] {fb_msg}");
                                    }
                                })),
                            );
                        }
                    }
                });
            if let Err(err) = spawn_res {
                let msg = format!("{source} spawn shell-app-launch failed: {err}");
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
            }
        }
        AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => {
            let aumid_log = aumid.clone();
            crate::os_services::activate_application_async(
                aumid.clone(),
                Some(Box::new(move |res| {
                    if let Err(err) = res {
                        let msg = format!(
                            "{source} activate_application('{aumid_log}') failed: {err}"
                        );
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        let spawn_res = std::thread::Builder::new()
                            .name("shell-app-launch-fallback".into())
                            .spawn(move || {
                                if let Some(ref fb_path) = fallback_path
                                    && !is_virtual_uwp_launch_path(fb_path)
                                    && fb_path.exists()
                                {
                                    match open_shell_path_with_url_fallback(fb_path) {
                                        Ok(()) => return,
                                        Err(fb_err) => {
                                            let fb_msg = format!(
                                                "{source} fallback shell launch '{}' failed: {fb_err}",
                                                fb_path.display()
                                            );
                                            shell_win32::log_warn(&fb_msg);
                                            eprintln!("[shell-app] {fb_msg}");
                                        }
                                    }
                                }
                                let shell_uri = format!(r"shell:AppsFolder\{aumid}");
                                if let Err(shell_err) = shell_win32::open_settings_uri(&shell_uri) {
                                    let uri_msg = format!(
                                        "{source} fallback ShellExecute('{shell_uri}') failed: {shell_err}"
                                    );
                                    shell_win32::log_warn(&uri_msg);
                                    eprintln!("[shell-app] {uri_msg}");
                                }
                            });
                        if let Err(spawn_err) = spawn_res {
                            let s_msg = format!(
                                "{source} spawn shell-app-launch-fallback failed: {spawn_err}"
                            );
                            shell_win32::log_warn(&s_msg);
                            eprintln!("[shell-app] {s_msg}");
                        }
                    }
                })),
            );
        }
        AppLaunchPlan::Unlaunchable => {
            let msg = format!("{source} launch skipped: empty launch_path and aumid");
            shell_win32::log_warn(&msg);
            eprintln!("[shell-app] {msg}");
        }
    }
}
