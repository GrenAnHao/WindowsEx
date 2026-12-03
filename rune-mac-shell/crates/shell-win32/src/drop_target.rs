//! Native Win32 OLE `IDropTarget` for the Dock HWND, UWP `IApplicationActivationManager`
//! file-launch routing, and Recycle Bin `SHFileOperationW(FO_DELETE, FOF_ALLOWUNDO)`.

use std::ffi::c_void;
use std::mem::{ManuallyDrop, size_of};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, POINT, POINTL, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, DragQueryFileW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_WANTNUKEWARNING, HDROP, IApplicationActivationManager, SHCreateShellItemArrayFromIDLists,
    SHFILEOPSTRUCTW, SHFileOperationW, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, PCWSTR, Ref, implement, w};

use crate::raii::{OwnedCoTaskMemPtr, OwnedStgMedium};
use crate::{ComGuard, Result, ShellWin32Error, utf16_slice_to_string};

/// Drag cursor feedback effect returned by the Dock OLE drop callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZoneEffect {
    None,
    OpenApp,
    RecycleBin,
}

impl DropZoneEffect {
    /// Converts a logical Dock zone effect to Win32 `DROPEFFECT` for `DragEnter` / `DragOver`
    /// cursor feedback.
    #[inline]
    pub const fn to_dropeffect(self) -> DROPEFFECT {
        match self {
            Self::None => DROPEFFECT_NONE,
            Self::OpenApp => DROPEFFECT_COPY,
            Self::RecycleBin => DROPEFFECT_MOVE,
        }
    }

    /// Returns the final `*pdwEffect` reported from `IDropTarget::Drop`.
    ///
    /// Per the Win32 Shell OLE Optimized Move contract, when the drop target itself moves/recycles
    /// the dropped files (`SHFileOperationW(FO_DELETE | FOF_ALLOWUNDO)`), `Drop` MUST return
    /// `DROPEFFECT_NONE` (alongside `CFSTR_PERFORMEDDROPEFFECT = DROPEFFECT_NONE`) so `Explorer.exe`
    /// does not perform an unoptimized source `DeleteFile` that races with or bypasses `$Recycle.Bin`.
    #[inline]
    pub const fn to_drop_completion_effect(self) -> DROPEFFECT {
        match self {
            Self::None | Self::RecycleBin => DROPEFFECT_NONE,
            Self::OpenApp => DROPEFFECT_COPY,
        }
    }
}

/// Event delivered synchronously on the Dock UI thread by [`OleDropTargetGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTargetEvent {
    DragEnter {
        client_x_px: i32,
        client_y_px: i32,
    },
    DragOver {
        client_x_px: i32,
        client_y_px: i32,
    },
    DragLeave,
    Drop {
        client_x_px: i32,
        client_y_px: i32,
        files: Vec<PathBuf>,
    },
}

/// Callback deciding the visual highlight & `DROPEFFECT` for an active OLE file drag over Dock.
pub type DropTargetHandler = Arc<dyn Fn(DropTargetEvent) -> DropZoneEffect + Send + Sync>;

fn cf_hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_hdrop_data(data: Option<&IDataObject>) -> bool {
    let Some(data) = data else {
        return false;
    };
    let fmt = cf_hdrop_format();
    unsafe { data.QueryGetData(&fmt) }.is_ok()
}

fn set_data_object_dword(data: &IDataObject, format_name: PCWSTR, value: u32) {
    let cf = unsafe { RegisterClipboardFormatW(format_name) };
    if cf == 0 || cf > u32::from(u16::MAX) {
        return;
    }
    let Ok(hglobal) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) }) else {
        return;
    };
    if hglobal.is_invalid() {
        return;
    }
    let mut medium_guard = OwnedStgMedium(STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: ManuallyDrop::new(None),
    });
    let ptr = unsafe { GlobalLock(hglobal) } as *mut u32;
    if ptr.is_null() {
        return;
    }
    unsafe {
        ptr.write_unaligned(value);
        let _ = GlobalUnlock(hglobal);
    }
    let fmt = FORMATETC {
        cfFormat: cf as u16,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // With `fRelease = true`, `IDataObject::SetData` takes ownership of `medium` on `Ok(())`;
    // defuse the guard on success, otherwise `Drop` calls `ReleaseStgMedium` automatically.
    if unsafe { data.SetData(&fmt, &medium_guard.0, true) }.is_ok() {
        medium_guard.defuse();
    }
}

/// Marks an OLE Optimized Move on `data` (`CFSTR_PERFORMEDDROPEFFECT = DROPEFFECT_NONE` and
/// `CFSTR_LOGICALPERFORMEDDROPEFFECT = DROPEFFECT_MOVE`) so `Explorer.exe` knows the logical move
/// succeeded without deleting the original files before `SHFileOperationW(FO_DELETE | FOF_ALLOWUNDO)`.
fn mark_optimized_move_performed(data: Option<&IDataObject>) {
    let Some(data) = data else {
        return;
    };
    set_data_object_dword(data, w!("Performed DropEffect"), DROPEFFECT_NONE.0);
    set_data_object_dword(data, w!("Logical Performed DropEffect"), DROPEFFECT_MOVE.0);
}

fn extract_dropped_files(data: Option<&IDataObject>) -> Vec<PathBuf> {
    let Some(data) = data else {
        return Vec::new();
    };
    let fmt = cf_hdrop_format();
    let mut out = Vec::new();
    unsafe {
        let Ok(medium) = data.GetData(&fmt) else {
            return out;
        };
        let medium = OwnedStgMedium(medium);
        let hdrop = HDROP(medium.0.u.hGlobal.0);
        if !hdrop.0.is_null() {
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for idx in 0..count {
                let len = DragQueryFileW(hdrop, idx, None) as usize;
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len + 1];
                let copied = DragQueryFileW(hdrop, idx, Some(&mut buf)) as usize;
                if copied > 0 {
                    let s = utf16_slice_to_string(&buf[..copied.min(buf.len())]);
                    if !s.is_empty() {
                        out.push(PathBuf::from(s));
                    }
                }
            }
        }
    }
    out
}

fn screen_point_to_client_px(hwnd: isize, pt: &POINTL) -> (i32, i32) {
    let mut p = POINT { x: pt.x, y: pt.y };
    if hwnd != 0 {
        let hwnd_win = HWND(hwnd as *mut c_void);
        if unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
            unsafe {
                let _ = ScreenToClient(hwnd_win, &mut p);
            }
        }
    }
    (p.x, p.y)
}

#[implement(IDropTarget)]
struct DockOleDropTarget {
    hwnd: isize,
    has_files: AtomicBool,
    handler: DropTargetHandler,
}

impl IDropTarget_Impl for DockOleDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _key_state: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let has_files = has_hdrop_data(data.as_ref());
        self.has_files.store(has_files, Ordering::Release);
        let mapped = if has_files {
            let (client_x_px, client_y_px) = screen_point_to_client_px(self.hwnd, pt);
            (self.handler)(DropTargetEvent::DragEnter {
                client_x_px,
                client_y_px,
            })
        } else {
            let _ = (self.handler)(DropTargetEvent::DragLeave);
            DropZoneEffect::None
        };
        if !effect.is_null() {
            unsafe {
                *effect = mapped.to_dropeffect();
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _key_state: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let has_files = self.has_files.load(Ordering::Acquire);
        let mapped = if has_files {
            let (client_x_px, client_y_px) = screen_point_to_client_px(self.hwnd, pt);
            (self.handler)(DropTargetEvent::DragOver {
                client_x_px,
                client_y_px,
            })
        } else {
            DropZoneEffect::None
        };
        if !effect.is_null() {
            unsafe {
                *effect = mapped.to_dropeffect();
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.has_files.store(false, Ordering::Release);
        let _ = (self.handler)(DropTargetEvent::DragLeave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _key_state: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let was_files = self.has_files.swap(false, Ordering::AcqRel);
        let files = if was_files || has_hdrop_data(data.as_ref()) {
            extract_dropped_files(data.as_ref())
        } else {
            Vec::new()
        };
        let mapped = if !files.is_empty() {
            let (client_x_px, client_y_px) = screen_point_to_client_px(self.hwnd, pt);
            (self.handler)(DropTargetEvent::Drop {
                client_x_px,
                client_y_px,
                files,
            })
        } else {
            let _ = (self.handler)(DropTargetEvent::DragLeave);
            DropZoneEffect::None
        };
        if mapped == DropZoneEffect::RecycleBin {
            mark_optimized_move_performed(data.as_ref());
        }
        if !effect.is_null() {
            unsafe {
                *effect = mapped.to_drop_completion_effect();
            }
        }
        Ok(())
    }
}

/// RAII OLE Single-Threaded Apartment (STA) guard for a UI thread.
///
/// Claims the thread's COM/OLE apartment early so GPU/DX12 drivers or child libraries cannot
/// switch an uninitialized thread to MTA (`COINIT_MULTITHREADED`), and pairs `OleUninitialize()`
/// strictly when `OleInitialize(None)` incremented the thread's OLE reference count.
pub struct OleThreadGuard {
    ole_initialized: bool,
}

impl OleThreadGuard {
    /// Initializes OLE STA on the calling thread (`OleInitialize(None)`).
    pub fn init() -> Result<Self> {
        match unsafe { OleInitialize(None) } {
            Ok(()) => Ok(Self {
                ole_initialized: true,
            }),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Err(ShellWin32Error::win32(
                "OleInitialize(RPC_E_CHANGED_MODE)",
                err,
            )),
            Err(err) => Err(ShellWin32Error::win32("OleInitialize", err)),
        }
    }
}

impl Drop for OleThreadGuard {
    fn drop(&mut self) {
        if self.ole_initialized {
            unsafe {
                OleUninitialize();
            }
            self.ole_initialized = false;
        }
    }
}

/// RAII registration guard owning an OLE `IDropTarget` bound to a live Dock `HWND`.
///
/// Calls `RevokeDragDrop(hwnd)` strictly before `_ole` drops (`OleUninitialize()`) so Window
/// teardown never leaks COM references.
pub struct OleDropTargetGuard {
    hwnd: isize,
    _ole: OleThreadGuard,
}

impl OleDropTargetGuard {
    /// Registers an OLE `CF_HDROP` `IDropTarget` on `hwnd` (must run on the window's STA thread).
    pub fn register(hwnd: isize, handler: DropTargetHandler) -> Result<Self> {
        if hwnd == 0 {
            return Err(ShellWin32Error::InvalidState(
                "OleDropTargetGuard::register hwnd cannot be 0".into(),
            ));
        }
        let hwnd_win = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
            return Err(ShellWin32Error::InvalidState(
                "OleDropTargetGuard::register target is not a live HWND".into(),
            ));
        }

        let ole = OleThreadGuard::init()?;
        let guard = Self { hwnd, _ole: ole };

        let target: IDropTarget = DockOleDropTarget {
            hwnd,
            has_files: AtomicBool::new(false),
            handler,
        }
        .into();

        if let Err(first_err) = unsafe { RegisterDragDrop(hwnd_win, &target) } {
            // If Rune's default `DropTarget` was installed first on frame 1, revoke it and take
            // ownership so per-slot COPY/MOVE/NONE feedback works on the Dock pill.
            unsafe {
                let _ = RevokeDragDrop(hwnd_win);
            }
            if let Err(retry_err) = unsafe { RegisterDragDrop(hwnd_win, &target) } {
                drop(guard);
                return Err(ShellWin32Error::win32(
                    "RegisterDragDrop",
                    format!("{first_err} (retry: {retry_err})"),
                ));
            }
        }

        Ok(guard)
    }
}

impl Drop for OleDropTargetGuard {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            let hwnd_win = HWND(self.hwnd as *mut c_void);
            if unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
                unsafe {
                    let _ = RevokeDragDrop(hwnd_win);
                }
            }
            self.hwnd = 0;
        }
    }
}

/// Encodes `files` into a Win32 double-NUL terminated UTF-16 buffer for `SHFileOperationW`.
pub fn format_double_null_file_list(files: &[PathBuf]) -> Vec<u16> {
    let mut out = Vec::new();
    for path in files {
        let text = path.to_string_lossy();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.extend(trimmed.encode_utf16());
        out.push(0);
    }
    if out.is_empty() {
        out.push(0);
    }
    out.push(0);
    out
}

/// Moves `files` to the Windows Recycle Bin (`SHFileOperationW(FO_DELETE, FOF_ALLOWUNDO)`).
pub fn recycle_files(files: &[PathBuf]) -> Result<()> {
    let valid_count = files
        .iter()
        .filter(|p| !p.to_string_lossy().trim().is_empty())
        .count();
    if valid_count == 0 {
        return Err(ShellWin32Error::InvalidState(
            "recycle_files requires at least one non-empty path".into(),
        ));
    }
    let _com = ComGuard::init_sta();
    let double_null = format_double_null_file_list(files);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(double_null.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(ShellWin32Error::InvalidState(format!(
            "SHFileOperationW(FO_DELETE | FOF_ALLOWUNDO) failed with code {rc}"
        )));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err(ShellWin32Error::InvalidState(
            "SHFileOperationW(FO_DELETE | FOF_ALLOWUNDO) was aborted by user".into(),
        ));
    }
    Ok(())
}

fn resolve_packaged_aumid(
    exe_or_launch: Option<&Path>,
    explicit_aumid: Option<&str>,
) -> Option<String> {
    let normalize = |raw: &str| -> Option<String> {
        let trimmed = raw.trim();
        let stripped = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("aumid:") {
            &trimmed[6..]
        } else if trimmed.len() >= 17
            && trimmed[..17].eq_ignore_ascii_case("shell:appsfolder\\")
        {
            &trimmed[17..]
        } else {
            trimmed
        };
        let clean = stripped.trim();
        (clean.contains('!') && !clean.is_empty()).then(|| clean.to_string())
    };

    if let Some(raw) = explicit_aumid
        && let Some(aumid) = normalize(raw)
    {
        return Some(aumid);
    }
    if let Some(path) = exe_or_launch {
        let s = path.to_string_lossy();
        if let Some(aumid) = normalize(&s) {
            return Some(aumid);
        }
        if let Some(resolved) = crate::icons::resolve_app_exec_alias(path)
            && !resolved.aumid.is_empty()
        {
            return Some(resolved.aumid);
        }
    }
    None
}

fn activate_packaged_app_for_files(aumid: &str, files: &[PathBuf]) -> Result<()> {
    let _com = ComGuard::init_sta();
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(ApplicationActivationManager)", e))?;

    let mut pidls: Vec<OwnedCoTaskMemPtr<ITEMIDLIST>> = Vec::with_capacity(files.len());
    for file in files {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let path_w = HSTRING::from(file.as_os_str());
        if unsafe { SHParseDisplayName(&path_w, None, &mut pidl, 0, None) }.is_ok()
            && let Some(owned) = OwnedCoTaskMemPtr::from_raw(pidl)
        {
            pidls.push(owned);
        }
    }

    if pidls.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "SHParseDisplayName produced no valid PIDLs for dropped files".into(),
        ));
    }

    let const_pidls: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.as_ptr()).collect();
    let activate_res = match unsafe { SHCreateShellItemArrayFromIDLists(&const_pidls) } {
        Ok(arr) => unsafe {
            manager.ActivateForFile(
                &HSTRING::from(aumid),
                &arr,
                &HSTRING::from("open"),
            )
        }
        .map_err(|e| ShellWin32Error::win32("IApplicationActivationManager::ActivateForFile", e)),
        Err(e) => Err(ShellWin32Error::win32(
            "SHCreateShellItemArrayFromIDLists",
            e,
        )),
    };

    drop(pidls);
    let _pid = activate_res?;
    Ok(())
}

/// Opens dropped `files` with a Dock app target (`IApplicationActivationManager::ActivateForFile`
/// for Store/UWP/AppExecLink packaged apps, or `open_files_with_app` / `open_path_safely` fallback).
pub fn open_files_with_target(
    exe_or_launch: Option<&Path>,
    aumid: Option<&str>,
    files: &[PathBuf],
) -> Result<()> {
    let non_empty: Vec<PathBuf> = files
        .iter()
        .filter(|p| !p.to_string_lossy().trim().is_empty())
        .cloned()
        .collect();
    if non_empty.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "open_files_with_target requires at least one file".into(),
        ));
    }

    if let Some(resolved_aumid) = resolve_packaged_aumid(exe_or_launch, aumid)
        && activate_packaged_app_for_files(&resolved_aumid, &non_empty).is_ok()
    {
        return Ok(());
    }

    if let Some(target) = exe_or_launch
        && !target.as_os_str().is_empty()
    {
        let raw = target.to_string_lossy();
        let is_shell_folder = raw.len() >= 17 && raw[..17].eq_ignore_ascii_case("shell:appsfolder\\");
        if !is_shell_folder {
            return crate::dock_click::open_files_with_app(target, &non_empty);
        }
    }

    for file in &non_empty {
        crate::controls::open_path_safely(file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_zone_effect_maps_to_expected_win32_dropeffect() {
        assert_eq!(DropZoneEffect::None.to_dropeffect(), DROPEFFECT_NONE);
        assert_eq!(DropZoneEffect::OpenApp.to_dropeffect(), DROPEFFECT_COPY);
        assert_eq!(DropZoneEffect::RecycleBin.to_dropeffect(), DROPEFFECT_MOVE);

        // Completion effect on `IDropTarget::Drop` must use Optimized Move (`DROPEFFECT_NONE`)
        // for RecycleBin so Explorer never permanently deletes source files itself.
        assert_eq!(
            DropZoneEffect::None.to_drop_completion_effect(),
            DROPEFFECT_NONE
        );
        assert_eq!(
            DropZoneEffect::OpenApp.to_drop_completion_effect(),
            DROPEFFECT_COPY
        );
        assert_eq!(
            DropZoneEffect::RecycleBin.to_drop_completion_effect(),
            DROPEFFECT_NONE
        );
    }

    #[test]
    fn ole_recycle_bin_drop_marks_optimized_move_on_real_shell_data_object() {
        use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};

        std::thread::spawn(|| {
            let _ole = OleThreadGuard::init().expect("OleThreadGuard::init");
            let tmp_path = std::env::temp_dir().join(format!(
                "rune_ole_opt_move_test_{}.txt",
                std::process::id()
            ));
            std::fs::write(&tmp_path, b"ole recycle bin optimized move test")
                .expect("write temp file");

            let wide_path = HSTRING::from(tmp_path.as_os_str());
            let shell_item: IShellItem =
                unsafe { SHCreateItemFromParsingName(&wide_path, None) }.expect("SHCreateItem");
            let data_obj: IDataObject =
                unsafe { shell_item.BindToHandler(None, &BHID_DataObject) }.expect("BHID_DataObject");

            let seen_files = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
            let seen_cb = Arc::clone(&seen_files);
            let target: IDropTarget = DockOleDropTarget {
                hwnd: 0,
                has_files: AtomicBool::new(false),
                handler: Arc::new(move |ev| match ev {
                    DropTargetEvent::DragEnter { .. } | DropTargetEvent::DragOver { .. } => {
                        DropZoneEffect::RecycleBin
                    }
                    DropTargetEvent::Drop { files, .. } => {
                        *seen_cb.lock().unwrap() = files;
                        DropZoneEffect::RecycleBin
                    }
                    DropTargetEvent::DragLeave => DropZoneEffect::None,
                }),
            }
            .into();

            let pt = POINTL { x: 100, y: 20 };
            let mut enter_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            unsafe {
                target
                    .DragEnter(&data_obj, MODIFIERKEYS_FLAGS(0), pt, &mut enter_effect)
                    .expect("DragEnter");
            }
            assert_eq!(
                enter_effect, DROPEFFECT_MOVE,
                "DragEnter over RecycleBin must show DROPEFFECT_MOVE cursor"
            );

            let mut over_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            unsafe {
                target
                    .DragOver(MODIFIERKEYS_FLAGS(0), pt, &mut over_effect)
                    .expect("DragOver");
            }
            assert_eq!(
                over_effect, DROPEFFECT_MOVE,
                "DragOver RecycleBin must preserve DROPEFFECT_MOVE cursor"
            );

            let mut drop_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            unsafe {
                target
                    .Drop(&data_obj, MODIFIERKEYS_FLAGS(0), pt, &mut drop_effect)
                    .expect("Drop");
            }
            assert_eq!(
                drop_effect, DROPEFFECT_NONE,
                "Drop on RecycleBin must return DROPEFFECT_NONE (Optimized Move) so Explorer never unlinks source"
            );
            assert_eq!(
                seen_files.lock().unwrap().as_slice(),
                std::slice::from_ref(&tmp_path)
            );
            assert!(
                tmp_path.exists(),
                "source file must remain intact on disk until recycle_files() moves it to $Recycle.Bin"
            );

            // Verify CFSTR_PERFORMEDDROPEFFECT == DROPEFFECT_NONE (0) and
            // CFSTR_LOGICALPERFORMEDDROPEFFECT == DROPEFFECT_MOVE (2) on the real Shell IDataObject!
            let read_dword_fmt = |name: PCWSTR| -> Option<u32> {
                let cf = unsafe { RegisterClipboardFormatW(name) };
                let fmt = FORMATETC {
                    cfFormat: cf as u16,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let stg = OwnedStgMedium(unsafe { data_obj.GetData(&fmt) }.ok()?);
                let ptr = unsafe { GlobalLock(stg.0.u.hGlobal) } as *const u32;
                let val = (!ptr.is_null()).then(|| unsafe { ptr.read_unaligned() });
                if !ptr.is_null() {
                    unsafe {
                        let _ = GlobalUnlock(stg.0.u.hGlobal);
                    }
                }
                val
            };
            assert_eq!(
                read_dword_fmt(w!("Performed DropEffect")),
                Some(DROPEFFECT_NONE.0)
            );
            assert_eq!(
                read_dword_fmt(w!("Logical Performed DropEffect")),
                Some(DROPEFFECT_MOVE.0)
            );

            let _ = std::fs::remove_file(&tmp_path);
        })
        .join()
        .expect("ole_recycle_bin_drop test thread");
    }

    #[test]
    fn format_double_null_file_list_separates_items_and_double_terminates() {
        let encoded = format_double_null_file_list(&[
            PathBuf::from(r"C:\Temp\a.txt"),
            PathBuf::from(""),
            PathBuf::from(r"D:\Work\b.png"),
        ]);
        let expected: Vec<u16> = "C:\\Temp\\a.txt\0D:\\Work\\b.png\0\0"
            .encode_utf16()
            .collect();
        assert_eq!(encoded, expected);

        assert_eq!(format_double_null_file_list(&[]), vec![0u16, 0u16]);
    }

    #[test]
    fn recycle_and_open_reject_empty_file_lists_safely() {
        assert!(recycle_files(&[]).is_err());
        assert!(recycle_files(&[PathBuf::from("   ")]).is_err());
        assert!(open_files_with_target(None, None, &[]).is_err());
        assert!(open_files_with_target(None, None, &[PathBuf::from("")]).is_err());
    }

    #[test]
    fn resolve_packaged_aumid_parses_prefixes_and_ignores_plain_exes() {
        assert_eq!(
            resolve_packaged_aumid(
                Some(Path::new(r"shell:AppsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App")),
                None
            ),
            Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into())
        );
        assert_eq!(
            resolve_packaged_aumid(
                None,
                Some("aumid:Microsoft.Windows.Photos_8wekyb3d8bbwe!App")
            ),
            Some("Microsoft.Windows.Photos_8wekyb3d8bbwe!App".into())
        );
        assert_eq!(
            resolve_packaged_aumid(Some(Path::new(r"C:\Windows\notepad.exe")), None),
            None
        );
    }

    #[test]
    fn ole_thread_guard_blocks_mta_hijack_and_allows_backdrop_and_drop_target() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::sync::Once;
        use shell_compositor::{
            BackdropStyle, HostBackdropController, release_thread_backdrop_state,
        };
        use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows::core::w;

        unsafe extern "system" fn test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        static REG_ONCE: Once = Once::new();

        std::thread::spawn(|| {
            let _ole_main = OleThreadGuard::init().expect("OleThreadGuard::init");

            let mta_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert_eq!(
                mta_hr, RPC_E_CHANGED_MODE,
                "MTA hijack must fail with RPC_E_CHANGED_MODE after OleThreadGuard::init"
            );

            let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default() }.into();
            REG_ONCE.call_once(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(test_wnd_proc),
                    hInstance: hinst,
                    lpszClassName: w!("RuneOleDropTestWnd"),
                    ..Default::default()
                };
                unsafe {
                    let _ = RegisterClassW(&wc);
                }
            });

            let menubar_hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("RuneOleDropTestWnd"),
                    w!("MenuBarOleTest"),
                    WS_POPUP,
                    0,
                    0,
                    64,
                    28,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
                .expect("CreateWindowExW(menubar)")
            };
            let dock_hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("RuneOleDropTestWnd"),
                    w!("DockOleTest"),
                    WS_POPUP,
                    0,
                    40,
                    128,
                    64,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
                .expect("CreateWindowExW(dock)")
            };

            let menubar_backdrop = HostBackdropController::attach_with_style(
                menubar_hwnd.0 as isize,
                BackdropStyle::dock_and_menubar(),
            )
            .expect("menubar backdrop");
            let dock_drop = OleDropTargetGuard::register(
                dock_hwnd.0 as isize,
                Arc::new(|_| DropZoneEffect::None),
            )
            .expect("dock OleDropTargetGuard");
            let dock_backdrop = HostBackdropController::attach_with_style(
                dock_hwnd.0 as isize,
                BackdropStyle::dock_and_menubar(),
            )
            .expect("dock backdrop");

            drop(dock_backdrop);
            drop(dock_drop);
            drop(menubar_backdrop);
            unsafe {
                let _ = DestroyWindow(dock_hwnd);
                let _ = DestroyWindow(menubar_hwnd);
            }
            release_thread_backdrop_state();
            drop(_ole_main);
        })
        .join()
        .expect("ole_thread_guard test thread");
    }
}
