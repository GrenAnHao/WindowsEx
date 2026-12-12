//! Pinned Windows Taskbar `.lnk` shortcut loading and `IShellLinkW` target resolution.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::{ComGuard, PKEY_APP_USER_MODEL_ID, utf16_slice_to_string};

use super::identity::{
    extract_profile_directory_arg, extract_squirrel_process_start_arg, normalize_app_id,
    normalize_path_key,
};
use super::types::{LnkResolvedMeta, PinnedShortcut, ShortcutTargetMeta};

/// Resolves executable target, AUMID, Chromium `--profile-directory`, and Squirrel
/// `--processStart` metadata from `launch_path` when it points to an on-disk `.lnk`.
pub fn resolve_shortcut_target_meta(launch_path: &Path) -> ShortcutTargetMeta {
    let meta = resolve_lnk_if_existing(launch_path);
    ShortcutTargetMeta {
        exe_path: meta.exe_path,
        aumid: meta.aumid,
        profile_directory: meta.profile_directory,
        squirrel_process_start: meta.squirrel_process_start,
    }
}

pub(in crate::window_tracker) fn resolve_lnk_if_existing(launch_path: &Path) -> LnkResolvedMeta {
    let is_lnk = launch_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if is_lnk && launch_path.exists() {
        let _com = ComGuard::init_sta();
        resolve_lnk_target(launch_path)
    } else {
        LnkResolvedMeta::default()
    }
}

/// Loads pinned `.lnk` shortcuts from `%AppData%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar`.
pub fn load_pinned_taskbar_shortcuts() -> Vec<PinnedShortcut> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");
    load_pinned_shortcuts_from_dir(&dir)
}

/// Loads and resolves `.lnk` files from a specific directory using `IShellLinkW` / `IPersistFile`.
pub fn load_pinned_shortcuts_from_dir(dir: &Path) -> Vec<PinnedShortcut> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let _com = ComGuard::init_sta();
    let mut lnk_paths: Vec<PathBuf> = read_dir
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        })
        .collect();
    lnk_paths.sort();

    let mut out = Vec::new();
    for lnk_path in lnk_paths {
        let title = lnk_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();

        let resolved = resolve_lnk_target(&lnk_path);
        let exe_path = resolved.exe_path;
        let aumid = resolved.aumid;
        let profile_directory = resolved.profile_directory;
        let base_id = aumid
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty())
            .or_else(|| exe_path.as_deref().map(normalize_path_key))
            .unwrap_or_else(|| normalize_path_key(&lnk_path));
        let app_id = match &profile_directory {
            Some(prof) => format!("{base_id}::profile={prof}"),
            None => base_id,
        };

        out.push(PinnedShortcut {
            app_id,
            title,
            exe_path,
            launch_path: lnk_path,
            profile_directory,
        });
    }
    out
}

pub(super) fn resolve_lnk_target(lnk_path: &Path) -> LnkResolvedMeta {
    let link: IShellLinkW = match unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
    {
        Ok(l) => l,
        Err(_) => return LnkResolvedMeta::default(),
    };

    let persist: IPersistFile = match link.cast() {
        Ok(p) => p,
        Err(_) => return LnkResolvedMeta::default(),
    };

    let wide_lnk = HSTRING::from(lnk_path.as_os_str());
    if unsafe { persist.Load(&wide_lnk, STGM_READ) }.is_err() {
        return LnkResolvedMeta::default();
    }

    let mut target_buf = [0u16; 1024];
    let mut exe_path = if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
        let s = utf16_slice_to_string(&target_buf);
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    } else {
        None
    };

    let mut aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
        let prop = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }.ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });

    if let Some(ref p) = exe_path
        && let Some(alias) = crate::icons::resolve_app_exec_alias(p)
    {
        if !alias.aumid.is_empty() && aumid.is_none() {
            aumid = Some(alias.aumid);
        }
        if !alias.exe_path.as_os_str().is_empty() {
            exe_path = Some(alias.exe_path);
        }
    }

    let mut args_buf = [0u16; 1024];
    let (profile_directory, squirrel_process_start) =
        if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
            let args_str = utf16_slice_to_string(&args_buf);
            (
                extract_profile_directory_arg(&args_str),
                extract_squirrel_process_start_arg(&args_str),
            )
        } else {
            (None, None)
        };

    LnkResolvedMeta {
        exe_path,
        aumid,
        profile_directory,
        squirrel_process_start,
    }
}
